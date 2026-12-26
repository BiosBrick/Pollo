//! Registrazione dell'output in formato aperto asciicast v2.
//! Si registra solo ciò che appare, non i tasti premuti.
//! In fondo, i registri automatici in testo semplice.

use std::fs::File;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::ssh::{err, Res};

pub struct Recorder {
    file: BufWriter<File>,
    start: Instant,
    /// Carattere UTF-8 arrivato a metà.
    tail: Vec<u8>,
}

pub type Slot = Arc<Mutex<Option<Recorder>>>;

impl Recorder {
    pub fn new(path: &Path, cols: u32, rows: u32) -> Res<Self> {
        let mut file = BufWriter::new(File::create(path).map_err(err)?);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let head = serde_json::json!({ "version": 2, "width": cols, "height": rows, "timestamp": now });
        writeln!(file, "{head}").map_err(err)?;
        Ok(Self { file, start: Instant::now(), tail: vec![] })
    }

    fn event(&mut self, kind: &str, text: &str) -> std::io::Result<()> {
        let t = self.start.elapsed().as_secs_f64();
        writeln!(self.file, "{}", serde_json::json!([t, kind, text]))?;
        // Subito su disco: se l'app si chiude la registrazione resta completa.
        self.file.flush()
    }

    pub fn output(&mut self, data: &[u8]) -> std::io::Result<()> {
        self.tail.extend_from_slice(data);
        let cut = match std::str::from_utf8(&self.tail) {
            // Sequenza incompleta in fondo: si aspetta il resto.
            Err(e) if e.error_len().is_none() => e.valid_up_to(),
            _ => self.tail.len(),
        };
        let rest = self.tail.split_off(cut);
        let text = String::from_utf8_lossy(&std::mem::replace(&mut self.tail, rest)).into_owned();
        if text.is_empty() { Ok(()) } else { self.event("o", &text) }
    }

    pub fn resize(&mut self, cols: u32, rows: u32) {
        let _ = self.event("r", &format!("{cols}x{rows}"));
    }

    pub fn finish(mut self) -> Res<()> {
        self.file.flush().map_err(err)
    }
}

// ---- registri automatici ----

/// Prima riga di ogni registro: distingue i nostri file da quelli della persona.
const MARK: &str = "# Shellhen log";

/// Registro di testo di un terminale. Le righe arrivano già pulite e con i
/// segreti riconosciuti coperti; qui si pensa solo a non perderle.
pub struct Log {
    file: File,
    pub path: PathBuf,
}

/// Un nome valido su ogni sistema, senza cartelle.
fn safe_name(name: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| if c.is_control() || r#"/\:*?"<>|"#.contains(c) { '-' } else { c })
        .take(100)
        .collect();
    let clean = clean.trim_matches(|c: char| c == '.' || c.is_whitespace());
    let stem = clean.split('.').next().unwrap_or("").trim();
    // Windows riserva ai dispositivi alcuni nomi, tutti di 3 o 4 lettere.
    if stem.chars().count() <= 4 { format!("log {clean}").trim().into() } else { clean.into() }
}

impl Log {
    pub fn new(dir: &Path, name: &str, head: &str) -> Res<Self> {
        let mut make = std::fs::DirBuilder::new();
        make.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
        make.create(dir).map_err(err)?;
        let name = safe_name(name);
        let mut o = std::fs::OpenOptions::new();
        o.append(true).create_new(true);
        // Può contenere dati riservati: lo legge solo chi l'ha creato.
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        let mut n = 1;
        let (file, path) = loop {
            let path = dir.join(if n == 1 { format!("{name}.txt") } else { format!("{name} ({n}).txt") });
            match o.open(&path) {
                Ok(f) => break (f, path),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 10_000 => n += 1,
                Err(e) => return Err(err(e)),
            }
        };
        let mut log = Self { file, path };
        log.write(&format!("{MARK}\n{head}\n"))?;
        // Anche il nome del file deve resistere a un'interruzione di corrente.
        #[cfg(unix)]
        let _ = File::open(dir).and_then(|d| d.sync_all());
        Ok(log)
    }

    /// Torna solo quando le righe sono sul disco, non nella memoria del sistema.
    pub fn write(&mut self, text: &str) -> Res<()> {
        self.file.write_all(text.as_bytes()).and_then(|_| self.file.sync_data()).map_err(err)
    }
}

/// Elimina i registri più vecchi di `days` giorni, mai altri file o quelli in uso.
pub fn prune(dir: &Path, days: u32, open: &[PathBuf]) {
    let age = std::time::Duration::from_secs(u64::from(days) * 86_400);
    let Some(limit) = std::time::SystemTime::now().checked_sub(age) else { return };
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = e.path();
        let old = e.metadata().is_ok_and(|m| m.is_file() && m.modified().is_ok_and(|t| t < limit));
        if !old || path.extension().is_none_or(|x| x != "txt") || open.contains(&path) {
            continue;
        }
        let mut start = vec![0u8; MARK.len() + 1];
        let ours = File::open(&path).and_then(|mut f| f.read_exact(&mut start)).is_ok() && start == format!("{MARK}\n").as_bytes();
        if ours {
            let _ = std::fs::remove_file(&path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nomi_dei_registri() {
        assert_eq!(safe_name("../web: prod/1"), "-web- prod-1");
        assert_eq!(safe_name("con"), "log con");
        assert_eq!(safe_name(" .. "), "log");
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("a/b");
        let one = Log::new(&dir, "server", "").unwrap();
        let two = Log::new(&dir, "server", "").unwrap();
        assert_eq!(two.path, dir.join("server (2).txt"));
        assert_ne!(one.path, two.path);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&one.path).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }

    /// Il processo figlio scrive e muore di colpo: il file deve avere tutto.
    #[test]
    fn registro_completo_se_l_app_muore() {
        const WHERE: &str = "SHELLHEN_TEST_LOG";
        if let Some(dir) = std::env::var_os(WHERE) {
            let mut log = Log::new(Path::new(&dir), "server", "testa").unwrap();
            for i in 0..50 {
                log.write(&format!("riga {i}\n")).unwrap();
            }
            std::process::abort();
        }
        let d = tempfile::tempdir().unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "record::tests::registro_completo_se_l_app_muore"])
            .env(WHERE, d.path())
            .stderr(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(!status.success());
        let text = std::fs::read_to_string(d.path().join("server.txt")).unwrap();
        let rows: String = (0..50).map(|i| format!("riga {i}\n")).collect();
        assert_eq!(text, format!("{MARK}\ntesta\n{rows}"));
    }

    #[test]
    fn scadenza_solo_dei_propri_registri() {
        let d = tempfile::tempdir().unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(40 * 86_400);
        let make = |name: &str| {
            let log = Log::new(d.path(), name, "").unwrap();
            log.file.set_modified(old).unwrap();
            log.path
        };
        let (gone, busy) = (make("vecchio"), make("aperto"));
        let recent = Log::new(d.path(), "recente", "").unwrap().path;
        let theirs = d.path().join("tesi.txt");
        std::fs::write(&theirs, "il mio lavoro, lungo abbastanza").unwrap();
        std::fs::OpenOptions::new().write(true).open(&theirs).unwrap().set_modified(old).unwrap();
        prune(d.path(), 30, std::slice::from_ref(&busy));
        assert!(!gone.exists());
        assert!(busy.exists() && recent.exists() && theirs.exists());
    }
}
