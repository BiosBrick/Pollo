//! Coda dei trasferimenti: più file insieme su una sola connessione, ognuno con il suo stato.
//! Vive più a lungo della connessione: se la linea cade, [`Transfer::run`] si chiama di nuovo
//! con quella nuova e riparte da dove era arrivata.

use std::collections::{BTreeSet, HashMap, HashSet, VecDeque};
use std::io::SeekFrom;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use russh_sftp::client::error::Error;
use russh_sftp::client::SftpSession;
use russh_sftp::protocol::FileAttributes;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWrite, AsyncWriteExt};

use crate::disk::{self, dress, facts, Draft};
use crate::files::{join, read_dirs, safe_name, Clash, Fault, Progress, Report};
use crate::put::{all, head, head_there, refused, Done, Goal, How, Made, Part, Putter, Src, WORTH};
use crate::ssh::{err, Conn, Res};
use crate::sync::{inside, seen, Pick};

/// File in viaggio insieme. Un file piccolo è quasi solo attesa: in fila, le attese si sommano.
const TOGETHER: usize = 16;
/// Oltre questa dimensione conta la linea, non l'attesa: ne bastano pochi, che non la intasino.
const BIG: u64 = 256 * 1024;
const BIG_TOGETHER: usize = 4;
const CHUNK: usize = 256 * 1024;

pub type Tell<'a> = dyn Fn(Progress) + Send + Sync + 'a;

/// Velocità massima, in comune tra tutti i trasferimenti.
#[derive(Default)]
pub struct Speed {
    /// Byte al secondo; zero = nessun limite.
    max: AtomicU64,
    next: Mutex<Option<Instant>>,
}

impl Speed {
    pub fn set(&self, max: u64) {
        self.max.store(max, Ordering::Relaxed);
        *self.next.lock().unwrap() = None;
    }

    fn chunk(&self) -> usize {
        match self.max.load(Ordering::Relaxed) {
            0 => CHUNK,
            max => (max as usize / 16).clamp(1024, CHUNK),
        }
    }

    /// Aspetta il turno di `n` byte.
    async fn pass(&self, n: usize) {
        let max = self.max.load(Ordering::Relaxed);
        if max == 0 {
            return;
        }
        let at = {
            let mut next = self.next.lock().unwrap();
            let at = next.unwrap_or_else(Instant::now).max(Instant::now());
            *next = Some(at + Duration::from_secs_f64(n as f64 / max as f64));
            at
        };
        tokio::time::sleep_until(at.into()).await;
    }
}

#[derive(Serialize, Clone, Copy, PartialEq, PartialOrd, Debug)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Failed,
    Copying,
    Waiting,
    Skipped,
    Done,
}

#[derive(Serialize, Clone, Debug)]
pub struct FileState {
    pub path: String,
    pub size: u64,
    pub state: State,
    pub reason: String,
}

/// Comandi e stato, raggiungibili mentre la copia è in corso.
#[derive(Default)]
pub struct Control {
    pub hold: AtomicBool,
    pub speed: std::sync::Arc<Speed>,
    states: Mutex<Vec<FileState>>,
}

impl Control {
    pub fn new(speed: std::sync::Arc<Speed>) -> Self {
        Control { speed, ..Default::default() }
    }

    /// Prima ciò che conta: non riusciti, in corso, in attesa.
    pub fn files(&self, max: usize) -> Vec<FileState> {
        let all = self.states.lock().unwrap();
        let mut at: Vec<_> = (0..all.len()).collect();
        at.sort_by(|a, b| all[*a].state.partial_cmp(&all[*b].state).unwrap());
        at.into_iter().take(max).map(|i| all[i].clone()).collect()
    }
}

/// Una copia in corso, dal punto di vista di chi la segue.
pub struct Flow<'a> {
    cancel: &'a AtomicBool,
    ctl: &'a Control,
    tell: &'a Tell<'a>,
    p: Mutex<(Progress, Instant)>,
    lost: AtomicBool,
}

impl<'a> Flow<'a> {
    pub fn new(cancel: &'a AtomicBool, ctl: &'a Control, tell: &'a Tell<'a>) -> Self {
        Flow { cancel, ctl, tell, p: Mutex::new((Progress::default(), Instant::now())), lost: AtomicBool::new(false) }
    }

    /// Da chiamare spesso: qui la copia si ferma, in pausa o per sempre.
    async fn check(&self) -> Res<()> {
        loop {
            if self.cancel.load(Ordering::Relaxed) {
                return Err("Trasferimento annullato".into());
            }
            if !self.ctl.hold.load(Ordering::Relaxed) {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    fn progress(&self, change: impl FnOnce(&mut Progress)) {
        let mut p = self.p.lock().unwrap();
        change(&mut p.0);
        if p.1.elapsed() > Duration::from_millis(100) {
            p.1 = Instant::now();
            let now = p.0.clone();
            drop(p);
            (self.tell)(now);
        }
    }

    fn mark(&self, i: usize, state: State, reason: &str) {
        if let Some(s) = self.ctl.states.lock().unwrap().get_mut(i) {
            s.state = state;
            s.reason = reason.into();
        }
    }
}

/// La copia di un solo file.
pub(crate) struct Job<'a> {
    flow: &'a Flow<'a>,
    mine: u64,
    pub part: Option<Part>,
    /// Il server non ha voluto aprire un altro file.
    pub refused: bool,
    /// Nessun altro file in viaggio: se il server rifiuta non è perché sono troppi.
    pub alone: bool,
    /// Si è cominciato a scrivere nel file stesso.
    pub touched: bool,
    /// Il file a destinazione l'abbiamo lasciato a metà noi.
    pub half: bool,
    /// È caduta la linea del server di partenza.
    pub cut: bool,
    pub made: Option<Made>,
}

impl<'a> Job<'a> {
    pub fn new(flow: &'a Flow<'a>) -> Self {
        Job { flow, mine: 0, part: None, refused: false, alone: true, touched: false, half: false, cut: false, made: None }
    }

    pub async fn check(&self) -> Res<()> {
        self.flow.check().await
    }

    pub fn mine(&self) -> u64 {
        self.mine
    }

    pub fn count(&mut self, n: u64) {
        self.mine += n;
        self.flow.progress(|p| p.done += n);
    }

    /// Si ricomincia, o non se ne fa nulla: ciò che era contato non vale più.
    pub fn back(&mut self) {
        let n = std::mem::take(&mut self.mine);
        self.flow.progress(|p| p.done -= n);
    }

    pub fn landing(&mut self, to: Option<&str>) {
        if let Some(p) = &mut self.part {
            p.landing(to);
        }
    }

    /// Copia `src` dal byte `from` e dice quanti byte ha in tutto.
    pub async fn feed(&mut self, src: &Src<'_>, w: &mut (impl AsyncWrite + Unpin), from: u64) -> Res<u64> {
        match src {
            Src::Bytes(mut b) => self.copy(&mut b, w).await?,
            Src::File(path) => {
                let mut r = tokio::fs::File::open(path).await.map_err(err)?;
                let before = facts(&r.metadata().await.map_err(err)?);
                if from > 0 {
                    r.seek(SeekFrom::Start(from)).await.map_err(err)?;
                    self.count(from);
                }
                self.copy(&mut r, w).await?;
                // Metà di una versione e metà di un'altra non sono nessuna delle due.
                if from > 0 && facts(&r.metadata().await.map_err(err)?) != before {
                    return Err(CHANGED.into());
                }
            }
            Src::There(conn, _) => {
                let read = async {
                    let before = src.facts().await?;
                    let mut r = src.open(self).await?;
                    if from > 0 {
                        r.seek(SeekFrom::Start(from)).await.map_err(err)?;
                        self.count(from);
                    }
                    self.copy(&mut r, w).await?;
                    // La data ha solo i secondi: conta anche la lunghezza.
                    if src.facts().await? != before || self.mine != before.0 {
                        return Err(CHANGED.into());
                    }
                    Ok::<_, String>(())
                };
                let read = read.await;
                self.cut = read.is_err() && !alive(conn).await;
                read?;
            }
        }
        Ok(self.mine)
    }

    /// L'inizio di un file, senza contarlo tra i byte copiati.
    pub async fn peek(&self, r: impl AsyncRead + Unpin, max: u64) -> Res<Vec<u8>> {
        let (mut r, mut data) = (r.take(max), vec![]);
        loop {
            self.check().await?;
            let n = (&mut r).take(self.flow.ctl.speed.chunk() as u64).read_to_end(&mut data).await.map_err(err)?;
            if n == 0 {
                return Ok(data);
            }
            self.flow.ctl.speed.pass(n).await;
        }
    }

    pub async fn copy(&mut self, r: &mut (impl AsyncRead + Unpin), w: &mut (impl AsyncWrite + Unpin)) -> Res<()> {
        let mut buf = vec![0; CHUNK];
        loop {
            self.check().await?;
            let n = r.read(&mut buf[..self.flow.ctl.speed.chunk()]).await.map_err(err)?;
            if n == 0 {
                return Ok(());
            }
            self.flow.ctl.speed.pass(n).await;
            w.write_all(&buf[..n]).await.map_err(err)?;
            self.count(n as u64);
        }
    }
}

pub(crate) const CHANGED: &str = "Il file è cambiato durante la copia: riprova";

/// Cosa fare di un file che sul server c'è già.
#[derive(Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Exists {
    Replace,
    /// Solo se quello da copiare è più recente.
    Newer,
    Both,
    Skip,
}

/// Risposte della persona alle domande dell'ultimo [`Report`].
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Answer {
    /// Da sovrascrivere senza protezione.
    pub direct: Vec<String>,
    pub each: HashMap<String, Exists>,
    pub rest: Option<Exists>,
    /// Riprova quelli non riusciti.
    pub retry: bool,
}

#[derive(Default)]
struct Item {
    /// Posto tra gli stati, e ordine di partenza.
    id: usize,
    /// Come lo vede la persona.
    label: String,
    local: PathBuf,
    remote: String,
    /// Tra due server: percorso su quello di partenza, e data che ha là.
    origin: Option<(String, Option<u32>)>,
    /// Scaricando: nome, e cartella che lo contiene (assente per quelli scelti dalla persona).
    name: String,
    into: Option<usize>,
    size: u64,
    mtime: Option<u32>,
    mode: Option<u32>,
    /// A destinazione c'era già quando la persona ha deciso.
    existed: Option<bool>,
    /// Dimensione e data viste nel confronto; assente se non contano più.
    was: Option<(u64, u64)>,
    decided: bool,
    both: bool,
    direct: bool,
    goal: Option<Goal>,
    /// Copia rimasta a metà: sul server, oppure qui.
    part: Option<Part>,
    draft: Option<Draft>,
    half: bool,
    made: Option<Made>,
}

/// Qualcosa che non si è potuto leggere: riprovando si legge di nuovo.
struct Broken {
    path: String,
    reason: String,
    what: Unread,
}

#[derive(Clone)]
enum Unread {
    /// Di questo computer: percorso, destinazione, e se l'ha scelto la persona.
    Here(PathBuf, String, bool),
    /// Del server: percorso, nome, e cartella che lo contiene.
    There(String, String, Option<usize>),
    /// Di una sincronizzazione.
    Picked(Pick),
}

#[derive(Default)]
struct Folder {
    local: PathBuf,
    remote: String,
    name: String,
    into: Option<usize>,
    mtime: Option<u32>,
    mode: Option<u32>,
    /// Solo a quelle create da noi si danno data e permessi.
    created: bool,
    /// Già preparata a destinazione.
    ready: bool,
}

enum Way {
    Up(Vec<PathBuf>, String),
    Down(Vec<String>, PathBuf),
    /// Da un altro server: si elenca come uno scaricamento e si scrive come un caricamento.
    Cross(Vec<String>, String),
    Sync { local: PathBuf, remote: String, up: bool, picks: Vec<Pick> },
}

/// Un trasferimento intero.
pub struct Transfer {
    way: Way,
    /// Conserva date e permessi.
    keep: bool,
    /// Per chi c'è già; assente = si chiede.
    rest: Option<Exists>,
    listed: bool,
    /// Le cartelle ci sono e le copie sono cominciate.
    started: bool,
    folders: Vec<Folder>,
    waiting: Vec<Item>,
    failed: Vec<(Item, String)>,
    /// Aspettano il consenso a scrivere senza protezione.
    asked: Vec<Item>,
    broken: Vec<Broken>,
    /// Destinazioni già prese: due file scelti possono avere lo stesso nome.
    used: HashSet<String>,
    /// Quanti file sono entrati nell'elenco.
    count: usize,
    /// Le cartelle create hanno già i permessi definitivi.
    dressed: bool,
    saved: Vec<(usize, PathBuf)>,
    renamed: Vec<(String, String)>,
    missed: Vec<String>,
    kept: u32,
    p: Progress,
}

/// Linea viva? Un errore del server su un file non dice nulla, una risposta qualsiasi sì.
pub(crate) async fn alive(conn: &Conn) -> bool {
    if conn.handle.is_closed() {
        return false;
    }
    let Ok(sftp) = conn.sftp().await else { return !conn.handle.is_closed() };
    matches!(tokio::time::timeout(Duration::from_secs(15), sftp.canonicalize(".")).await, Ok(Ok(_) | Err(Error::Status(_))))
}

/// Le due linee di una copia tra server.
async fn both(conn: &Conn, from: &Conn) -> bool {
    alive(conn).await && (std::ptr::eq(conn, from) || alive(from).await)
}

pub(crate) fn facts_there(m: &FileAttributes) -> (u64, Option<u32>, Option<u32>) {
    (m.len(), m.mtime, m.permissions.map(|p| p & 0o777))
}

/// Crea la cartella e dice se non c'era. `follow`: va bene anche un link a una cartella.
async fn ensure_dir(sftp: &SftpSession, path: &str, follow: bool) -> Res<bool> {
    let Err(e) = sftp.create_dir(path).await else { return Ok(true) };
    let there = if follow { sftp.metadata(path).await } else { sftp.symlink_metadata(path).await };
    match there {
        Ok(m) if m.is_dir() => Ok(false),
        // Scrivere su un link cambierebbe un file fuori dalla cartella scelta.
        Ok(m) if m.is_symlink() => Err(format!("{path} è un link simbolico")),
        _ => Err(format!("{path}: {e}")),
    }
}

impl Transfer {
    fn new(way: Way, keep: bool, rest: Option<Exists>) -> Self {
        Transfer {
            way, keep, rest, listed: false, started: false, folders: vec![], waiting: vec![], failed: vec![], asked: vec![], broken: vec![], used: HashSet::new(), count: 0, dressed: false,
            saved: vec![], renamed: vec![], missed: vec![], kept: 0, p: Progress::default(),
        }
    }

    pub fn upload(paths: Vec<PathBuf>, dest: String, keep: bool, exists: Option<Exists>) -> Self {
        Self::new(Way::Up(paths, dest), keep, exists)
    }

    /// Non sovrascrive mai file di questo computer: usa un altro nome.
    pub fn download(paths: Vec<String>, dest: PathBuf, keep: bool) -> Self {
        Self::new(Way::Down(paths, dest), keep, None)
    }

    /// Da un server a un altro, passando da qui senza salvare nulla: vedi [`run_from`](Self::run_from).
    pub fn between(paths: Vec<String>, dest: String, keep: bool, exists: Option<Exists>) -> Self {
        Self::new(Way::Cross(paths, dest), keep, exists)
    }

    /// Le date si conservano sempre: il confronto successivo si basa su quelle.
    pub fn sync(local: PathBuf, remote: String, up: bool, picks: Vec<Pick>, keep: bool) -> Self {
        Self::new(Way::Sync { local, remote, up, picks }, keep, Some(Exists::Replace))
    }

    fn up(&self) -> bool {
        matches!(self.way, Way::Up(..) | Way::Cross(..) | Way::Sync { up: true, .. })
    }

    fn syncing(&self) -> bool {
        matches!(self.way, Way::Sync { .. })
    }

    fn report(&self) -> Report {
        let mut saved: Vec<_> = self.saved.iter().collect();
        saved.sort_by_key(|s| s.0);
        let failed = self.failed.iter().map(|(i, e)| Fault { path: i.label.clone(), reason: e.clone() });
        Report {
            done: self.p.done,
            copied: self.p.copied,
            skipped: self.p.skipped,
            kept: self.kept,
            renamed: self.renamed.clone(),
            saved: saved.into_iter().map(|s| s.1.clone()).collect(),
            missed: self.missed.clone(),
            ask: self.asked.iter().map(|i| i.label.clone()).collect(),
            failed: self.broken.iter().map(|b| Fault { path: b.path.clone(), reason: b.reason.clone() }).chain(failed).collect(),
            late: self.started,
            ..Default::default()
        }
    }

    /// Copia ciò che resta. Se la linea cade il rapporto ha `lost`, e si può chiamare di nuovo.
    /// Un errore invece è definitivo.
    pub async fn run(&mut self, conn: &Conn, cancel: &AtomicBool, ctl: &Control, tell: &Tell<'_>, answer: &Answer) -> Res<Report> {
        self.run_from(conn, conn, cancel, ctl, tell, answer).await
    }

    /// Come [`run`](Self::run), leggendo da un altro server: `from`.
    pub async fn run_from(&mut self, conn: &Conn, from: &Conn, cancel: &AtomicBool, ctl: &Control, tell: &Tell<'_>, answer: &Answer) -> Res<Report> {
        let flow = Flow::new(cancel, ctl, tell);
        flow.p.lock().unwrap().0 = self.p.clone();
        let r = self.go(conn, from, &flow, answer).await;
        self.p = flow.p.lock().unwrap().0.clone();
        tell(self.p.clone());
        match r {
            Err(e) if cancel.load(Ordering::Relaxed) => Err(e),
            Err(_) if flow.lost.load(Ordering::Relaxed) || !both(conn, from).await => {
                let lost_from = !std::ptr::eq(conn, from) && !alive(from).await;
                Ok(Report { lost: true, lost_from, ..self.report() })
            }
            r => r.map(|r| Report { done: self.p.done, copied: self.p.copied, skipped: self.p.skipped, ..r }),
        }
    }

    /// Toglie dal server le copie a metà, quando non si riprenderà.
    pub async fn clean(&mut self, conn: &Conn) {
        let Ok(to) = Putter::new(conn).await else { return };
        for i in self.waiting.iter_mut().chain(self.failed.iter_mut().map(|f| &mut f.0)).chain(&mut self.asked) {
            // Rinunciando non importa più se stava prendendo il suo nome: se l'ha preso, qui non c'è.
            if let Some(p) = &mut i.part {
                p.landing(None);
            }
            to.discard(&mut i.part).await;
        }
    }

    async fn go(&mut self, conn: &Conn, from: &Conn, flow: &Flow<'_>, answer: &Answer) -> Res<Report> {
        let sftp = conn.sftp().await?;
        // Su una linea lenta una risposta aspetta tutte quelle prima; se è caduta lo si sa per altre vie.
        let source = from.sftp().await?;
        // Un luogo di soli file decide da sé quanto aspettare.
        for (c, sftp) in [(conn, sftp), (from, source)] {
            if c.place.is_none() {
                sftp.set_timeout(120);
            }
        }
        if !self.listed {
            self.list(from, source, flow, None).await?;
            self.listed = true;
        }
        if answer.retry {
            let again: Vec<_> = self.broken.iter().map(|b| b.what.clone()).collect();
            if !again.is_empty() {
                self.list(from, source, flow, Some(again)).await?;
            }
            for (i, _) in self.failed.drain(..) {
                flow.mark(i.id, State::Waiting, "");
                self.waiting.push(i);
            }
        }
        for i in &mut self.waiting {
            i.direct |= answer.direct.contains(&i.label);
        }
        for mut i in std::mem::take(&mut self.asked) {
            i.direct = answer.direct.contains(&i.label);
            if i.direct { self.waiting.push(i) } else { self.asked.push(i) }
        }
        // Prima di riprovare le cartelle di sola lettura vanno riaperte.
        if self.dressed && !(self.waiting.is_empty() && self.folders.iter().all(|f| f.ready)) {
            self.undress(sftp).await?;
            self.dressed = false;
        }
        let to = Putter::new(conn).await?;
        if self.up() {
            if let Some(r) = self.look(conn, from, &to, flow, answer).await? {
                return Ok(r);
            }
        }
        // Riprovando si riprova anche a creare sul server le cartelle che mancano.
        if !self.started || answer.retry && self.up() || self.folders.iter().any(|f| !f.ready) {
            self.folders(conn, sftp, flow).await?;
            self.started = true;
        }
        self.copy(conn, from, &to, flow).await?;
        self.dress(sftp).await;
        self.dressed = true;
        Ok(self.report())
    }

    // ---- elenco ----

    /// Prima si elenca tutto, per avere un totale attendibile. `again`: solo ciò che non si era potuto leggere.
    async fn list(&mut self, conn: &Conn, sftp: &SftpSession, flow: &Flow<'_>, again: Option<Vec<Unread>>) -> Res<()> {
        let first = again.is_none();
        let todo = match (again, &self.way) {
            (Some(again), _) => again,
            (None, Way::Up(paths, dest)) => paths.iter().map(|p| {
                let name = p.file_name().ok_or("Percorso non valido")?.to_string_lossy();
                Ok(Unread::Here(p.clone(), join(dest, &name), true))
            }).collect::<Res<_>>()?,
            (None, Way::Down(paths, _) | Way::Cross(paths, _)) => paths.iter().map(|p| {
                let name = p.trim_end_matches('/').rsplit('/').next().unwrap_or("");
                if safe_name(name) { Ok(Unread::There(p.clone(), name.into(), None)) } else { Err(format!("Nome non valido: {name:?}")) }
            }).collect::<Res<_>>()?,
            (None, Way::Sync { picks, .. }) => picks.iter().cloned().map(Unread::Picked).collect(),
        };
        let (waiting, broken) = (std::mem::take(&mut self.waiting), std::mem::take(&mut self.broken));
        let (folders, used) = (self.folders.len(), self.used.clone());
        let mut skipped = 0;
        let read = if self.syncing() {
            self.list_sync(conn, sftp, todo, first).await
        } else if matches!(self.way, Way::Up(..)) {
            self.list_up(todo, &mut skipped);
            Ok(())
        } else {
            self.list_down(conn, sftp, flow, todo, &mut skipped).await
        };
        if read.is_ok() {
            self.aim(folders);
        }
        let mut new = std::mem::replace(&mut self.waiting, waiting);
        if let Err(e) = read {
            // Si rileggerà tutto da capo: ciò che si è trovato a metà non conta.
            self.folders.truncate(folders);
            (self.broken, self.used) = (broken, used);
            return Err(e);
        }
        if !self.keep {
            let sync = self.syncing();
            for i in &mut new {
                i.mode = None;
                i.mtime = i.mtime.filter(|_| sync);
            }
            for f in &mut self.folders[folders..] {
                (f.mode, f.mtime) = (None, None);
            }
        }
        for i in &mut new {
            i.id = self.count;
            self.count += 1;
        }
        let mut states = flow.ctl.states.lock().unwrap();
        if first {
            states.clear();
        }
        states.extend(new.iter().map(|i| FileState { path: i.label.clone(), size: i.size, state: State::Waiting, reason: String::new() }));
        drop(states);
        flow.progress(|p| {
            p.total += new.iter().map(|i| i.size).sum::<u64>();
            p.files += new.len();
            p.skipped += skipped;
        });
        self.waiting.extend(new);
        Ok(())
    }

    fn list_up(&mut self, todo: Vec<Unread>, skipped: &mut u32) {
        for t in todo {
            let Unread::Here(local, remote, top) = t else { continue };
            let mut stack = vec![(local, remote, top)];
            while let Some((local, remote, top)) = stack.pop() {
                let found = if top { std::fs::metadata(&local) } else { std::fs::symlink_metadata(&local) };
                let inside = found.and_then(|m| if m.is_dir() { std::fs::read_dir(&local)?.collect::<Result<Vec<_>, _>>().map(|l| (m, l)) } else { Ok((m, vec![])) });
                let (meta, inside) = match inside {
                    Ok(x) => x,
                    Err(e) => {
                        self.broken.push(Broken { path: local.display().to_string(), reason: e.to_string(), what: Unread::Here(local, remote, top) });
                        continue;
                    }
                };
                let (size, mtime, mode) = facts(&meta);
                if meta.is_dir() {
                    stack.extend(inside.into_iter().map(|e| (e.path(), join(&remote, &e.file_name().to_string_lossy()), false)));
                    self.folders.push(Folder { remote, mtime, mode, ..Default::default() });
                } else if meta.is_file() && !self.used.insert(remote.clone()) {
                    // Uno dei due sparirebbe sotto l'altro.
                    self.broken.push(Broken { path: local.display().to_string(), reason: "Un altro file scelto ha lo stesso nome".into(), what: Unread::Here(local, remote, top) });
                } else if meta.is_file() {
                    self.waiting.push(Item { label: remote.clone(), local, remote, size, mtime, mode, ..Default::default() });
                } else {
                    *skipped += 1;
                }
            }
        }
    }

    /// Tra due server, dà a ciò che si è elencato in quello di partenza il suo posto in quello di arrivo.
    fn aim(&mut self, folders: usize) {
        let Way::Cross(_, dest) = &self.way else { return };
        // Una cartella viene sempre dopo quella che la contiene.
        for i in folders..self.folders.len() {
            let f = &self.folders[i];
            self.folders[i].remote = join(f.into.map_or(dest, |i| &self.folders[i].remote), &f.name);
        }
        for mut i in std::mem::take(&mut self.waiting) {
            let to = join(i.into.map_or(dest, |i| &self.folders[i].remote), &i.name);
            if !self.used.insert(to.clone()) {
                self.broken.push(Broken { path: i.label, reason: "Un altro file scelto ha lo stesso nome".into(), what: Unread::There(i.remote, i.name, i.into) });
                continue;
            }
            i.label = to.clone();
            i.origin = Some((std::mem::replace(&mut i.remote, to), i.mtime));
            self.waiting.push(i);
        }
    }

    /// Un livello di cartelle alla volta: quelle dello stesso livello si leggono insieme.
    async fn list_down(&mut self, conn: &Conn, sftp: &SftpSession, flow: &Flow<'_>, todo: Vec<Unread>, skipped: &mut u32) -> Res<()> {
        let mut level: Vec<_> = todo.into_iter().filter_map(|t| {
            let Unread::There(remote, name, into) = t else { return None };
            Some((Item { name, label: remote.clone(), remote, into, ..Default::default() }, None))
        }).collect();
        while !level.is_empty() {
            let mut dirs = vec![];
            for some in chunks(std::mem::take(&mut level), 32) {
                flow.check().await?;
                let found = all(some.into_iter().map(|(item, meta): (Item, Option<FileAttributes>)| async move {
                    let path = item.remote.as_str();
                    let meta = match meta {
                        Some(m) => Ok(m),
                        // Un link scelto dalla persona si segue; dentro le cartelle no (cicli).
                        None if item.into.is_none() => sftp.metadata(path).await,
                        None => sftp.symlink_metadata(path).await,
                    };
                    (item, meta)
                }).collect()).await;
                for (mut item, meta) in found {
                    let meta = match meta {
                        Ok(m) => m,
                        Err(e) => {
                            self.trouble(conn, item.label, e.to_string(), Unread::There(item.remote, item.name, item.into)).await?;
                            continue;
                        }
                    };
                    (item.size, item.mtime, item.mode) = facts_there(&meta);
                    if meta.is_dir() {
                        dirs.push(item);
                    } else if meta.is_regular() || meta.permissions.is_none() {
                        self.waiting.push(item);
                    } else {
                        *skipped += 1;
                    }
                }
            }
            for some in chunks(dirs, 8) {
                flow.check().await?;
                let found = read_dirs(sftp, some.iter().map(|d| d.remote.as_str()).collect()).await;
                for (d, found) in some.into_iter().zip(found) {
                    let i = self.folders.len();
                    match found {
                        Ok(list) => {
                            for e in list {
                                let name = e.file_name().to_string_lossy().into_owned();
                                if safe_name(&name) {
                                    let remote = join(&d.remote, &name);
                                    level.push((Item { into: Some(i), name, label: remote.clone(), remote, ..Default::default() }, Some(e.metadata()).filter(|m| m.permissions.is_some())));
                                } else {
                                    *skipped += 1;
                                }
                            }
                        }
                        Err(e) => {
                            let e = e.to_string();
                            self.trouble(conn, d.label, e, Unread::There(d.remote, d.name, d.into)).await?;
                            continue;
                        }
                    }
                    self.folders.push(Folder { remote: d.remote, name: d.name, into: d.into, mtime: d.mtime, mode: d.mode, ..Default::default() });
                }
            }
        }
        Ok(())
    }

    /// Un elemento che non si legge non ferma gli altri, ma una linea caduta sì.
    async fn trouble(&mut self, conn: &Conn, path: String, reason: String, what: Unread) -> Res<()> {
        if !alive(conn).await {
            return Err(reason);
        }
        self.broken.push(Broken { path, reason, what });
        Ok(())
    }

    async fn list_sync(&mut self, conn: &Conn, sftp: &SftpSession, todo: Vec<Unread>, first: bool) -> Res<()> {
        let Way::Sync { local, remote, up, .. } = &self.way else { return Ok(()) };
        let up = *up;
        let mut names = BTreeSet::new();
        let mut items = vec![];
        let picks: Vec<_> = todo.into_iter().filter_map(|t| if let Unread::Picked(p) = t { Some(p) } else { None }).collect();
        for p in &picks {
            names.extend(p.path.match_indices('/').map(|(i, _)| p.path[..i].to_string()));
            items.push(Item { label: p.path.clone(), local: inside(local, &p.path)?, remote: join(remote, &p.path), existed: Some(!p.new), was: p.was, ..Default::default() });
        }
        // In ordine alfabetico una cartella viene prima di ciò che contiene.
        let mut folders: Vec<_> = names.into_iter().map(|n| Folder { local: local.join(&n), remote: join(remote, &n), ..Default::default() }).collect();
        for f in &mut folders {
            if up {
                (_, f.mtime, f.mode) = std::fs::metadata(&f.local).map(|m| facts(&m)).unwrap_or_default();
            }
        }
        let mut wrong = vec![];
        let items: Vec<_> = items.into_iter().zip(picks).collect();
        if up {
            for (mut i, pick) in items {
                match std::fs::metadata(&i.local) {
                    Ok(m) => {
                        (i.size, i.mtime, i.mode) = facts(&m);
                        self.waiting.push(i);
                    }
                    Err(e) => self.broken.push(Broken { path: i.label, reason: e.to_string(), what: Unread::Picked(pick) }),
                }
            }
        } else {
            for some in folders.chunks_mut(32) {
                let found = all(some.iter().map(|f| sftp.metadata(f.remote.as_str())).collect()).await;
                for (f, m) in some.iter_mut().zip(found) {
                    (_, f.mtime, f.mode) = m.map(|m| facts_there(&m)).unwrap_or_default();
                }
            }
            for some in chunks(items, 32) {
                let found = all(some.iter().map(|(i, _)| sftp.metadata(i.remote.as_str())).collect()).await;
                for ((mut i, pick), m) in some.into_iter().zip(found) {
                    match m {
                        Ok(m) => {
                            (i.size, i.mtime, i.mode) = facts_there(&m);
                            self.waiting.push(i);
                        }
                        Err(e) => wrong.push((pick, e)),
                    }
                }
            }
        }
        // Riprovando, le cartelle sono quelle del primo elenco.
        if first {
            self.folders = folders;
        }
        for (pick, e) in wrong {
            self.trouble(conn, pick.path.clone(), e.to_string(), Unread::Picked(pick)).await?;
        }
        Ok(())
    }

    // ---- preparazione ----

    /// Guarda che cosa c'è già sul server. `Some` se prima serve una risposta.
    async fn look(&mut self, conn: &Conn, from: &Conn, to: &Putter<'_>, flow: &Flow<'_>, answer: &Answer) -> Res<Option<Report>> {
        let paths: Vec<_> = self.waiting.iter().map(|i| i.remote.clone()).collect();
        let goals = to.look(&paths, !self.syncing()).await;
        if goals.iter().any(Result::is_err) && !alive(conn).await {
            return Err("Connessione chiusa".into());
        }
        let place = |c: &Conn| c.info().iter().map(|i| (i.host.clone(), i.port)).collect::<Vec<_>>();
        let same = place(conn) == place(from);
        // I nomi possono passare da un link: contano i percorsi veri.
        let (source, dest) = (from.sftp().await?, conn.sftp().await?);
        let mut twins = vec![];
        for some in self.waiting.iter().zip(&goals).collect::<Vec<_>>().chunks(32) {
            twins.extend(all(some.iter().map(|(i, g)| async move {
                let (Some((p, _)), Ok(g)) = (i.origin.as_ref().filter(|_| same), g) else { return false };
                if g.old.is_none() || g.is(p) {
                    return g.is(p);
                }
                let (a, b) = tokio::join!(source.canonicalize(p.as_str()), dest.canonicalize(g.path.as_str()));
                matches!((a, b), (Ok(a), Ok(b)) if a == b)
            }).collect()).await);
        }
        for ((mut i, g), twin) in std::mem::take(&mut self.waiting).into_iter().zip(goals).zip(twins) {
            // Scrivendo senza protezione si svuoterebbe proprio ciò che si sta leggendo.
            let g = g.and_then(|g| if twin { Err("Partenza e destinazione sono lo stesso file".into()) } else { Ok(g) });
            match g {
                Ok(g) => {
                    i.existed.get_or_insert(g.old.is_some());
                    i.goal = Some(g);
                    self.waiting.push(i);
                }
                Err(e) => {
                    let e = e.strip_prefix(&format!("{}: ", i.remote)).unwrap_or(&e).to_string();
                    flow.mark(i.id, State::Failed, &e);
                    self.failed.push((i, e));
                }
            }
        }
        self.rest = answer.rest.or(self.rest);
        let rest = self.rest;
        let old = |i: &Item| i.goal.as_ref().and_then(|g| g.old.as_ref()).filter(|_| i.existed == Some(true) && !i.decided).cloned();
        let rule = |i: &Item| answer.each.get(&i.label).copied().or(rest);
        let clash: Vec<_> = self.waiting.iter().filter(|i| rule(i).is_none())
            .filter_map(|i| old(i).map(|o| Clash { path: i.label.clone(), size: i.size, mtime: i.mtime, old_size: o.len(), old_mtime: o.mtime })).collect();
        if !clash.is_empty() {
            return Ok(Some(Report { clash, ..self.report() }));
        }
        for mut i in std::mem::take(&mut self.waiting) {
            if let Some(o) = old(&i) {
                i.decided = true;
                let skip = match rule(&i) {
                    Some(Exists::Skip) => true,
                    // La data si legge dal disco: senza "conserva" quella dell'elenco non c'è.
                    Some(Exists::Newer) => i.origin.as_ref().map_or_else(|| std::fs::metadata(&i.local).ok().and_then(|m| facts(&m).1), |o| o.1) <= o.mtime,
                    _ => false,
                };
                if skip {
                    self.kept += 1;
                    flow.mark(i.id, State::Skipped, "");
                    flow.progress(|p| {
                        p.total -= i.size;
                        p.files -= 1;
                    });
                    continue;
                }
                i.both = rule(&i) == Some(Exists::Both);
            }
            self.waiting.push(i);
        }
        // Chi si può solo sovrascrivere va detto prima di cominciare; dopo, si chiede alla fine.
        if !self.started {
            let goals = self.waiting.iter().filter(|i| !i.both && !i.direct).filter_map(|i| i.goal.as_ref());
            let ask: BTreeSet<_> = to.unsafe_ones(goals).await?.into_iter().map(|g| g.path.clone()).collect();
            if !ask.is_empty() {
                let (asked, waiting) = std::mem::take(&mut self.waiting).into_iter().partition(|i| ask.contains(&i.remote));
                (self.asked, self.waiting) = (asked, waiting);
                return Ok(Some(self.report()));
            }
        }
        Ok(None)
    }

    async fn folders(&mut self, conn: &Conn, sftp: &SftpSession, flow: &Flow<'_>) -> Res<()> {
        if !self.up() {
            let dest = match &self.way {
                Way::Down(_, dest) => dest.clone(),
                Way::Sync { local, .. } => {
                    std::fs::create_dir_all(local).map_err(err)?;
                    local.clone()
                }
                Way::Up(..) | Way::Cross(..) => return Ok(()),
            };
            for i in 0..self.folders.len() {
                if self.folders[i].ready {
                    continue;
                }
                let (into, name) = (self.folders[i].into, self.folders[i].name.clone());
                if self.syncing() {
                    let f = &mut self.folders[i];
                    // Se non si può creare lo diranno i file che contiene.
                    f.created = std::fs::create_dir(&f.local).is_ok();
                    f.ready = true;
                    continue;
                }
                // Una cartella può ricevere un altro nome: chi sta dentro segue quello vero.
                let path = disk::free(into.map_or(&dest, |i| &self.folders[i].local), &name, |p| std::fs::create_dir(p))?;
                self.note(into, None, &self.folders[i].remote.clone(), &name, &path);
                self.folders[i].local = path;
                (self.folders[i].created, self.folders[i].ready) = (true, true);
            }
            return Ok(());
        }
        let follow = !self.syncing();
        let mut bad: Vec<(String, String)> = vec![];
        let mut deep: Vec<_> = (0..self.folders.len()).map(|i| (self.folders[i].remote.matches('/').count(), i)).collect();
        deep.sort();
        for level in deep.chunk_by(|a, b| a.0 == b.0) {
            for some in level.chunks(32) {
                flow.check().await?;
                let made = all(some.iter().map(|(_, i)| {
                    let path = self.folders[*i].remote.as_str();
                    // Dentro una cartella che non va, o dietro un link, non si crea nulla.
                    let inside = bad.iter().any(|(b, _)| below(path, b));
                    async move { if inside { Ok(false) } else { ensure_dir(sftp, path, follow).await } }
                }).collect()).await;
                for ((_, i), made) in some.iter().zip(made) {
                    match made {
                        Ok(new) => self.folders[*i].created |= new,
                        Err(e) if !alive(conn).await => return Err(e),
                        Err(e) => bad.push((self.folders[*i].remote.clone(), e)),
                    }
                }
            }
        }
        self.folders.iter_mut().for_each(|f| f.ready = true);
        if !bad.is_empty() {
            for i in std::mem::take(&mut self.waiting) {
                match bad.iter().find(|(b, _)| below(&i.remote, b)) {
                    Some((_, e)) => {
                        flow.mark(i.id, State::Failed, e);
                        self.failed.push((i, e.clone()));
                    }
                    None => self.waiting.push(i),
                }
            }
        }
        Ok(())
    }

    /// Tiene conto di dove è finito un elemento scaricato.
    fn note(&mut self, into: Option<usize>, id: Option<usize>, remote: &str, name: &str, path: &Path) {
        let now = path.file_name().unwrap_or_default().to_string_lossy();
        if now != name {
            self.renamed.push((remote.into(), now.into_owned()));
        }
        if into.is_none() {
            // Prima le cartelle, poi i file, come sono stati scelti.
            self.saved.push((id.map_or(0, |i| i + 1), path.into()));
        }
    }

    // ---- copia ----

    async fn copy(&mut self, conn: &Conn, from: &Conn, to: &Putter<'_>, flow: &Flow<'_>) -> Res<()> {
        let waiting = std::mem::take(&mut self.waiting);
        if waiting.is_empty() {
            return Ok(());
        }
        let (big, small): (VecDeque<_>, VecDeque<_>) = waiting.into_iter().partition(|i| i.size > BIG);
        let workers = TOGETHER.min(big.len() + small.len());
        let crew = Crew { t: self, conn, from, to, flow, pool: Mutex::new(Pool { big, small, workers, ..Default::default() }) };
        all((0..workers).map(|_| crew.work()).collect()).await;
        // Quelli che il server non ha voluto aprire insieme agli altri: ora uno alla volta.
        let alone = {
            let mut p = crew.pool.lock().unwrap();
            p.workers = 1;
            // Se la linea è caduta in `small` c'è ancora chi non era partito.
            let later = std::mem::take(&mut p.later);
            p.small.extend(later);
            p.stop.is_none() && !p.small.is_empty()
        };
        if alone {
            crew.work().await;
        }
        let p = crew.pool.into_inner().unwrap();
        self.waiting = p.back.into_iter().chain(p.big).chain(p.small).collect();
        self.failed.extend(p.failed);
        self.asked.extend(p.asked);
        self.missed.extend(p.missed);
        for (i, path) in p.saved {
            self.note(i.into, Some(i.id), &i.remote, &i.name, &path);
        }
        match p.stop {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    /// Date e permessi delle cartelle create, per ultimi: scriverci dentro ne cambia la data,
    /// e in una cartella di sola lettura non si potrebbe scrivere.
    async fn dress(&self, sftp: &SftpSession) {
        let mut made: Vec<_> = self.folders.iter().filter(|f| f.created && (f.mtime.is_some() || f.mode.is_some())).collect();
        // Dalla più interna: una cartella chiusa nasconde quelle che contiene.
        made.sort_by_key(|f| std::cmp::Reverse(self.depth(f)));
        if !self.up() {
            return made.iter().for_each(|f| dress(&f.local, f.mtime, f.mode));
        }
        for level in made.chunk_by(|a, b| a.remote.matches('/').count() == b.remote.matches('/').count()) {
            for some in level.chunks(32) {
                all(some.iter().map(|f| sftp.set_metadata(f.remote.as_str(), FileAttributes { permissions: f.mode, atime: f.mtime, mtime: f.mtime, ..Default::default() })).collect()).await;
            }
        }
    }
}

impl Transfer {
    fn depth(&self, f: &Folder) -> usize {
        if self.up() { f.remote.matches('/').count() } else { f.local.components().count() }
    }

    /// Ridà al proprietario l'accesso alle cartelle create, dalla più esterna: dopo la copia torna quello giusto.
    async fn undress(&self, sftp: &SftpSession) -> Res<()> {
        let mut made: Vec<_> = self.folders.iter().filter(|f| f.created).filter_map(|f| Some((f, f.mode.filter(|m| m & 0o700 != 0o700)? | 0o700))).collect();
        made.sort_by_key(|(f, _)| self.depth(f));
        for (f, mode) in made {
            if !self.up() {
                dress(&f.local, None, Some(mode));
            } else if let Err(e) = sftp.set_metadata(f.remote.as_str(), FileAttributes { permissions: Some(mode), ..Default::default() }).await {
                // Un rifiuto lo diranno i file; una linea caduta no, e va rifatto.
                if !matches!(e, Error::Status(_)) {
                    return Err(err(e));
                }
            }
        }
        Ok(())
    }
}

fn below(path: &str, dir: &str) -> bool {
    path.strip_prefix(dir).is_some_and(|r| r.is_empty() || r.starts_with('/'))
}

fn chunks<T>(list: Vec<T>, n: usize) -> impl Iterator<Item = Vec<T>> {
    let mut list = list.into_iter();
    std::iter::from_fn(move || Some(list.by_ref().take(n).collect::<Vec<_>>()).filter(|c| !c.is_empty()))
}

#[derive(Default)]
struct Pool {
    big: VecDeque<Item>,
    small: VecDeque<Item>,
    /// Grandi in viaggio adesso.
    bigs: usize,
    workers: usize,
    /// Rifiutati mentre ne erano aperti altri.
    later: VecDeque<Item>,
    /// Linea caduta o annullamento: si fermano tutti.
    stop: Option<String>,
    back: Vec<Item>,
    failed: Vec<(Item, String)>,
    asked: Vec<Item>,
    missed: Vec<String>,
    saved: Vec<(Item, PathBuf)>,
}

struct Crew<'a> {
    t: &'a Transfer,
    conn: &'a Conn,
    /// Dove si legge, copiando tra due server; altrimenti è lo stesso.
    from: &'a Conn,
    to: &'a Putter<'a>,
    flow: &'a Flow<'a>,
    pool: Mutex<Pool>,
}

impl Crew<'_> {
    fn take(&self) -> Option<Item> {
        let mut p = self.pool.lock().unwrap();
        if p.stop.is_none() {
            if p.bigs < BIG_TOGETHER && !p.big.is_empty() {
                p.bigs += 1;
                return p.big.pop_front();
            }
            if let Some(i) = p.small.pop_front() {
                return Some(i);
            }
        }
        p.workers = p.workers.saturating_sub(1);
        None
    }

    async fn work(&self) {
        while let Some(mut item) = self.take() {
            self.flow.mark(item.id, State::Copying, "");
            let mut job = Job::new(self.flow);
            job.part = item.part.take();
            (job.half, job.made) = (item.half, item.made.take());
            job.alone = self.pool.lock().unwrap().workers == 1;
            let result = self.one(&mut item, &mut job).await;
            item.part = job.part.take();
            (item.half, item.made) = (job.half, job.made.take());
            // Da qui la destinazione l'abbiamo cambiata noi: riprendendo non è un conflitto.
            item.was = item.was.filter(|_| !job.touched);
            if !matches!(result, Ok((Done::Saved, _))) {
                job.back();
            }
            let stop = result.is_err() && (self.flow.cancel.load(Ordering::Relaxed) || {
                let lost = !both(self.conn, self.from).await;
                self.flow.lost.fetch_or(lost, Ordering::Relaxed);
                lost
            });
            let mut p = self.pool.lock().unwrap();
            if item.size > BIG {
                p.bigs = p.bigs.saturating_sub(1);
            }
            match result {
                Ok((Done::Saved, path)) => {
                    self.flow.mark(item.id, State::Done, "");
                    self.flow.progress(|p| {
                        p.copied += 1;
                        p.file = item.label.clone();
                    });
                    if let Some(path) = path {
                        p.saved.push((item, path));
                    }
                }
                Ok((Done::Direct, _)) => {
                    self.flow.mark(item.id, State::Waiting, "");
                    p.asked.push(item);
                }
                Ok(_) => {
                    self.flow.mark(item.id, State::Failed, TAKEN);
                    p.missed.push(item.label);
                }
                Err(e) if stop => {
                    self.flow.mark(item.id, State::Waiting, "");
                    p.stop = Some(e);
                    p.back.push(item);
                }
                // Il server non ne apre altri: si continua in meno.
                Err(_) if job.refused && !job.alone => {
                    self.flow.mark(item.id, State::Waiting, "");
                    p.later.push_back(item);
                    if p.workers > 1 {
                        p.workers -= 1;
                        return;
                    }
                }
                Err(e) => {
                    self.flow.mark(item.id, State::Failed, &e);
                    item.draft = None;
                    p.failed.push((item, e));
                }
            }
        }
    }

    async fn one(&self, item: &mut Item, job: &mut Job<'_>) -> Res<(Done, Option<PathBuf>)> {
        let Some(goal) = &item.goal else { return self.fetch(item, job).await };
        let how = How { mtime: item.mtime, mode: item.mode, direct: item.direct, both: item.both, fresh: item.existed == Some(false), was: item.was, why: if self.t.syncing() { "sync" } else { "upload" }, ..Default::default() };
        let src = match &item.origin {
            Some((path, _)) => Src::There(self.from, path),
            None => Src::File(item.local.clone()),
        };
        Ok((self.to.put(goal, &src, &how, job).await?, None))
    }

    async fn fetch(&self, item: &mut Item, job: &mut Job<'_>) -> Res<(Done, Option<PathBuf>)> {
        let into = match (&self.t.way, item.into) {
            (_, Some(i)) => self.t.folders[i].local.as_path(),
            (Way::Down(_, dest), _) => dest,
            _ => item.local.parent().ok_or("Percorso non valido")?,
        };
        let sftp = self.conn.sftp().await?;
        let mut r = sftp.open(item.remote.as_str()).await.map_err(|e| {
            job.refused |= refused(&e);
            err(e)
        })?;
        let mut from = 0;
        let mut before = None;
        if let Some(d) = &item.draft {
            let n = std::fs::metadata(d.path()).map_or(0, |m| m.len());
            let now = r.metadata().await.map_err(err)?;
            // Senza una shell bisognerebbe rileggere tutto: tanto vale ricominciare.
            if n >= WORTH && n <= now.len() {
                let theirs = head_there(self.conn, &item.remote, n).await;
                if theirs.is_some() && theirs == Some(head(tokio::fs::File::open(d.path()).await.map_err(err)?, n, job).await?) {
                    from = n;
                    before = Some(facts_there(&now));
                }
            }
        }
        let w = match &item.draft {
            Some(d) => d.again(from).map_err(err)?,
            None => {
                let (draft, w) = Draft::new(into, item.mode.is_some())?;
                item.draft = Some(draft);
                w
            }
        };
        let mut w = tokio::fs::File::from_std(w);
        let copied = async {
            if from > 0 {
                r.seek(SeekFrom::Start(from)).await.map_err(err)?;
                job.count(from);
            }
            job.copy(&mut r, &mut w).await?;
            w.flush().await.map_err(err)?;
            // La data del server ha i secondi: conta anche la lunghezza davvero ricevuta.
            if let Some(b) = before {
                if facts_there(&r.metadata().await.map_err(err)?) != b || job.mine() != b.0 {
                    return Err(CHANGED.into());
                }
            }
            Ok::<_, String>(())
        }
        .await;
        // Windows non rinomina e non elimina un file ancora aperto.
        drop(w.into_std().await);
        copied?;
        job.check().await?;
        let Some(draft) = item.draft.take() else { return Err("Percorso non valido".into()) };
        if self.t.syncing() {
            if item.was.is_some_and(|w| std::fs::symlink_metadata(&item.local).is_ok_and(|m| seen(&m) != w)) {
                return Ok((Done::Changed(None), None));
            }
            // Un file sostituito tiene i permessi che ha qui.
            let old = if item.existed == Some(true) { std::fs::metadata(&item.local).ok() } else { None };
            dress(draft.path(), item.mtime, old.map_or(item.mode, |m| facts(&m).2));
            let new = item.existed != Some(true);
            return match if new { draft.claim(&item.local) } else { draft.replace(&item.local) } {
                Err(e) if new && e.kind() == std::io::ErrorKind::AlreadyExists => Ok((Done::Exists, None)),
                r => r.map(|_| (Done::Saved, None)).map_err(err),
            };
        }
        dress(draft.path(), item.mtime, item.mode);
        let path = disk::free(into, &item.name, |p| draft.claim(p))?;
        Ok((Done::Saved, Some(path)))
    }
}

const TAKEN: &str = "A destinazione ora c'è un file diverso";
