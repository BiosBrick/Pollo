//! Lettura e modifica di `known_hosts`, con le stesse regole di OpenSSH.

use std::path::Path;

use hmac::{Hmac, KeyInit, Mac};
use russh::keys::ssh_key::known_hosts::HostPatterns;
use russh::keys::{known_hosts, parse_public_key_base64, Algorithm, PublicKey};

use crate::ssh::{err, Res};

/// Che cosa dice una riga della sua chiave.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark {
    /// È la chiave del server.
    Host,
    /// `@cert-authority`: firma i certificati del server.
    Authority,
    /// `@revoked`: non vale più, né come chiave né come autorità.
    Revoked,
}

/// Una riga che riguarda il server cercato.
pub struct Known {
    /// Riga del file, contata come in un editor: commenti e righe vuote compresi.
    pub line: usize,
    pub mark: Mark,
    /// Vale per il nome senza la porta: conta solo se per la porta non c'è altro.
    pub any_port: bool,
    pub key: PublicKey,
}

/// Le chiavi da confrontare. Come OpenSSH: su una porta diversa dalla 22, se non c'è
/// nulla per quella porta, valgono quelle scritte per il solo nome.
pub fn keys(all: &[Known]) -> impl Iterator<Item = &Known> {
    let any_port = exact(all).next().is_none();
    all.iter().filter(move |k| k.mark == Mark::Host && k.any_port == any_port)
}

/// L'autorità `ca`, se può firmare per questo server: anche qui il solo nome vale per ogni porta.
pub fn authority<'a>(all: &'a [Known], ca: &PublicKey) -> Option<&'a Known> {
    let mut found: Vec<_> = all.iter().filter(|k| k.mark == Mark::Authority && k.key.key_data() == ca.key_data()).collect();
    found.sort_by_key(|k| k.any_port);
    found.into_iter().next()
}

/// Le chiavi registrate proprio per questo server e questa porta.
pub fn exact(all: &[Known]) -> impl Iterator<Item = &Known> {
    all.iter().filter(|k| k.mark == Mark::Host && !k.any_port)
}

pub fn same_kind(a: &Algorithm, b: &Algorithm) -> bool {
    a == b || matches!((a, b), (Algorithm::Rsa { .. }, Algorithm::Rsa { .. }))
}

/// Il nome con cui OpenSSH registra un server.
fn name(host: &str, port: u16) -> String {
    let host = host.to_lowercase();
    if port == 22 { host } else { format!("[{host}]:{port}") }
}

pub(crate) fn glob(pattern: &[u8], text: &[u8]) -> bool {
    // Senza ricorsione: tanti asterischi non devono moltiplicare il lavoro.
    let (mut p, mut t, mut star) = (0, 0, None);
    while t < text.len() {
        match pattern.get(p) {
            Some(b'*') => {
                star = Some((p, t));
                p += 1;
            }
            Some(c) if *c == b'?' || *c == text[t] => {
                p += 1;
                t += 1;
            }
            _ => match star {
                Some((sp, st)) => {
                    star = Some((sp, st + 1));
                    p = sp + 1;
                    t = st + 1;
                }
                None => return false,
            },
        }
    }
    pattern[p..].iter().all(|c| *c == b'*')
}

/// Il primo campo della riga riguarda questo server?
fn matches(hosts: &str, name: &str) -> bool {
    if hosts.starts_with("|1|") {
        let Ok(HostPatterns::HashedName { salt, hash }) = hosts.parse() else { return false };
        let Ok(mac) = Hmac::<sha1::Sha1>::new_from_slice(&salt) else { return false };
        return mac.chain_update(name).verify_slice(&hash).is_ok();
    }
    // Il nome cercato è già minuscolo.
    let hosts = hosts.to_ascii_lowercase();
    let mut found = false;
    for p in hosts.split(',') {
        match p.strip_prefix('!') {
            Some(p) if glob(p.as_bytes(), name.as_bytes()) => return false,
            Some(_) => {}
            None => found |= glob(p.as_bytes(), name.as_bytes()),
        }
    }
    found
}

fn read(path: &Path) -> Res<Vec<u8>> {
    match std::fs::read(path) {
        Ok(b) => Ok(b),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(format!("Impossibile leggere known_hosts: {e}")),
    }
}

/// Le righe che riguardano un server: chiavi, autorità e revoche.
pub fn lookup(path: &Path, host: &str, port: u16) -> Res<Vec<Known>> {
    let (full, bare) = (name(host, port), name(host, 22));
    let mut out = vec![];
    for (i, line) in read(path)?.split(|b| *b == b'\n').enumerate() {
        let line = String::from_utf8_lossy(line);
        let mut f = line.split_whitespace().peekable();
        let mark = match f.next_if(|x| x.starts_with('@')) {
            None => Mark::Host,
            // Dopo un tabulatore OpenSSH non la riconosce: nel dubbio non ci si fida.
            Some("@cert-authority") if line.trim_start().starts_with("@cert-authority ") => Mark::Authority,
            Some("@revoked") => Mark::Revoked,
            Some(_) => continue,
        };
        let (Some(hosts), Some(kind), Some(key)) = (f.next(), f.next(), f.next()) else { continue };
        // Il tipo è un numero nelle righe del vecchio SSH 1.
        if hosts.starts_with('#') || kind.bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        let any_port = !matches(hosts, &full);
        if !any_port || matches(hosts, &bare) {
            let key = match parse_public_key_base64(key) {
                Ok(k) => k,
                Err(_) if mark == Mark::Authority => continue,
                Err(e) => return Err(format!("Impossibile leggere known_hosts: riga {}, {e}", i + 1)),
            };
            // Una riga che si contraddice non vale; una revoca sì, per prudenza.
            if mark != Mark::Revoked && key.algorithm().as_str() != kind {
                continue;
            }
            out.push(Known { line: i + 1, mark, any_port, key });
        }
    }
    Ok(out)
}

pub fn learn(path: &Path, host: &str, port: u16, key: &PublicKey) -> Res<()> {
    known_hosts::learn_known_hosts_path(&host.to_lowercase(), port, key, path)
        .map_err(|e| format!("Impossibile scrivere known_hosts: {e}"))
}

/// Mette `new` al posto delle chiavi `old` di un solo server. Gli altri nomi
/// sulla stessa riga tengono la loro chiave. Prima conserva una copia del file.
pub fn replace(path: &Path, host: &str, port: u16, old: &[PublicKey], new: &PublicKey) -> Res<()> {
    let now = lookup(path, host, port)?;
    if exact(&now).any(|k| k.key.key_data() == new.key_data()) {
        return Ok(()); // Già sostituita da un'altra scheda.
    }
    let stale: Vec<usize> = exact(&now)
        .filter(|k| old.iter().any(|o| o.key_data() == k.key.key_data()))
        .map(|k| k.line)
        .collect();
    if stale.is_empty() {
        return learn(path, host, port, new);
    }
    let name = name(host, port);
    let public = PublicKey::from(new.key_data().clone()).to_openssh().map_err(err)?;
    let bytes = read(path)?;
    let mut out: Vec<u8> = vec![];
    let mut written = false;
    for (i, line) in bytes.split_inclusive(|b| *b == b'\n').enumerate() {
        if !stale.contains(&(i + 1)) {
            out.extend(line);
            continue;
        }
        let text = String::from_utf8_lossy(line);
        let end = if text.ends_with("\r\n") { "\r\n" } else { "\n" };
        let text = text.trim();
        let (hosts, rest) = text.split_once(char::is_whitespace).unwrap_or((text, ""));
        // Un nome cifrato resta cifrato.
        let mut mine = hosts.to_string();
        if !hosts.starts_with("|1|") {
            mine = name.clone();
            let mut others: Vec<&str> = hosts.split(',').filter(|p| !p.eq_ignore_ascii_case(&name)).collect();
            let except = format!("!{name}");
            // Un modello come *.esempio.it vale ancora, ma non più per questo server.
            if matches(&others.join(","), &name) {
                others.push(&except);
            }
            if others.iter().any(|p| !p.starts_with('!')) {
                out.extend(format!("{} {}{end}", others.join(","), rest.trim_start()).bytes());
            }
        }
        if !written {
            out.extend(format!("{mine} {public}{end}").bytes());
            written = true;
        }
    }
    save(path, &out).map_err(|e| format!("Impossibile scrivere known_hosts: {e}"))
}

fn save(path: &Path, data: &[u8]) -> std::io::Result<()> {
    // Può essere un link a un altro file: si cambia quello, il link resta.
    let path = path.canonicalize()?;
    let near = |ext: String| path.with_file_name(format!("known_hosts.{ext}"));
    let secs = std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs());
    std::fs::copy(&path, near(format!("copia-{secs}")))?;
    // La copia porta con sé i permessi; il cambio di nome non lascia file a metà.
    let tmp = near(format!("tmp-{}", std::process::id()));
    std::fs::copy(&path, &tmp)?;
    std::fs::write(&tmp, data)?;
    std::fs::rename(&tmp, &path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use russh::keys::PrivateKey;

    fn key() -> PublicKey {
        PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap().public_key().clone()
    }

    fn text(k: &PublicKey) -> String {
        k.to_openssh().unwrap()
    }

    fn hashed(name: &str) -> String {
        let mac = Hmac::<sha1::Sha1>::new_from_slice(&[7; 20]).unwrap().chain_update(name);
        HostPatterns::HashedName { salt: vec![7; 20], hash: mac.finalize().into_bytes().into() }.to_string()
    }

    fn file(text: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("known_hosts");
        std::fs::write(&p, text).unwrap();
        (d, p)
    }

    #[test]
    fn numero_di_riga() {
        let (a, b, c) = (key(), key(), key());
        let (_d, p) = file(&format!(
            "# commento\n\n   # rientrato\naltro {}\nweb,192.0.2.1\t{} nota finale\r\n#\n{} {}\n@cert-authority * {}\n",
            text(&a), text(&b), hashed("[web]:2222"), text(&c), text(&a)
        ));
        let at = |h, port| exact(&lookup(&p, h, port).unwrap()).map(|k| k.line).collect::<Vec<_>>();
        assert_eq!(at("web", 22), [5]);
        assert_eq!(at("WEB", 22), [5]);
        assert_eq!(at("192.0.2.1", 22), [5]);
        assert_eq!(at("web", 2222), [7]);
        assert_eq!(at("nessuno", 22), [] as [usize; 0]);
        let ca = lookup(&p, "nessuno", 2222).unwrap();
        assert_eq!((ca.len(), ca[0].line, ca[0].mark, ca[0].any_port), (1, 8, Mark::Authority, false));
        assert!(lookup(&p.with_file_name("manca"), "web", 22).unwrap().is_empty());
    }

    #[test]
    fn modelli_di_nomi() {
        for (hosts, name, yes) in [
            ("*.esempio.it", "web.esempio.it", true),
            ("*.esempio.it,!web.esempio.it", "web.esempio.it", false),
            ("!web,*", "web", false),
            ("10.0.0.?", "10.0.0.12", false),
            ("10.0.0.?*", "10.0.0.12", true),
            ("[web]:2222", "web", false),
            ("a*b*c", "axbybzc", true),
            ("*.ESEMPIO.it", "web.esempio.it", true),
            ("|1|rotto", "web", false),
        ] {
            assert_eq!(matches(hosts, name), yes, "{hosts} {name}");
        }
    }

    #[test]
    fn sostituisce_solo_la_voce_giusta() {
        let (old, new, other) = (key(), key(), key());
        let hash = hashed("cifrato");
        let start = format!(
            "# caff\u{e8}\n\nweb,192.0.2.1 {0} mia nota\n*.lan {0}\n{hash} {0}\nweb {1}\n@revoked web {1}\nsolo {0}",
            text(&old), text(&other)
        );
        let (d, p) = file(&start);
        let first = |h| lookup(&p, h, 22).unwrap().into_iter().find(|k| k.mark == Mark::Host).unwrap().key;
        let swap = |h| replace(&p, h, 22, std::slice::from_ref(&old), &new).unwrap();

        // Le copie hanno l'orario nel nome: la prima conserva il file di partenza.
        swap("web");
        let copy = std::fs::read_dir(d.path()).unwrap().flatten().find(|e| e.file_name().to_string_lossy().contains("copia")).unwrap();
        assert_eq!(std::fs::read_to_string(copy.path()).unwrap(), start);
        for h in ["nas.lan", "cifrato", "solo"] {
            swap(h);
        }
        for h in ["web", "nas.lan", "cifrato", "solo"] {
            assert_eq!(first(h).key_data(), new.key_data(), "{h}");
            assert!(lookup(&p, h, 22).unwrap().iter().all(|k| k.key.key_data() != old.key_data()), "{h}");
        }
        for h in ["192.0.2.1", "tv.lan"] {
            assert_eq!(first(h).key_data(), old.key_data(), "{h}");
        }
        let after = std::fs::read_to_string(&p).unwrap();
        let expected = format!(
            "# caff\u{e8}\n\n192.0.2.1 {0} mia nota\nweb {2}\n*.lan,!nas.lan {0}\nnas.lan {2}\n{hash} {2}\nweb {1}\n@revoked web {1}\nsolo {2}\n",
            text(&old), text(&other), text(&new)
        );
        assert_eq!(after, expected);

        // Se la chiave c'è già non si tocca nulla.
        swap("web");
        assert_eq!(std::fs::read_to_string(&p).unwrap(), after);
    }

    #[cfg(unix)]
    #[test]
    fn rispetta_link_e_permessi() {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let (old, new) = (key(), key());
        let (d, p) = file(&format!("web {}\n", text(&old)));
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o644)).unwrap();
        let link = d.path().join("link");
        symlink(&p, &link).unwrap();
        replace(&link, "web", 22, &[old], &new).unwrap();
        assert!(link.is_symlink());
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o644);
        assert_eq!(lookup(&p, "web", 22).unwrap()[0].key.key_data(), new.key_data());
    }
}
