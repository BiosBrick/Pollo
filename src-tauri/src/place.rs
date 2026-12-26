//! Un posto che non parla SFTP, visto dal resto dell'app come se lo parlasse.
//!
//! Chi copia, modifica, sincronizza e conserva le versioni usa sempre una sessione SFTP. Per
//! un posto diverso basta scrivere un [`Place`]: [`serve`] risponde al suo posto a una sessione
//! che resta dentro l'app, e coda, conferme e controlli sono gli stessi.

use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex as Lock};
use std::time::Duration;

use bytes::Bytes;
use russh_sftp::protocol::{Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, Packet, SftpHandle, SftpString, StatusCode, Version};
use tokio::io::{split, AsyncReadExt, AsyncWriteExt, DuplexStream};
use serde::Serialize;
use tokio::sync::{mpsc, oneshot, watch, Mutex, OwnedSemaphorePermit, Semaphore};

use crate::ssh::Link;

pub enum Fail {
    /// Il posto ha risposto di no.
    Said(StatusCode, String),
    /// Non ha risposto: è caduta la linea.
    Lost,
}

pub type Got<T> = Result<T, Fail>;

pub fn no<T>(why: impl Into<String>) -> Got<T> {
    Err(Fail::Said(StatusCode::Failure, why.into()))
}

/// Il motivo più comune per cui non si può: il nome non c'è, o non è permesso.
pub fn said<T>(code: StatusCode, why: impl Into<String>) -> Got<T> {
    Err(Fail::Said(code, why.into()))
}

/// Che cosa sa fare un luogo di soli file. Ciò che manca l'interfaccia lo spegne, con il motivo.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Can {
    /// "s3", "webdav" oppure "ftp"
    pub kind: &'static str,
    /// La cartella più alta che si può aprire.
    pub top: String,
    /// I file hanno permessi che si possono cambiare.
    pub modes: bool,
    /// Un file copiato può tenere la sua data.
    pub dates: bool,
    /// Le cartelle si possono rinominare.
    pub folders: bool,
    /// Si continua una copia rimasta a metà.
    pub resume: bool,
    /// Un file prende il suo nome solo quando è arrivato tutto: non servono copie di lavoro.
    pub whole: bool,
    /// Ciò che passa si può leggere lungo la strada.
    pub open: bool,
}

/// Percorso assoluto senza `.`, `..` e barre doppie; se è relativo parte da `base`.
pub fn tidy(base: &str, path: &str) -> String {
    let mut out: Vec<&str> = vec![];
    let from = if path.starts_with('/') { "" } else { base };
    for part in from.split('/').chain(path.split('/')) {
        match part {
            "" | "." => {}
            ".." => drop(out.pop()),
            p => out.push(p),
        }
    }
    format!("/{}", out.join("/"))
}

/// Dati di un file dove non ci sono proprietari né permessi: valori fissi, uguali per tutti.
pub fn plain(dir: bool, size: u64, mtime: Option<u32>) -> FileAttributes {
    FileAttributes { size: Some(size), permissions: Some(if dir { 0o040755 } else { 0o100644 }), atime: mtime, mtime, ..Default::default() }
}

/// Un nome che si può mostrare e ritrovare.
pub fn fair(name: &str) -> bool {
    !name.contains('\u{fffd}') && crate::files::safe_name(name)
}

/// Come si comincia a scrivere.
pub enum Start {
    /// Solo se il nome è libero; con i permessi, se detti.
    New(Option<u32>),
    /// Il file c'è, e si svuota.
    Over,
    /// Il file c'è, e si continua dalla fine.
    After,
}

pub trait Place: Send + Sync + 'static {
    type Reader: Reader;
    type Writer: Writer;
    /// Percorso assoluto senza link; `.` è la cartella di partenza.
    fn real(&self, path: &str) -> impl Future<Output = Got<Vec<u8>>> + Send;
    fn stat(&self, path: &str, follow: bool) -> impl Future<Output = Got<FileAttributes>> + Send;
    fn list(&self, path: &str) -> impl Future<Output = Got<Vec<File>>> + Send;
    fn change(&self, path: &str, to: FileAttributes) -> impl Future<Output = Got<()>> + Send;
    fn mkdir(&self, path: &str) -> impl Future<Output = Got<()>> + Send;
    fn rmdir(&self, path: &str) -> impl Future<Output = Got<()>> + Send;
    fn remove(&self, path: &str) -> impl Future<Output = Got<()>> + Send;
    /// `over`: prende il posto di un file che c'è già.
    fn rename(&self, from: &str, to: &str, over: bool) -> impl Future<Output = Got<()>> + Send;
    fn read(&self, path: &str, from: u64) -> impl Future<Output = Got<Self::Reader>> + Send;
    /// `size`: quanto sarà lungo, se si sa.
    fn write(&self, path: &str, how: Start, size: Option<u64>) -> impl Future<Output = Got<Self::Writer>> + Send;
}

pub trait Reader: Send + 'static {
    /// `None` solo se il file è arrivato fino in fondo.
    fn more(&mut self) -> impl Future<Output = Got<Option<Bytes>>> + Send;
    fn stop(self) -> impl Future<Output = ()> + Send;
}

pub trait Writer: Send + 'static {
    fn put(&mut self, data: Vec<u8>) -> impl Future<Output = Got<()>> + Send;
    /// Riesce solo se è stato scritto tutto.
    fn end(self) -> impl Future<Output = Got<()>> + Send;
    /// Il file è intero e lungo `size`: chiudendolo può prendere il suo nome. Serve dove [`Can::whole`],
    /// perché una sessione chiude un file allo stesso modo anche quando rinuncia.
    fn seal(&mut self, _size: u64) -> Got<()> {
        said(StatusCode::OpUnsupported, "")
    }
    /// Se non c'è ancora con il suo nome, ciò che se ne sa.
    fn attrs(&self) -> Option<FileAttributes> {
        None
    }
}

/// File aperti insieme: ognuno occupa una sessione, e i server ne concedono di solito dieci in tutto.
const OPEN: usize = 6;
/// Richieste in corso insieme.
const BUSY: usize = 128;

enum What<P: Place> {
    Read { from: Option<P::Reader>, at: u64, kept: Vec<u8>, ended: bool },
    Write { to: P::Writer, at: u64 },
    Dir(Vec<File>),
}

struct Open<P: Place> {
    path: String,
    what: Mutex<Option<What<P>>>,
    _turn: Option<OwnedSemaphorePermit>,
}

struct Desk<P: Place> {
    place: P,
    open: Lock<HashMap<Vec<u8>, Arc<Open<P>>>>,
    turns: Arc<Semaphore>,
    last: AtomicU32,
}

fn text(p: &SftpString) -> String {
    p.to_string_lossy().into_owned()
}

/// I due nomi di una `posix-rename@openssh.com`.
fn pair(data: &[u8]) -> Option<(String, String)> {
    let one = |d: &[u8]| {
        let n = u32::from_be_bytes(d.get(..4)?.try_into().ok()?) as usize;
        Some((String::from_utf8_lossy(d.get(4..4usize.checked_add(n)?)?).into_owned(), 4 + n))
    };
    let (a, n) = one(data)?;
    Some((a, one(&data[n..])?.0))
}

/// Risponde per `place` a una sessione SFTP, che parla dall'altro capo. `link`: la linea che si
/// chiude insieme a lui, e che lo ferma se si chiude prima.
pub fn serve<P: Place>(place: P, link: Option<Arc<Link>>) -> DuplexStream {
    let (ours, theirs) = tokio::io::duplex(256 * 1024);
    let desk = Arc::new(Desk { place, open: Default::default(), turns: Arc::new(Semaphore::new(OPEN)), last: AtomicU32::new(0) });
    tokio::spawn(desk.run(ours, link));
    theirs
}

impl<P: Place> Desk<P> {
    async fn run(self: Arc<Self>, stream: DuplexStream, link: Option<Arc<Link>>) {
        let (mut r, mut w) = split(stream);
        let (out, mut replies) = mpsc::unbounded_channel::<Packet>();
        let (dead, mut gone) = watch::channel(false);
        let mut quit = gone.clone();
        tokio::spawn(async move {
            loop {
                let p = tokio::select! { p = replies.recv() => p, _ = quit.changed() => None };
                let Some(Ok(data)) = p.map(Bytes::try_from) else { break };
                if w.write_all(&data).await.is_err() {
                    break;
                }
            }
        });
        let dead = Arc::new(dead);
        let room = Arc::new(Semaphore::new(BUSY));
        // Le richieste sullo stesso percorso vanno in ordine, come le ha mandate chi copia; le altre insieme.
        let mut tails: HashMap<String, oneshot::Receiver<()>> = HashMap::new();
        loop {
            let next = async {
                let mut data = vec![0; r.read_u32().await.ok()? as usize];
                r.read_exact(&mut data).await.ok()?;
                Packet::try_from(&mut Bytes::from(data)).ok()
            };
            // Con la linea caduta anche la sessione deve cadere: un "no" vorrebbe dire un'altra cosa.
            let ended = async { if let Some(l) = &link { l.ended().await } else { std::future::pending().await } };
            let Some(p) = (tokio::select! { p = next => p, _ = gone.changed() => None, _ = ended => None }) else { break };
            if tails.len() > 256 {
                tails.retain(|_, t| matches!(t.try_recv(), Err(oneshot::error::TryRecvError::Empty)));
            }
            let mut before = vec![];
            let mut after = vec![];
            for path in self.about(&p) {
                let (tx, rx) = oneshot::channel::<()>();
                before.extend(tails.insert(path, rx));
                after.push(tx);
            }
            let Ok(turn) = room.clone().acquire_owned().await else { break };
            let (desk, out, dead, link) = (self.clone(), out.clone(), dead.clone(), link.clone());
            tokio::spawn(async move {
                for b in before {
                    let _ = b.await;
                }
                let id = p.get_request_id();
                match desk.answer(p).await {
                    Ok(p) => drop(out.send(p)),
                    Err(Fail::Said(code, why)) => drop(out.send(Packet::status(id, code, if why.is_empty() { code.to_string() } else { why }.as_str(), ""))),
                    Err(Fail::Lost) => {
                        // Prima che la sessione cada: chi chiede perché deve già saperlo.
                        if let Some(l) = &link {
                            l.shut();
                        }
                        let _ = dead.send(true);
                    }
                }
                drop((after, turn));
            });
        }
        // Chi si ferma qui non risponde più a nessuno.
        if let Some(l) = &link {
            l.shut();
        }
        self.open.lock().unwrap().clear();
        let _ = dead.send(true);
    }

    fn opened(&self, h: &SftpHandle) -> Got<Arc<Open<P>>> {
        self.open.lock().unwrap().get(h.as_bytes()).cloned().ok_or(Fail::Said(StatusCode::Failure, String::new()))
    }

    /// I percorsi di cui parla una richiesta.
    fn about(&self, p: &Packet) -> Vec<String> {
        let file = |h: &SftpHandle| self.opened(h).map(|o| vec![o.path.clone()]).unwrap_or_default();
        match p {
            Packet::Open(x) => vec![text(&x.filename)],
            Packet::Close(x) => file(&x.handle),
            Packet::Read(x) => file(&x.handle),
            Packet::Write(x) => file(&x.handle),
            Packet::Fstat(x) => file(&x.handle),
            Packet::FSetStat(x) => file(&x.handle),
            Packet::ReadDir(x) => file(&x.handle),
            Packet::Lstat(x) => vec![text(&x.path)],
            Packet::Stat(x) => vec![text(&x.path)],
            Packet::SetStat(x) => vec![text(&x.path)],
            Packet::OpenDir(x) => vec![text(&x.path)],
            Packet::MkDir(x) => vec![text(&x.path)],
            Packet::RmDir(x) => vec![text(&x.path)],
            Packet::Remove(x) => vec![text(&x.filename)],
            Packet::Rename(x) => two(text(&x.oldpath), text(&x.newpath)),
            Packet::Extended(x) => pair(&x.data).map(|(a, b)| two(a, b)).unwrap_or_default(),
            _ => vec![],
        }
    }

    fn keep(&self, id: u32, path: String, what: What<P>, turn: Option<OwnedSemaphorePermit>) -> Packet {
        let handle = self.last.fetch_add(1, Ordering::Relaxed).to_be_bytes().to_vec();
        self.open.lock().unwrap().insert(handle.clone(), Arc::new(Open { path, what: Mutex::new(Some(what)), _turn: turn }));
        Handle { id, handle: handle.into() }.into()
    }

    async fn answer(&self, p: Packet) -> Got<Packet> {
        let id = p.get_request_id();
        let done = |()| Packet::status(id, StatusCode::Ok, "", "");
        Ok(match p {
            Packet::Init(_) => {
                let mut v = Version::new();
                v.extensions.insert("posix-rename@openssh.com".into(), "1".into());
                v.into()
            }
            Packet::Open(x) => {
                // Chi copia sa rallentare, se un file non si apre perché ce ne sono già troppi.
                let turn = tokio::time::timeout(Duration::from_secs(2), self.turns.clone().acquire_owned()).await;
                let Ok(Ok(turn)) = turn else { return no("Troppi file aperti insieme: riprova tra poco") };
                let (path, f, size) = (text(&x.filename), x.pflags, x.attrs.size);
                let what = if !f.contains(OpenFlags::WRITE) {
                    What::Read { from: Some(self.place.read(&path, 0).await?), at: 0, kept: vec![], ended: false }
                } else if f.contains(OpenFlags::EXCLUDE) {
                    What::Write { to: self.place.write(&path, Start::New(x.attrs.permissions.map(|p| p & 0o777)), size).await?, at: 0 }
                } else if f.contains(OpenFlags::CREATE) {
                    return Err(Fail::Said(StatusCode::OpUnsupported, String::new()));
                } else if f.contains(OpenFlags::TRUNCATE) {
                    What::Write { to: self.place.write(&path, Start::Over, size).await?, at: 0 }
                } else {
                    let at = self.place.stat(&path, true).await?.len();
                    What::Write { to: self.place.write(&path, Start::After, size).await?, at }
                };
                self.keep(id, path, what, Some(turn))
            }
            Packet::Read(x) => {
                let file = self.opened(&x.handle)?;
                let mut what = file.what.lock().await;
                let Some(What::Read { from, at, kept, ended }) = what.as_mut() else { return no("") };
                if x.offset != *at {
                    // Chi legge chiede in anticipo anche oltre la fine.
                    if *ended && x.offset > *at {
                        return Err(Fail::Said(StatusCode::Eof, String::new()));
                    }
                    if let Some(old) = from.take() {
                        old.stop().await;
                    }
                    kept.clear();
                    (*at, *ended) = (x.offset, false);
                }
                let len = x.len.min(256 * 1024 - 1024) as usize;
                while kept.len() < len && !*ended {
                    let r = match from {
                        Some(r) => r,
                        None => from.insert(self.place.read(&file.path, *at + kept.len() as u64).await?),
                    };
                    match r.more().await {
                        Ok(Some(b)) => kept.extend_from_slice(&b),
                        Ok(None) => *ended = true,
                        Err(e) => {
                            *from = None;
                            return Err(e);
                        }
                    }
                }
                if kept.is_empty() {
                    return Err(Fail::Said(StatusCode::Eof, String::new()));
                }
                let rest = kept.split_off(len.min(kept.len()));
                let data = std::mem::replace(kept, rest);
                *at += data.len() as u64;
                Data { id, data }.into()
            }
            Packet::Write(x) => {
                let file = self.opened(&x.handle)?;
                let mut what = file.what.lock().await;
                let Some(What::Write { to, at }) = what.as_mut() else { return no("") };
                if x.offset != *at {
                    return no("Qui si può scrivere solo dall'inizio alla fine");
                }
                *at += x.data.len() as u64;
                to.put(x.data).await.map(done)?
            }
            Packet::Close(x) => {
                let file = self.opened(&x.handle)?;
                self.open.lock().unwrap().remove(x.handle.as_bytes());
                let what = file.what.lock().await.take();
                match what {
                    Some(What::Read { from: Some(r), .. }) => r.stop().await,
                    Some(What::Write { to, .. }) => to.end().await?,
                    _ => {}
                }
                done(())
            }
            Packet::Fstat(x) => {
                let file = self.opened(&x.handle)?;
                let what = file.what.lock().await;
                let new = if let Some(What::Write { to, .. }) = &*what { to.attrs() } else { None };
                let mut attrs = match new {
                    Some(a) => a,
                    None => self.place.stat(&file.path, true).await?,
                };
                // Ciò che è stato mandato può non essere ancora sul disco.
                if let Some(What::Write { at, .. }) = &*what {
                    attrs.size = Some(*at);
                }
                Attrs { id, attrs }.into()
            }
            Packet::FSetStat(x) => {
                let file = self.opened(&x.handle)?;
                if let (Some(size), Some(What::Write { to, .. })) = (x.attrs.size, file.what.lock().await.as_mut()) {
                    return to.seal(size).map(done);
                }
                self.place.change(&file.path, x.attrs).await.map(done)?
            }
            Packet::OpenDir(x) => {
                let path = text(&x.path);
                let mut files = self.place.list(&path).await?;
                files.reverse();
                self.keep(id, path, What::Dir(files), None)
            }
            Packet::ReadDir(x) => {
                let file = self.opened(&x.handle)?;
                let mut what = file.what.lock().await;
                let Some(What::Dir(left)) = what.as_mut() else { return no("") };
                // Un pacchetto ha una dimensione massima.
                let (mut files, mut size) = (vec![], 0);
                while size < 128 * 1024 {
                    let Some(f) = left.pop() else { break };
                    size += 2 * f.filename.len() + 100;
                    files.push(f);
                }
                if files.is_empty() {
                    return Err(Fail::Said(StatusCode::Eof, String::new()));
                }
                Name { id, files }.into()
            }
            Packet::Lstat(x) => Attrs { id, attrs: self.place.stat(&text(&x.path), false).await? }.into(),
            Packet::Stat(x) => Attrs { id, attrs: self.place.stat(&text(&x.path), true).await? }.into(),
            Packet::SetStat(x) => self.place.change(&text(&x.path), x.attrs).await.map(done)?,
            Packet::Remove(x) => self.place.remove(&text(&x.filename)).await.map(done)?,
            Packet::MkDir(x) => self.place.mkdir(&text(&x.path)).await.map(done)?,
            Packet::RmDir(x) => self.place.rmdir(&text(&x.path)).await.map(done)?,
            Packet::RealPath(x) => Name { id, files: vec![File::dummy(&self.place.real(&text(&x.path)).await?[..])] }.into(),
            Packet::Rename(x) => self.place.rename(&text(&x.oldpath), &text(&x.newpath), false).await.map(done)?,
            Packet::Extended(x) if x.request == "posix-rename@openssh.com" => {
                let Some((from, to)) = pair(&x.data) else { return Err(Fail::Said(StatusCode::BadMessage, String::new())) };
                self.place.rename(&from, &to, true).await.map(done)?
            }
            _ => return Err(Fail::Said(StatusCode::OpUnsupported, String::new())),
        })
    }
}

fn two(a: String, b: String) -> Vec<String> {
    if a == b { vec![a] } else { vec![a, b] }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nomi_di_una_sostituzione() {
        assert_eq!(pair(b"\0\0\0\x01a\0\0\0\x02bc"), Some(("a".into(), "bc".into())));
        for bad in [&b""[..], b"\0\0\0\x05a", b"\0\0\0\x01a", b"\xff\xff\xff\xffa"] {
            assert_eq!(pair(bad), None);
        }
    }
}
