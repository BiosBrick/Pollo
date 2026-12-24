//! Confronto e allineamento di cartelle, e modifica con un editor esterno.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use russh_sftp::client::SftpSession;
use russh_sftp::protocol::FileAttributes;
use serde::Serialize;

use crate::files::{ensure_dir, join, safe_name, Job, Progress};
use crate::ssh::{err, Conn, Res};

#[derive(Clone, Copy, PartialEq, Debug)]
struct Meta {
    size: u64,
    mtime: u64,
    /// Link simbolico o file speciale: non si copia e non si attraversa.
    link: bool,
}

type Tree = BTreeMap<String, Meta>;

#[derive(Serialize, Debug, PartialEq)]
pub struct Change {
    pub path: String,
    /// "new", "changed", "older" se la copia di destinazione è più recente,
    /// "link" se a destinazione c'è un link simbolico, che non va sovrascritto
    pub kind: &'static str,
    pub size: u64,
}

#[derive(Serialize)]
pub struct Plan {
    pub changes: Vec<Change>,
    pub same: usize,
    /// File presenti solo nella destinazione: vengono lasciati dove sono.
    pub extra: usize,
}

const MAX_FILES: usize = 100_000;

fn secs(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn check(cancel: &AtomicBool, count: usize) -> Res<()> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Confronto annullato".into());
    }
    if count > MAX_FILES {
        return Err("Troppi file: scegli una cartella più piccola o escludine alcune".into());
    }
    Ok(())
}

fn child(rel: &str, name: &str) -> String {
    if rel.is_empty() { name.into() } else { format!("{rel}/{name}") }
}

// I link simbolici non si seguono: potrebbero uscire dalla cartella o ripetersi.
fn local_tree(root: &Path, skip: &HashSet<String>, cancel: &AtomicBool) -> Res<Tree> {
    let mut out = Tree::new();
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, rel)) = stack.pop() {
        for e in std::fs::read_dir(&dir).map_err(|e| format!("{}: {e}", dir.display()))? {
            check(cancel, out.len())?;
            let e = e.map_err(err)?;
            let name = e.file_name().to_string_lossy().into_owned();
            if skip.contains(&name) {
                continue;
            }
            let meta = e.path().symlink_metadata().map_err(err)?;
            if meta.is_dir() {
                stack.push((e.path(), child(&rel, &name)));
            } else if meta.is_file() {
                let mtime = meta.modified().map(secs).unwrap_or(0);
                out.insert(child(&rel, &name), Meta { size: meta.len(), mtime, link: false });
            } else {
                out.insert(child(&rel, &name), Meta { size: 0, mtime: 0, link: true });
            }
        }
    }
    Ok(out)
}

async fn remote_tree(sftp: &SftpSession, root: &str, skip: &HashSet<String>, cancel: &AtomicBool) -> Res<Tree> {
    let mut out = Tree::new();
    let mut stack = vec![(root.to_string(), String::new())];
    while let Some((dir, rel)) = stack.pop() {
        for e in sftp.read_dir(dir.as_str()).await.map_err(|e| format!("{dir}: {e}"))? {
            check(cancel, out.len())?;
            let name = e.file_name().to_string_lossy().into_owned();
            if !safe_name(&name) || skip.contains(&name) {
                continue;
            }
            let meta = e.metadata();
            if meta.is_dir() {
                stack.push((join(&dir, &name), child(&rel, &name)));
            } else if meta.is_regular() {
                out.insert(child(&rel, &name), Meta { size: meta.len(), mtime: meta.mtime.unwrap_or(0) as u64, link: false });
            } else {
                out.insert(child(&rel, &name), Meta { size: 0, mtime: 0, link: true });
            }
        }
    }
    Ok(out)
}

fn compare(from: &Tree, to: &Tree) -> Plan {
    let mut plan = Plan { changes: vec![], same: 0, extra: to.iter().filter(|(k, m)| !m.link && !from.contains_key(*k)).count() };
    // Il percorso stesso o una delle cartelle che lo contengono.
    let through_link = |path: &str| {
        to.get(path).is_some_and(|m| m.link)
            || path.match_indices('/').any(|(i, _)| to.get(&path[..i]).is_some_and(|m| m.link))
    };
    for (path, a) in from.iter().filter(|(_, m)| !m.link) {
        // Alcuni file system arrotondano l'orario a due secondi.
        let kind = match to.get(path) {
            _ if through_link(path) => "link",
            None => "new",
            Some(b) if a.size == b.size && a.mtime.abs_diff(b.mtime) <= 2 => {
                plan.same += 1;
                continue;
            }
            Some(b) if b.mtime > a.mtime + 2 => "older",
            Some(_) => "changed",
        };
        plan.changes.push(Change { path: path.clone(), kind, size: a.size });
    }
    plan
}

pub async fn plan(conn: &Conn, local: &str, remote: &str, up: bool, skip: Vec<String>, cancel: &AtomicBool) -> Res<Plan> {
    let skip: HashSet<String> = skip.into_iter().collect();
    let theirs = remote_tree(conn.sftp().await?, remote, &skip, cancel).await?;
    let ours = tokio::task::block_in_place(|| local_tree(Path::new(local), &skip, cancel))?;
    Ok(if up { compare(&ours, &theirs) } else { compare(&theirs, &ours) })
}

/// Percorso locale di un file relativo, senza uscire da `root` né attraversare link.
fn inside(root: &Path, rel: &str) -> Res<PathBuf> {
    let mut path = root.to_path_buf();
    for part in rel.split('/') {
        if !safe_name(part) {
            return Err(format!("Percorso non valido: {rel}"));
        }
        path.push(part);
        if path.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(format!("{rel} passa da un link simbolico"));
        }
    }
    Ok(path)
}

async fn remote_meta(sftp: &SftpSession, path: &str) -> Res<Meta> {
    let m = sftp.metadata(path).await.map_err(err)?;
    Ok(Meta { size: m.len(), mtime: m.mtime.unwrap_or(0) as u64, link: false })
}

fn local_meta(path: &Path) -> Res<Meta> {
    let m = std::fs::metadata(path).map_err(err)?;
    Ok(Meta { size: m.len(), mtime: m.modified().map(secs).unwrap_or(0), link: false })
}

/// Scrivere su un link cambierebbe un file fuori dalla cartella scelta.
async fn no_link(sftp: &SftpSession, path: &str) -> Res<()> {
    match sftp.symlink_metadata(path).await {
        Ok(m) if m.is_symlink() => Err(format!("{path} è un link simbolico")),
        // Se non esiste ancora va bene.
        _ => Ok(()),
    }
}

/// Copia i file scelti, sostituendo quelli esistenti. Non elimina mai nulla.
/// L'orario viene conservato, così il confronto successivo li vede uguali.
pub async fn run(
    conn: &Conn,
    local: &str,
    remote: &str,
    up: bool,
    paths: &[String],
    cancel: &AtomicBool,
    report: &(dyn Fn(Progress) + Send + Sync),
) -> Res<Progress> {
    let sftp = conn.sftp().await?;
    let mut job = Job::new(cancel, report);
    let mut files = vec![];
    for rel in paths {
        let here = inside(Path::new(local), rel)?;
        let there = join(remote, rel);
        let meta = if up { local_meta(&here)? } else { remote_meta(sftp, &there).await? };
        job.p.total += meta.size;
        files.push((rel, here, there, meta.mtime));
    }
    let mut made = HashSet::new();
    for (rel, here, there, mtime) in files {
        job.p.file = rel.clone();
        let result = async {
            if up {
                let mut dir = remote.to_string();
                for part in rel.split('/').rev().skip(1).collect::<Vec<_>>().into_iter().rev() {
                    dir = join(&dir, part);
                    if made.insert(dir.clone()) {
                        no_link(sftp, &dir).await?;
                        ensure_dir(sftp, &dir).await?;
                    }
                }
                no_link(sftp, &there).await?;
                let mut r = tokio::fs::File::open(&here).await.map_err(err)?;
                let mut w = sftp.create(there.as_str()).await.map_err(err)?;
                job.copy(&mut r, &mut w).await?;
                w.close().await.map_err(err)?;
                let t = Some(mtime as u32);
                // Se il server non lo permette il file è comunque copiato.
                let _ = sftp.set_metadata(there.as_str(), FileAttributes { atime: t, mtime: t, ..Default::default() }).await;
            } else {
                if let Some(dir) = here.parent() {
                    tokio::fs::create_dir_all(dir).await.map_err(err)?;
                }
                let mut name = here.clone().into_os_string();
                name.push(".part");
                let part = PathBuf::from(name);
                let copied = async {
                    let mut r = sftp.open(there.as_str()).await.map_err(err)?;
                    let mut w = tokio::fs::File::create(&part).await.map_err(err)?;
                    job.copy(&mut r, &mut w).await?;
                    tokio::io::AsyncWriteExt::flush(&mut w).await.map_err(err)?;
                    let w = w.into_std().await;
                    let _ = w.set_modified(UNIX_EPOCH + Duration::from_secs(mtime));
                    drop(w);
                    tokio::fs::rename(&part, &here).await.map_err(err)
                }
                .await;
                if copied.is_err() {
                    let _ = tokio::fs::remove_file(&part).await;
                }
                copied?;
            }
            Ok(())
        }
        .await;
        result.map_err(|e: String| format!("{rel}: {e}"))?;
    }
    report(job.p.clone());
    Ok(job.p)
}

// ---- editor esterno ----

#[derive(Serialize, Clone)]
pub struct EditEvent {
    /// "open", "saved", "conflict", "error" oppure "closed"
    pub state: &'static str,
    pub detail: String,
}

const MAX_EXTERNAL: u64 = 50 * 1024 * 1024;

fn edit_root() -> Res<PathBuf> {
    Ok(dirs::cache_dir().ok_or("Cartella temporanea non trovata")?.join("shellhen").join("modifiche"))
}

/// Toglie le copie di lavoro più vecchie di una settimana.
fn clean(root: &Path) {
    let old = SystemTime::now() - Duration::from_secs(7 * 86400);
    for e in std::fs::read_dir(root).into_iter().flatten().flatten() {
        // Conta l'ultimo salvataggio del file, non la data della cartella.
        let files: Vec<_> = std::fs::read_dir(e.path()).into_iter().flatten().flatten().collect();
        let fresh = files.iter().any(|f| f.metadata().and_then(|m| m.modified()).map(|t| t > old).unwrap_or(true));
        if !fresh && !files.is_empty() {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// Apre il file in un editor di testo, mai con il programma associato: un file
/// scelto dal server potrebbe altrimenti essere eseguito.
fn launch(editor: &str, file: &Path) -> Res<()> {
    use std::process::Command;
    // Su macOS un'app è una cartella; un file è un comando, come quello di VS Code.
    let app = cfg!(target_os = "macos") && !(editor.starts_with('/') && Path::new(editor).is_file());
    let mut cmd = if app {
        let mut c = Command::new("/usr/bin/open");
        if editor.is_empty() { c.arg("-t") } else { c.args(["-a", editor]) };
        c
    } else if !editor.is_empty() {
        Command::new(editor)
    } else if cfg!(windows) {
        Command::new("notepad.exe")
    } else {
        return Err("Scegli prima il tuo editor nelle Impostazioni".into());
    };
    let mut child = cmd.arg(file).spawn().map_err(|e| format!("Editor non avviato: {e}"))?;
    if app {
        if !child.wait().map_err(err)?.success() {
            return Err("Editor non trovato: controlla le Impostazioni".into());
        }
    } else {
        std::thread::spawn(move || child.wait());
    }
    Ok(())
}

async fn send(sftp: &SftpSession, file: &Path, path: &str) -> Res<Meta> {
    let data = tokio::fs::read(file).await.map_err(err)?;
    let mut w = sftp.create(path).await.map_err(err)?;
    tokio::io::AsyncWriteExt::write_all(&mut w, &data).await.map_err(err)?;
    w.close().await.map_err(err)?;
    remote_meta(sftp, path).await
}

pub struct External {
    pub path: String,
    pub editor: String,
    pub stop: std::sync::Arc<AtomicBool>,
    pub force: std::sync::Arc<AtomicBool>,
}

/// Scarica il file, apre l'editor e ricarica sul server ogni salvataggio.
/// Ritorna quando `stop` diventa vero o `alive` dice che la connessione è finita.
pub async fn external(conn: &Conn, x: External, alive: impl Fn() -> bool, out: impl Fn(EditEvent)) -> Res<()> {
    let sftp = conn.sftp().await?;
    let name = x.path.rsplit('/').next().unwrap_or("");
    if !safe_name(name) {
        return Err(format!("Nome non valido: {name:?}"));
    }
    let mut base = remote_meta(sftp, &x.path).await?;
    if base.size > MAX_EXTERNAL {
        return Err("File troppo grande (massimo 50 MB)".into());
    }
    let root = edit_root()?;
    clean(&root);
    let dir = root.join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir_all(&dir).map_err(err)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).map_err(err)?;
    }
    let file = dir.join(name);
    let data = sftp.read(x.path.as_str()).await.map_err(err)?;
    std::fs::write(&file, data).map_err(err)?;
    let mut sent = stamp(&file);
    launch(&x.editor, &file)?;
    let event = |state, detail: String| out(EditEvent { state, detail });
    event("open", String::new());

    let mut before = sent;
    let mut told = None;
    while !x.stop.load(Ordering::Relaxed) {
        tokio::time::sleep(Duration::from_millis(700)).await;
        let now = stamp(&file);
        // Due letture uguali: l'editor ha finito di scrivere.
        let steady = now == before;
        before = now;
        let force = x.force.load(Ordering::Relaxed);
        if now.is_none() || now == sent || !steady || (told == now && !force) {
            if !alive() {
                break;
            }
            continue;
        }
        if !alive() {
            event("closed", format!("Le ultime modifiche non sono sul server. Le trovi in {}", file.display()));
            return Ok(());
        }
        // Una sola segnalazione per ogni versione salvata.
        told = now;
        if !force && remote_meta(sftp, &x.path).await.is_ok_and(|m| m != base) {
            event("conflict", "Il file sul server è cambiato nel frattempo".into());
            continue;
        }
        x.force.store(false, Ordering::Relaxed);
        match send(sftp, &file, &x.path).await {
            Ok(m) => {
                base = m;
                sent = now;
                event("saved", String::new());
            }
            Err(e) => event("error", format!("{e}. La copia è in {}", file.display())),
        }
    }
    // La copia di lavoro resta una settimana: l'editor può essere ancora aperto.
    let unsent = before.is_some() && before != sent;
    event("closed", if unsent { format!("Le ultime modifiche non sono sul server. Le trovi in {}", file.display()) } else { String::new() });
    Ok(())
}

fn stamp(file: &Path) -> Option<(u64, SystemTime)> {
    let m = std::fs::metadata(file).ok()?;
    Some((m.len(), m.modified().ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confronto() {
        let t = |v: &[(&str, u64, u64)]| v.iter().map(|(p, size, mtime)| (p.to_string(), Meta { size: *size, mtime: *mtime, link: *size == 0 })).collect::<Tree>();
        let p = compare(
            &t(&[("a", 1, 10), ("b", 2, 50), ("c", 3, 10), ("d", 4, 10), ("l", 5, 10), ("m/x", 6, 10)]),
            &t(&[("a", 1, 11), ("b", 2, 10), ("c", 3, 90), ("z", 1, 1), ("l", 0, 0), ("m", 0, 0)]),
        );
        let kinds: Vec<_> = p.changes.iter().map(|c| (c.path.as_str(), c.kind)).collect();
        assert_eq!(kinds, [("b", "changed"), ("c", "older"), ("d", "new"), ("l", "link"), ("m/x", "link")]);
        assert_eq!((p.same, p.extra), (1, 1));
    }

    #[test]
    fn percorsi_fuori_dalla_cartella() {
        let d = tempfile::tempdir().unwrap();
        assert!(inside(d.path(), "../x").is_err());
        assert!(inside(d.path(), "a//b").is_err());
        assert!(inside(d.path(), "a/b.txt").is_ok());
    }
}
