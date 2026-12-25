//! Confronto e allineamento di cartelle, e modifica con un editor esterno.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use russh_sftp::client::SftpSession;
use serde::{Deserialize, Serialize};

use crate::disk::local_name;
use crate::files::{join, read_dirs, safe_name, whole, Report};
use crate::put::{mark, Done, Goal, How, Putter, Src, DRAFT};
use crate::queue::{Answer, Control, Flow, Job, Tell, Transfer};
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
    /// "link" se a destinazione c'è un link simbolico, che non va sovrascritto,
    /// "clash" se per questo disco il nome è già di un altro file (maiuscole, accenti)
    pub kind: &'static str,
    pub size: u64,
    /// Dimensione e data di quello a destinazione, se c'è.
    pub was: Option<(u64, u64)>,
}

#[derive(Serialize)]
pub struct Plan {
    pub changes: Vec<Change>,
    pub same: usize,
    /// File presenti solo nella destinazione: vengono lasciati dove sono.
    pub extra: usize,
    /// Nomi del server impossibili su questo computer.
    pub impossible: usize,
}

#[derive(Deserialize, Clone)]
pub struct Pick {
    pub path: String,
    /// Nel confronto non c'era a destinazione: se ora c'è, non si tocca.
    pub new: bool,
    /// [`Change::was`]: se a destinazione non è più così, non si tocca.
    pub was: Option<(u64, u64)>,
}

const MAX_FILES: usize = 100_000;

fn secs(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Dimensione e data con cui si confronta un file di questo computer.
pub(crate) fn seen(m: &std::fs::Metadata) -> (u64, u64) {
    (m.len(), m.modified().map(secs).unwrap_or(0))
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
            if skip.contains(&name) || name.starts_with(DRAFT) {
                continue;
            }
            let meta = e.path().symlink_metadata().map_err(err)?;
            if meta.is_dir() {
                stack.push((e.path(), child(&rel, &name)));
            } else if meta.is_file() {
                let (size, mtime) = seen(&meta);
                out.insert(child(&rel, &name), Meta { size, mtime, link: false });
            } else {
                out.insert(child(&rel, &name), Meta { size: 0, mtime: 0, link: true });
            }
        }
    }
    Ok(out)
}

async fn remote_tree(sftp: &SftpSession, root: &str, skip: &HashSet<String>, cancel: &AtomicBool) -> Res<(Tree, usize)> {
    let mut impossible = 0;
    let mut out = Tree::new();
    let mut level = vec![(root.to_string(), String::new())];
    while !level.is_empty() {
        // Le cartelle si leggono a gruppi: su una linea lenta costano quanto una.
        let some = level.split_off(level.len().saturating_sub(8));
        let found = read_dirs(sftp, some.iter().map(|d| d.0.as_str()).collect()).await;
        let list = some.into_iter().zip(found);
        for ((dir, rel), list) in list {
            for e in list.map_err(|e| format!("{dir}: {e}"))? {
                check(cancel, out.len())?;
                let name = e.file_name().to_string_lossy().into_owned();
                if name == "." || name == ".." || skip.contains(&name) || name.starts_with(DRAFT) {
                    continue;
                }
                if !safe_name(&name) || local_name(&name) != name {
                    impossible += 1;
                    continue;
                }
                let meta = e.metadata();
                if meta.is_dir() {
                    level.push((join(&dir, &name), child(&rel, &name)));
                } else if meta.is_regular() {
                    out.insert(child(&rel, &name), Meta { size: meta.len(), mtime: meta.mtime.unwrap_or(0) as u64, link: false });
                } else {
                    out.insert(child(&rel, &name), Meta { size: 0, mtime: 0, link: true });
                }
            }
        }
    }
    Ok((out, impossible))
}

/// `stamps`: a destinazione un file copiato tiene la sua data; altrimenti ha quella della copia.
fn compare(from: &Tree, to: &Tree, stamps: bool) -> Plan {
    let mut plan = Plan { changes: vec![], same: 0, impossible: 0, extra: to.iter().filter(|(k, m)| !m.link && !from.contains_key(*k)).count() };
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
            Some(b) if a.size == b.size && (a.mtime.abs_diff(b.mtime) <= 2 || !stamps && b.mtime > a.mtime) => {
                plan.same += 1;
                continue;
            }
            Some(b) if b.mtime > a.mtime + 2 => "older",
            Some(_) => "changed",
        };
        plan.changes.push(Change { path: path.clone(), kind, size: a.size, was: to.get(path).filter(|m| !m.link).map(|m| (m.size, m.mtime)) });
    }
    plan
}

pub async fn plan(conn: &Conn, local: &str, remote: &str, up: bool, skip: Vec<String>, cancel: &AtomicBool) -> Res<Plan> {
    let skip: HashSet<String> = skip.into_iter().collect();
    let (theirs, impossible) = remote_tree(conn.sftp().await?, remote, &skip, cancel).await?;
    let ours = tokio::task::block_in_place(|| local_tree(Path::new(local), &skip, cancel))?;
    let stamps = conn.place.as_ref().is_none_or(|c| c.dates);
    let mut plan = if up { compare(&ours, &theirs, stamps) } else { compare(&theirs, &ours, true) };
    if !up {
        for c in plan.changes.iter_mut().filter(|c| c.kind == "new") {
            if Path::new(local).join(&c.path).symlink_metadata().is_ok() {
                c.kind = "clash";
            }
        }
    }
    Ok(Plan { impossible, ..plan })
}

/// Percorso locale di un file relativo, senza uscire da `root` né attraversare link.
pub(crate) fn inside(root: &Path, rel: &str) -> Res<PathBuf> {
    let mut path = root.to_path_buf();
    for part in rel.split('/') {
        if !safe_name(part) || local_name(part) != part {
            return Err(format!("Percorso non valido: {rel}"));
        }
        path.push(part);
        if path.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(format!("{rel} passa da un link simbolico"));
        }
    }
    Ok(path)
}

/// Copia i file scelti, sostituendo quelli esistenti. Non elimina mai nulla.
/// L'orario viene conservato, così il confronto successivo li vede uguali.
#[allow(clippy::too_many_arguments)]
pub async fn run(conn: &Conn, local: &str, remote: &str, up: bool, picks: &[Pick], direct: &[String], cancel: &AtomicBool, tell: &Tell<'_>) -> Res<Report> {
    let answer = Answer { direct: direct.into(), ..Default::default() };
    whole(Transfer::sync(local.into(), remote.into(), up, picks.into(), true), conn, answer, cancel, tell).await
}

// ---- editor esterno ----

#[derive(Serialize, Clone)]
pub struct EditEvent {
    /// "open", "saved", "conflict", "gone", "direct", "error" oppure "closed"
    pub state: &'static str,
    pub detail: String,
}

pub(crate) const MAX_EXTERNAL: u64 = 50 * 1024 * 1024;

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
    let mut known = stamp_there(&Putter::new(conn).await?.look_one(&x.path, true).await?);
    if known.ok_or("Il file non è più sul server")?.0 > MAX_EXTERNAL {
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
    let file = dir.join(local_name(name));
    let data = sftp.read(x.path.as_str()).await.map_err(err)?;
    std::fs::write(&file, &data).map_err(err)?;
    let mut sent = stamp(&file);
    launch(&x.editor, &file)?;
    let event = |state, detail: String| out(EditEvent { state, detail });
    event("open", String::new());

    let mut before = sent;
    let mut told = None;
    // Impronta di ciò che si sostituisce; vuota se il file non c'è più.
    let mut base = mark(&data);
    // `force` risponde all'ultima cosa detta: vale per la versione segnalata, non per una successiva.
    let mut shown = base.clone();
    let (mut asked, mut direct) = (false, false);
    let (go, ctl, quiet) = (AtomicBool::new(false), Control::default(), |_| {});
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
        x.force.store(false, Ordering::Relaxed);
        direct |= force && asked;
        let result: Res<(Done, String)> = async {
            let data = tokio::fs::read(&file).await.map_err(err)?;
            let to = Putter::new(conn).await?;
            let goal = to.look_one(&x.path, true).await?;
            let how = How { keep: true, base: Some(if force { &shown } else { &base }), direct, why: "external", ..Default::default() };
            let src = Src::Bytes(&data);
            // Se sembra cambiato si rilegge subito, senza prima mandare il file intero.
            if goal.old.is_some() && stamp_there(&goal) != known {
                if let Some((d,)) = to.changed(&goal, &src, &how).await? {
                    return Ok((d, mark(&data)));
                }
            }
            Ok((to.put(&goal, &src, &how, &mut Job::new(&Flow::new(&go, &ctl, &quiet))).await?, mark(&data)))
        }
        .await;
        asked = matches!(result, Ok((Done::Direct, _)));
        match &result {
            Ok((Done::Changed(Some(now)), _)) => shown = mark(now),
            Ok((Done::Changed(None), _)) => shown.clear(),
            _ => {}
        }
        match result {
            Ok((Done::Saved, mine)) => {
                sent = now;
                shown = mine.clone();
                base = mine;
                if let Ok(to) = Putter::new(conn).await {
                    known = to.look_one(&x.path, true).await.ok().as_ref().and_then(stamp_there);
                }
                event("saved", String::new());
            }
            Ok((Done::Direct, _)) => event("direct", "Questo server permette solo di scrivere sopra il file: se la linea cade a metà resta incompleto".into()),
            Ok((Done::Changed(None), _)) => event("gone", "Il file non è più sul server".into()),
            Ok(_) => event("conflict", "Il file sul server è cambiato nel frattempo".into()),
            Err(e) => event("error", format!("{e}. La copia è in {}", file.display())),
        }
    }
    // La copia di lavoro resta una settimana: l'editor può essere ancora aperto.
    let unsent = before.is_some() && before != sent;
    event("closed", if unsent { format!("Le ultime modifiche non sono sul server. Le trovi in {}", file.display()) } else { String::new() });
    Ok(())
}

fn stamp_there(g: &Goal) -> Option<(u64, u64)> {
    g.old.as_ref().map(crate::put::seen)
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
            true,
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
