//! Sessioni salvate (JSON) e segreti (portachiavi del sistema operativo).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::ssh::{err, Res};
use crate::tunnel::TunnelSpec;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Session {
    /// "ssh" (anche se vuoto), "telnet", "serial", "vnc" oppure "rdp"
    pub protocol: String,
    /// Vuoto per le connessioni rapide non salvate.
    pub id: String,
    pub name: String,
    pub folder: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    /// "auto", "password" oppure "key"
    pub auth: String,
    pub key_path: String,
    /// Id della sessione da usare come jump host.
    pub jump: String,
    pub tunnels: Vec<TunnelSpec>,
    pub x11: bool,
    pub agent_forward: bool,
    /// Velocità della porta seriale (il percorso è in `host`).
    pub baud: u32,
    // Catalogo
    pub tags: Vec<String>,
    /// "", "dev", "test" oppure "prod"
    pub env: String,
    pub favorite: bool,
    pub notes: String,
    /// Comando scritto nella shell appena aperta.
    pub start_command: String,
    /// "terminal" (anche se vuoto), "files" oppure "server"
    pub open_with: String,
}

impl Session {
    pub fn is_ssh(&self) -> bool {
        self.protocol.is_empty() || self.protocol == "ssh"
    }
}

pub fn dir() -> Res<PathBuf> {
    Ok(dirs::config_dir().ok_or("Cartella di configurazione non trovata")?.join("Shellhen"))
}

pub fn file() -> Res<PathBuf> {
    Ok(dir()?.join("sessions.json"))
}

pub fn load(path: &Path) -> Res<Vec<Session>> {
    match std::fs::read(path) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("{} è danneggiato: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(err(e)),
    }
}

pub fn save(path: &Path, sessions: &[Session]) -> Res<()> {
    write(path, &serde_json::to_vec_pretty(sessions).map_err(err)?)
}

/// Scrittura atomica: un'interruzione non lascia file a metà.
pub fn write(path: &Path, data: &[u8]) -> Res<()> {
    std::fs::create_dir_all(path.parent().ok_or("Percorso non valido")?).map_err(err)?;
    let tmp = path.with_extension("tmp");
    // Può contenere comandi e indirizzi: lo legge solo chi l'ha creato.
    let _ = std::fs::remove_file(&tmp);
    let mut o = std::fs::OpenOptions::new();
    o.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    std::io::Write::write_all(&mut o.open(&tmp).map_err(err)?, data).map_err(err)?;
    std::fs::rename(&tmp, path).map_err(err)
}

/// Aggiunge sessioni esportate altrove, con nuovi id e jump host coerenti.
pub fn merge(all: &mut Vec<Session>, mut new: Vec<Session>) -> usize {
    let ids: std::collections::HashMap<String, String> =
        new.iter().map(|s| (s.id.clone(), uuid::Uuid::new_v4().to_string())).collect();
    for s in &mut new {
        s.id = ids[&s.id].clone();
        s.jump = ids.get(&s.jump).cloned().unwrap_or_default();
    }
    let n = new.len();
    all.extend(new);
    n
}

/// Catena di sessioni dal primo jump host alla destinazione.
pub fn chain(target: Session, all: &[Session]) -> Res<Vec<Session>> {
    let mut hops = vec![target];
    loop {
        let jump = &hops[hops.len() - 1].jump;
        if jump.is_empty() {
            hops.reverse();
            return Ok(hops);
        }
        if hops.iter().any(|h| &h.id == jump) {
            return Err("I jump host formano un ciclo".into());
        }
        let next = all.iter().find(|s| &s.id == jump).ok_or("Il jump host non esiste più")?;
        if !next.is_ssh() {
            return Err("Un jump host deve essere una sessione SSH".into());
        }
        hops.push(next.clone());
    }
}

fn entry(id: &str) -> Res<keyring::Entry> {
    keyring::Entry::new("Shellhen", id).map_err(err)
}

pub fn secret(id: &str) -> Option<String> {
    if id.is_empty() {
        return None;
    }
    entry(id).ok()?.get_password().ok()
}

pub fn set_secret(id: &str, value: &str) -> Res<()> {
    entry(id)?.set_password(value).map_err(|e| format!("Portachiavi: {e}"))
}

pub fn delete_secret(id: &str) -> Res<()> {
    match entry(id)?.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(format!("Portachiavi: {e}")),
    }
}

/// Legge gli host di un `ssh_config`. Ignora i modelli con caratteri jolly,
/// `Match` e `Include`.
pub fn parse_ssh_config(text: &str, default_user: &str) -> Vec<Session> {
    let mut out: Vec<Session> = vec![];
    let mut current: Vec<usize> = vec![];
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some(i) = line.find(|c: char| c.is_whitespace() || c == '=') else { continue };
        let key = line[..i].to_lowercase();
        let value = line[i..].trim_start_matches(|c: char| c.is_whitespace() || c == '=').trim();
        let unquoted = value.trim_matches('"').to_string();
        match key.as_str() {
            "host" => {
                current.clear();
                for name in value.split_whitespace().filter(|n| !n.contains(['*', '?', '!'])) {
                    current.push(out.len());
                    out.push(Session {
                        id: uuid::Uuid::new_v4().to_string(),
                        name: name.into(),
                        folder: "ssh_config".into(),
                        host: name.into(),
                        port: 22,
                        user: default_user.into(),
                        auth: "auto".into(),
                        ..Default::default()
                    });
                }
            }
            "match" => current.clear(),
            _ => {
                for &i in &current {
                    let s = &mut out[i];
                    match key.as_str() {
                        "hostname" => s.host = unquoted.replace("%h", &s.name),
                        "user" => s.user = unquoted.clone(),
                        "port" => s.port = unquoted.parse().unwrap_or(22),
                        "identityfile" if s.key_path.is_empty() => {
                            s.key_path = unquoted.clone();
                            s.auth = "key".into();
                        }
                        "forwardx11" => s.x11 = unquoted.eq_ignore_ascii_case("yes"),
                        "forwardagent" => s.agent_forward = unquoted.eq_ignore_ascii_case("yes"),
                        // Per ora il nome: risolto in id più sotto.
                        "proxyjump" if unquoted != "none" => s.jump = unquoted.clone(),
                        _ => {}
                    }
                }
            }
        }
    }
    let ids: Vec<(String, String)> = out.iter().map(|s| (s.name.clone(), s.id.clone())).collect();
    let mut extra: Vec<Session> = vec![];
    for s in out.iter_mut().filter(|s| !s.jump.is_empty()) {
        let spec = std::mem::take(&mut s.jump);
        if let Some((_, id)) = ids.iter().find(|(n, _)| *n == spec) {
            s.jump = id.clone();
        } else if let Some(x) = extra.iter().find(|x| x.name == spec) {
            s.jump = x.id.clone();
        } else if !spec.contains(',') {
            let (user, rest) = spec.split_once('@').unwrap_or((default_user, &spec));
            let (host, port) = match rest.rsplit_once(':') {
                Some((h, p)) => (h, p.parse().unwrap_or(22)),
                None => (rest, 22),
            };
            let id = uuid::Uuid::new_v4().to_string();
            extra.push(Session {
                id: id.clone(),
                name: spec.clone(),
                folder: "ssh_config".into(),
                host: host.into(),
                port,
                user: user.into(),
                auth: "auto".into(),
                ..Default::default()
            });
            s.jump = id;
        } else {
            s.name = format!("{} (jump multipli da configurare)", s.name);
        }
    }
    out.extend(extra);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn importa_ssh_config() {
        let v = parse_ssh_config(
            "Host *\n User x\nHost web db\n HostName=%h.example.com\n Port 2222\n ProxyJump bast\n\
             Host bast\n User root\n IdentityFile \"~/.ssh/k 1\"\nHost z\n ProxyJump joe@j.it:99\n",
            "me",
        );
        assert_eq!(v.len(), 5);
        assert_eq!((v[0].host.as_str(), v[0].port, v[0].user.as_str()), ("web.example.com", 2222, "me"));
        assert_eq!(v[1].jump, v[2].id);
        assert_eq!((v[2].auth.as_str(), v[2].key_path.as_str()), ("key", "~/.ssh/k 1"));
        assert_eq!((v[4].user.as_str(), v[4].host.as_str(), v[4].port), ("joe", "j.it", 99));
        assert_eq!(v[3].jump, v[4].id);
        let c = chain(v[1].clone(), &v).unwrap();
        assert_eq!(c[0].name, "bast");
    }

    #[test]
    fn ciclo_di_jump() {
        let a = Session { id: "a".into(), jump: "b".into(), ..Default::default() };
        let b = Session { id: "b".into(), jump: "a".into(), ..Default::default() };
        assert!(chain(a.clone(), &[a, b]).is_err());
    }

    #[test]
    fn salva_e_ricarica() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("x/s.json");
        assert!(load(&f).unwrap().is_empty());
        save(&f, &[Session { name: "a".into(), ..Default::default() }]).unwrap();
        assert_eq!(load(&f).unwrap()[0].name, "a");
        std::fs::write(&f, "{rotto").unwrap();
        assert!(load(&f).is_err());
    }
}
