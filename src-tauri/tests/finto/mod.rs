//! Server SFTP in memoria: fa a comando ciò che un vero `sshd` non fa, come nomi
//! impossibili su questo disco, file di altri utenti, disco pieno e linea tagliata
//! a una certa richiesta. Funziona anche su Windows.
#![allow(dead_code)]

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::server::{Auth, ChannelOpenHandle, Msg, Session as Ssh};
use russh::{Channel, ChannelId};
use russh_sftp::protocol::{Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, Packet, SftpHandle, SftpString, Status, StatusCode, Version};
use shellhen_lib::files::Report;
use shellhen_lib::past::Past;
use shellhen_lib::queue::{self, Control, Transfer};
use shellhen_lib::ssh::{connect, Answer, Conn, Env, Hop};
use shellhen_lib::store::Session;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;

/// L'utente connesso e il suo gruppo.
pub const ME: u32 = 1000;
const DIR: u32 = 0o040000;
const FILE: u32 = 0o100000;
const LINK: u32 = 0o120000;

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub data: Vec<u8>,
    /// Tipo e permessi, come in `stat`.
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub mtime: u32,
    /// Cambia se il file viene sostituito da un altro, resta se viene riscritto.
    pub ino: u32,
}

#[derive(Default)]
pub struct Disk {
    pub nodes: BTreeMap<String, Node>,
    /// Richieste ricevute, in ordine.
    pub log: Vec<String>,
    /// Richieste da rifiutare, per nome.
    pub refuse: HashSet<&'static str>,
    pub posix_rename: bool,
    /// Accetta comandi, e non solo SFTP.
    pub shell: bool,
    /// Rifiuta ogni comando ripetendolo nell'errore, come PowerShell e alcune shell ristrette.
    pub repeats: bool,
    /// Byte ancora liberi; assente se lo spazio non finisce.
    pub free: Option<u64>,
    /// Taglia la linea a questa richiesta (da 1), prima oppure dopo averla eseguita.
    pub cut: Option<(usize, bool)>,
    /// Prima di tagliare aspetta questo: ciò che è in viaggio andrebbe perso, un po' sì e un po' no.
    pub cut_when: Option<Box<dyn Fn() -> bool + Send + Sync>>,
    /// Byte di file davvero letti e scritti.
    pub moved: usize,
    /// Quanti file si possono tenere aperti insieme; assente se non c'è un limite.
    pub max_open: Option<usize>,
    /// Il numero più alto di file aperti insieme.
    pub most_open: usize,
    /// Avvisi arrivati alla persona.
    pub notices: Vec<String>,
    /// Eseguito a questa richiesta, prima di servirla: un altro utente che lavora insieme a noi.
    #[allow(clippy::type_complexity)]
    pub meanwhile: Option<(usize, Box<dyn FnOnce(&mut Disk) + Send>)>,
    open: HashMap<Vec<u8>, u32>,
    listed: HashMap<Vec<u8>, String>,
    last: u32,
}

impl Disk {
    pub fn new() -> Self {
        let mut d = Disk { posix_rename: true, shell: true, ..Default::default() };
        d.dir("/");
        d.dir("/dati");
        d
    }

    fn put(&mut self, path: &str, data: &[u8], mode: u32, uid: u32) {
        self.last += 1;
        self.nodes.insert(path.into(), Node { data: data.into(), mode, uid, gid: uid, mtime: 1_700_000_000, ino: self.last });
    }

    pub fn dir(&mut self, path: &str) {
        self.put(path, b"", DIR | 0o755, ME);
    }

    pub fn file(&mut self, path: &str, data: &[u8]) {
        self.put(path, data, FILE | 0o644, ME);
    }

    /// Riscrive un file che resta lo stesso, anche per chi lo sta leggendo.
    pub fn file_in_place(&mut self, path: &str, data: &[u8]) {
        let n = self.nodes.get_mut(path).unwrap();
        (n.data, n.mtime) = (data.into(), n.mtime + 60);
    }

    pub fn owned(&mut self, path: &str, data: &[u8], mode: u32, uid: u32) {
        self.put(path, data, FILE | mode, uid);
    }

    pub fn link(&mut self, path: &str, to: &str) {
        self.put(path, to.as_bytes(), LINK | 0o777, ME);
    }

    pub fn data(&self, path: &str) -> &[u8] {
        &self.nodes[path].data
    }

    /// Nomi dentro una cartella.
    pub fn names(&self, dir: &str) -> Vec<String> {
        let base = if dir == "/" { "/".into() } else { format!("{dir}/") };
        self.nodes.keys().filter_map(|p| p.strip_prefix(&base)).filter(|n| !n.is_empty() && !n.contains('/')).map(String::from).collect()
    }

    /// Segue i link delle cartelle attorno, non quello finale.
    fn place(&self, path: &str) -> String {
        match path.rsplit_once('/') {
            Some((dir, name)) if !dir.is_empty() => format!("{}/{name}", self.resolve(dir).trim_end_matches('/')),
            _ => path.into(),
        }
    }

    fn resolve(&self, path: &str) -> String {
        let mut path = if path == "." || path.is_empty() { "/".to_string() } else { path.to_string() };
        for _ in 0..10 {
            path = self.place(&path);
            match self.nodes.get(&path) {
                Some(n) if n.mode & 0o170000 == LINK => {
                    let to = String::from_utf8(n.data.clone()).unwrap();
                    path = if to.starts_with('/') { to } else { format!("{}/{to}", parent(&path).trim_end_matches('/')) };
                }
                _ => break,
            }
        }
        path
    }

    fn may_write(&self, path: &str) -> bool {
        self.nodes.get(path).is_some_and(|n| {
            let bit = if n.uid == ME { 0o200 } else if n.gid == ME { 0o020 } else { 0o002 };
            n.mode & bit != 0
        })
    }

    fn by_ino(&mut self, ino: u32) -> Option<&mut Node> {
        self.nodes.values_mut().find(|n| n.ino == ino)
    }

    fn change(n: &mut Node, a: &FileAttributes) -> Result<(), StatusCode> {
        if let Some(size) = a.size {
            n.data.resize(size as usize, 0);
        }
        if let Some(p) = a.permissions {
            if n.uid != ME {
                return Err(StatusCode::PermissionDenied);
            }
            n.mode = n.mode & 0o170000 | p & 0o7777;
        }
        if let Some(t) = a.mtime {
            n.mtime = t;
        }
        if let (Some(uid), Some(gid)) = (a.uid, a.gid) {
            // Solo root può cambiare proprietario; il gruppo deve essere uno dei propri.
            if uid != n.uid || gid != n.gid && gid != ME {
                return Err(StatusCode::PermissionDenied);
            }
            n.gid = gid;
        }
        Ok(())
    }

    fn mv(&mut self, from: &str, to: &str, over: bool) -> Result<(), StatusCode> {
        if !self.nodes.contains_key(from) {
            return Err(StatusCode::NoSuchFile);
        }
        if !self.may_write(&parent(from)) || !self.may_write(&parent(to)) {
            return Err(StatusCode::PermissionDenied);
        }
        if self.nodes.get(to).is_some_and(|n| !over || n.mode & 0o170000 == DIR) {
            return Err(StatusCode::Failure);
        }
        let n = self.nodes.remove(from).unwrap();
        self.nodes.insert(to.into(), n);
        Ok(())
    }
}

/// Il testo tra apici come lo legge una shell.
fn unquoted(text: &str) -> String {
    let (mut out, mut inside, mut chars) = (String::new(), false, text.chars());
    while let Some(c) = chars.next() {
        match c {
            '\'' => inside = !inside,
            '\\' if !inside => out.extend(chars.next()),
            c => out.push(c),
        }
    }
    out
}

fn parent(path: &str) -> String {
    match path.rfind('/') {
        Some(i) if i > 0 => path[..i].into(),
        _ => "/".into(),
    }
}

pub type Shared = Arc<Mutex<Disk>>;

struct Sftp {
    disk: Shared,
    cut: Arc<Notify>,
}

fn ok(id: u32) -> Status {
    Status { id, status_code: StatusCode::Ok, error_message: "Ok".into(), language_tag: "".into() }
}

fn attrs(n: &Node) -> FileAttributes {
    FileAttributes { size: Some(n.data.len() as u64), uid: Some(n.uid), gid: Some(n.gid), permissions: Some(n.mode), atime: Some(n.mtime), mtime: Some(n.mtime), ..Default::default() }
}

impl Sftp {
    /// Serve una richiesta; la linea può cadere prima o dopo che sia stata eseguita.
    async fn serve<T>(&self, name: &'static str, about: &str, f: impl FnOnce(&mut Disk) -> Result<T, StatusCode>) -> Result<T, StatusCode> {
        let (result, cut, when) = {
            let mut d = self.disk.lock().unwrap();
            d.log.push(format!("{name} {about}").trim().to_string());
            let n = d.log.len();
            if d.meanwhile.as_ref().is_some_and(|(at, _)| *at == n) {
                (d.meanwhile.take().unwrap().1)(&mut d);
            }
            let cut = d.cut.filter(|(at, _)| *at == n);
            let result = match cut {
                Some((_, false)) => None,
                _ if d.refuse.contains(name) => Some(Err(StatusCode::PermissionDenied)),
                _ => Some(f(&mut d)),
            };
            (result, cut.is_some(), cut.and_then(|_| d.cut_when.take()))
        };
        if cut {
            // Se non succede mai si taglia lo stesso: la prova dirà cosa mancava.
            let ready = async { while when.as_ref().is_some_and(|w| !w()) { tokio::time::sleep(Duration::from_millis(5)).await } };
            let _ = tokio::time::timeout(Duration::from_secs(20), ready).await;
            self.cut.notify_one();
            std::future::pending::<()>().await;
        }
        result.unwrap()
    }
}

impl russh_sftp::server::Handler for Sftp {
    type Error = StatusCode;

    fn unimplemented(&self) -> StatusCode {
        StatusCode::OpUnsupported
    }

    async fn init(&mut self, _: u32, _: HashMap<String, String>) -> Result<Version, StatusCode> {
        let mut v = Version::new();
        if self.disk.lock().unwrap().posix_rename {
            v.extensions.insert("posix-rename@openssh.com".into(), "1".into());
        }
        Ok(v)
    }

    async fn open(&mut self, id: u32, filename: SftpString, flags: OpenFlags, a: FileAttributes) -> Result<Handle, StatusCode> {
        let path = filename.to_string_lossy().into_owned();
        let kind = if flags.contains(OpenFlags::EXCLUDE) { "create" } else if flags.contains(OpenFlags::WRITE) { "write-open" } else { "open" };
        self.serve(kind, &path.clone(), |d| {
            if d.max_open.is_some_and(|m| d.open.len() >= m) {
                return Err(StatusCode::Failure);
            }
            // Con EXCL un link, anche rotto, conta come un file che esiste già.
            let to = if flags.contains(OpenFlags::EXCLUDE) { path.clone() } else { d.resolve(&path) };
            let found = d.nodes.contains_key(&to);
            if flags.contains(OpenFlags::EXCLUDE) && found {
                return Err(StatusCode::Failure);
            }
            if !found {
                if !flags.contains(OpenFlags::CREATE) {
                    return Err(StatusCode::NoSuchFile);
                }
                if !d.may_write(&parent(&to)) {
                    return Err(StatusCode::PermissionDenied);
                }
                d.owned(&to, b"", a.permissions.unwrap_or(0o666) & 0o7777 & !0o022, ME);
            } else if flags.contains(OpenFlags::WRITE) && !d.may_write(&to) {
                return Err(StatusCode::PermissionDenied);
            }
            if d.nodes[&to].mode & 0o170000 == DIR {
                return Err(StatusCode::Failure);
            }
            if kind == "open" && d.nodes[&to].uid == ME && d.nodes[&to].mode & 0o400 == 0 {
                return Err(StatusCode::PermissionDenied);
            }
            if flags.contains(OpenFlags::TRUNCATE) {
                let freed = d.nodes[&to].data.len() as u64;
                d.nodes.get_mut(&to).unwrap().data.clear();
                d.free = d.free.map(|f| f + freed);
            }
            let ino = d.nodes[&to].ino;
            d.last += 1;
            let handle = d.last.to_be_bytes().to_vec();
            d.open.insert(handle.clone(), ino);
            d.most_open = d.most_open.max(d.open.len());
            Ok(Handle { id, handle: handle.into() })
        })
        .await
    }

    async fn close(&mut self, id: u32, handle: SftpHandle) -> Result<Status, StatusCode> {
        self.serve("close", "", |d| {
            d.open.remove(handle.as_bytes());
            d.listed.remove(handle.as_bytes());
            Ok(ok(id))
        })
        .await
    }

    async fn read(&mut self, id: u32, handle: SftpHandle, offset: u64, len: u32) -> Result<Data, StatusCode> {
        self.serve("read", "", |d| {
            let ino = *d.open.get(handle.as_bytes()).ok_or(StatusCode::Failure)?;
            let data = &d.by_ino(ino).ok_or(StatusCode::Failure)?.data;
            let from = (offset as usize).min(data.len());
            let part = data[from..data.len().min(from + len as usize)].to_vec();
            d.moved += part.len();
            if part.is_empty() { Err(StatusCode::Eof) } else { Ok(Data { id, data: part }) }
        })
        .await
    }

    async fn write(&mut self, id: u32, handle: SftpHandle, offset: u64, data: Vec<u8>) -> Result<Status, StatusCode> {
        self.serve("write", "", |d| {
            let ino = *d.open.get(handle.as_bytes()).ok_or(StatusCode::Failure)?;
            let free = d.free;
            let n = d.by_ino(ino).ok_or(StatusCode::Failure)?;
            let end = offset as usize + data.len();
            let more = end.saturating_sub(n.data.len()) as u64;
            // Disco pieno: come un vero disco scrive ciò che può, poi dà errore.
            let short = free.map_or(0, |f| more.saturating_sub(f)) as usize;
            let part = &data[..data.len().saturating_sub(short)];
            let end = offset as usize + part.len();
            if n.data.len() < end {
                n.data.resize(end, 0);
            }
            n.data[offset as usize..end].copy_from_slice(part);
            n.mtime = 1_800_000_000;
            // Scrivere toglie setuid e setgid.
            n.mode &= !0o6000;
            d.moved += data.len().saturating_sub(short);
            d.free = free.map(|f| f - (more - short as u64));
            if short > 0 { Err(StatusCode::Failure) } else { Ok(ok(id)) }
        })
        .await
    }

    async fn lstat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusCode> {
        let p = path.to_string_lossy().into_owned();
        self.serve("lstat", &p.clone(), |d| d.nodes.get(&d.place(&p)).map(|n| Attrs { id, attrs: attrs(n) }).ok_or(StatusCode::NoSuchFile)).await
    }

    async fn stat(&mut self, id: u32, path: SftpString) -> Result<Attrs, StatusCode> {
        let p = path.to_string_lossy().into_owned();
        self.serve("stat", &p.clone(), |d| d.nodes.get(&d.resolve(&p)).map(|n| Attrs { id, attrs: attrs(n) }).ok_or(StatusCode::NoSuchFile)).await
    }

    async fn fstat(&mut self, id: u32, handle: SftpHandle) -> Result<Attrs, StatusCode> {
        self.serve("fstat", "", |d| {
            let ino = *d.open.get(handle.as_bytes()).ok_or(StatusCode::Failure)?;
            d.by_ino(ino).map(|n| Attrs { id, attrs: attrs(n) }).ok_or(StatusCode::Failure)
        })
        .await
    }

    async fn setstat(&mut self, id: u32, path: SftpString, a: FileAttributes) -> Result<Status, StatusCode> {
        let p = path.to_string_lossy().into_owned();
        self.serve("setstat", &p.clone(), |d| {
            let to = d.resolve(&p);
            Disk::change(d.nodes.get_mut(&to).ok_or(StatusCode::NoSuchFile)?, &a).map(|_| ok(id))
        })
        .await
    }

    async fn fsetstat(&mut self, id: u32, handle: SftpHandle, a: FileAttributes) -> Result<Status, StatusCode> {
        self.serve("fsetstat", "", |d| {
            let ino = *d.open.get(handle.as_bytes()).ok_or(StatusCode::Failure)?;
            Disk::change(d.by_ino(ino).ok_or(StatusCode::Failure)?, &a).map(|_| ok(id))
        })
        .await
    }

    async fn opendir(&mut self, id: u32, path: SftpString) -> Result<Handle, StatusCode> {
        let p = path.to_string_lossy().into_owned();
        self.serve("opendir", &p.clone(), |d| {
            let to = d.resolve(&p);
            if d.nodes.get(&to).ok_or(StatusCode::NoSuchFile)?.mode & 0o170000 != DIR {
                return Err(StatusCode::Failure);
            }
            d.last += 1;
            let handle = d.last.to_be_bytes().to_vec();
            d.listed.insert(handle.clone(), to);
            Ok(Handle { id, handle: handle.into() })
        })
        .await
    }

    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, StatusCode> {
        self.serve("readdir", "", |d| {
            // Svuotato alla prima lettura: la seconda dice che è finita.
            let dir = d.listed.get_mut(handle.as_bytes()).map(std::mem::take).filter(|p| !p.is_empty()).ok_or(StatusCode::Eof)?;
            let base = if dir == "/" { String::new() } else { dir.clone() };
            let files = d.names(&dir).into_iter().map(|n| File::new(n.as_str(), attrs(&d.nodes[&format!("{base}/{n}")]))).collect();
            Ok(Name { id, files })
        })
        .await
    }

    async fn remove(&mut self, id: u32, filename: SftpString) -> Result<Status, StatusCode> {
        let p = filename.to_string_lossy().into_owned();
        self.serve("remove", &p.clone(), |d| {
            if !d.may_write(&parent(&p)) {
                return Err(StatusCode::PermissionDenied);
            }
            let gone = d.nodes.remove(&p).ok_or(StatusCode::NoSuchFile)?;
            d.free = d.free.map(|f| f + gone.data.len() as u64);
            Ok(ok(id))
        })
        .await
    }

    async fn mkdir(&mut self, id: u32, path: SftpString, _: FileAttributes) -> Result<Status, StatusCode> {
        let p = path.to_string_lossy().into_owned();
        self.serve("mkdir", &p.clone(), |d| {
            if d.nodes.contains_key(&p) {
                return Err(StatusCode::Failure);
            }
            d.dir(&p);
            Ok(ok(id))
        })
        .await
    }

    async fn realpath(&mut self, id: u32, path: SftpString) -> Result<Name, StatusCode> {
        let p = path.to_string_lossy().into_owned();
        self.serve("realpath", &p.clone(), |d| Ok(Name { id, files: vec![File::dummy(d.resolve(&p))] })).await
    }

    async fn rename(&mut self, id: u32, from: SftpString, to: SftpString) -> Result<Status, StatusCode> {
        let (a, b) = (from.to_string_lossy().into_owned(), to.to_string_lossy().into_owned());
        self.serve("rename", &format!("{a} {b}"), |d| d.mv(&a, &b, false).map(|_| ok(id))).await
    }

    async fn extended(&mut self, id: u32, request: String, data: Vec<u8>) -> Result<Packet, StatusCode> {
        if request != "posix-rename@openssh.com" {
            return Err(StatusCode::OpUnsupported);
        }
        let n = u32::from_be_bytes(data[..4].try_into().unwrap()) as usize;
        let (a, b) = (String::from_utf8(data[4..4 + n].into()).unwrap(), String::from_utf8(data[8 + n..].into()).unwrap());
        self.serve("posix-rename", &format!("{a} {b}"), |d| d.mv(&a, &b, true).map(|_| Packet::Status(ok(id)))).await
    }
}

struct Server {
    disk: Shared,
    cut: Arc<Notify>,
    channels: HashMap<ChannelId, Channel<Msg>>,
}

impl russh::server::Handler for Server {
    type Error = russh::Error;

    async fn auth_password(&mut self, _: &str, _: &str) -> Result<Auth, Self::Error> {
        Ok(Auth::Accept)
    }

    async fn channel_open_session(&mut self, channel: Channel<Msg>, reply: ChannelOpenHandle, _: &mut Ssh) -> Result<(), Self::Error> {
        self.channels.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    /// Capisce solo i comandi dell'app: la domanda "ci sei?", l'impronta di un inizio di file
    /// e il travaso, che fa come lo script vero.
    async fn exec_request(&mut self, id: ChannelId, data: &[u8], session: &mut Ssh) -> Result<(), Self::Error> {
        if !self.disk.lock().unwrap().shell {
            return session.channel_failure(id);
        }
        session.channel_success(id)?;
        if self.disk.lock().unwrap().repeats {
            session.extended_data(id, 1, [b"comando non ammesso: ", data, b"\n"].concat())?;
            session.exit_status_request(id, 1)?;
            session.eof(id)?;
            return session.close(id);
        }
        let text = unquoted(std::str::from_utf8(data).unwrap());
        let out = if text.contains("echo \"@${x}i\"") {
            Some("Benvenuto!\n@si\n".to_string())
        } else if text.contains("sha256sum") {
            let f = text.split_once("f='").unwrap().1.split_once('\'').unwrap().0;
            let n: usize = text.split_once(" n=").unwrap().1.lines().next().unwrap().parse().unwrap();
            let mut d = self.disk.lock().unwrap();
            d.log.push(format!("impronta {f} {n}"));
            let mark = d.nodes.get(f).map(|x| shellhen_lib::put::mark(&x.data[..n.min(x.data.len())])).unwrap_or_default();
            Some(format!("Benvenuto!\n@{mark}  -\n"))
        } else {
            let part = |k: &str| text.split_once(&format!("{k}='")).unwrap().1.split_once('\'').unwrap().0.to_string();
            let (n, f) = (part("n"), part("f"));
            let size = text.split_once(" s=").unwrap().1.lines().next().unwrap().to_string();
            let mut d = self.disk.lock().unwrap();
            d.log.push(format!("travaso {n} {f}"));
            let at = d.log.len();
            if d.meanwhile.as_ref().is_some_and(|(i, _)| *i == at) {
                (d.meanwhile.take().unwrap().1)(&mut d);
            }
            let cut = d.cut.filter(|(i, _)| *i == at);
            let word = if cut == Some((at, false)) {
                ""
            } else if !d.nodes.contains_key(&n) || !d.may_write(&f) {
                "@no"
            } else if !size.is_empty() && size != d.nodes[&f].data.len().to_string() {
                "@cambiato"
            } else {
                let new = d.nodes.remove(&n).unwrap().data;
                let to = d.nodes.get_mut(&f).unwrap();
                to.data = new;
                to.mode &= !0o6000;
                "@fatto"
            };
            if cut.is_some() {
                self.cut.notify_one();
                None
            } else {
                Some(format!("Benvenuto!\n{word}\n"))
            }
        };
        if let Some(out) = out {
            session.data(id, out.into_bytes())?;
            session.exit_status_request(id, 0)?;
            session.eof(id)?;
            session.close(id)?;
        }
        Ok(())
    }

    async fn subsystem_request(&mut self, id: ChannelId, _: &str, session: &mut Ssh) -> Result<(), Self::Error> {
        let channel = self.channels.remove(&id).unwrap();
        session.channel_success(id)?;
        russh_sftp::server::run(channel.into_stream(), Sftp { disk: self.disk.clone(), cut: self.cut.clone() }).await;
        Ok(())
    }
}

/// Passaggio verso `port` che aggiunge `rtt` a ogni andata e ritorno, come un server lontano.
/// Ritarda i dati senza rallentarli: le richieste mandate insieme arrivano insieme.
pub async fn far(port: u16, rtt: Duration) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((a, _)) = l.accept().await {
            let b = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            a.set_nodelay(true).unwrap();
            b.set_nodelay(true).unwrap();
            let ((ar, aw), (br, bw)) = (a.into_split(), b.into_split());
            for (mut r, mut w) in [(ar, bw), (br, aw)] {
                let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<(tokio::time::Instant, Vec<u8>)>();
                tokio::spawn(async move {
                    let mut buf = vec![0; 64 * 1024];
                    while let Ok(n @ 1..) = r.read(&mut buf).await {
                        let _ = tx.send((tokio::time::Instant::now() + rtt / 2, buf[..n].to_vec()));
                    }
                });
                tokio::spawn(async move {
                    while let Some((when, data)) = rx.recv().await {
                        tokio::time::sleep_until(when).await;
                        if w.write_all(&data).await.is_err() {
                            break;
                        }
                    }
                });
            }
        }
    });
    at
}

/// Avvia il server e apre una connessione. La cartella serve solo per `known_hosts`.
pub async fn connected(disk: &Shared) -> Arc<Conn> {
    connected_far(disk, Duration::ZERO).await
}

/// Come [`connected`], con un server lontano.
pub async fn connected_far(disk: &Shared, rtt: Duration) -> Arc<Conn> {
    let mut config = russh::server::Config::default();
    config.keys = vec![russh::keys::PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519).unwrap()];
    config.auth_rejection_time = Duration::from_millis(10);
    let config = Arc::new(config);
    // Poco spazio tra i due, come può capitare su Windows: chi scrive aspetta spesso che l'altro legga.
    let s = tokio::net::TcpSocket::new_v4().unwrap();
    s.set_send_buffer_size(16 * 1024).unwrap();
    s.set_recv_buffer_size(16 * 1024).unwrap();
    s.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let l = s.listen(16).unwrap();
    let mut port = l.local_addr().unwrap().port();
    if !rtt.is_zero() {
        port = far(port, rtt).await;
    }
    let cut = Arc::new(Notify::new());
    let handler = Server { disk: disk.clone(), cut: cut.clone(), channels: HashMap::new() };
    tokio::spawn(async move {
        let (stream, _) = l.accept().await.unwrap();
        let (_handle, session) = russh::server::start_stream(config, stream, handler).await.unwrap();
        // Uscendo si chiude la linea, come quando cade la rete.
        tokio::select! { _ = session => {} _ = cut.notified() => {} }
    });
    let dir = tempfile::tempdir().unwrap();
    let ask = Arc::new(|_| Box::pin(async { Some(Answer { values: vec!["".into()], remember: false }) }) as _);
    let d = disk.clone();
    let notice = Arc::new(move |m| d.lock().unwrap().notices.push(m));
    let env = Env { ask, known_hosts: dir.path().join("known"), use_agent: false, notice, mode: Default::default() };
    let session = Session { id: "f".into(), host: "127.0.0.1".into(), port, user: "u".into(), auth: "password".into(), ..Default::default() };
    connect(vec![Hop { session, secret: Some("x".into()) }], env).await.unwrap()
}

pub fn shared(d: Disk) -> Shared {
    Arc::new(Mutex::new(d))
}

pub fn big(seed: u32) -> Vec<u8> {
    (0..3_000_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8 ^ seed as u8).collect()
}

pub async fn go(t: &mut Transfer, c: &Conn, answer: queue::Answer) -> Report {
    t.run(c, &AtomicBool::new(false), &Control::default(), &|_| {}, &answer).await.unwrap()
}

pub fn remember(c: &Conn, dir: &Path, key: Result<[u8; 32], String>) {
    let p = Past { dir: dir.into(), id: "1".into(), address: "io@finto:22".into(), key: Arc::new(move || key.clone()) };
    assert!(c.past.set(p).is_ok());
}
