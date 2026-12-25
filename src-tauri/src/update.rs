//! Versioni nuove di Shellhen. Si guarda su GitHub una volta al giorno, e solo se la
//! persona ha detto di sì: senza quella risposta da qui non parte nessuna richiesta.

use std::path::Path;
use std::process::Stdio;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::ssh::{err, Res};

pub const URL: &str = "https://api.github.com/repos/BiosBrick/Shellhen/releases/latest";
const PAGE: &str = "https://github.com/BiosBrick/Shellhen/releases/tag/";
const FILE: &str = "updates.json";
const DAY: u64 = 86_400;

/// Ciò che si ricorda tra un giorno e l'altro.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct Kept {
    /// Secondi dell'ultima richiesta, riuscita o no.
    at: u64,
    ok: bool,
    tag: String,
    notes: String,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct Seen {
    pub at: u64,
    /// L'ultima richiesta ha avuto risposta.
    pub ok: bool,
    pub news: Option<News>,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct News {
    pub version: String,
    /// Testo semplice, da mostrare com'è.
    pub notes: String,
    pub link: String,
    /// Chi ha installato l'app e deve aggiornarla: "brew", "aur" o vuoto se non si sa.
    pub manager: &'static str,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    body: Option<String>,
}

fn agreed(dir: &Path) -> bool {
    // Impostazioni illeggibili: nel dubbio è un no.
    crate::backup::load(dir, "settings").ok().flatten().is_some_and(|s| s["updates"] == "yes")
}

/// "v1.2.3" o "1.2.3", e niente altro: finisce in un indirizzo.
fn numbers(tag: &str) -> Option<[u32; 3]> {
    let mut all = tag.strip_prefix('v').unwrap_or(tag).split('.').map(|n| n.parse().ok().filter(|_| n.bytes().all(|b| b.is_ascii_digit())));
    let v = [all.next()??, all.next()??, all.next()??];
    all.next().is_none().then_some(v)
}

/// Le note senza le parti per GitHub (commenti e tabella delle misure), e non più lunghe del necessario.
fn tidy(body: &str) -> String {
    let mut text = crate::backup::clean(body);
    for (from, to) in [("<!-- velocita -->", "<!-- /velocita -->"), ("<!--", "-->")] {
        while let Some(i) = text.find(from) {
            let end = text[i..].find(to).map_or(text.len(), |n| i + n + to.len());
            text.replace_range(i..end, "");
        }
    }
    text.trim().chars().take(6000).collect()
}

/// `root`: dove cominciano i percorsi, diverso solo nelle prove.
fn manager(root: &Path) -> &'static str {
    if cfg!(target_os = "macos") && ["opt/homebrew", "usr/local"].iter().any(|p| root.join(p).join("Caskroom/shellhen").exists()) {
        return "brew";
    }
    let arch = || std::fs::read_dir(root.join("var/lib/pacman/local")).ok()?.flatten().find(|e| e.file_name().to_string_lossy().starts_with("shellhen-bin-"));
    if cfg!(target_os = "linux") && arch().is_some() { "aur" } else { "" }
}

/// Una pagina, senza dire chi siamo: niente configurazioni di curl, niente biscotti, nessuna versione.
async fn fetch(url: &str) -> Res<Release> {
    // Nelle prove il server è locale e senza certificato.
    let proto = if cfg!(test) { "=https,http" } else { "=https" };
    let mut c = tokio::process::Command::new(crate::ai::curl()?);
    c.args(["-q", "-sSfL", "--proto", proto, "--proto-redir", proto, "--max-redirs", "3", "--connect-timeout", "10", "--max-time", "30"])
        .args(["--max-filesize", "1000000", "-A", "Shellhen", "-H", "Accept: application/vnd.github+json", url])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    c.creation_flags(0x0800_0000);
    let o = c.output().await.map_err(err)?;
    if !o.status.success() {
        return Err("GitHub non ha risposto".into());
    }
    serde_json::from_slice(&o.stdout).map_err(err)
}

/// Ciò che si sa delle versioni nuove; `None` se la persona non ha detto di sì.
pub async fn look(dir: &Path, url: &str, current: &str) -> Res<Option<Seen>> {
    // Due controlli insieme sarebbero due richieste.
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _one = ONE.lock().await;
    if !agreed(dir) {
        return Ok(None);
    }
    let path = dir.join(FILE);
    let mut kept: Kept = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(err)?.as_secs();
    // Una data nel futuro è un orologio corretto dopo: non deve fermare i controlli per anni.
    if kept.at > now || now - kept.at >= DAY {
        (kept.at, kept.ok) = (now, false);
        // Prima si segna, poi si chiede: anche se qualcosa va storto resta una richiesta al giorno.
        let save = |k: &Kept| crate::disk::write(&path, &serde_json::to_vec(k).map_err(err)?);
        save(&kept)?;
        if let Ok(r) = fetch(url).await {
            (kept.ok, kept.notes) = (true, tidy(&r.body.unwrap_or_default()));
            kept.tag = r.tag_name;
            save(&kept)?;
        }
    }
    let news = numbers(&kept.tag).filter(|v| numbers(current).is_some_and(|c| *v > c)).map(|v| News {
        version: v.map(|n| n.to_string()).join("."),
        notes: kept.notes,
        link: format!("{PAGE}{}", kept.tag),
        manager: manager(Path::new("/")),
    });
    Ok(Some(Seen { at: kept.at, ok: kept.ok, news }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Fa la parte di GitHub, e tiene da parte ogni richiesta che riceve.
    async fn github(status: &'static str, body: String) -> (String, Arc<Mutex<Vec<String>>>) {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/latest", l.local_addr().unwrap());
        let log = Arc::new(Mutex::new(vec![]));
        let seen = log.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let mut b = vec![0; 8192];
                let n = s.read(&mut b).await.unwrap();
                seen.lock().unwrap().push(String::from_utf8_lossy(&b[..n]).into_owned());
                let _ = s.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await;
            }
        });
        (url, log)
    }

    fn release(tag: &str, notes: &str) -> String {
        serde_json::json!({ "tag_name": tag, "body": notes, "html_url": "https://example.com/altrove" }).to_string()
    }

    fn set(dir: &Path, text: &str) {
        std::fs::write(dir.join("settings.json"), text).unwrap();
    }

    fn later(dir: &Path, at: u64) {
        let mut k: Kept = serde_json::from_slice(&std::fs::read(dir.join(FILE)).unwrap()).unwrap();
        k.at = at;
        std::fs::write(dir.join(FILE), serde_json::to_vec(&k).unwrap()).unwrap();
    }

    #[tokio::test]
    async fn senza_un_si_non_parte_nessuna_richiesta() {
        let (url, log) = github("200 OK", release("v9.0.0", "")).await;
        let d = tempfile::tempdir().unwrap();
        assert_eq!(look(d.path(), &url, "0.1.2").await.unwrap(), None);
        for no in ["{}", r#"{"updates":"no"}"#, r#"{"updates":""}"#, r#"{"updates":true}"#, "rotto"] {
            set(d.path(), no);
            assert_eq!(look(d.path(), &url, "0.1.2").await.unwrap(), None, "{no}");
        }
        // Anche se prima era sì: quello che si sapeva non si mostra più, e non si chiede altro.
        std::fs::write(d.path().join(FILE), r#"{"at":1,"ok":true,"tag":"v9.0.0"}"#).unwrap();
        assert_eq!(look(d.path(), &url, "0.1.2").await.unwrap(), None);
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert!(log.lock().unwrap().is_empty(), "{log:?}");
    }

    #[tokio::test]
    async fn una_richiesta_al_giorno_che_non_dice_nulla_di_chi_la_fa() {
        let (url, log) = github("200 OK", release("v0.2.0", "Novità <b>\u{202e}\n<!-- velocita -->\n| 1 |\n<!-- /velocita -->\nFine <!-- nota -->")).await;
        let d = tempfile::tempdir().unwrap();
        set(d.path(), r#"{"updates":"yes"}"#);
        let (a, b) = tokio::join!(look(d.path(), &url, "0.1.2"), look(d.path(), &url, "0.1.2"));
        assert_eq!(a.as_ref().unwrap(), b.as_ref().unwrap());
        let seen = a.unwrap().unwrap();
        let news = seen.news.unwrap();
        assert!(seen.ok);
        assert_eq!((news.version.as_str(), news.notes.as_str()), ("0.2.0", "Novità <b>\n\nFine"));
        // Il collegamento è sempre alla nostra pagina, non quello scritto nella risposta.
        assert_eq!(news.link, format!("{PAGE}v0.2.0"));
        // Aggiornata l'app, non c'è più niente da dire.
        assert_eq!(look(d.path(), &url, "0.2.0").await.unwrap().unwrap().news, None);
        let head = log.lock().unwrap().clone();
        assert_eq!(head.len(), 1);
        let mut lines: Vec<&str> = head[0].trim_end().split("\r\n").collect();
        lines.sort();
        let host = url.trim_start_matches("http://").trim_end_matches("/latest");
        assert_eq!(lines, ["Accept: application/vnd.github+json", "GET /latest HTTP/1.1", &format!("Host: {host}"), "User-Agent: Shellhen"]);

        // Il giorno dopo si chiede di nuovo; con un orologio che era avanti anche.
        for at in [1, u64::MAX] {
            later(d.path(), at);
            look(d.path(), &url, "0.1.2").await.unwrap();
        }
        assert_eq!(log.lock().unwrap().len(), 3);
    }

    #[tokio::test]
    async fn una_risposta_sbagliata_non_si_ripete_e_non_inganna() {
        let d = tempfile::tempdir().unwrap();
        set(d.path(), r#"{"updates":"yes"}"#);
        let (url, log) = github("500 Errore", String::new()).await;
        for _ in 0..3 {
            let s = look(d.path(), &url, "0.1.2").await.unwrap().unwrap();
            assert_eq!((s.ok, s.news), (false, None));
        }
        assert_eq!(log.lock().unwrap().len(), 1);
        // Un nome di versione strano non diventa un indirizzo.
        for tag in ["v9.0.0/../../altro", "v9", "9.0.0-beta", "v9.0.0.0", "+9.0.0", ""] {
            let (url, _) = github("200 OK", release(tag, "")).await;
            later(d.path(), 1);
            assert_eq!(look(d.path(), &url, "0.1.2").await.unwrap().unwrap().news, None, "{tag}");
        }
    }

    #[test]
    fn confronto_e_gestore() {
        assert!(numbers("v0.10.0") > numbers("0.9.9") && numbers("1.0.0") > numbers("v0.99.99"));
        let d = tempfile::tempdir().unwrap();
        assert_eq!(manager(d.path()), "");
        std::fs::create_dir_all(d.path().join("opt/homebrew/Caskroom/shellhen")).unwrap();
        std::fs::create_dir_all(d.path().join("var/lib/pacman/local/shellhen-bin-0.1.2-1")).unwrap();
        assert_eq!(manager(d.path()), if cfg!(target_os = "macos") { "brew" } else if cfg!(target_os = "linux") { "aur" } else { "" });
    }
}
