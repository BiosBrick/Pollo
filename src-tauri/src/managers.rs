//! Gestori di password di altri: il segreto si chiede al loro programma quando serve, e non si conserva.
//!
//! L'elenco è chiuso e gli argomenti sono fissi: la persona sceglie quale programma e quale voce,
//! mai un comando. Non passa da una shell.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::sync::Semaphore;
use zeroize::{Zeroize, Zeroizing};

use crate::ssh::Res;

struct Manager {
    id: &'static str,
    name: &'static str,
    program: &'static str,
    /// Argomenti prima della voce: per la password e per il codice.
    secret: &'static [&'static str],
    code: &'static [&'static str],
    /// Come comincia una voce.
    starts: &'static str,
}

const ALL: [Manager; 4] = [
    Manager { id: "op", name: "1Password", program: "op", secret: &["read", "--no-newline"], code: &["read", "--no-newline"], starts: "op://" },
    // Senza quell'opzione una voce che manca ne aprirebbe una dal nome simile.
    Manager { id: "gopass", name: "gopass", program: "gopass", secret: &["show", "--password", "--nofuzzysearch"], code: &["otp", "--password"], starts: "" },
    Manager { id: "pass", name: "pass", program: "pass", secret: &["show"], code: &["otp", "code"], starts: "" },
    Manager { id: "rbw", name: "Bitwarden (rbw)", program: "rbw", secret: &["get"], code: &["code"], starts: "" },
];

/// Dove stanno la password e il codice di una connessione. Non è un segreto, ma dice quale chiedere:
/// si scrive solo da qui e non entra mai nei file esportati o importati.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Reference {
    pub manager: String,
    pub item: String,
    pub code: String,
}

impl Reference {
    pub fn check(&self) -> Res<()> {
        let m = manager(&self.manager)?;
        for text in [&self.item, &self.code].into_iter().filter(|t| !t.is_empty()) {
            // Un trattino all'inizio diventerebbe un'opzione.
            if text.starts_with('-') || text.len() > 500 || text.trim() != text || text.chars().any(char::is_control) || !text.starts_with(m.starts) {
                return Err(if m.starts.is_empty() { "Voce non valida: scrivi il nome che ha nel gestore di password".into() } else { format!("Voce non valida: deve cominciare con {}", m.starts) });
            }
        }
        Ok(())
    }
}

#[derive(Serialize)]
pub struct Found {
    id: &'static str,
    name: &'static str,
    here: bool,
}

fn manager(id: &str) -> Res<&'static Manager> {
    ALL.iter().find(|m| m.id == id).ok_or_else(|| "Gestore di password sconosciuto".into())
}

/// Aperta dal sistema, l'app non ha il PATH della shell. Quelle relative non valgono: dipendono da dove si è.
fn folders() -> Vec<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let more = if cfg!(windows) { vec![] } else { ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin", "/bin", "/home/linuxbrew/.linuxbrew/bin"].map(PathBuf::from).to_vec() };
    let home = dirs::home_dir().filter(|_| !cfg!(windows)).into_iter().flat_map(|h| [h.join(".local/bin"), h.join(".cargo/bin")]);
    std::env::split_paths(&path).chain(more).chain(home).filter(|p| p.is_absolute()).collect()
}

fn find(program: &str, folders: &[PathBuf]) -> Option<PathBuf> {
    // Su Windows solo i programmi veri: un .cmd passerebbe gli argomenti a una shell.
    folders.iter().map(|d| d.join(format!("{program}{}", std::env::consts::EXE_SUFFIX))).find(|p| runs(p))
}

fn runs(p: &Path) -> bool {
    #[cfg(unix)]
    return std::fs::metadata(p).is_ok_and(|m| m.is_file() && std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o111 != 0);
    #[cfg(not(unix))]
    p.is_file()
}

pub fn list() -> Vec<Found> {
    let at = folders();
    ALL.iter().map(|m| Found { id: m.id, name: m.name, here: find(m.program, &at).is_some() }).collect()
}

/// Legge al massimo `max` byte, in un blocco che non si sposta: crescendo lascerebbe copie.
async fn gather(from: Option<impl AsyncRead + Unpin>, max: usize) -> std::io::Result<Zeroizing<Vec<u8>>> {
    let (mut out, mut at) = (Zeroizing::new(vec![0; max]), 0);
    if let Some(mut from) = from {
        while at < max {
            match from.read(&mut out[at..]).await? {
                0 => break,
                n => at += n,
            }
        }
    }
    out.truncate(at);
    Ok(out)
}

pub async fn read(r: &Reference, code: bool) -> Res<Zeroizing<String>> {
    ask(r, code, &folders(), Duration::from_secs(90)).await
}

async fn ask(r: &Reference, code: bool, folders: &[PathBuf], patience: Duration) -> Res<Zeroizing<String>> {
    // Con molti server insieme non si aprono cento finestre di sblocco.
    static TURNS: Semaphore = Semaphore::const_new(4);
    r.check()?;
    let m = manager(&r.manager)?;
    let program = find(m.program, folders).ok_or_else(|| format!("{} non è su questo computer, oppure non trovo il suo programma {}", m.name, m.program))?;
    let _turn = TURNS.acquire().await;
    let mut c = Command::new(program);
    c.args(if code { m.code } else { m.secret }).arg(if code { &r.code } else { &r.item });
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    // Anche lui ha bisogno di trovare i suoi, come gpg.
    if let Ok(path) = std::env::join_paths(folders) {
        c.env("PATH", path);
    }
    #[cfg(windows)]
    c.creation_flags(0x0800_0000);
    let mut child = c.spawn().map_err(|e| format!("{} non si avvia: {e}", m.name))?;
    let (out, said) = (child.stdout.take(), child.stderr.take());
    let work = async { tokio::join!(gather(out, 16 * 1024), gather(said, 16 * 1024), child.wait()) };
    // Può aspettare un'impronta o la password del gestore.
    let (out, said, end) = tokio::time::timeout(patience, work).await.map_err(|_| format!("{} non ha risposto in tempo", m.name))?;
    let (mut out, said) = (out.unwrap_or_default(), said.unwrap_or_default());
    if !end.is_ok_and(|e| e.success()) {
        let why: String = String::from_utf8_lossy(&said).lines().find(|l| !l.trim().is_empty()).unwrap_or_default().chars().filter(|c| !c.is_control()).take(200).collect();
        return Err(format!("{} non ha dato la password: {why}", m.name));
    }
    // La password è la prima riga; sotto ci possono essere altre note.
    let end = out.iter().position(|b| matches!(b, b'\n' | b'\r')).unwrap_or(out.len());
    let text = std::str::from_utf8(&out[..end]).map(|t| Zeroizing::new(t.to_string()));
    out.zeroize();
    text.ok().filter(|t| !t.is_empty()).ok_or_else(|| format!("{} ha risposto senza una password", m.name))
}

#[cfg(test)]
mod tests {
    #![cfg(unix)]
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// Un gestore finto, che annota gli argomenti ricevuti.
    fn fake(program: &str, body: &str) -> (tempfile::TempDir, Vec<PathBuf>) {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join(program);
        std::fs::write(&p, format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}/args'\n{body}\n", d.path().display())).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o700)).unwrap();
        let at = vec![d.path().to_path_buf(), "/usr/bin".into(), "/bin".into()];
        (d, at)
    }

    fn of(manager: &str, item: &str, code: &str) -> Reference {
        Reference { manager: manager.into(), item: item.into(), code: code.into() }
    }

    const LONG: Duration = Duration::from_secs(20);

    #[tokio::test]
    async fn argomenti_senza_shell() {
        for (id, item, before) in [("op", "op://Casa/web $(id)/password", "read\n--no-newline\n"), ("pass", "web; id", "show\n"), ("gopass", "a b", "show\n--password\n--nofuzzysearch\n"), ("rbw", "web'\"", "get\n")] {
            let (d, at) = fake(id, "printf 'segreta \\nnote\\n'");
            assert_eq!(*ask(&of(id, item, ""), false, &at, LONG).await.unwrap(), "segreta ");
            assert_eq!(std::fs::read_to_string(d.path().join("args")).unwrap(), format!("{before}{item}\n"));
        }
        let (d, at) = fake("pass", "echo 123456");
        assert_eq!(*ask(&of("pass", "web", "web-codice"), true, &at, LONG).await.unwrap(), "123456");
        assert_eq!(std::fs::read_to_string(d.path().join("args")).unwrap(), "otp\ncode\nweb-codice\n");
    }

    #[tokio::test]
    async fn chi_non_risponde_e_un_errore() {
        let (_d, at) = fake("pass", "echo 'non sbloccato' >&2; echo mezza; exit 1");
        assert!(ask(&of("pass", "web", ""), false, &at, LONG).await.unwrap_err().ends_with("non sbloccato"));
        let (_d, at) = fake("pass", "true");
        assert!(ask(&of("pass", "web", ""), false, &at, LONG).await.is_err());
        let (_d, at) = fake("pass", "exec sleep 30");
        assert!(ask(&of("pass", "web", ""), false, &at, Duration::from_millis(300)).await.unwrap_err().contains("in tempo"));
        let empty = tempfile::tempdir().unwrap();
        assert!(ask(&of("pass", "web", ""), false, &[empty.path().into()], LONG).await.is_err());
    }

    #[test]
    fn voci_valide() {
        for (m, item) in [("pass", "-c"), ("op", "--version"), ("op", "Casa/web"), ("pass", "a\nb"), ("pass", " a"), ("sh", "id"), ("", "x")] {
            assert!(of(m, item, "").check().is_err() && of(m, "", item).check().is_err(), "{m} {item}");
        }
        assert!(of("op", "op://Casa/web/password", "op://Casa/web/codice?attribute=otp").check().is_ok());
    }
}
