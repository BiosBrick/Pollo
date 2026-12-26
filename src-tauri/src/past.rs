//! Versioni precedenti dei file cambiati sui server.
//!
//! Prima di sostituire un file se ne tiene qui il contenuto, cifrato perché spesso
//! contiene segreti: la chiave è nel portachiavi. Nemmeno i nomi delle cartelle dicono
//! di quale server o file si tratta. Ogni versione è un file a sé:
//! `versions/<connessione>/<file>/<millisecondi>`.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use hmac::{Hmac, Mac};
use russh_sftp::client::SftpSession;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::AsyncReadExt;

use crate::disk;
use crate::files::{decode, saved, Saved};
use crate::put::{mark, refused, How, Putter, Src};
use crate::queue::{Control, Flow, Job};
use crate::ssh::{err, Conn, Hop, Res};
use crate::secrets::{self, Place};
use crate::store;

/// Oltre questa misura un file si sostituisce senza conservarlo.
pub const MAX: u64 = 10 * 1024 * 1024;

pub type Key = [u8; 32];

/// Limiti scelti nelle impostazioni. Il primo raggiunto elimina le versioni più vecchie.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Limits {
    pub on: bool,
    /// Versioni per ogni file.
    pub count: usize,
    pub days: u64,
    /// Per tutte insieme.
    pub bytes: u64,
}

impl Limits {
    fn of(v: &Value) -> Self {
        let n = |k: &str, d: u64, max: u64| v.get(k).and_then(Value::as_u64).filter(|n| *n > 0).unwrap_or(d).min(max);
        Limits {
            on: v.get("versions").and_then(Value::as_bool).unwrap_or(true),
            count: n("versionsCount", 20, 1000) as usize,
            days: n("versionsDays", 30, 3650),
            bytes: n("versionsMb", 200, 100_000) * 1024 * 1024,
        }
    }

    fn load(dir: &Path) -> Self {
        Self::of(&crate::backup::load(dir, "settings").ok().flatten().unwrap_or(Value::Null))
    }
}

/// Di quale connessione sono i file, e dove si tengono le versioni.
#[derive(Clone)]
pub struct Past {
    /// Cartella dei dati dell'app.
    pub dir: PathBuf,
    /// Sessione salvata; vuota per le connessioni rapide.
    pub id: String,
    /// Tutta la strada fino al server: dietro a due jump host diversi lo stesso indirizzo è un altro computer.
    pub address: String,
    pub key: Arc<dyn Fn() -> Res<Key> + Send + Sync>,
}

/// La strada fino al server, per [`Past::address`]. Anche dietro a due proxy lo stesso indirizzo può essere un altro computer.
pub fn address(hops: &[Hop]) -> String {
    let p = hops.first().map(|h| &h.session.proxy).filter(|p| !matches!(p.kind.as_str(), "" | "none"));
    let proxy = p.map(|p| if p.kind == "command" { p.command.clone() } else { format!("{}:{}:{}", p.kind, p.host, p.port) });
    proxy.into_iter().chain(hops.iter().map(|h| format!("{}@{}:{}", h.session.user, h.session.host, h.session.port))).collect::<Vec<_>>().join(" ")
}

#[derive(Serialize, Deserialize, Debug, Clone)]
struct Meta {
    path: String,
    why: String,
    size: u64,
    mode: Option<u32>,
    /// Impronta di ciò che ha preso il suo posto: dice se poi il file l'ha cambiato qualcun altro.
    after: String,
    /// Proprietario e gruppo, se il file è stato cambiato come amministratore: serve per ricrearlo.
    #[serde(default)]
    owner: Option<(u32, u32)>,
}

#[derive(Serialize, Debug)]
pub struct Version {
    pub at: u64,
    /// "editor", "external", "upload", "sync" oppure "restore": da dove è stata sostituita.
    pub why: String,
    pub size: u64,
}

#[derive(Serialize, Debug)]
pub struct Timeline {
    pub path: String,
    /// Com'è ora il file sul server, da ridare a `restore`; vuoto se non c'è più.
    pub now: String,
    /// Testo di adesso; assente se non si può mostrare.
    pub text: Option<String>,
    /// Dopo l'ultima modifica fatta da qui l'ha cambiato qualcun altro.
    pub touched: bool,
    /// Troppo grande perché se ne conservino le versioni.
    pub big: bool,
    pub versions: Vec<Version>,
}

fn root(dir: &Path) -> PathBuf {
    dir.join("versions")
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

pub(crate) fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn unhex(text: &str) -> Option<Vec<u8>> {
    if text.len() % 2 > 0 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    (0..text.len() / 2).map(|i| u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok()).collect()
}

/// La sua voce tra i segreti.
pub const ENTRY: &str = "versions-key";

static KEY: Mutex<Option<Key>> = Mutex::new(None);

/// Passando alla cassaforte la chiave letta dal portachiavi non deve restare in memoria.
pub fn drop_key() {
    *KEY.lock().unwrap() = None;
}

/// La chiave, creata la prima volta. Dal portachiavi si legge una volta sola per avvio; dalla
/// cassaforte ogni volta, perché da bloccata non deve restare in memoria.
pub fn key() -> Res<Key> {
    let mut known = KEY.lock().unwrap();
    let vault = secrets::all()?.state()?.place == Place::Vault;
    match *known {
        Some(_) if vault => *known = None,
        Some(k) => return Ok(k),
        None => {}
    }
    // Due copie dell'app non devono crearne due.
    let _guard = crate::backup::lock(&store::dir()?)?;
    let text = secrets::all()?.get_or(ENTRY, || hex(&rand::random::<Key>()))?;
    let k = unhex(&text).and_then(|b| Key::try_from(b).ok()).ok_or("La chiave delle versioni nel portachiavi non è valida")?;
    if !vault {
        *known = Some(k);
    }
    Ok(k)
}

/// Nome di cartella che non dice nulla a chi non ha la chiave.
fn secret_name(key: &Key, parts: &[&str]) -> String {
    let mut m = <Hmac<sha2::Sha256> as hmac::KeyInit>::new_from_slice(key).expect("ogni misura va bene");
    for p in parts {
        m.update(p.as_bytes());
        m.update(b"\0");
    }
    hex(&m.finalize().into_bytes()[..16])
}

pub(crate) fn seal(key: &Key, place: &str, data: &[u8]) -> Res<Vec<u8>> {
    let nonce: [u8; 12] = rand::random();
    let sealed = Aes256Gcm::new(&(*key).into()).encrypt(&Nonce::from(nonce), Payload { msg: data, aad: place.as_bytes() });
    Ok([&nonce[..], &sealed.map_err(|_| "Cifratura non riuscita")?].concat())
}

pub(crate) fn unseal(key: &Key, place: &str, data: &[u8]) -> Res<Vec<u8>> {
    let bad = "Questa versione è danneggiata, oppure la chiave nel portachiavi è cambiata";
    let (nonce, data) = data.split_at_checked(12).ok_or(bad)?;
    let nonce = <[u8; 12]>::try_from(nonce).map_err(err)?;
    Aes256Gcm::new(&(*key).into()).decrypt(&Nonce::from(nonce), Payload { msg: data, aad: place.as_bytes() }).map_err(|_| bad.into())
}

/// Versioni in una cartella, dalla più recente.
fn dates(folder: &Path) -> Vec<u64> {
    let mut all: Vec<u64> = std::fs::read_dir(folder).into_iter().flatten().flatten().filter_map(|e| e.file_name().to_str()?.parse().ok()).collect();
    all.sort_unstable_by(|a, b| b.cmp(a));
    all
}

/// Le versioni di una connessione, pronte da leggere e scrivere.
pub struct Open {
    dir: PathBuf,
    folder: PathBuf,
    address: String,
    key: Key,
    limits: Limits,
    /// Spazio occupato da tutte, contato la prima volta che serve.
    used: Mutex<Option<u64>>,
}

impl Past {
    fn open(&self) -> Res<Open> {
        let key = (self.key)()?;
        Ok(Open {
            folder: root(&self.dir).join(secret_name(&key, &["c", &self.id])),
            dir: self.dir.clone(),
            address: self.address.clone(),
            key,
            limits: Limits::load(&self.dir),
            used: Mutex::new(None),
        })
    }

    /// `None` se per questa connessione, o per tutte, non si conserva nulla.
    pub(crate) async fn wanted(&self) -> Res<Option<Open>> {
        let me = self.clone();
        // Il portachiavi può mostrare una finestra di sistema: fuori dal runtime.
        let open = move || {
            let off = || store::load(&me.dir.join("sessions.json")).is_ok_and(|all| all.iter().any(|s| s.id == me.id && s.versions == "off"));
            if !Limits::load(&me.dir).on || off() { Ok(None) } else { me.open().map(Some) }
        };
        tokio::task::spawn_blocking(open).await.map_err(err)?
    }

    async fn always(&self) -> Res<Open> {
        let me = self.clone();
        tokio::task::spawn_blocking(move || me.open()).await.map_err(err)?
    }
}

impl Open {
    fn of(&self, path: &str) -> PathBuf {
        self.folder.join(secret_name(&self.key, &["f", &self.address, path]))
    }

    /// Ogni contenuto è legato al suo posto: spostare i file non ne scambia le versioni.
    fn place(folder: &Path, at: u64, what: &str) -> String {
        format!("{}/{at}/{what}", folder.file_name().unwrap_or_default().to_string_lossy())
    }

    fn add(&self, meta: &Meta, data: &[u8]) -> Res<PathBuf> {
        let folder = self.of(&meta.path);
        let mut used = self.used.lock().unwrap();
        // Prima di creare la cartella: quelle vuote vengono tolte.
        let total = used.unwrap_or_else(|| trim(&self.dir, &self.limits));
        private_dir(&folder)?;
        // Sempre dopo l'ultima, anche se l'orologio è tornato indietro.
        let at = now().max(dates(&folder).first().map_or(0, |l| l + 1));
        let head = seal(&self.key, &Self::place(&folder, at, "m"), &serde_json::to_vec(meta).map_err(err)?)?;
        let body = seal(&self.key, &Self::place(&folder, at, "d"), data)?;
        let all = [&(head.len() as u32).to_le_bytes()[..], &head, &body].concat();
        let total = total + all.len() as u64;
        let file = folder.join(at.to_string());
        disk::write(&file, &all)?;
        for old in dates(&folder).into_iter().skip(self.limits.count) {
            let _ = std::fs::remove_file(folder.join(old.to_string()));
        }
        *used = Some(if total > self.limits.bytes { trim(&self.dir, &self.limits) } else { total });
        Ok(file)
    }

    fn head(&self, folder: &Path, at: u64) -> Res<(Meta, std::fs::File)> {
        let mut f = std::fs::File::open(folder.join(at.to_string())).map_err(err)?;
        let mut len = [0; 4];
        f.read_exact(&mut len).map_err(err)?;
        let mut head = vec![];
        (&mut f).take(u32::from_le_bytes(len) as u64).read_to_end(&mut head).map_err(err)?;
        let meta = unseal(&self.key, &Self::place(folder, at, "m"), &head)?;
        Ok((serde_json::from_slice(&meta).map_err(err)?, f))
    }

    fn read(&self, path: &str, at: u64) -> Res<(Meta, Vec<u8>)> {
        let folder = self.of(path);
        let (meta, mut f) = self.head(&folder, at)?;
        let mut data = vec![];
        f.read_to_end(&mut data).map_err(err)?;
        Ok((meta, unseal(&self.key, &Self::place(&folder, at, "d"), &data)?))
    }

    fn list(&self, path: &str) -> Vec<(u64, Meta)> {
        let folder = self.of(path);
        dates(&folder).into_iter().filter_map(|at| Some((at, self.head(&folder, at).ok()?.0))).collect()
    }

    /// Mette da parte il file che sta per essere sostituito. `None` se non c'è nulla da conservare.
    /// L'errore dice anche se riguarda solo questo file, o se nessuna versione si può conservare.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn keep(self: &Arc<Self>, sftp: &SftpSession, file: &str, size: Option<u64>, mode: Option<u32>, why: &str, src: &Src<'_>, job: &mut Job<'_>) -> Result<Option<PathBuf>, (bool, String)> {
        let one = |e: String| (true, e);
        if size.is_some_and(|s| s > MAX) {
            return Ok(None);
        }
        let old = sftp.open(file).await.map_err(|e| {
            job.refused |= refused(&e);
            one(err(e))
        })?;
        let old = job.peek(old, MAX + 1).await.map_err(one)?;
        let new = match src {
            Src::Bytes(b) => b[..b.len().min(MAX as usize + 1)].to_vec(),
            _ => head_of(src.open(job).await.map_err(one)?).await.map_err(one)?,
        };
        // Un file che avevamo lasciato a metà noi non è una versione di prima.
        if old.len() as u64 > MAX || old == new || job.half && new.starts_with(&old) {
            return Ok(None);
        }
        self.keep_bytes(real(sftp, file).await, old, mode, None, why, &new).await.map_err(|e| (false, e))
    }

    /// Come [`keep`](Self::keep), con il contenuto già letto. `path` è quello senza link.
    pub(crate) async fn keep_bytes(self: &Arc<Self>, path: String, old: Vec<u8>, mode: Option<u32>, owner: Option<(u32, u32)>, why: &str, new: &[u8]) -> Res<Option<PathBuf>> {
        if old == new {
            return Ok(None);
        }
        let meta = Meta { path, why: why.into(), size: old.len() as u64, mode: mode.map(|m| m & 0o777), after: mark(new), owner };
        // Un thread a parte: cifrare e scrivere non deve fermare gli altri file in viaggio.
        let me = self.clone();
        tokio::task::spawn_blocking(move || me.add(&meta, &old)).await.map_err(err).flatten().map(Some)
    }
}

pub(crate) fn private_dir(path: &Path) -> Res<()> {
    let mut b = std::fs::DirBuilder::new();
    b.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(path).map_err(err)
}

/// L'inizio di un file: un byte oltre il limite basta a sapere che lo supera.
async fn head_of(f: impl tokio::io::AsyncRead + Unpin) -> Res<Vec<u8>> {
    let mut data = vec![];
    f.take(MAX + 1).read_to_end(&mut data).await.map_err(err)?;
    Ok(data)
}

/// Il percorso senza link, così lo stesso file si ritrova da qualunque strada. Vale anche se non c'è più.
async fn real(sftp: &SftpSession, path: &str) -> String {
    let full = |p: String| async move { sftp.canonicalize(p).await.ok().map(|p| p.to_string_lossy().into_owned()) };
    let (dir, name) = path.rsplit_once('/').unwrap_or((".", path));
    match sftp.symlink_metadata(path).await {
        Ok(_) => full(path.into()).await,
        Err(_) => full(if dir.is_empty() { "/".into() } else { dir.into() }).await.map(|d| crate::files::join(&d, name)),
    }
    .unwrap_or_else(|| path.into())
}

/// Applica i limiti a tutte le versioni e dice quanto spazio occupano quelle rimaste.
fn trim(dir: &Path, limits: &Limits) -> u64 {
    let oldest = now().saturating_sub(limits.days * 86_400_000);
    let day = Duration::from_secs(86400);
    let mut all: Vec<(u64, u64, PathBuf)> = vec![];
    let dirs = |p: &Path| std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>();
    for folder in dirs(&root(dir)).iter().flat_map(|c| dirs(c)) {
        let mut here = vec![];
        for f in dirs(&folder) {
            let Ok(m) = f.metadata() else { continue };
            match f.file_name().and_then(|n| n.to_str()?.parse::<u64>().ok()) {
                Some(at) => here.push((at, m.len(), f)),
                // Una copia di lavoro rimasta da un'interruzione.
                None if m.modified().is_ok_and(|t| t.elapsed().is_ok_and(|e| e > day)) => drop(std::fs::remove_file(f)),
                None => {}
            }
        }
        here.sort_by_key(|f| std::cmp::Reverse(f.0));
        for f in here.split_off(here.len().min(limits.count)) {
            let _ = std::fs::remove_file(f.2);
        }
        all.extend(here);
    }
    all.sort_by_key(|f| std::cmp::Reverse(f.0));
    let (mut used, mut full) = (0, false);
    for (at, size, f) in all {
        // Finito lo spazio se ne vanno tutte le più vecchie, anche quelle piccole.
        full |= at < oldest || used + size > limits.bytes;
        if full {
            let _ = std::fs::remove_file(f);
        } else {
            used += size;
        }
    }
    // Riesce solo con quelle vuote.
    for c in dirs(&root(dir)) {
        for f in dirs(&c) {
            let _ = std::fs::remove_dir(f);
        }
        let _ = std::fs::remove_dir(c);
    }
    used
}

/// Applica i limiti attuali e dice quante versioni ci sono e quanto occupano.
pub fn usage(dir: &Path) -> Res<(usize, u64)> {
    // Una cartella che non si apre non vuol dire "nessuna versione".
    if let Err(e) = std::fs::read_dir(root(dir)) {
        if e.kind() != std::io::ErrorKind::NotFound {
            return Err(format!("La cartella delle versioni non si può leggere: {e}"));
        }
    }
    let used = trim(dir, &Limits::load(dir));
    let dirs = |p: PathBuf| std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path());
    Ok((dirs(root(dir)).flat_map(dirs).map(|f| dates(&f).len()).sum(), used))
}

/// Elimina tutte le versioni di tutti i server.
pub fn clear(dir: &Path) -> Res<()> {
    match std::fs::remove_dir_all(root(dir)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(err(e)),
        _ => Ok(()),
    }
}

/// Elimina le versioni di una connessione tolta dal catalogo.
pub fn forget(dir: &Path, id: &str, key: impl Fn() -> Res<Key>) -> Res<()> {
    // Senza versioni non serve nemmeno chiedere la chiave.
    if !id.is_empty() && root(dir).exists() {
        // Su Windows ciò che sta sotto una cartella che non si apre sembra soltanto assente.
        std::fs::read_dir(root(dir)).map_err(err)?;
        // Se non riesce si dice: chi chiama ci riprova.
        return match std::fs::remove_dir_all(root(dir).join(secret_name(&key()?, &["c", id]))) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(err(e)),
            _ => Ok(()),
        };
    }
    Ok(())
}

// ---- comandi ----

/// Impronta con cui riconoscere il file. Di uno troppo grande si legge solo l'inizio: contano anche dimensione e data.
fn token(data: &[u8], size: Option<u64>, mtime: Option<u32>) -> String {
    let m = mark(data);
    if data.len() as u64 > MAX { format!("{m}:{}:{}", size.unwrap_or(0), mtime.unwrap_or(0)) } else { m }
}

fn past(conn: &Conn) -> Res<&Past> {
    conn.past.get().ok_or_else(|| "Versioni precedenti non disponibili".into())
}

/// `admin`: legge il file come amministratore.
pub async fn timeline(conn: &Conn, path: &str, admin: bool) -> Res<Timeline> {
    if admin {
        let (path, data) = crate::admin::content(conn, path).await?;
        let (now, text) = data.map_or((String::new(), None), |d| (mark(&d), decode(&d).map(|t| t.0)));
        return listed(conn, path, now, text, false).await;
    }
    let sftp = conn.sftp().await?;
    let goal = Putter::new(conn).await?.look_one(path, true).await?;
    let (mut now, mut text, mut big) = (String::new(), None, false);
    if let Some(m) = &goal.old {
        let data = head_of(sftp.open(path).await.map_err(err)?).await?;
        now = token(&data, m.size, m.mtime);
        big = data.len() as u64 > MAX;
        text = if big { None } else { decode(&data).map(|t| t.0) };
    }
    listed(conn, real(sftp, path).await, now, text, big).await
}

async fn listed(conn: &Conn, path: String, now: String, text: Option<String>, big: bool) -> Res<Timeline> {
    let open = past(conn)?.always().await?;
    let all = tokio::task::block_in_place(|| open.list(&path));
    let touched = all.first().is_some_and(|(_, m)| Some(m.after.as_str()) != now.split(':').next());
    let versions = all.into_iter().map(|(at, m)| Version { at, why: m.why, size: m.size }).collect();
    Ok(Timeline { path, now, text, touched, big, versions })
}

/// Il testo di una versione; `None` se non si può mostrare. `path` è quello dato da `timeline`.
pub async fn text(conn: &Conn, path: &str, at: u64) -> Res<Option<String>> {
    let open = past(conn)?.always().await?;
    let (_, data) = tokio::task::block_in_place(|| open.read(path, at))?;
    Ok(decode(&data).map(|t| t.0))
}

/// Rimette una versione, solo se sul server c'è ancora ciò che si è visto (`now`).
/// Anche ciò che c'era prima del ripristino diventa una versione.
pub async fn restore(conn: &Conn, path: &str, at: u64, now: &str, direct: bool, admin: bool) -> Res<Saved> {
    let open = past(conn)?.always().await?;
    let (meta, data) = tokio::task::block_in_place(|| open.read(path, at))?;
    if admin {
        return Ok(saved(crate::admin::write(conn, path, &data, now, meta.mode, meta.owner, "restore").await?, &data));
    }
    let to = Putter::new(conn).await?;
    let goal = to.look_one(path, true).await?;
    let (base, seen) = now.split_once(':').map_or((now, None), |(b, s)| (b, Some(s)));
    let is = goal.old.as_ref().map(|m| format!("{}:{}", m.size.unwrap_or(0), m.mtime.unwrap_or(0)));
    if seen.is_some() && seen != is.as_deref() {
        return Ok(Saved::plain("changed"));
    }
    let how = How { mode: meta.mode, keep: true, base: Some(base), direct, why: "restore", ..Default::default() };
    let (go, ctl, quiet) = (std::sync::atomic::AtomicBool::new(false), Control::default(), |_| {});
    Ok(saved(to.put(&goal, &Src::Bytes(&data), &how, &mut Job::new(&Flow::new(&go, &ctl, &quiet))).await?, &data))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn past(dir: &Path, id: &str) -> Past {
        Past { dir: dir.into(), id: id.into(), address: "anna@web:22".into(), key: Arc::new(|| Ok([7; 32])) }
    }

    fn meta(path: &str) -> Meta {
        Meta { path: path.into(), why: "editor".into(), size: 1, mode: Some(0o640), after: "x".into(), owner: None }
    }

    fn settings(dir: &Path, text: &str) {
        std::fs::write(dir.join("settings.json"), text).unwrap();
    }

    /// Tutti i file sotto `dir`, con il contenuto.
    fn files(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path())
            .flat_map(|p| if p.is_dir() { files(&p) } else { vec![(p.clone(), std::fs::read(&p).unwrap())] }).collect()
    }

    #[test]
    fn una_cartella_che_non_si_apre_non_e_vuota() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(usage(d.path()).unwrap(), (0, 0));
        std::fs::write(root(d.path()), "").unwrap();
        assert!(usage(d.path()).is_err() && forget(d.path(), "a", || Ok([1; 32])).is_err());
    }

    #[test]
    fn cifrate_e_private() {
        let d = tempfile::tempdir().unwrap();
        let o = past(d.path(), "1").open().unwrap();
        let f = o.add(&meta("/etc/segreto.conf"), b"password=pippo").unwrap();
        let all = files(d.path());
        assert_eq!(all.len(), 1);
        for word in ["pippo", "segreto", "anna", "editor"] {
            assert!(!String::from_utf8_lossy(&all[0].1).contains(word) && !f.to_string_lossy().contains(word), "{word}");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| p.metadata().unwrap().permissions().mode() & 0o777;
            assert_eq!((mode(&f), mode(f.parent().unwrap()), mode(&root(d.path()))), (0o600, 0o700, 0o700));
        }
        let at = o.list("/etc/segreto.conf")[0].0;
        assert_eq!(o.read("/etc/segreto.conf", at).unwrap().1, b"password=pippo");
        // Altra chiave, altro indirizzo o altra connessione: non si vede nulla.
        assert!(Open { key: [8; 32], ..past(d.path(), "1").open().unwrap() }.head(f.parent().unwrap(), at).is_err());
        assert!(past(d.path(), "2").open().unwrap().list("/etc/segreto.conf").is_empty());
        assert!(Past { address: "anna@altro:22".into(), ..past(d.path(), "1") }.open().unwrap().list("/etc/segreto.conf").is_empty());
        // Manomessa.
        let mut bytes = all[0].1.clone();
        *bytes.last_mut().unwrap() ^= 1;
        std::fs::write(&f, bytes).unwrap();
        assert!(o.read("/etc/segreto.conf", at).is_err());
    }

    #[test]
    fn limiti_di_numero_eta_e_spazio() {
        let d = tempfile::tempdir().unwrap();
        settings(d.path(), r#"{"versionsCount":3,"versionsDays":10,"versionsMb":1}"#);
        let o = past(d.path(), "1").open().unwrap();
        for i in 0..5u8 {
            o.add(&meta("/a"), &[i]).unwrap();
        }
        let left: Vec<u8> = o.list("/a").iter().map(|(at, _)| o.read("/a", *at).unwrap().1[0]).collect();
        assert_eq!(left, [4, 3, 2]);
        // Spazio: restano le più recenti, di qualunque file. Quelle nate insieme hanno orari messi in fila, un po' avanti.
        std::thread::sleep(Duration::from_millis(20));
        for _ in 0..3 {
            o.add(&meta("/b"), &vec![0; 400 * 1024]).unwrap();
        }
        assert_eq!((o.list("/a").len(), o.list("/b").len()), (0, 2));
        assert!(usage(d.path()).unwrap().1 <= 1024 * 1024);
        // Età.
        let old = now() - 11 * 86_400_000;
        let folder = o.of("/b");
        std::fs::rename(folder.join(dates(&folder)[1].to_string()), folder.join(old.to_string())).unwrap();
        assert_eq!(usage(d.path()).unwrap().0, 1);
        settings(d.path(), r#"{"versionsCount":1}"#);
        o.add(&meta("/c"), b"1").unwrap();
        o.add(&meta("/c"), b"2").unwrap();
        assert_eq!(usage(d.path()).unwrap().0, 2);
        clear(d.path()).unwrap();
        clear(d.path()).unwrap();
        assert_eq!((usage(d.path()).unwrap(), root(d.path()).exists()), ((0, 0), false));
    }

    #[test]
    fn la_strada_distingue_i_server() {
        let hop = |kind: &str, host: &str| {
            let proxy = crate::proxy::Proxy { kind: kind.into(), host: host.into(), port: 1080, command: format!("nc {host}"), ..Default::default() };
            [Hop { session: store::Session { host: "10.0.0.5".into(), port: 22, user: "anna".into(), proxy, ..Default::default() }, secret: None }]
        };
        assert_eq!(address(&hop("", "")), "anna@10.0.0.5:22");
        assert_eq!(address(&hop("none", "a")), "anna@10.0.0.5:22");
        for kind in ["socks5", "http", "command"] {
            assert_ne!(address(&hop(kind, "a")), address(&hop(kind, "b")));
            assert_ne!(address(&hop(kind, "a")), address(&hop("", "")));
        }
    }

    #[test]
    fn dimentica_una_connessione() {
        let d = tempfile::tempdir().unwrap();
        forget(d.path(), "1", || panic!("chiave non necessaria")).unwrap();
        for id in ["1", "2", ""] {
            past(d.path(), id).open().unwrap().add(&meta("/a"), b"x").unwrap();
        }
        forget(d.path(), "1", || Ok([7; 32])).unwrap();
        forget(d.path(), "", || Ok([7; 32])).unwrap();
        let n = |id: &str| past(d.path(), id).open().unwrap().list("/a").len();
        assert_eq!((n("1"), n("2"), n("")), (0, 1, 1));
    }

    #[tokio::test]
    async fn spente_per_tutte_o_per_una() {
        let d = tempfile::tempdir().unwrap();
        let on = |id: &str| { let p = past(d.path(), id); async move { p.wanted().await.unwrap().is_some() } };
        assert!(on("1").await);
        std::fs::write(d.path().join("sessions.json"), r#"[{"id":"1","versions":"off"},{"id":"2"}]"#).unwrap();
        assert!(!on("1").await && on("2").await && on("").await);
        settings(d.path(), r#"{"versions":false}"#);
        assert!(!on("2").await);
    }
}
