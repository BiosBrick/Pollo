//! Scrivere su questo computer senza toccare i file degli altri: copie di lavoro
//! con un nome solo loro e nomi che il disco accetta.

use std::fs::{File, OpenOptions};
use std::io::{ErrorKind, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::ssh::{err, Res};

/// Copia di lavoro nella cartella di destinazione. Se non arriva in fondo sparisce da sola.
pub struct Draft(PathBuf);

impl Draft {
    /// `private`: lo legge solo chi l'ha creato.
    pub fn new(dir: &Path, private: bool) -> Res<(Draft, File)> {
        let path = dir.join(format!(".shellhen-{}.part", uuid::Uuid::new_v4().simple()));
        let mut o = OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, if private { 0o600 } else { 0o666 });
        #[cfg(not(unix))]
        let _ = private;
        let file = o.open(&path).map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok((Draft(path), file))
    }

    /// Riapre per continuare a scrivere dopo i primi `len` byte.
    pub fn again(&self, len: u64) -> std::io::Result<File> {
        let mut file = OpenOptions::new().write(true).open(&self.0)?;
        file.set_len(len)?;
        file.seek(SeekFrom::Start(len))?;
        Ok(file)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// Prende il posto di `dest`, che può esistere.
    pub fn replace(&self, dest: &Path) -> std::io::Result<()> {
        std::fs::rename(&self.0, dest)
    }

    /// Prende il nome `dest` solo se è libero, altrimenti `AlreadyExists`.
    pub fn claim(&self, dest: &Path) -> std::io::Result<()> {
        // Il nome si occupa con un file vuoto: rinominare da solo sostituirebbe quello di un altro.
        OpenOptions::new().write(true).create_new(true).open(dest)?;
        self.replace(dest).inspect_err(|_| drop(std::fs::remove_file(dest)))
    }
}

impl Drop for Draft {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Scrittura atomica: un'interruzione non lascia file a metà.
/// Può contenere comandi e indirizzi: lo legge solo chi l'ha creato.
pub fn write(path: &Path, data: &[u8]) -> Res<()> {
    let dir = path.parent().ok_or("Percorso non valido")?;
    std::fs::create_dir_all(dir).map_err(err)?;
    let (draft, mut file) = Draft::new(dir, true)?;
    file.write_all(data).map_err(err)?;
    // Altrimenti, dopo un blackout, il nome nuovo potrebbe puntare a un file vuoto.
    file.sync_all().map_err(err)?;
    drop(file);
    draft.replace(path).map_err(err)
}

/// "nota.txt", poi "nota (1).txt", "nota (2).txt"…
pub fn numbered(name: &str, i: u32) -> String {
    if i == 0 {
        return name.into();
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 && name.len() - i <= 16 => name.split_at(i),
        _ => (name, ""),
    };
    // Quasi tutti i dischi si fermano a 255.
    let tail = format!(" ({i}){ext}");
    format!("{}{tail}", &stem[..stem.floor_char_boundary(255 - tail.len())])
}

/// Data e permessi di un file o di una cartella di questo computer. Quelli speciali mai.
pub fn dress(path: &Path, mtime: Option<u32>, mode: Option<u32>) {
    if let Some(t) = mtime {
        let mut o = OpenOptions::new();
        #[cfg(unix)]
        o.read(true);
        // Su Windows così si apre anche una cartella, chiedendo solo di cambiarne la data.
        #[cfg(windows)]
        std::os::windows::fs::OpenOptionsExt::custom_flags(std::os::windows::fs::OpenOptionsExt::access_mode(&mut o, 0x100), 0x0200_0000);
        let _ = o.open(path).and_then(|f| f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(t.into())));
    }
    #[cfg(unix)]
    if let Some(m) = mode {
        let _ = std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(m & 0o777));
    }
    #[cfg(not(unix))]
    let _ = mode;
}

/// Dimensione, data e permessi; Windows non ha permessi da riportare sul server.
pub fn facts(m: &std::fs::Metadata) -> (u64, Option<u32>, Option<u32>) {
    let mtime = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).and_then(|d| u32::try_from(d.as_secs()).ok());
    #[cfg(unix)]
    let mode = Some(std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o777);
    #[cfg(not(unix))]
    let mode = None;
    (m.len(), mtime, mode)
}

/// Crea `name` in `dir`, oppure "name (1)", "name (2)"… Se un nome è già preso lo
/// decide il disco, che ha le sue regole su maiuscole e accenti.
pub fn free(dir: &Path, name: &str, create: impl Fn(&Path) -> std::io::Result<()>) -> Res<PathBuf> {
    let name = local_name(name);
    let mut i = 0;
    loop {
        let path = dir.join(numbered(&name, i));
        match create(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => i += 1,
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
    }
}

/// Il nome con cui salvare qui un file del server: di solito lo stesso.
pub fn local_name(name: &str) -> String {
    if cfg!(windows) { windows_name(name) } else { name.into() }
}

/// Windows non accetta alcuni caratteri, né un punto o uno spazio in fondo, e scrivere
/// in `NUL.txt` o `con.log` andrebbe a un dispositivo: il file non resterebbe sul disco.
fn windows_name(name: &str) -> String {
    let mut n: String = name.chars().map(|c| if c < ' ' || "\\/:*?\"<>|".contains(c) { '_' } else { c }).collect();
    if n.ends_with(['.', ' ']) {
        n.pop();
        n.push('_');
    }
    let stem = n.split('.').next().unwrap_or("").trim_end().to_uppercase();
    let numbered = |p| stem.strip_prefix(p).is_some_and(|d: &str| ["1", "2", "3", "4", "5", "6", "7", "8", "9", "¹", "²", "³"].contains(&d));
    if ["CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$"].contains(&stem.as_str()) || numbered("COM") || numbered("LPT") {
        n.insert(0, '_');
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(dir: &Path) -> Vec<String> {
        let mut n: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        n.sort();
        n
    }

    #[test]
    fn nomi_di_windows() {
        for (a, b) in [
            ("a:b.txt", "a_b.txt"), ("a\\b", "a_b"), ("a\u{1}b", "a_b"),
            ("NUL", "_NUL"), ("nul.tar.gz", "_nul.tar.gz"), ("Con .txt", "_Con .txt"), ("com1.log", "_com1.log"), ("LPT³", "_LPT³"), ("conin$", "_conin$"),
            ("fine.", "fine_"), ("fine ", "fine_"), ("a..", "a._"),
            ("COM10", "COM10"), ("COM0", "COM0"), ("console", "console"), (".env", ".env"), ("normale.txt", "normale.txt"),
        ] {
            assert_eq!(windows_name(a), b);
            assert_eq!(windows_name(b), b, "due volte");
        }
    }

    /// Quali nomi si scontrino dipende dal disco: nessuno deve perdere il contenuto.
    #[test]
    fn nessun_file_si_perde() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a.txt"), "già qui").unwrap();
        std::fs::write(d.path().join(".env"), "già qui").unwrap();
        let mine = ["a.txt", "A.txt", ".env", "README", "readme", "Readme", "caff\u{e8}", "caffe\u{300}", "straße", "STRASSE"];
        for n in mine {
            let (draft, mut f) = Draft::new(d.path(), false).unwrap();
            f.write_all(n.as_bytes()).unwrap();
            drop(f);
            let path = free(d.path(), n, |p| draft.claim(p)).unwrap();
            assert_eq!(std::fs::read_to_string(path).unwrap(), n);
        }
        assert_eq!(std::fs::read_to_string(d.path().join("a.txt")).unwrap(), "già qui");
        assert!(d.path().join("a (1).txt").exists() && d.path().join(".env (1)").exists());
        let mut all: Vec<_> = names(d.path()).iter().map(|n| std::fs::read_to_string(d.path().join(n)).unwrap()).collect();
        all.sort();
        let mut want: Vec<_> = mine.iter().map(|n| n.to_string()).chain(["già qui".into(), "già qui".into()]).collect();
        want.sort();
        assert_eq!(all, want);
    }

    #[test]
    fn nome_lunghissimo() {
        let d = tempfile::tempdir().unwrap();
        let long = "è".repeat(125) + ".txt";
        for _ in 0..12 {
            free(d.path(), &long, |p| std::fs::create_dir(p)).unwrap();
        }
        assert_eq!(names(d.path()).len(), 12);
        assert!(names(d.path()).iter().all(|n| n.ends_with(".txt") && n.len() <= 255));
    }

    #[test]
    fn non_tocca_i_vicini() {
        let d = tempfile::tempdir().unwrap();
        for n in ["guida.tmp", "guida.md.tmp", "guida.md.part"] {
            std::fs::write(d.path().join(n), "di un altro").unwrap();
        }
        write(&d.path().join("guida.md"), b"prima").unwrap();
        write(&d.path().join("guida.md"), b"dopo").unwrap();
        assert_eq!(std::fs::read_to_string(d.path().join("guida.md")).unwrap(), "dopo");
        assert_eq!(names(d.path()), ["guida.md", "guida.md.part", "guida.md.tmp", "guida.tmp"]);
        for n in ["guida.tmp", "guida.md.tmp", "guida.md.part"] {
            assert_eq!(std::fs::read_to_string(d.path().join(n)).unwrap(), "di un altro");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(d.path().join("guida.md")).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }

    #[test]
    fn interrotto_non_lascia_nulla() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("a"), "vecchio").unwrap();
        // A metà strada: la copia di lavoro c'è, il file vecchio è intatto.
        let (draft, mut f) = Draft::new(d.path(), true).unwrap();
        f.write_all(b"nuo").unwrap();
        assert_eq!(names(d.path()).len(), 2);
        drop((f, draft));
        assert_eq!(names(d.path()), ["a"]);
        assert_eq!(std::fs::read_to_string(d.path().join("a")).unwrap(), "vecchio");
        // Una cartella non si può sostituire con un file: errore, e niente avanzi.
        std::fs::create_dir(d.path().join("cartella")).unwrap();
        std::fs::write(d.path().join("cartella/dentro"), "x").unwrap();
        assert!(write(&d.path().join("cartella"), b"x").is_err());
        assert_eq!(names(d.path()), ["a", "cartella"]);
    }
}
