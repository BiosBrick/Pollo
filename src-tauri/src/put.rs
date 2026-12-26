//! Scrivere un file sul server senza mai perdere quello che c'era.
//!
//! Il contenuto nuovo arriva prima per intero in una copia di lavoro, poi prende il
//! posto del vecchio in uno di questi modi:
//! - scambio: la copia viene rinominata sopra il file, in un colpo solo;
//! - travaso: il server copia il contenuto dentro il file, che resta lo stesso. Serve
//!   quando con lo scambio cambierebbe proprietario, e negli editor: un file montato in un
//!   container, un collegamento fisico o una ACL non sopravvivono a uno scambio.
//!
//! Se non è possibile nessuno dei due resta la scrittura diretta, solo con il consenso.
//!
//! Anche un file nuovo nasce in una copia di lavoro: con il suo nome c'è solo intero. Se la
//! linea cade la copia resta sul server, e chi riprova continua da lì dopo averla controllata.

use std::collections::HashMap;
use std::future::Future;
use std::io::SeekFrom;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::Poll;
use std::time::Duration;

use russh_sftp::client::error::Error;
use russh_sftp::client::fs::File;
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::{FileAttributes, OpenFlags, StatusCode};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::sync::Semaphore;

use crate::disk::{facts, numbered};
use crate::files::join;
use crate::past::Open;
use crate::queue::{alive, facts_there, Job, CHANGED};
use crate::server::quote;
use crate::ssh::{err, Conn, Res};

const NEW: OpenFlags = OpenFlags::WRITE.union(OpenFlags::CREATE).union(OpenFlags::EXCLUDE);
/// Prefisso delle copie di lavoro: il punto iniziale le tiene fuori da `*` e dai servizi che leggono una cartella intera.
pub const DRAFT: &str = ".shellhen-";

pub enum Src<'a> {
    File(PathBuf),
    Bytes(&'a [u8]),
    /// Di un altro server: passa da qui senza essere salvato.
    There(&'a Conn, &'a str),
}

pub(crate) trait Source: AsyncRead + tokio::io::AsyncSeek + Send + Unpin {}
impl<T: AsyncRead + tokio::io::AsyncSeek + Send + Unpin> Source for T {}

// "Server di partenza" sta davanti agli errori di chi si legge: gli altri sono di chi riceve.
impl Src<'_> {
    /// Dimensione, data e permessi di adesso.
    pub(crate) async fn facts(&self) -> Res<(u64, Option<u32>, Option<u32>)> {
        Ok(match self {
            Src::File(p) => facts(&std::fs::metadata(p).map_err(err)?),
            Src::Bytes(b) => (b.len() as u64, None, None),
            Src::There(c, p) => facts_there(&c.sftp().await?.metadata(*p).await.map_err(|e| format!("Server di partenza: {e}"))?),
        })
    }

    pub(crate) async fn open(&self, job: &mut Job<'_>) -> Res<Box<dyn Source + '_>> {
        Ok(match self {
            Src::File(p) => Box::new(tokio::fs::File::open(p).await.map_err(err)?),
            Src::Bytes(b) => Box::new(std::io::Cursor::new(*b)),
            Src::There(c, p) => Box::new(c.sftp().await?.open(*p).await.map_err(|e| {
                job.refused |= refused(&e);
                format!("Server di partenza: {e}")
            })?),
        })
    }

    /// Impronta dei primi `n` byte; un server la calcola da sé, se può.
    async fn head(&self, n: u64, job: &mut Job<'_>) -> Res<String> {
        if let Src::There(c, p) = self {
            if let Some(h) = head_there(c, p, n).await {
                return Ok(h);
            }
        }
        head(self.open(job).await?, n, job).await
    }
}

/// Copia di lavoro rimasta sul server quando è caduta la linea.
pub(crate) struct Part {
    path: String,
    how: Swap,
    /// Destinata al travaso.
    pour: bool,
    /// Stava per prendere questo nome: se la copia non c'è più, l'ha preso.
    landing: Option<String>,
}

impl Part {
    /// `None`: il server ha detto di no, quindi quel nome non l'ha preso.
    pub fn landing(&mut self, to: Option<&str>) {
        self.landing = to.map(Into::into);
    }
}

/// File nuovo scritto subito con il suo nome, e rimasto a metà.
pub(crate) struct Made {
    path: String,
    /// Senza la risposta del server può essere di un altro, che lo ha creato prima: vale solo se è vuoto.
    sure: bool,
}

/// Sotto questa dimensione si fa prima a ricominciare.
pub(crate) const WORTH: u64 = 1 << 20;

/// Un file da scrivere, com'era quando lo si è guardato.
pub struct Goal {
    pub path: String,
    /// Dove porta `path` se è un link.
    real: String,
    pub old: Option<FileAttributes>,
}

impl Goal {
    /// Porta a questo percorso?
    pub(crate) fn is(&self, path: &str) -> bool {
        self.path == path || self.real == path
    }

    /// Dove creare il file, e da quale "nome (1)" partire. Accanto a un link, non a ciò a cui porta.
    fn fresh(&self, how: &How<'_>) -> (&str, u32) {
        if how.both && self.old.is_some() { (&self.path, 1) } else { (&self.real, 0) }
    }
}

#[derive(Default)]
pub struct How<'a> {
    pub mtime: Option<u32>,
    /// Non c'era quando la persona ha deciso: se ora c'è, non si tocca.
    pub fresh: bool,
    /// Se il nome è già preso ne usa un altro: "nome (1)".
    pub both: bool,
    /// Permessi di un file nuovo; senza, decide il server.
    pub mode: Option<u32>,
    /// Il file deve restare lo stesso, non uno nuovo con lo stesso nome.
    pub keep: bool,
    /// Impronta del contenuto che ci si aspetta di sostituire.
    pub base: Option<&'a str>,
    /// Dimensione e data che aveva nel confronto: se sono altre, non si tocca.
    pub was: Option<(u64, u64)>,
    /// Consenso a scrivere sopra senza protezione.
    pub direct: bool,
    /// Da dove arriva la modifica: resta scritto accanto alla versione precedente.
    pub why: &'a str,
}

#[derive(Debug, PartialEq)]
pub enum Done {
    Saved,
    /// Doveva essere nuovo, ma il nome è già preso.
    Exists,
    /// Non è più il contenuto atteso: ecco quello attuale, se il file c'è ancora.
    Changed(Option<Vec<u8>>),
    /// Si può solo scrivere sopra: serve il consenso. Non è stato toccato nulla.
    Direct,
}

pub fn mark(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect()
}

/// Impronta dei primi `n` byte.
pub(crate) async fn head(r: impl AsyncRead + Unpin, n: u64, job: &Job<'_>) -> Res<String> {
    let (mut r, mut hash, mut buf) = (r.take(n), Sha256::new(), vec![0; 256 * 1024]);
    loop {
        job.check().await?;
        match r.read(&mut buf).await.map_err(err)? {
            0 => return Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect()),
            n => hash.update(&buf[..n]),
        }
    }
}

const HEAD: &str = r#"if command -v sha256sum >/dev/null 2>&1; then s=sha256sum
elif command -v shasum >/dev/null 2>&1; then s='shasum -a 256'
else s='sha256 -q'; fi
echo "@$(head -c "$n" <"$f" 2>/dev/null | $s 2>/dev/null)""#;

/// Come [`head`], calcolata dal server senza trasferire nulla. `None` se non sa farlo.
pub(crate) async fn head_there(conn: &Conn, path: &str, n: u64) -> Option<String> {
    if path.contains(['\n', '\u{fffd}']) || !conn.has_shell().await {
        return None;
    }
    let script = format!("f={} n={n}\n{HEAD}", quote(path));
    let (out, _) = conn.script(&script, 60 + n / 20_000_000).await.ok()?;
    let mark = out.lines().rev().find_map(|l| l.trim().strip_prefix('@'))?.split_whitespace().next()?;
    (mark.len() == 64).then(|| mark.to_lowercase())
}

/// Un server che non apre altri file, per esempio perché ne ha già troppi, lo dice così.
pub(crate) fn refused(e: &Error) -> bool {
    code(e) == Some(StatusCode::Failure)
}

fn code(e: &Error) -> Option<StatusCode> {
    match e {
        Error::Status(s) => Some(s.status_code),
        _ => None,
    }
}

/// Aspetta più richieste insieme: su una linea lenta costano quanto una.
pub(crate) async fn all<F: Future>(futures: Vec<F>) -> Vec<F::Output> {
    let mut futures: Vec<_> = futures.into_iter().map(Box::pin).collect();
    let mut out: Vec<Option<F::Output>> = futures.iter().map(|_| None).collect();
    std::future::poll_fn(|cx| {
        for (f, o) in futures.iter_mut().zip(&mut out).filter(|(_, o)| o.is_none()) {
            if let Poll::Ready(v) = f.as_mut().poll(cx) {
                *o = Some(v);
            }
        }
        if out.iter().all(Option::is_some) { Poll::Ready(()) } else { Poll::Pending }
    })
    .await;
    out.into_iter().flatten().collect()
}

fn dir(path: &str) -> &str {
    match path.rfind('/') {
        Some(0) => "/",
        Some(i) => &path[..i],
        None => ".",
    }
}

fn owner(a: &FileAttributes) -> (Option<u32>, Option<u32>) {
    (a.uid, a.gid)
}

/// Dimensione e data, per accorgersi che un file è cambiato.
pub(crate) fn seen(a: &FileAttributes) -> (u64, u64) {
    (a.len(), a.mtime.unwrap_or(0).into())
}

fn times(t: u32) -> FileAttributes {
    FileAttributes { atime: Some(t), mtime: Some(t), ..Default::default() }
}

pub(crate) const UNKEPT: &str = "Versioni precedenti non conservate: ";

pub(crate) const SAME: &str = "Il file sul server è rimasto com'era";

pub(crate) const LOST: &str = "Il collegamento è caduto alla fine: sul server c'è il file di prima oppure quello nuovo, intero in ogni caso";

const PARTIAL: &str = "Il file sul server può essere incompleto: caricalo di nuovo";

pub(crate) const BROKEN: &str = "Spazio esaurito sul server. Il contenuto di prima è in ";

/// Una cartella nuova e solo nostra dove lavorare. Chi può scrivere nella cartella attorno può
/// sostituire ciò che contiene con un link: da qui dentro si usano nomi relativi, che non può toccare.
/// - `mine`: la cartella `$1` la cambia solo chi esegue lo script;
/// - `room`: crea `$2` dentro `$1` e ci entra, controllando che sia davvero quella;
/// - `hold`: dà al file `$1` un secondo nome qui dentro e lo mette in `f`. È lo stesso file, con
///   proprietario, permessi e contesto SELinux. Dove non si può, root scrive solo se nessun altro può sostituirlo.
pub(crate) const ROOM: &str = r#"mine() { [ -O "$1" ] && case $(ls -ld "$1") in d????-??-*) ;; *) false;; esac; }
room() { cd -P "$1/" && q=$(pwd -P) && mkdir -m 700 "./$2" && cd -P "./$2" && w=$(pwd -P) && [ "$w" = "${q%/}/$2" ] && mine .; }
hold() { f=l
if ln -P part l; then rm -f l; ln -P "$1" l; else ln "$1" l; fi && [ ! -L l ] && [ -f l ] && return
rm -f l; f=$1; [ ! -L "$f" ] && [ -f "$f" ] && { [ ! -O / ] || mine "${f%/*}/."; }; }
"#;

/// Versa `part` in `$f`, da dentro la cartella di `room`. Prima mette da parte il vecchio
/// contenuto, per rimetterlo a posto se lo spazio finisce.
/// Misure solo con `-eq`: se `wc` non risponde, `$((…))` vuoto chiude dash senza ripulire.
pub(crate) const SPILL: &str = r#"[ -r "$f" ] && [ -w "$f" ] && (: >>"$f") || end @no
cat "$f" >part.old || end @spazio
[ -z "$s" ] || [ "$(wc -c <part.old)" -eq "$s" ] || end @cambiato
if cat part >"$f"; then after; end @fatto
elif cat part.old >"$f"; then after; end @spazio
else rm -f l; echo @rotto; echo "$w"; fi"#;

/// Versa la copia `$n` nel file `$f`. Va avanti anche se la linea cade. Risponde `@no` senza
/// aver toccato il file, per esempio se la shell vede cartelle diverse da SFTP o manca un comando.
const POUR: &str = r#"trap '' HUP INT TERM PIPE; umask 077; exec 2>/dev/null
for c in cat ls mkdir mv rm rmdir wc; do command -v $c >/dev/null || { echo @no; exit; }; done
case $n in /*) ;; *) n=$PWD/$n;; esac; case $f in /*) ;; *) f=$PWD/$f;; esac
x=${n##*/}; d=${n%/*}; t=$f; [ "${f%/*}" != "$d" ] || t=../${f##*/}
[ -f "$n" ] && [ -f "$f" ] && room "$d" "$x.d" || { cd /; rmdir "$n.d"; echo @no; exit; }
end() { rm -f l part part.old; cd ..; rmdir "$x.d"; echo "$1"; exit; }
after() { :; }
mv "../$x" part </dev/null && [ ! -L part ] && [ -f part ] && [ -O part ] && hold "$t" || end @no
"#;

pub struct Putter<'a> {
    conn: &'a Conn,
    sftp: &'a SftpSession,
    /// Per cartella e proprietario.
    swaps: Mutex<HashMap<Key, Swap>>,
    /// Il primo file di una cartella scopre come fare; gli altri lo aspettano.
    first: tokio::sync::Mutex<()>,
    /// Ogni comando occupa una sessione, e i server ne concedono poche.
    shells: Semaphore,
    /// Il server non rinomina: un file nuovo si può solo scrivere con il suo nome.
    fixed: AtomicBool,
    /// Dove tenere ciò che si sostituisce. Si apre alla prima sostituzione: chi scarica non deve vedere il portachiavi.
    past: tokio::sync::OnceCell<Option<Arc<Open>>>,
    /// Le versioni non si possono conservare: detto una volta, non si riprova a ogni file.
    unkept: AtomicBool,
    /// Di un file solo non si è potuta conservare: gli avvisi non si ripetono per ogni altro.
    told: AtomicBool,
}

type Key = (String, Option<u32>, Option<u32>);

#[derive(Clone, Copy, PartialEq)]
enum Swap {
    No,
    /// I file nuovi nascono già del proprietario giusto.
    Same,
    /// Il proprietario va impostato ogni volta (root).
    Own,
}

impl<'a> Putter<'a> {
    pub async fn new(conn: &'a Conn) -> Res<Putter<'a>> {
        Ok(Putter { conn, sftp: conn.sftp().await?, swaps: Default::default(), first: Default::default(), shells: Semaphore::new(2), fixed: AtomicBool::new(false), past: Default::default(), unkept: AtomicBool::new(false), told: AtomicBool::new(false) })
    }

    fn known(&self, key: &Key) -> Option<Swap> {
        self.swaps.lock().unwrap().get(key).copied()
    }

    fn learn(&self, key: &Key, how: Swap) {
        self.swaps.lock().unwrap().insert(key.clone(), how);
    }

    /// Guarda cosa c'è in ogni destinazione, senza cambiare nulla.
    pub async fn look(&self, paths: &[String], follow: bool) -> Vec<Res<Goal>> {
        let mut out = vec![];
        for some in paths.chunks(64) {
            out.extend(all(some.iter().map(|p| self.look_one(p, follow)).collect()).await);
        }
        out
    }

    pub async fn look_one(&self, path: &str, follow: bool) -> Res<Goal> {
        let fail = |e: Error| format!("{path}: {e}");
        let stat = |p: String| async move {
            match self.sftp.symlink_metadata(p).await {
                Ok(m) => Ok(Some(m)),
                Err(e) if code(&e) == Some(StatusCode::NoSuchFile) => Ok(None),
                Err(e) => Err(e),
            }
        };
        let mut real = path.to_string();
        let mut old = stat(real.clone()).await.map_err(fail)?;
        if old.as_ref().is_some_and(|m| m.is_symlink()) {
            if !follow {
                return Err(format!("{path} è un link simbolico"));
            }
            real = self.sftp.canonicalize(path).await.map_err(fail)?.to_string_lossy().into_owned();
            old = stat(real.clone()).await.map_err(fail)?;
        }
        if old.as_ref().is_some_and(|m| m.permissions.is_some() && !m.is_regular()) {
            return Err(format!("{path} non è un file normale"));
        }
        Ok(Goal { path: path.into(), real, old })
    }

    /// Le destinazioni che si potranno solo scrivere direttamente, da sapere prima di iniziare.
    pub async fn unsafe_ones<'g>(&self, goals: impl Iterator<Item = &'g Goal>) -> Res<Vec<&'g Goal>> {
        let mut out = vec![];
        for g in goals {
            let Some(old) = &g.old else { continue };
            // Con una shell c'è sempre il travaso.
            if self.at_once() || self.conn.has_shell().await {
                break;
            }
            let key = (dir(&g.real).to_string(), old.uid, old.gid);
            let known = self.known(&key);
            let how = if let Some(how) = known { how } else {
                let mut how = Swap::No;
                if self.conn.has_rename().await? {
                    if let Some((path, file, h)) = self.draft(dir(&g.real), Some(old), None, Some(0)).await.map_err(err)? {
                        drop(file);
                        self.remove(&path).await;
                        how = h;
                    }
                }
                self.learn(&key, how);
                how
            };
            if how == Swap::No {
                out.push(g);
            }
        }
        Ok(out)
    }

    /// Copia di lavoro in `dir`, del proprietario di `like`. `None` se lì non si può.
    /// `mode`: permessi con cui nasce; di solito la legge solo chi l'ha creata.
    async fn draft(&self, dir: &str, like: Option<&FileAttributes>, mode: Option<FileAttributes>, size: Option<u64>) -> Result<Option<(String, File, Swap)>, Error> {
        let path = join(dir, &format!("{DRAFT}{}.part", uuid::Uuid::new_v4().simple()));
        let mut mode = mode.unwrap_or(FileAttributes { permissions: Some(0o600), ..Default::default() });
        // A un server SFTP non si dice: qualcuno riempirebbe subito il file di zeri.
        mode.size = size.filter(|_| self.conn.place.is_some());
        let file = match self.sftp.open_with_flags_and_attributes(path.as_str(), NEW, mode).await {
            Ok(f) => f,
            Err(e) if code(&e) == Some(StatusCode::PermissionDenied) => return Ok(None),
            Err(e) => {
                if code(&e).is_none() {
                    self.remove(&path).await;
                }
                return Err(e);
            }
        };
        let Some(old) = like.filter(|a| a.uid.is_some() && a.gid.is_some()) else { return Ok(Some((path, file, Swap::Same))) };
        let same = async {
            if owner(&file.metadata().await?) == owner(old) {
                return Ok(Swap::Same);
            }
            let ids = FileAttributes { uid: old.uid, gid: old.gid, ..Default::default() };
            match file.set_metadata(ids).await {
                Ok(()) if owner(&file.metadata().await?) == owner(old) => Ok::<_, Error>(Swap::Own),
                Ok(()) => Ok(Swap::No),
                Err(e) if code(&e).is_some() => Ok(Swap::No),
                Err(e) => Err(e),
            }
        }
        .await;
        match same {
            Ok(h) if h != Swap::No => Ok(Some((path, file, h))),
            other => {
                drop(file);
                self.remove(&path).await;
                other.map(|_| None)
            }
        }
    }

    /// Toglie una copia di lavoro nostra. Se la linea è caduta non si può.
    async fn remove(&self, path: &str) -> bool {
        let r = tokio::time::timeout(Duration::from_secs(5), self.sftp.remove_file(path)).await;
        matches!(r, Ok(Ok(()) | Err(Error::Status(_))))
    }

    /// Toglie la copia di lavoro di `job`; se non si può, resta segnata per riprenderla.
    pub(crate) async fn discard(&self, part: &mut Option<Part>) {
        if let Some(p) = part.take() {
            // Forse ha preso il suo nome: togliendola ora, poi non si saprebbe più.
            if p.landing.is_some() || !self.remove(&p.path).await {
                *part = Some(p);
            }
        }
    }

    /// Come [`discard`](Self::discard), ma se è caduta la linea del server di partenza la copia servirà.
    async fn give_up(&self, job: &mut Job<'_>) {
        if !job.cut {
            self.discard(&mut job.part).await;
        }
    }

    /// La copia rimasta da prima, se il suo inizio è uguale a quello di `src`, altrimenti una
    /// nuova. Dice anche da dove continuare.
    async fn work(&self, dir: &str, like: Option<&FileAttributes>, mode: Option<FileAttributes>, pour: bool, src: &Src<'_>, job: &mut Job<'_>) -> Res<Option<(String, File, Swap, u64)>> {
        if let Some((path, how)) = job.part.as_ref().map(|p| (p.path.clone(), p.how)) {
            if let Some((f, n)) = self.again(&path, src, job).await? {
                return Ok(Some((path, f, how, n)));
            }
            self.discard(&mut job.part).await;
        }
        let size = if self.conn.place.is_some() { Some(src.facts().await?.0) } else { None };
        let made = self.draft(dir, like, mode, size).await.map_err(|e| {
            job.refused |= refused(&e);
            err(e)
        })?;
        Ok(made.map(|(path, f, how)| {
            job.part = Some(Part { path: path.clone(), how, pour, landing: None });
            (path, f, how, 0)
        }))
    }

    async fn again(&self, path: &str, src: &Src<'_>, job: &mut Job<'_>) -> Res<Option<(File, u64)>> {
        if matches!(src, Src::Bytes(_)) || self.conn.place.as_ref().is_some_and(|c| !c.resume) {
            return Ok(None);
        }
        let mut there = None;
        loop {
            let now = match self.sftp.symlink_metadata(path).await {
                Ok(m) if m.is_regular() => m.len(),
                Ok(_) | Err(Error::Status(_)) => return Ok(None),
                Err(e) => return Err(err(e)),
            };
            // Senza SFTP si continua dalla fine del file, e dopo una caduta il comando di prima può essere ancora al lavoro.
            if !self.conn.by_shell() || there.replace(now) == Some(now) {
                there = Some(now);
                break;
            }
            job.check().await?;
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        let n = there.unwrap_or(0).min(src.facts().await?.0);
        if n < WORTH {
            return Ok(None);
        }
        let ours = src.head(n, job).await?;
        let shell = { let _turn = self.shells.acquire().await; head_there(self.conn, path, n).await };
        // Senza una shell si rilegge: di solito scaricare è più veloce che ricaricare.
        let theirs = match shell {
            Some(h) => h,
            None => match self.reopen(path, OpenFlags::READ, job).await? {
                Some(f) => head(f, n, job).await?,
                None => return Ok(None),
            },
        };
        if ours != theirs {
            return Ok(None);
        }
        let Some(mut f) = self.reopen(path, OpenFlags::WRITE, job).await? else { return Ok(None) };
        f.seek(SeekFrom::Start(n)).await.map_err(err)?;
        Ok(Some((f, n)))
    }

    /// `None` se il server non vuole: la copia può avere già i permessi definitivi, di sola lettura.
    async fn reopen(&self, path: &str, flags: OpenFlags, job: &mut Job<'_>) -> Res<Option<File>> {
        match self.sftp.open_with_flags(path, flags).await {
            Ok(f) => Ok(Some(f)),
            // Forse ne ha solo troppi aperti: la copia servirà quando toccherà di nuovo a lei.
            Err(e) if refused(&e) && !job.alone => {
                job.refused = true;
                Err(err(e))
            }
            Err(e) if code(&e).is_some() => Ok(None),
            Err(e) => Err(err(e)),
        }
    }

    /// La linea era caduta proprio mentre la copia prendeva il suo nome: ce l'aveva fatta?
    async fn landed(&self, src: &Src<'_>, job: &mut Job<'_>) -> Res<bool> {
        let Some(Part { path, landing: Some(to), .. }) = &job.part else { return Ok(false) };
        match self.sftp.symlink_metadata(path.as_str()).await {
            Err(Error::Status(s)) if s.status_code == StatusCode::NoSuchFile => {}
            Ok(_) | Err(Error::Status(_)) => {
                job.landing(None);
                return Ok(false);
            }
            Err(e) => return Err(err(e)),
        }
        let len = src.facts().await?.0;
        let there = match self.sftp.symlink_metadata(to.as_str()).await {
            Ok(m) => m.len() == len,
            Err(Error::Status(_)) => false,
            Err(e) => return Err(err(e)),
        };
        job.part = None;
        if there {
            job.count(len);
        }
        Ok(there)
    }

    pub(crate) async fn put(&self, g: &Goal, src: &Src<'_>, how: &How<'_>, job: &mut Job<'_>) -> Res<Done> {
        if self.landed(src, job).await? {
            return Ok(Done::Saved);
        }
        if let Some(done) = self.made(src, how, job).await? {
            return Ok(done);
        }
        if how.fresh && g.old.is_some() {
            return Ok(Done::Exists);
        }
        self.write(g, src, how, job).await
    }

    /// Data e permessi: un rifiuto non conta, una linea caduta sì, perché il file sarebbe da finire.
    async fn set(&self, path: &str, a: FileAttributes) -> Res<()> {
        self.sftp.set_metadata(path, a).await.or_else(|e| if code(&e).is_some() { Ok(()) } else { Err(err(e)) })
    }

    /// Completa il file che la linea caduta aveva lasciato a metà con il suo nome vero. `None` se non c'è, o non è il nostro.
    async fn made(&self, src: &Src<'_>, how: &How<'_>, job: &mut Job<'_>) -> Res<Option<Done>> {
        let Some(m) = &job.made else { return Ok(None) };
        let len = src.facts().await?.0;
        let g = self.look_one(&m.path, false).await?;
        if g.old.as_ref().is_none_or(|o| o.len() > if m.sure { len } else { 0 }) {
            job.made = None;
            return Ok(None);
        }
        (job.made, job.half) = (Some(Made { path: g.path.clone(), sure: true }), true);
        let ours = How { mtime: how.mtime, direct: true, why: how.why, ..Default::default() };
        let done = self.write(&g, src, &ours, job).await?;
        if let (Done::Saved, Some(m)) = (&done, how.mode) {
            self.set(&g.path, FileAttributes { permissions: Some(m & 0o777), ..Default::default() }).await?;
        }
        Ok(Some(done))
    }

    async fn past(&self) -> Option<&Arc<Open>> {
        let past = self.conn.past.get()?;
        let open = || async {
            past.wanted().await.unwrap_or_else(|e| {
                self.unkept(&e);
                None
            }).map(Arc::new)
        };
        self.past.get_or_init(open).await.as_ref().filter(|_| !self.unkept.load(Ordering::Relaxed))
    }

    fn unkept(&self, e: &str) {
        if !self.unkept.swap(true, Ordering::Relaxed) {
            (self.conn.notice)(format!("{UNKEPT}{e}"));
        }
    }

    async fn write(&self, g: &Goal, src: &Src<'_>, how: &How<'_>, job: &mut Job<'_>) -> Res<Done> {
        let Some(old) = g.old.as_ref().filter(|_| !how.both) else {
            return if how.base.is_some_and(|b| !b.is_empty()) { Ok(Done::Changed(None)) } else { self.create(g, src, how, job).await };
        };
        if how.base == Some("") {
            return Ok(Done::Exists);
        }
        if how.was.is_some_and(|w| w != seen(old)) {
            return Ok(Done::Changed(None));
        }
        // Prima di toccare il file: se il computer si spegne a metà la versione c'è già.
        let mut kept = None;
        if let Some(past) = self.past().await {
            match past.keep(self.sftp, &g.real, old.size, old.permissions.map(|p| p & 0o777), how.why, src, job).await {
                Ok(k) => kept = k,
                Err((one, e)) => {
                    job.check().await?;
                    // Con la linea caduta, o con troppi file aperti insieme, si potrà ancora conservarla dopo.
                    if job.refused && !job.alone || !alive(self.conn).await {
                        return Err(e);
                    }
                    job.refused = false;
                    // Senza quello da copiare non si sostituisce nulla: non c'è niente da conservare.
                    src.open(job).await.map_err(|e| format!("{e}. {SAME}"))?;
                    if !one {
                        self.unkept(&e);
                    } else if !self.told.swap(true, Ordering::Relaxed) {
                        (self.conn.notice)(format!("Di qualche file la versione precedente non si è potuta conservare. Il primo è {}: {e}", g.path));
                    }
                }
            }
        }
        let done = self.replace(g, old, src, how, job).await;
        job.half |= done.as_ref().is_err_and(|e| e.ends_with(PARTIAL));
        let maybe = |e: &String| e == LOST || e.starts_with(BROKEN) || e.ends_with(PARTIAL);
        if let Some(file) = kept.filter(|_| done != Ok(Done::Saved) && !done.as_ref().is_err_and(maybe)) {
            let _ = std::fs::remove_file(file);
        }
        done
    }

    /// Dove un file prende il suo nome solo quando è arrivato tutto, la copia di lavoro la tiene il server.
    async fn whole(&self, real: &str, over: Option<&Goal>, src: &Src<'_>, how: &How<'_>, job: &mut Job<'_>) -> Res<Done> {
        let size = FileAttributes { size: Some(src.facts().await?.0), ..Default::default() };
        let flags = if over.is_some() { OpenFlags::WRITE | OpenFlags::TRUNCATE } else { NEW };
        let there = || async { over.is_none() && self.sftp.symlink_metadata(real).await.is_ok() };
        let mut f = match self.sftp.open_with_flags_and_attributes(real, flags, size).await {
            Ok(f) => f,
            Err(e) if code(&e).is_some() && there().await => return Ok(Done::Exists),
            Err(e) => {
                job.refused |= refused(&e);
                return Err(err(e));
            }
        };
        let me = job.feed(src, &mut f, 0).await?;
        if let Some(g) = over {
            if let Some((d,)) = self.changed(g, src, how).await? {
                return Ok(d);
            }
        } else {
            // Se la linea cade adesso, chi riprende guarda se il file c'è già.
            let path = join(dir(real), &format!("{DRAFT}{}.part", uuid::Uuid::new_v4().simple()));
            job.part = Some(Part { path, how: Swap::Same, pour: false, landing: Some(real.into()) });
        }
        job.check().await?;
        let sealed = f.set_metadata(FileAttributes { size: Some(me), ..Default::default() }).await;
        let end = match sealed {
            Ok(()) => f.shutdown().await.map_err(|e| (e.to_string(), alive(self.conn))),
            Err(e) => Err((err(e), alive(self.conn))),
        };
        match end {
            Ok(()) => job.part = None,
            Err((e, alive)) => {
                if !alive.await {
                    return Err(if over.is_some() { LOST.into() } else { e });
                }
                job.part = None;
                return if there().await { Ok(Done::Exists) } else { Err(e) };
            }
        }
        Ok(Done::Saved)
    }

    fn at_once(&self) -> bool {
        self.conn.place.as_ref().is_some_and(|c| c.whole)
    }

    async fn replace(&self, g: &Goal, old: &FileAttributes, src: &Src<'_>, how: &How<'_>, job: &mut Job<'_>) -> Res<Done> {
        if self.at_once() {
            return self.whole(&g.real, Some(g), src, how, job).await.map_err(|e| if e == LOST { e } else { format!("{e}. {SAME}") });
        }
        for swap in [!how.keep, how.keep] {
            let done = if swap { self.swap(g, old, src, how, job).await } else { self.pour(g, old, src, how, job).await };
            match done.map_err(|e| if e == LOST || e.starts_with(BROKEN) { e } else { format!("{e}. {SAME}") })? {
                Some(d) => return Ok(d),
                None => job.back(),
            }
        }
        // Se non è permesso nemmeno scriverci, inutile chiedere il consenso.
        let f = self.sftp.open_with_flags(g.real.as_str(), OpenFlags::WRITE).await.map_err(err)?;
        f.close().await.map_err(err)?;
        if !how.direct {
            return Ok(Done::Direct);
        }
        if let Some(d) = self.changed(g, src, how).await? {
            return Ok(d.0);
        }
        let there = matches!(src, Src::There(..));
        let facts = src.facts().await.map_err(|e| format!("{e}. {SAME}"))?;
        // Può essere proprio lo stesso file, raggiunto con un altro indirizzo: svuotandolo si perderebbe.
        if there && self.twin(g, src, facts.0, job).await? {
            job.count(facts.0);
            self.finish(g, old, how).await;
            return Ok(Done::Saved);
        }
        // Prima di svuotare il file: quello locale può essere sparito o non leggibile.
        let mut from = src.open(job).await.map_err(|e| format!("{e}. {SAME}"))?;
        job.touched = true;
        // Senza CREATE: un file sparito nel frattempo non va ricreato.
        let mut f = self.sftp.open_with_flags(g.real.as_str(), OpenFlags::WRITE | OpenFlags::TRUNCATE).await
            // Senza una risposta può averlo già svuotato.
            .map_err(|e| if code(&e).is_some() { err(e) } else { format!("{e}. {PARTIAL}") })?;
        let copied = async {
            job.copy(&mut from, &mut f).await?;
            // Come in `Job::feed`, che però riaprirebbe il file di partenza quando questo è già vuoto.
            if there && (src.facts().await? != facts || job.mine() != facts.0) {
                return Err(CHANGED.into());
            }
            f.shutdown().await.map_err(err)
        };
        copied.await.map_err(|e| format!("{e}. {PARTIAL}"))?;
        self.finish(g, old, how).await;
        Ok(Done::Saved)
    }

    /// Il file ha già lo stesso contenuto di `src`, lungo `len`? Se non si può leggere, no.
    async fn twin(&self, g: &Goal, src: &Src<'_>, len: u64, job: &mut Job<'_>) -> Res<bool> {
        if !self.sftp.metadata(g.real.as_str()).await.is_ok_and(|m| m.len() == len) {
            return Ok(false);
        }
        let Ok(f) = self.sftp.open(g.real.as_str()).await else { return Ok(false) };
        let same = head(f, len, job).await.ok() == Some(src.head(len, job).await.map_err(|e| format!("{e}. {SAME}"))?);
        job.check().await?;
        Ok(same)
    }

    /// Orario e permessi speciali dopo aver scritto nel file stesso. Se il server non lo permette il contenuto c'è comunque.
    async fn finish(&self, g: &Goal, old: &FileAttributes, how: &How<'_>) {
        let mut a = how.mtime.map(times).unwrap_or_default();
        // Scrivere toglie setuid e setgid.
        a.permissions = old.permissions.map(|p| p & 0o7777).filter(|p| p & 0o6000 != 0);
        if a.mtime.is_some() || a.permissions.is_some() {
            let _ = self.sftp.set_metadata(g.real.as_str(), a).await;
        }
    }

    /// Rilegge il file: `Some` se non c'è più nulla da scrivere, con il motivo.
    /// Tra questo controllo e la scrittura restano uno o due viaggi di rete.
    pub(crate) async fn changed(&self, g: &Goal, src: &Src<'_>, how: &How<'_>) -> Res<Option<(Done,)>> {
        let Some(base) = how.base else {
            let Some(was) = how.was else { return Ok(None) };
            return match self.sftp.symlink_metadata(g.real.as_str()).await {
                Ok(m) if seen(&m) != was => Ok(Some((Done::Changed(None),))),
                Err(e) if code(&e) != Some(StatusCode::NoSuchFile) => Err(err(e)),
                _ => Ok(None),
            };
        };
        // Le impronte delle versioni precedenti guardano solo l'inizio dei file enormi.
        let max = if how.why == "external" { crate::sync::MAX_EXTERNAL } else { crate::past::MAX };
        let mut now = vec![];
        match self.sftp.open(g.real.as_str()).await {
            Ok(f) => f.take(max + 1).read_to_end(&mut now).await.map_err(err)?,
            Err(e) if code(&e) == Some(StatusCode::NoSuchFile) => return Ok(Some((Done::Changed(None),))),
            Err(e) => return Err(err(e)),
        };
        Ok(if mark(&now) == base {
            None
        } else if matches!(src, Src::Bytes(b) if *b == now) {
            Some((Done::Saved,))
        } else {
            Some((Done::Changed(Some(now)),))
        })
    }

    async fn swap(&self, g: &Goal, old: &FileAttributes, src: &Src<'_>, how: &How<'_>, job: &mut Job<'_>) -> Res<Option<Done>> {
        let key = (dir(&g.real).to_string(), old.uid, old.gid);
        if job.part.as_ref().is_some_and(|p| p.pour) || !self.conn.has_rename().await? {
            return Ok(None);
        }
        let mut known = self.known(&key);
        let turn = if known.is_none() { Some(self.first.lock().await) } else { None };
        known = self.known(&key);
        if known == Some(Swap::No) {
            return Ok(None);
        }
        // Dopo il primo file della cartella non serve più controllare di chi nascono.
        let Some((path, mut f, h, from)) = self.work(&key.0, Some(old).filter(|_| known != Some(Swap::Same)), None, false, src, job).await? else {
            self.learn(&key, Swap::No);
            return Ok(None);
        };
        self.learn(&key, h);
        drop(turn);
        let mode = old.permissions.map(|p| p & 0o7777);
        let done = async {
            let me = job.feed(src, &mut f, from).await?;
            // Chi non può scrivere nel vecchio file non deve poterlo cambiare passando dalla cartella.
            let now = f.metadata().await.map_err(err)?;
            if mode.is_some_and(|m| m & 0o200 == 0) && now.uid != Some(0) {
                return Err("Il file è in sola lettura".into());
            }
            let set = FileAttributes { permissions: mode, ..how.mtime.map(times).unwrap_or_default() };
            // In quest'ordine e in un solo viaggio. Le scritture sono già arrivate: alcuni server le
            // eseguono in parallelo al resto, e una in ritardo rovinerebbe orario e permessi.
            let (closed, set, new) = tokio::join!(biased; f.shutdown(), self.sftp.set_metadata(path.as_str(), set), self.sftp.symlink_metadata(path.as_str()));
            closed.map_err(err)?;
            if let Err(e) = set {
                code(&e).ok_or_else(|| e.to_string())?;
            }
            let new = new.map_err(err)?;
            if new.size.is_some_and(|s| s != me) {
                return Err("Il server non ha ricevuto tutto il file".into());
            }
            if owner(&new) != owner(old) || mode.is_some_and(|m| new.permissions.map(|p| p & 0o7777) != Some(m)) {
                return Ok(None);
            }
            if let Some((d,)) = self.changed(g, src, how).await? {
                return Ok(Some(d));
            }
            job.check().await?;
            job.landing(Some(&g.real));
            match self.sftp.posix_rename(path.as_str(), g.real.as_str()).await {
                Ok(true) => return Ok(Some(Done::Saved)),
                Err(e) if code(&e).is_none() => return Err(LOST.into()),
                _ => job.landing(None),
            }
            Ok(None)
        }
        .await;
        drop(f);
        if done == Ok(None) {
            self.learn(&key, Swap::No);
        }
        // Con `base` "salvato" può voler dire che non c'era nulla da scrivere.
        if done != Ok(Some(Done::Saved)) || job.part.as_ref().is_some_and(|p| p.landing.is_none()) {
            self.give_up(job).await;
        } else {
            job.part = None;
        }
        done
    }

    async fn pour(&self, g: &Goal, old: &FileAttributes, src: &Src<'_>, how: &How<'_>, job: &mut Job<'_>) -> Res<Option<Done>> {
        if g.real.contains(['\n', '\u{fffd}']) || !self.conn.has_shell().await {
            return Ok(None);
        }
        // Accanto al file, dove lo spazio c'è; se la cartella non è scrivibile, in quella personale.
        let found = match self.work(dir(&g.real), None, None, true, src, job).await? {
            Some(d) => Some(d),
            None => {
                let home = self.sftp.canonicalize(".").await.map_err(err)?.to_string_lossy().into_owned();
                self.work(&home, None, None, true, src, job).await?
            }
        };
        let Some((path, mut f, _, from)) = found else { return Ok(None) };
        let ready = async {
            job.feed(src, &mut f, from).await?;
            f.shutdown().await.map_err(err)?;
            let end = self.changed(g, src, how).await?;
            job.check().await?;
            Ok::<_, String>(end)
        }
        .await;
        drop(f);
        match ready {
            Ok(None) => {}
            other => {
                self.give_up(job).await;
                return other.map(|d| d.map(|d| d.0));
            }
        }
        let size = if how.base.is_some() || how.was.is_some() { old.size.map(|s| s.to_string()).unwrap_or_default() } else { String::new() };
        let seconds = 60 + (old.len() + job.mine()) / 10_000_000;
        let script = format!("n={} f={} s={size}\n{ROOM}{POUR}{SPILL}", quote(&path), quote(&g.real));
        let touched = std::mem::replace(&mut job.touched, true);
        let (out, _) = {
            let _turn = self.shells.acquire().await;
            self.conn.script(&script, seconds).await.map_err(|_| LOST.to_string())?
        };
        // Prima della risposta può esserci del testo stampato dalla shell all'avvio.
        let word = out.lines().rev().find_map(|l| l.trim().strip_prefix('@')).unwrap_or("");
        if word == "rotto" {
            // Le due copie servono alla persona: non vanno più toccate.
            job.part = None;
            return Err(format!("{BROKEN}{path}.d/part.old, quello nuovo in {path}.d/part"));
        }
        if word != "fatto" {
            self.give_up(job).await;
        } else {
            job.part = None;
        }
        if matches!(word, "no" | "cambiato") {
            job.touched = touched;
        }
        match word {
            "fatto" => {
                self.finish(g, old, how).await;
                Ok(Some(Done::Saved))
            }
            "no" => Ok(None),
            "spazio" => Err("Spazio esaurito sul server".into()),
            "cambiato" => {
                let how = How { base: Some("-"), why: how.why, ..Default::default() };
                Ok(self.changed(g, src, &how).await?.map(|d| d.0))
            }
            _ => Err(LOST.into()),
        }
    }

    /// Un file che non c'era. La copia prende il suo nome solo se è ancora libero.
    async fn create(&self, g: &Goal, src: &Src<'_>, how: &How<'_>, job: &mut Job<'_>) -> Res<Done> {
        if !self.at_once() && !self.fixed.load(Ordering::Relaxed) {
            if let Some(d) = self.fresh(g, src, how, job).await? {
                return Ok(d);
            }
            job.back();
        }
        let (real, mut i) = g.fresh(how);
        loop {
            let to = beside(real, i);
            let done = if self.at_once() { self.whole(&to, None, src, how, job).await? } else { self.straight(&to, src, how, job).await? };
            if done != Done::Exists || !how.both {
                return Ok(done);
            }
            i += 1;
        }
    }

    async fn fresh(&self, g: &Goal, src: &Src<'_>, how: &How<'_>, job: &mut Job<'_>) -> Res<Option<Done>> {
        let mode = how.mode.map(|m| m & 0o777);
        let (real, mut i) = g.fresh(how);
        // Il proprietario deve poterla scrivere anche se alla fine sarà in sola lettura.
        let born = FileAttributes { permissions: mode.map(|m| m | 0o600), ..Default::default() };
        let Some((path, mut f, _, from)) = self.work(dir(real), None, Some(born), false, src, job).await? else { return Ok(None) };
        let done = async {
            let me = job.feed(src, &mut f, from).await?;
            // Aspetta che le scritture siano arrivate, come in `swap`.
            let _ = f.metadata().await;
            let set = FileAttributes { permissions: mode, ..how.mtime.map(times).unwrap_or_default() };
            let set = async { if mode.is_some() || how.mtime.is_some() { self.sftp.set_metadata(path.as_str(), set).await } else { Ok(()) } };
            let (closed, set, new) = tokio::join!(biased; f.shutdown(), set, self.sftp.symlink_metadata(path.as_str()));
            closed.map_err(err)?;
            // Data e permessi rifiutati non sono un motivo per non copiare.
            if let Err(e) = set {
                code(&e).ok_or_else(|| e.to_string())?;
            }
            match new {
                Ok(m) if m.size.is_some_and(|s| s != me) => return Err("Il server non ha ricevuto tutto il file".into()),
                Err(e) if code(&e).is_none() => return Err(err(e)),
                _ => {}
            }
            loop {
                job.check().await?;
                let to = beside(real, i);
                job.landing(Some(&to));
                match self.sftp.rename(path.as_str(), to.as_str()).await {
                    Ok(()) => return Ok(Some(Done::Saved)),
                    Err(e) if code(&e).is_none() => return Err(err(e)),
                    Err(_) => job.landing(None),
                }
                // "Esiste già" non ha un codice suo.
                match self.sftp.symlink_metadata(to.as_str()).await {
                    Ok(_) if how.both => i += 1,
                    Ok(_) => return Ok(Some(Done::Exists)),
                    Err(e) if code(&e).is_none() => return Err(err(e)),
                    Err(_) => return Ok(None),
                }
            }
        }
        .await;
        drop(f);
        match done {
            Ok(Some(Done::Saved)) => job.part = None,
            _ => self.give_up(job).await,
        }
        if done == Ok(None) {
            self.fixed.store(true, Ordering::Relaxed);
        }
        done
    }

    /// Scrive subito con il nome vero: solo per i server che non sanno rinominare.
    async fn straight(&self, real: &str, src: &Src<'_>, how: &How<'_>, job: &mut Job<'_>) -> Res<Done> {
        // Il proprietario deve poterlo riaprire se la linea cade: i permessi definitivi per ultimi.
        let mode = how.mode.map(|m| m & 0o777);
        let size = if self.conn.place.is_some() { Some(src.facts().await?.0) } else { None };
        let a = FileAttributes { permissions: mode.map(|m| m | 0o600), size, ..Default::default() };
        let mut f = match self.sftp.open_with_flags_and_attributes(real, NEW, a).await {
            Ok(f) => f,
            Err(e) if code(&e).is_some() => {
                // "Esiste già" non ha un codice suo.
                return if self.sftp.symlink_metadata(real).await.is_ok() { Ok(Done::Exists) } else { job.refused |= refused(&e); Err(err(e)) };
            }
            Err(e) => {
                job.made = Some(Made { path: real.into(), sure: false });
                return Err(err(e));
            }
        };
        job.made = Some(Made { path: real.into(), sure: true });
        let copied = async {
            job.feed(src, &mut f, 0).await?;
            f.shutdown().await.map_err(err)
        }
        .await;
        if let Err(e) = copied {
            // Nel frattempo un altro può averlo sostituito con il suo: si toglie solo se è ancora il nostro.
            let ours = tokio::time::timeout(Duration::from_secs(5), async {
                let (a, b) = (f.metadata().await.ok()?, self.sftp.symlink_metadata(real).await.ok()?);
                (a.size == b.size && a.mtime == b.mtime && owner(&a) == owner(&b) && a.permissions == b.permissions).then_some(())
            })
            .await;
            drop(f);
            if matches!(ours, Ok(Some(()))) && self.remove(real).await {
                job.made = None;
                return Err(e);
            }
            return Err(format!("{e}. {PARTIAL}"));
        }
        let set = FileAttributes { permissions: mode.filter(|m| m & 0o600 != 0o600), ..how.mtime.map(times).unwrap_or_default() };
        if set.mtime.is_some() || set.permissions.is_some() {
            self.set(real, set).await?;
        }
        Ok(Done::Saved)
    }
}

/// Lo stesso percorso con un altro nome: "nota (1).txt". Con zero resta uguale.
fn beside(path: &str, i: u32) -> String {
    let at = path.rfind('/').map_or(0, |at| at + 1);
    format!("{}{}", &path[..at], numbered(&path[at..], i))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    fn pour(mode: u32) -> (String, String) {
        let d = tempfile::tempdir().unwrap();
        let (n, f) = (d.path().join("n"), d.path().join("f"));
        std::fs::write(&n, "nuovo").unwrap();
        std::fs::write(&f, "vecchio").unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(mode)).unwrap();
        let script = format!("n={} f={} s=\n{ROOM}{POUR}{SPILL}", quote(n.to_str().unwrap()), quote(f.to_str().unwrap()));
        let out = std::process::Command::new("sh").args(["-c", &script]).output().unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o600)).unwrap();
        (String::from_utf8(out.stdout).unwrap().trim().into(), std::fs::read_to_string(&f).unwrap())
    }

    /// Un link messo lì da un altro, con il nome che si può indovinare, non porta altrove.
    #[test]
    fn travaso_senza_seguire_i_link() {
        for (sh, name) in ["sh", "bash", "dash", "ksh"].into_iter().flat_map(|s| ["n.old", "n.d", "f"].map(|n| (s, n))) {
            let d = tempfile::tempdir().unwrap();
            let at = |n: &str| d.path().join(n).display().to_string();
            for (n, text) in [("n", "nuovo"), ("f", "vecchio"), ("altro", "altrui")] {
                std::fs::write(at(n), text).unwrap();
            }
            let _ = std::fs::remove_file(at(name));
            std::os::unix::fs::symlink(at("altro"), at(name)).unwrap();
            let script = format!("n={} f={} s=\n{ROOM}{POUR}{SPILL}", quote(&at("n")), quote(&at("f")));
            let Ok(out) = std::process::Command::new(sh).args(["-c", &script]).output() else { continue };
            let word = String::from_utf8(out.stdout).unwrap();
            assert_eq!(std::fs::read_to_string(at("altro")).unwrap(), "altrui", "{sh} {name} {word}");
            assert_eq!(word.trim(), if name == "n.old" { "@fatto" } else { "@no" }, "{sh} {name}");
        }
    }

    /// Un comando che non riesce, in qualunque punto, non lascia la cartella di appoggio accanto al file.
    #[test]
    fn travaso_senza_avanzi() {
        for (sh, tool) in ["sh", "bash", "dash", "ksh"].into_iter().flat_map(|s| ["", "ls", "mv", "ln", "cat", "wc", "mkdir"].map(|t| (s, t))) {
            let d = tempfile::tempdir().unwrap();
            let at = |n: &str| d.path().join(n).display().to_string();
            std::fs::create_dir(at("bin")).unwrap();
            if !tool.is_empty() {
                std::fs::write(at("bin/") + tool, "#!/bin/sh\nexit 1\n").unwrap();
                std::fs::set_permissions(at("bin/") + tool, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
            std::fs::write(at("n"), "nuovo").unwrap();
            std::fs::write(at("f"), "vecchio").unwrap();
            // Con la dimensione attesa, come nell'editor: è lì che serve `wc`.
            let script = format!("n={} f={} s=7\n{ROOM}{POUR}{SPILL}", quote(&at("n")), quote(&at("f")));
            let Ok(out) = std::process::Command::new(sh).args(["-c", &script]).env("PATH", format!("{}:/usr/bin:/bin", at("bin"))).output() else { continue };
            let word = String::from_utf8(out.stdout).unwrap();
            assert_eq!(std::fs::read_to_string(at("f")).unwrap(), if word.trim() == "@fatto" { "nuovo" } else { "vecchio" }, "{sh} {tool} {word}");
            assert!(!d.path().join("n.d").exists(), "{sh} {tool} {word}");
        }
    }

    #[test]
    fn travaso_su_un_file_che_non_si_legge() {
        assert_eq!(pour(0o600), ("@fatto".into(), "nuovo".into()));
        // root legge tutto: per lui il caso non esiste.
        if !std::process::Command::new("id").arg("-u").output().is_ok_and(|o| o.stdout == b"0\n") {
            assert_eq!(pour(0o200), ("@no".into(), "vecchio".into()));
        }
    }
}
