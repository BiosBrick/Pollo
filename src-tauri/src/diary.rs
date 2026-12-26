//! Registro locale dell'app: pochi eventi ed errori, utili a chi deve capire da
//! lontano perché qualcosa non funziona. Resta su questo computer.
//!
//! Vi entrano solo frasi già scritte nel programma, mai i valori che contengono:
//! [`note`] accetta soltanto testi fissi, e l'interfaccia manda i suoi messaggi
//! già svuotati (`shape` in translate.ts). [`mask`] è una seconda rete.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::ssh::Res;

/// Oltre questa misura si ricomincia, tenendo da parte il file precedente.
const MAX: u64 = 128 * 1024;

struct Diary {
    dir: PathBuf,
    /// Dice se l'app è aperta. Il sistema lo libera da solo se il processo muore.
    alive: Option<File>,
}

static DIARY: Mutex<Option<Diary>> = Mutex::new(None);

fn paths(dir: &Path) -> [PathBuf; 2] {
    [dir.join("shellhen.log"), dir.join("shellhen-old.log")]
}

/// Comincia a scrivere in `dir`. `true` se l'ultima volta l'app non si è chiusa
/// normalmente. Senza un disco scrivibile l'app funziona lo stesso.
pub fn open(dir: &Path) -> bool {
    let _ = std::fs::create_dir_all(dir);
    let mut crashed = false;
    let alive = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(dir.join("shellhen.run")).ok();
    // Occupato: un'altra copia dell'app è aperta, e a segnare la chiusura pensa lei.
    let alive = alive.filter(|f| f.try_lock().is_ok()).map(|mut f| {
        crashed = f.metadata().is_ok_and(|m| m.len() > 0);
        let _ = f.rewind().and_then(|_| f.write_all(b"1"));
        f
    });
    *DIARY.lock().unwrap() = Some(Diary { dir: dir.into(), alive });
    note(if crashed { "L'ultima volta l'app si è chiusa all'improvviso" } else { "Avvio dell'app" });
    crashed
}

/// L'app si chiude normalmente.
pub fn close() {
    note("Chiusura dell'app");
    if let Some(f) = DIARY.lock().unwrap().as_mut().and_then(|d| d.alive.take()) {
        let _ = f.set_len(0);
    }
}

/// Segna anche gli errori interni del motore: solo il punto del programma, perché
/// il messaggio potrebbe contenere dati.
pub fn watch_panics() {
    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |p| {
        let at = p.location().map(|l| format!("{}:{}", l.file().rsplit(['/', '\\']).next().unwrap_or(""), l.line()));
        add(&format!("Errore interno in {}", at.unwrap_or_default()));
        before(p);
    }));
}

/// Un evento: il testo è fisso, quindi non può contenere dati della persona.
pub fn note(text: &'static str) {
    write(text);
}

/// Un messaggio composto altrove.
pub fn add(text: &str) {
    write(&mask(text));
}

fn write(text: &str) {
    let guard = DIARY.lock().unwrap_or_else(|e| e.into_inner());
    let Some(d) = guard.as_ref() else { return };
    let [path, old] = paths(&d.dir);
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX) {
        let _ = std::fs::rename(&path, &old);
    }
    let mut o = OpenOptions::new();
    o.append(true).create(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |t| t.as_secs());
    let _ = o.open(path).and_then(|mut f| f.write_all(format!("{} {text}\n", stamp(secs)).as_bytes()));
}

/// Le ultime righe, dalla più vecchia.
pub fn last(count: usize) -> Vec<String> {
    let guard = DIARY.lock().unwrap();
    let Some(d) = guard.as_ref() else { return vec![] };
    let [path, old] = paths(&d.dir);
    let mut text = Vec::new();
    for p in [old, path] {
        let _ = File::open(p).and_then(|mut f| f.read_to_end(&mut text));
    }
    let text = String::from_utf8_lossy(&text);
    let lines: Vec<_> = text.lines().collect();
    lines[lines.len().saturating_sub(count)..].iter().map(|l| l.to_string()).collect()
}

pub fn clear() -> Res<()> {
    let guard = DIARY.lock().unwrap();
    for p in guard.iter().flat_map(|d| paths(&d.dir)) {
        match std::fs::remove_file(p) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
            _ => {}
        }
    }
    Ok(())
}

/// Toglie ciò che somiglia a un indirizzo, un utente, un percorso o una chiave.
fn mask(text: &str) -> String {
    let safe = |w: &str| {
        let core = w.trim_matches(|c: char| !c.is_alphanumeric() && c != ':');
        let host = core.rsplit_once(':').map_or(core, |(h, _)| h);
        let ip = |t: &str| t.trim_matches([':', '[', ']']).parse::<std::net::Ipv4Addr>().is_ok() || (t.matches(':').count() > 1 && t.parse::<std::net::Ipv6Addr>().is_ok());
        w.chars().count() <= 40 && !w.contains(['@', '/', '\\']) && !ip(core) && !ip(host)
    };
    let words: Vec<_> = text.split_whitespace().take(60).map(|w| if safe(w) { w } else { "…" }).collect();
    words.join(" ")
}

/// Data e ora universali: il fuso direbbe dove si trova la persona.
pub(crate) fn stamp(secs: u64) -> String {
    let (days, s) = ((secs / 86400) as i64, secs % 86400);
    // Giorni dal 1970 in data civile, con gli anni che cominciano a marzo.
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (day, month) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year}-{month:02}-{day:02} {:02}:{:02}:{:02}Z", s / 3600, s / 60 % 60, s % 60)
}

/// Nome e versione del sistema.
pub fn system() -> String {
    #[cfg(target_os = "macos")]
    let version = std::fs::read_to_string("/System/Library/CoreServices/SystemVersion.plist").ok().and_then(|t| {
        let rest = t.split("<key>ProductVersion</key>").nth(1)?;
        Some(rest.split("<string>").nth(1)?.split('<').next()?.to_string())
    });
    #[cfg(target_os = "windows")]
    let version = {
        use std::os::windows::process::CommandExt;
        // Senza aprire una finestra.
        let out = std::process::Command::new("cmd").args(["/c", "ver"]).creation_flags(0x0800_0000).output().ok();
        out.map(|o| String::from_utf8_lossy(&o.stdout).chars().filter(|c| c.is_ascii_digit() || *c == '.').collect::<String>())
    };
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let version = std::fs::read_to_string("/etc/os-release").ok().and_then(|t| {
        t.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=")).map(|v| v.trim_matches('"').to_string())
    });
    format!("{} {}, {}", std::env::consts::OS, version.unwrap_or_default(), std::env::consts::ARCH)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date() {
        assert_eq!(stamp(0), "1970-01-01 00:00:00Z");
        assert_eq!(stamp(1_709_210_096), "2024-02-29 12:34:56Z");
        assert_eq!(stamp(1_798_761_599), "2026-12-31 23:59:59Z");
    }

    #[test]
    fn coperti_indirizzi_utenti_e_percorsi() {
        let t = mask("Porta 10.0.0.7:22 e anna@web, [fe80::1] ::1 su /Users/anna C:\\Users\\anna https://a.b/c TypeError main.ts:12:3 os error 61");
        assert_eq!(t, "Porta … e … … … su … … … TypeError main.ts:12:3 os error 61");
        assert_eq!(mask(&"x".repeat(41)), "…");
    }

    /// Il registro è uno solo per tutto il processo: una prova sola.
    #[test]
    fn limite_e_chiusura_improvvisa() {
        let d = tempfile::tempdir().unwrap();
        assert!(!open(d.path()));
        // Con l'app già aperta una seconda copia non parla di chiusure improvvise.
        let first = DIARY.lock().unwrap().take();
        assert!(!open(d.path()));
        drop(first);
        // Un programma avviato da un'altra prova può tenere il file aperto ancora un istante.
        let run = std::fs::File::open(d.path().join("shellhen.run")).unwrap();
        run.lock().unwrap();
        run.unlock().unwrap();
        assert!(open(d.path()));
        for _ in 0..12_000 {
            note("Avvio dell'app");
        }
        let size: u64 = paths(d.path()).iter().map(|p| std::fs::metadata(p).unwrap().len()).sum();
        assert!(size < 2 * MAX + 200, "{size}");
        assert_eq!(last(3).len(), 3);
        close();
        assert!(!open(d.path()));
        clear().unwrap();
        assert!(last(10).is_empty());
        *DIARY.lock().unwrap() = None;
    }
}
