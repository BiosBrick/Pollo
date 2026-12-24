//! Operazioni SFTP e trasferimenti.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use russh_sftp::client::SftpSession;
use russh_sftp::protocol::FileAttributes;
use serde::Serialize;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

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
        if name == "." || name == ".." {
            continue;
        }
        let meta = e.metadata();
        let full = join(&path, &name);
        let is_link = meta.is_symlink();
        let is_dir = if is_link {
            sftp.metadata(full.as_str()).await.map(|m| m.is_dir()).unwrap_or(false)
        } else {
            meta.is_dir()
        };
        entries.push(Entry {
            is_dir,
            is_link,
            size: meta.len(),
            mtime: meta.mtime,
            mode: meta.permissions.map(|p| p & 0o7777),
            perms: meta.permissions().to_string(),
            path: full,
            name,
        });
    }
    entries.sort_by_key(|e| (!e.is_dir, e.name.to_lowercase()));
    Ok(Listing { path, entries })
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

const MAX_EDIT: u64 = 5 * 1024 * 1024;

pub async fn read_text(conn: &Conn, path: &str) -> Res<String> {
    let sftp = conn.sftp().await?;
    if sftp.metadata(path).await.map_err(err)?.len() > MAX_EDIT {
        return Err("File troppo grande per l'editor (massimo 5 MB): scaricalo".into());
    }
    let mut data = vec![];
    let file = sftp.open(path).await.map_err(err)?;
    file.take(MAX_EDIT + 1).read_to_end(&mut data).await.map_err(err)?;
    if data.len() as u64 > MAX_EDIT {
        return Err("File troppo grande per l'editor".into());
    }
    String::from_utf8(data).map_err(|_| "Non è un file di testo UTF-8".into())
}

pub async fn write_text(conn: &Conn, path: &str, text: &str) -> Res<()> {
    conn.sftp().await?.write(path, text.as_bytes()).await.map_err(err)
}

pub(crate) struct Job<'a> {
    cancel: &'a AtomicBool,
    report: &'a (dyn Fn(Progress) + Send + Sync),
    last: Instant,
    pub p: Progress,
}

impl<'a> Job<'a> {
    pub fn new(cancel: &'a AtomicBool, report: &'a (dyn Fn(Progress) + Send + Sync)) -> Self {
        Job { cancel, report, last: Instant::now(), p: Progress::default() }
    }

    pub async fn copy(
        &mut self,
        r: &mut (impl AsyncRead + Unpin),
        w: &mut (impl AsyncWrite + Unpin),
    ) -> Res<()> {
        let mut buf = vec![0; 256 * 1024];
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                return Err("Trasferimento annullato".into());
            }
            let n = r.read(&mut buf).await.map_err(err)?;
            if n == 0 {
                return Ok(());
            }
            w.write_all(&buf[..n]).await.map_err(err)?;
            self.p.done += n as u64;
            if self.last.elapsed() > Duration::from_millis(100) {
                self.last = Instant::now();
                (self.report)(self.p.clone());
            }
        }
    }
}

/// Nomi arrivati dal server: non devono poter uscire dalla cartella scelta.
pub(crate) fn safe_name(name: &str) -> bool {
    let windows_bad = cfg!(windows) && name.contains(['\\', ':', '*', '?', '"', '<', '>', '|']);
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\0']) && !windows_bad
}

fn free_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if first.symlink_metadata().is_err() {
        return first;
    }
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => name.split_at(i),
        _ => (name, ""),
    };
    (1..)
        .map(|i| dir.join(format!("{stem} ({i}){ext}")))
        .find(|p| p.symlink_metadata().is_err())
        .unwrap()
}

/// Scarica file e cartelle in `dest`, senza mai sovrascrivere file locali.
pub async fn download(
    conn: &Conn,
    paths: &[String],
    dest: &Path,
    cancel: &AtomicBool,
    report: &(dyn Fn(Progress) + Send + Sync),
) -> Res<Progress> {
    let sftp = conn.sftp().await?;
    let mut job = Job::new(cancel, report);
    // Prima si elenca tutto, per avere un totale attendibile.
    let mut files = vec![];
    let mut dirs = vec![];
    for p in paths {
        let name = p.trim_end_matches('/').rsplit('/').next().unwrap_or("");
        if !safe_name(name) {
            return Err(format!("Nome non valido: {name:?}"));
        }
        let mut stack = vec![(p.clone(), free_path(dest, name), true)];
        while let Some((remote, local, top)) = stack.pop() {
            if cancel.load(Ordering::Relaxed) {
                return Err("Trasferimento annullato".into());
            }
            // Un link scelto dall'utente si segue; dentro le cartelle no (cicli).
            let meta = if top {
                sftp.metadata(remote.as_str()).await
            } else {
                sftp.symlink_metadata(remote.as_str()).await
            }
            .map_err(|e| format!("{remote}: {e}"))?;
            if meta.is_dir() {
                for e in sftp.read_dir(remote.as_str()).await.map_err(|e| format!("{remote}: {e}"))? {
                    let n = e.file_name().to_string_lossy().into_owned();
                    if n == "." || n == ".." {
                        continue;
                    }
                    if safe_name(&n) {
                        stack.push((join(&remote, &n), local.join(&n), false));
                    } else {
                        job.p.skipped += 1;
                    }
                }
                dirs.push(local);
            } else if meta.is_regular() || meta.permissions.is_none() {
                job.p.total += meta.len();
                files.push((remote, local));
            } else {
                job.p.skipped += 1;
            }
        }
    }
    for d in dirs {
        tokio::fs::create_dir_all(&d).await.map_err(err)?;
    }
    for (remote, local) in files {
        job.p.file = remote.clone();
        let mut part = local.clone().into_os_string();
        part.push(".part");
        let part = PathBuf::from(part);
        let result = async {
            let mut r = sftp.open(remote.as_str()).await.map_err(err)?;
            let mut w = tokio::fs::File::create(&part).await.map_err(err)?;
            job.copy(&mut r, &mut w).await?;
            w.flush().await.map_err(err)?;
            drop(w);
            tokio::fs::rename(&part, &local).await.map_err(err)
        }
        .await;
        if let Err(e) = result {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(format!("{remote}: {e}"));
        }
    }
    (report)(job.p.clone());
    Ok(job.p)
}

pub(crate) async fn ensure_dir(sftp: &SftpSession, path: &str) -> Res<()> {
    if let Err(e) = sftp.create_dir(path).await {
        let exists = sftp.metadata(path).await.map(|m| m.is_dir()).unwrap_or(false);
        if !exists {
            return Err(format!("{path}: {e}"));
        }
    }
    Ok(())
}

/// Carica file e cartelle in `dest`; i file con lo stesso nome vengono sostituiti.
pub async fn upload(
    conn: &Conn,
    paths: &[PathBuf],
    dest: &str,
    cancel: &AtomicBool,
    report: &(dyn Fn(Progress) + Send + Sync),
) -> Res<Progress> {
    let sftp = conn.sftp().await?;
    let mut job = Job::new(cancel, report);
    let mut files = vec![];
    let mut dirs = vec![];
    for p in paths {
        let name = p.file_name().ok_or("Percorso non valido")?.to_string_lossy().into_owned();
        let mut stack = vec![(p.clone(), join(dest, &name), true)];
        while let Some((local, remote, top)) = stack.pop() {
            let meta = if top { std::fs::metadata(&local) } else { std::fs::symlink_metadata(&local) }
                .map_err(|e| format!("{}: {e}", local.display()))?;
            if meta.is_dir() {
                for e in std::fs::read_dir(&local).map_err(err)? {
                    let e = e.map_err(err)?;
                    stack.push((e.path(), join(&remote, &e.file_name().to_string_lossy()), false));
                }
                dirs.push(remote);
            } else if meta.is_file() {
                job.p.total += meta.len();
                files.push((local, remote));
            } else {
                job.p.skipped += 1;
            }
        }
    }
    for d in dirs {
        ensure_dir(sftp, &d).await?;
    }
    for (local, remote) in files {
        job.p.file = remote.clone();
        let result = async {
            let mut r = tokio::fs::File::open(&local).await.map_err(err)?;
            let mut w = sftp.create(remote.as_str()).await.map_err(err)?;
            job.copy(&mut r, &mut w).await?;
            w.close().await.map_err(err)
        }
        .await;
        result.map_err(|e: String| format!("{remote}: {e}. Il file sul server può essere incompleto: caricalo di nuovo"))?;
    }
    (report)(job.p.clone());
    Ok(job.p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nomi_pericolosi_rifiutati() {
        for n in ["", ".", "..", "../x", "a/b", "a\0b"] {
            assert!(!safe_name(n), "{n:?}");
        }
        assert!(safe_name("..file") && safe_name("a b.txt"));
    }

    #[test]
    fn non_sovrascrive() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(free_path(d.path(), "a.txt"), d.path().join("a.txt"));
        std::fs::write(d.path().join("a.txt"), "x").unwrap();
        assert_eq!(free_path(d.path(), "a.txt"), d.path().join("a (1).txt"));
        std::fs::write(d.path().join(".env"), "x").unwrap();
        assert_eq!(free_path(d.path(), ".env"), d.path().join(".env (1)"));
    }
}
