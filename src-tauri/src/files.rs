//! Operazioni SFTP e trasferimenti.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use russh_sftp::client::error::Error;
use russh_sftp::client::fs::ReadDir;
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::FileAttributes;
use serde::{Deserialize, Serialize};
use tokio::io::AsyncReadExt;

use crate::put::{all, mark, refused, Done, How, Putter, Src};
use crate::queue::{Answer, Control, Exists, Flow, Job, Tell, Transfer};
use crate::ssh::{err, Conn, Res};

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub is_link: bool,
    pub size: u64,
    pub mtime: Option<u32>,
    pub mode: Option<u32>,
    pub perms: String,
}

#[derive(Serialize)]
pub struct Listing {
    pub path: String,
    pub entries: Vec<Entry>,
}

#[derive(Serialize, Clone, Debug, Default)]
pub struct Progress {
    pub file: String,
    pub done: u64,
    pub total: u64,
    pub skipped: u32,
    pub files: usize,
    pub copied: usize,
}

/// Un elemento non riuscito e il motivo.
#[derive(Serialize, Clone, Debug)]
pub struct Fault {
    pub path: String,
    pub reason: String,
}

/// Un file che sul server c'è già: quello da copiare e quello di là.
#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Clash {
    pub path: String,
    pub size: u64,
    pub mtime: Option<u32>,
    pub old_size: u64,
    pub old_mtime: Option<u32>,
}

/// Com'è finito un trasferimento.
#[derive(Serialize, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub done: u64,
    /// File copiati.
    pub copied: usize,
    pub skipped: u32,
    /// Lasciati com'erano, per scelta della persona.
    pub kept: u32,
    /// Percorso sul server e nome avuto qui, per ciò che è stato salvato con un altro nome.
    pub renamed: Vec<(String, String)>,
    /// Dove sono finiti gli elementi scelti dall'utente.
    pub saved: Vec<PathBuf>,
    /// Non copiati, perché il nome è di un file apparso nel frattempo o con altre maiuscole.
    pub missed: Vec<String>,
    /// Si possono solo sovrascrivere senza protezione: serve il consenso, e non sono stati toccati.
    pub ask: Vec<String>,
    /// Ci sono già: serve una risposta, e non è ancora iniziato nulla.
    pub clash: Vec<Clash>,
    pub failed: Vec<Fault>,
    /// È caduta la linea: si può riprendere con una connessione nuova.
    pub lost: bool,
    /// Tra due server: è caduta quella del server di partenza.
    pub lost_from: bool,
    /// Gli altri file sono già a posto; altrimenti non è ancora iniziato nulla.
    pub late: bool,
}

/// Consensi dell'utente per un caricamento.
#[derive(Deserialize, Default)]
pub struct Agreed {
    /// File del server da sovrascrivere senza protezione.
    pub direct: Vec<String>,
}

#[derive(Serialize)]
pub struct LocalListing {
    pub path: String,
    pub parent: Option<String>,
    pub entries: Vec<Entry>,
}

/// Cartella di questo computer; vuoto = cartella personale.
pub fn local_list(path: &str) -> Res<LocalListing> {
    let dir = if path.is_empty() { dirs::home_dir().ok_or("Cartella personale non trovata")? } else { PathBuf::from(path) };
    let mut entries = vec![];
    for e in std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))?.flatten() {
        let Ok(link) = e.path().symlink_metadata() else { continue };
        let meta = e.path().metadata().unwrap_or_else(|_| link.clone());
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as u32);
        entries.push(Entry {
            name: e.file_name().to_string_lossy().into_owned(),
            path: e.path().to_string_lossy().into_owned(),
            is_dir: meta.is_dir(),
            is_link: link.is_symlink(),
            size: meta.len(),
            mtime,
            mode: None,
            perms: String::new(),
        });
    }
    entries.sort_by_key(|e| (!e.is_dir, e.name.to_lowercase()));
    Ok(LocalListing {
        path: dir.to_string_lossy().into_owned(),
        parent: dir.parent().map(|p| p.to_string_lossy().into_owned()),
        entries,
    })
}

pub fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') { format!("{dir}{name}") } else { format!("{dir}/{name}") }
}

pub async fn list(conn: &Conn, path: &str) -> Res<Listing> {
    let sftp = conn.sftp().await?;
    let path = sftp.canonicalize(if path.is_empty() { "." } else { path }).await.map_err(err)?;
    let path = path.to_string_lossy().into_owned();
    let mut entries = vec![];
    for e in sftp.read_dir(path.as_str()).await.map_err(err)? {
        let name = e.file_name().to_string_lossy().into_owned();
        let meta = e.metadata();
        entries.push(Entry {
            is_dir: meta.is_dir(),
            is_link: meta.is_symlink(),
            size: meta.len(),
            mtime: meta.mtime,
            mode: meta.permissions.map(|p| p & 0o7777),
            perms: meta.permissions().to_string(),
            path: join(&path, &name),
            name,
        });
    }
    // Un link porta a una cartella? Si chiede per molti insieme; se è rotto resta un link.
    for some in entries.iter_mut().filter(|e| e.is_link).collect::<Vec<_>>().chunks_mut(64) {
        let found = all(some.iter().map(|e| sftp.metadata(e.path.as_str())).collect()).await;
        for (e, m) in some.iter_mut().zip(found) {
            e.is_dir = m.is_ok_and(|m| m.is_dir());
        }
    }
    entries.sort_by_key(|e| (!e.is_dir, e.name.to_lowercase()));
    Ok(Listing { path, entries })
}

/// Legge più cartelle insieme.
pub(crate) async fn read_dirs(sftp: &SftpSession, paths: Vec<&str>) -> Vec<Result<ReadDir, Error>> {
    let mut found = all(paths.iter().map(|p| sftp.read_dir(*p)).collect()).await;
    for (p, f) in paths.iter().zip(&mut found) {
        // Forse per il server erano solo troppe insieme.
        if f.as_ref().is_err_and(refused) {
            *f = sftp.read_dir(*p).await;
        }
    }
    found
}

pub async fn chmod(conn: &Conn, path: &str, mode: u32) -> Res<()> {
    let attrs = FileAttributes { permissions: Some(mode & 0o7777), ..Default::default() };
    conn.sftp().await?.set_metadata(path, attrs).await.map_err(err)
}

/// Elimina file o cartelle. I link simbolici si rimuovono senza seguirli.
pub async fn delete(conn: &Conn, path: &str) -> Res<()> {
    let sftp = conn.sftp().await?;
    let mut dirs = vec![];
    let mut stack = vec![path.to_string()];
    while let Some(p) = stack.pop() {
        let meta = sftp.symlink_metadata(p.as_str()).await.map_err(|e| format!("{p}: {e}"))?;
        if meta.is_dir() {
            for e in sftp.read_dir(p.as_str()).await.map_err(|e| format!("{p}: {e}"))? {
                let name = e.file_name().to_string_lossy().into_owned();
                if name != "." && name != ".." {
                    stack.push(join(&p, &name));
                }
            }
            dirs.push(p);
        } else {
            sftp.remove_file(p.as_str()).await.map_err(|e| format!("{p}: {e}"))?;
        }
    }
    for d in dirs.iter().rev() {
        sftp.remove_dir(d.as_str()).await.map_err(|e| format!("{d}: {e}"))?;
    }
    Ok(())
}

pub(crate) const MAX_EDIT: u64 = 5 * 1024 * 1024;

#[derive(Serialize, Debug)]
pub struct Text {
    pub text: String,
    /// Impronta dei byte letti: dice se il file è cambiato anche a parità di data e dimensione.
    pub mark: String,
    pub mode: Option<u32>,
    pub encoding: &'static str,
}

/// Il testo e la sua codifica, solo se riscrivendolo tornano gli stessi byte. `None` se non è un testo.
pub fn decode(data: &[u8]) -> Option<(String, &'static str)> {
    if let Some(rest) = data.strip_prefix(b"\xef\xbb\xbf") {
        return Some((String::from_utf8(rest.into()).ok()?, "utf-8-bom"));
    }
    for (bom, name, unit) in [(b"\xff\xfe", "utf-16le", u16::from_le_bytes as fn([u8; 2]) -> u16), (b"\xfe\xff", "utf-16be", u16::from_be_bytes)] {
        if let Some(rest) = data.strip_prefix(bom).filter(|r| r.len() % 2 == 0) {
            let units: Vec<u16> = rest.chunks_exact(2).map(|c| unit([c[0], c[1]])).collect();
            return Some((String::from_utf16(&units).ok()?, name));
        }
    }
    if let Ok(t) = std::str::from_utf8(data) {
        return Some((t.into(), "utf-8"));
    }
    // Un vecchio testo a un byte per carattere: vale solo senza i caratteri di controllo dei file binari.
    let binary = |b: &u8| (*b < 0x20 && !b"\t\n\r\x0c\x1b".contains(b)) || *b == 0x7f;
    (!data.iter().any(binary)).then(|| (data.iter().map(|b| *b as char).collect(), "latin1"))
}

pub fn encode(text: &str, encoding: &str) -> Res<Vec<u8>> {
    let wide = |bom: [u8; 2], bytes: fn(u16) -> [u8; 2]| bom.into_iter().chain(text.encode_utf16().flat_map(bytes)).collect();
    Ok(match encoding {
        "utf-8-bom" => [b"\xef\xbb\xbf", text.as_bytes()].concat(),
        "utf-16le" => wide([0xff, 0xfe], u16::to_le_bytes),
        "utf-16be" => wide([0xfe, 0xff], u16::to_be_bytes),
        "latin1" => {
            let byte = |c: char| u8::try_from(c as u32).map_err(|_| format!("Il file usa la codifica ISO-8859-1, che non ha il carattere {c}: toglilo per salvare"));
            text.chars().map(byte).collect::<Res<_>>()?
        }
        _ => text.into(),
    })
}

#[derive(Serialize, Debug)]
pub struct Saved {
    /// "saved", "changed", "gone", "exists" oppure "direct" se serve il consenso
    pub state: &'static str,
    /// Impronta di ciò che ora è sul server.
    pub mark: String,
    /// Con "changed", il testo attuale; assente se non si può mostrare.
    pub text: Option<String>,
}

pub async fn read_text(conn: &Conn, path: &str) -> Res<Text> {
    let sftp = conn.sftp().await?;
    let meta = sftp.metadata(path).await.map_err(err)?;
    if meta.len() > MAX_EDIT {
        return Err("File troppo grande per l'editor (massimo 5 MB): scaricalo".into());
    }
    let mut data = vec![];
    let file = sftp.open(path).await.map_err(err)?;
    file.take(MAX_EDIT + 1).read_to_end(&mut data).await.map_err(err)?;
    if data.len() as u64 > MAX_EDIT {
        return Err("File troppo grande per l'editor".into());
    }
    let mark = mark(&data);
    let (text, encoding) = decode(&data).ok_or("Non è un file di testo")?;
    Ok(Text { text, encoding, mark, mode: meta.permissions.map(|p| p & 0o777) })
}

impl Saved {
    pub(crate) fn plain(state: &'static str) -> Self {
        Saved { state, mark: String::new(), text: None }
    }
}

/// Com'è andata la scrittura di `data`, da raccontare all'editor.
pub(crate) fn saved(done: Done, data: &[u8]) -> Saved {
    match done {
        Done::Saved => Saved { state: "saved", mark: mark(data), text: None },
        Done::Exists => Saved::plain("exists"),
        Done::Direct => Saved::plain("direct"),
        Done::Changed(None) => Saved::plain("gone"),
        Done::Changed(Some(now)) => Saved {
            state: "changed",
            mark: mark(&now),
            text: Some(now).filter(|n| n.len() as u64 <= MAX_EDIT).and_then(|n| decode(&n)).map(|t| t.0),
        },
    }
}

/// Salva un testo UTF-8: vedi `write_as`.
pub async fn write_text(conn: &Conn, path: &str, text: &str, base: &str, mode: Option<u32>, direct: bool) -> Res<Saved> {
    write_as(conn, path, text, "utf-8", base, mode, direct).await
}

/// Salva un testo solo se sul server c'è ancora `base`; con `base` vuota solo se il file non esiste.
pub async fn write_as(conn: &Conn, path: &str, text: &str, encoding: &str, base: &str, mode: Option<u32>, direct: bool) -> Res<Saved> {
    let data = encode(text, encoding)?;
    let to = Putter::new(conn).await?;
    let goal = to.look_one(path, true).await?;
    let (go, ctl, quiet) = (AtomicBool::new(false), Control::default(), |_| {});
    let how = How { mode, keep: true, base: Some(base), direct, why: "editor", ..Default::default() };
    Ok(saved(to.put(&goal, &Src::Bytes(&data), &how, &mut Job::new(&Flow::new(&go, &ctl, &quiet))).await?, &data))
}

/// Un file intero di al massimo `max` byte; `None` se non c'è.
pub async fn read_bytes(conn: &Conn, path: &str, max: u64) -> Res<Option<Vec<u8>>> {
    if Putter::new(conn).await?.look_one(path, true).await?.old.is_none() {
        return Ok(None);
    }
    let mut data = vec![];
    conn.sftp().await?.open(path).await.map_err(err)?.take(max + 1).read_to_end(&mut data).await.map_err(err)?;
    if data.len() as u64 > max { Err("File troppo grande (massimo 20 MB)".into()) } else { Ok(Some(data)) }
}

/// Sostituisce un file, che legge solo il suo utente, se ha ancora l'impronta `base` (vuota = non
/// deve esistere). Dice se l'ha fatto.
pub async fn write_bytes(conn: &Conn, path: &str, data: &[u8], base: &str) -> Res<bool> {
    let to = Putter::new(conn).await?;
    let goal = to.look_one(path, true).await?;
    let (go, ctl, quiet) = (AtomicBool::new(false), Control::default(), |_| {});
    let how = How { mode: Some(0o600), base: Some(base), why: "sync", ..Default::default() };
    match to.put(&goal, &Src::Bytes(data), &how, &mut Job::new(&Flow::new(&go, &ctl, &quiet))).await? {
        Done::Saved => Ok(true),
        Done::Direct => Err("Questo server non permette di sostituire il file senza rischi: scegli un'altra cartella".into()),
        _ => Ok(false),
    }
}

/// Nomi arrivati dal server: non devono poter uscire dalla cartella scelta.
pub(crate) fn safe_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\0'])
}

/// Dall'inizio alla fine su una sola connessione, senza domande. Se non riesce nulla è un errore.
pub(crate) async fn whole(mut t: Transfer, conn: &Conn, answer: Answer, cancel: &AtomicBool, tell: &Tell<'_>) -> Res<Report> {
    let r = t.run(conn, cancel, &Control::default(), tell, &answer).await?;
    if r.lost {
        return Err("Connessione chiusa".into());
    }
    match r.failed.first() {
        Some(f) if r.copied == 0 => Err(format!("{}: {}", f.path, f.reason)),
        _ => Ok(r),
    }
}

/// Scarica file e cartelle in `dest`, senza mai sovrascrivere file locali.
pub async fn download(conn: &Conn, paths: &[String], dest: &Path, cancel: &AtomicBool, tell: &Tell<'_>) -> Res<Report> {
    whole(Transfer::download(paths.into(), dest.into(), true), conn, Answer::default(), cancel, tell).await
}

/// Carica file e cartelle in `dest`; i file con lo stesso nome vengono sostituiti.
pub async fn upload(conn: &Conn, paths: &[PathBuf], dest: &str, agreed: &Agreed, cancel: &AtomicBool, tell: &Tell<'_>) -> Res<Report> {
    let answer = Answer { direct: agreed.direct.clone(), ..Default::default() };
    whole(Transfer::upload(paths.into(), dest.into(), true, Some(Exists::Replace)), conn, answer, cancel, tell).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codifiche_conservate() {
        let same: [(&[u8], &str, &str); 7] = [
            (b"", "", "utf-8"),
            ("perché\r\n".as_bytes(), "perché\r\n", "utf-8"),
            (b"\xef\xbb\xbfciao", "ciao", "utf-8-bom"),
            (b"\xff\xfec\0\xe8\0", "cè", "utf-16le"),
            (b"\xfe\xff\0c\0\xe8", "cè", "utf-16be"),
            (b"perch\xe9\n", "perché\n", "latin1"),
            (b"\x93virgolette\x94", "\u{93}virgolette\u{94}", "latin1"),
        ];
        for (bytes, text, encoding) in same {
            assert_eq!(decode(bytes), Some((text.to_string(), encoding)));
            assert_eq!(encode(text, encoding).unwrap(), bytes);
        }
        for binary in [&b"\x89PNG\0\x01"[..], b"\xff\xfe\x00\xd8", b"\xef\xbb\xbf\xff"] {
            assert_eq!(decode(binary), None);
        }
        assert!(encode("€", "latin1").is_err());
    }

    #[test]
    fn nomi_pericolosi_rifiutati() {
        for n in ["", ".", "..", "../x", "a/b", "a\0b"] {
            assert!(!safe_name(n), "{n:?}");
        }
        assert!(safe_name("..file") && safe_name("a b.txt"));
    }
}
