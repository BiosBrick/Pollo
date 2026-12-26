//! Creazione delle chiavi SSH e installazione sul server.

use std::io::Write;
use std::path::Path;

use russh::keys::{parse_public_key_base64, ssh_key::LineEnding, Algorithm, HashAlg, PrivateKey, PublicKey};
use serde::Serialize;

use crate::ssh::{err, expand_home, Conn, Res};

#[derive(Serialize)]
pub struct KeyInfo {
    pub name: String,
    pub path: String,
    pub kind: String,
    pub fingerprint: String,
    pub public: String,
}

pub fn list() -> Res<Vec<KeyInfo>> {
    let mut v = vec![];
    let Ok(dir) = std::fs::read_dir(expand_home("~/.ssh")) else { return Ok(v) };
    for e in dir.flatten() {
        let path = e.path();
        if path.extension().is_none_or(|x| x != "pub") {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let Some(key) = text.split_whitespace().nth(1).and_then(|k| parse_public_key_base64(k).ok()) else {
            continue;
        };
        let private = path.with_extension("");
        v.push(KeyInfo {
            name: private.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            path: private.display().to_string(),
            kind: key.algorithm().to_string(),
            fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
            public: text.trim().to_string(),
        });
    }
    v.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(v)
}

/// La parte pubblica, se il file è di una chiave che sta in un dispositivo: si legge anche senza passphrase.
pub fn device_public(path: &Path) -> Option<PublicKey> {
    let key = PrivateKey::from_openssh(std::fs::read(path).ok()?).ok()?;
    crate::agent::on_device(&key.algorithm()).then(|| key.public_key().clone())
}

fn write_new(path: &Path, text: &str, private: bool) -> Res<()> {
    let mut o = std::fs::OpenOptions::new();
    // Mai sovrascrivere una chiave esistente.
    o.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        o.mode(if private { 0o600 } else { 0o644 });
    }
    #[cfg(not(unix))]
    let _ = private;
    let mut f = o.open(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::AlreadyExists => format!("{} esiste già: scegli un altro nome", path.display()),
        _ => format!("{}: {e}", path.display()),
    })?;
    f.write_all(text.as_bytes()).map_err(err)
}

pub fn generate(name: &str, passphrase: &str) -> Res<()> {
    let ok = |c: char| c.is_ascii_alphanumeric() || "-_.".contains(c);
    if name.is_empty() || name.starts_with('.') || name.ends_with(".pub") || !name.chars().all(ok) {
        return Err("Nome non valido: usa lettere, numeri, - _ e punto".into());
    }
    let dir = expand_home("~/.ssh");
    std::fs::create_dir_all(&dir).map_err(err)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).map_err(err)?;
    }
    let mut key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).map_err(err)?;
    key.set_comment(name);
    let public = key.public_key().to_openssh().map_err(err)?;
    if !passphrase.is_empty() {
        key = key.encrypt(&mut rand::rng(), passphrase).map_err(err)?;
    }
    let public_path = dir.join(format!("{name}.pub"));
    if public_path.exists() {
        return Err(format!("{} esiste già: scegli un altro nome", public_path.display()));
    }
    write_new(&dir.join(name), &key.to_openssh(LineEnding::LF).map_err(err)?, true)?;
    write_new(&public_path, &format!("{public}\n"), false)
}

/// La riga per `authorized_keys`. Solo tipo e corpo, già verificati: il commento potrebbe contenere apici.
fn authorized(public: &str) -> Res<String> {
    let mut parts = public.split_whitespace();
    let (kind, body) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let key = parse_public_key_base64(body).map_err(|_| "Chiave pubblica non valida")?;
    if key.algorithm().to_string() != kind {
        return Err("Chiave pubblica non valida".into());
    }
    Ok(format!("{kind} {body}"))
}

/// Autorizza la chiave pubblica per l'utente connesso, senza duplicarla.
pub async fn install(conn: &Conn, public: &str) -> Res<()> {
    let line = authorized(public)?;
    let script = format!(
        "umask 077; mkdir -p ~/.ssh && f=~/.ssh/authorized_keys && touch \"$f\" && \
         {{ grep -qF '{line}' \"$f\" || {{ [ -z \"$(tail -c1 \"$f\")\" ] || echo >> \"$f\"; \
         echo '{line}' >> \"$f\"; }}; }}"
    );
    let (out, code) = conn.script(&script, 30).await?;
    match code {
        Some(0) => Ok(()),
        _ => Err(format!("Installazione non riuscita: {}", out.trim())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Chiave pubblica inventata, tutta di 1.
    const DEVICE: &str = "AAAAGnNrLXNzaC1lZDI1NTE5QG9wZW5zc2guY29tAAAAIAEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAAAABHNzaDo=";

    #[test]
    fn riga_da_autorizzare() {
        let line = format!("sk-ssh-ed25519@openssh.com {DEVICE}");
        // Anche per una chiave che sta in un dispositivo; il commento non arriva al server.
        assert_eq!(authorized(&format!("{line} anna'; rm -rf ~ #")).unwrap(), line);
        for bad in ["", "ssh-ed25519", &format!("ssh-ed25519 {DEVICE}"), "ssh-ed25519 '$(id)'"] {
            assert!(authorized(bad).is_err(), "{bad}");
        }
    }
}
