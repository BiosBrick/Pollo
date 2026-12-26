//! Le richieste HTTP di S3 e WebDAV: poche connessioni tenute pronte, corpi di lunghezza nota e
//! nessun rinvio seguito verso altri server, che riceverebbero credenziali non loro.

use std::future::poll_fn;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use bytes::Bytes;
use hyper::body::{Body, Frame, Incoming, SizeHint};
use hyper::client::conn::http1::SendRequest;
use hyper::{HeaderMap, Method, Request, StatusCode};
use hyper_util::rt::TokioIo;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::place::{no, Fail, Got};
use crate::wire::Wire;

/// Quanto può stare fermo un collegamento, in secondi.
pub(crate) const STILL: u64 = 60;
/// Quanto può pensarci il server prima di rispondere a un lavoro lungo.
pub(crate) const LONG: u64 = 900;
/// Oltre, i server chiudono i collegamenti pronti senza dirlo.
const IDLE: Duration = Duration::from_secs(20);
/// Le risposte in XML più grandi di così non sono elenchi credibili.
const PAGE: usize = 64 << 20;
/// Righe di un elenco, o elementi di una risposta. Contano a parte: anche di pochi byte, ognuno occupa memoria.
pub(crate) const MANY: usize = 1_000_000;

pub(crate) enum Load {
    Bytes(Bytes),
    /// A pezzi, lungo quanto detto. Se finisce prima, la richiesta si interrompe.
    Flow(mpsc::Receiver<Bytes>, u64),
}

impl Body for Load {
    type Data = Bytes;
    type Error = std::io::Error;

    fn poll_frame(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        match &mut *self {
            Load::Bytes(b) if b.is_empty() => Poll::Ready(None),
            Load::Bytes(b) => Poll::Ready(Some(Ok(Frame::data(std::mem::take(b))))),
            Load::Flow(_, 0) => Poll::Ready(None),
            Load::Flow(rx, left) => rx.poll_recv(cx).map(|b| match b {
                Some(b) if b.len() as u64 <= *left => {
                    *left -= b.len() as u64;
                    Some(Ok(Frame::data(b)))
                }
                _ => Some(Err(std::io::Error::other("interrotto"))),
            }),
        }
    }

    fn is_end_stream(&self) -> bool {
        self.size_hint().exact() == Some(0)
    }

    fn size_hint(&self) -> SizeHint {
        SizeHint::with_exact(match self {
            Load::Bytes(b) => b.len() as u64,
            Load::Flow(_, left) => *left,
        })
    }
}

type Line = SendRequest<Load>;

pub(crate) struct Web {
    pub wire: Wire,
    /// Il server, come va scritto nelle richieste.
    pub host: String,
    idle: Mutex<Vec<(Line, Instant)>>,
}

pub(crate) struct Reply {
    pub status: StatusCode,
    pub headers: HeaderMap,
    body: Incoming,
    line: Option<Line>,
    web: Arc<Web>,
}

impl Web {
    pub fn new(wire: Wire) -> Arc<Self> {
        let s = &wire.session;
        let host = if s.host.contains(':') { format!("[{}]", s.host) } else { s.host.clone() };
        let usual = if wire.open() { 80 } else { 443 };
        let host = if s.port == usual { host } else { format!("{host}:{}", s.port) };
        Arc::new(Web { wire, host, idle: Mutex::default() })
    }

    async fn dial(&self) -> Result<Line, String> {
        let mut pipe = self.wire.tcp(self.wire.session.port).await?;
        if !self.wire.open() {
            pipe = self.wire.secure(pipe).await?;
        }
        let (line, conn) = hyper::client::conn::http1::Builder::new().max_buf_size(256 * 1024).handshake(TokioIo::new(pipe)).await.map_err(|e| e.to_string())?;
        tokio::spawn(async move { drop(conn.await) });
        Ok(line)
    }

    /// Il primo collegamento: dice perché non riesce, e chiede del certificato.
    pub async fn greet(&self) -> Result<(), String> {
        loop {
            match self.dial().await {
                Ok(line) => {
                    self.idle.lock().unwrap().push((line, Instant::now()));
                    return Ok(());
                }
                Err(e) => self.wire.trust(e).await?,
            }
        }
    }

    fn ready(&self, fresh: Duration) -> Option<Line> {
        let mut idle = self.idle.lock().unwrap();
        idle.retain(|(l, at)| l.is_ready() && at.elapsed() < IDLE);
        let i = idle.iter().rposition(|(_, at)| at.elapsed() < fresh)?;
        Some(idle.swap_remove(i).0)
    }

    /// Manda una richiesta e aspetta l'inizio della risposta. `target` è già codificato.
    pub async fn send(self: &Arc<Self>, method: &Method, target: &str, headers: &[(String, String)], load: Load, wait: u64) -> Got<Reply> {
        self.wire.guard(self.send_now(method, target, headers, load, wait)).await?
    }

    /// Come [`send`](Self::send), ma parte anche a luogo chiuso.
    pub async fn send_now(self: &Arc<Self>, method: &Method, target: &str, headers: &[(String, String)], load: Load, wait: u64) -> Got<Reply> {
        let make = |load: Load| {
            let mut r = Request::builder().method(method).uri(target).header("host", &self.host).header("user-agent", "Shellhen").header("accept-encoding", "identity");
            for (k, v) in headers {
                r = r.header(k, v);
            }
            if load.size_hint().exact() != Some(0) || matches!(*method, Method::PUT | Method::POST) {
                r = r.header("content-length", load.size_hint().lower());
            }
            r.body(load).or_else(|e| no(format!("Richiesta non valida: {e}")))
        };
        // Ripetere queste non cambia nulla; un corpo a pezzi invece non si può rimandare.
        let (keep, again) = match load {
            Load::Bytes(b) => (Some(b.clone()), matches!(method.as_str(), "GET" | "HEAD" | "PROPFIND" | "PUT")),
            flow => {
                let line = self.fresh().await?;
                return self.ask(line, make(flow)?, wait).await.map_err(|(f, _)| f);
            }
        };
        let bytes = || Load::Bytes(keep.clone().unwrap_or_default());
        if let Some(line) = self.ready(if again { IDLE } else { Duration::from_secs(3) }) {
            match self.ask(line, make(bytes())?, wait).await {
                Ok(r) => return Ok(r),
                // Il server aveva già chiuso quel collegamento.
                Err((_, unsent)) if unsent || again => {}
                Err((f, _)) => return Err(f),
            }
        }
        let line = self.fresh().await?;
        self.ask(line, make(bytes())?, wait).await.map_err(|(f, _)| f)
    }

    async fn fresh(&self) -> Got<Line> {
        self.dial().await.map_err(|_| Fail::Lost)
    }

    /// Nell'errore: la richiesta non è mai partita?
    async fn ask(self: &Arc<Self>, mut line: Line, r: Request<Load>, wait: u64) -> Result<Reply, (Fail, bool)> {
        let r = tokio::time::timeout(Duration::from_secs(wait), async {
            line.ready().await.map_err(|e| (e, true))?;
            line.send_request(r).await.map_err(|e| { let c = e.is_canceled(); (e, c) })
        });
        match r.await {
            Ok(Ok(r)) => {
                let (head, body) = r.into_parts();
                Ok(Reply { status: head.status, headers: head.headers, body, line: Some(line), web: self.clone() })
            }
            Ok(Err((e, unsent))) => Err((self.wire.blame(e).await, unsent)),
            Err(_) => Err((self.wire.blame("tempo scaduto").await, false)),
        }
    }
}

impl Reply {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name)?.to_str().ok()
    }

    /// Il prossimo pezzo; `None` in fondo, e il collegamento torna pronto.
    pub async fn more(&mut self) -> Got<Option<Bytes>> {
        let web = self.web.clone();
        loop {
            let next = tokio::time::timeout(Duration::from_secs(STILL), poll_fn(|cx| Pin::new(&mut self.body).poll_frame(cx)));
            match web.wire.guard(next).await? {
                Ok(Some(Ok(f))) => {
                    if let Ok(b) = f.into_data() {
                        return Ok(Some(b));
                    }
                }
                Ok(None) => {
                    if let Some(l) = self.line.take() {
                        web.idle.lock().unwrap().push((l, Instant::now()));
                    }
                    return Ok(None);
                }
                Ok(Some(Err(e))) => return Err(web.wire.guard(web.wire.blame(e)).await?),
                Err(_) => return Err(web.wire.guard(web.wire.blame("tempo scaduto")).await?),
            }
        }
    }

    pub async fn text(&mut self) -> Got<String> {
        let mut all = vec![];
        while let Some(b) = self.more().await? {
            all.extend_from_slice(&b);
            if all.len() > PAGE {
                return no("Risposta del server troppo lunga");
            }
        }
        Ok(String::from_utf8_lossy(&all).into_owned())
    }
}

/// Un corpo mandato mentre arriva: la risposta si legge quando è partito tutto.
pub(crate) struct Sending {
    to: Option<mpsc::Sender<Bytes>>,
    task: JoinHandle<Got<Reply>>,
    left: u64,
}

pub(crate) const GROWN: &str = "Il file di partenza è cambiato durante la copia";

impl Sending {
    pub fn start(web: &Arc<Web>, method: Method, target: String, headers: Vec<(String, String)>, size: u64) -> Self {
        let (to, rx) = mpsc::channel(4);
        let web = web.clone();
        // La durata totale dipende dal file: chi scrive controlla che non resti fermo.
        let task = tokio::spawn(async move { web.send(&method, &target, &headers, Load::Flow(rx, size), 7 * 86_400).await });
        Sending { to: Some(to), task, left: size }
    }

    /// `Some`: il server ha risposto prima della fine, di solito un rifiuto.
    pub async fn put(&mut self, data: Bytes) -> Got<Option<Reply>> {
        if data.len() as u64 > self.left {
            return no(GROWN);
        }
        self.left -= data.len() as u64;
        let Some(to) = &self.to else { return no("") };
        match tokio::time::timeout(Duration::from_secs(STILL), to.send(data)).await {
            Ok(Ok(())) => Ok(None),
            Ok(Err(_)) => self.reply().await.map(Some),
            Err(_) => Err(Fail::Lost),
        }
    }

    async fn reply(&mut self) -> Got<Reply> {
        self.to = None;
        match tokio::time::timeout(Duration::from_secs(LONG), &mut self.task).await {
            Ok(Ok(r)) => r,
            _ => Err(Fail::Lost),
        }
    }

    pub async fn end(mut self) -> Got<Reply> {
        if self.left > 0 {
            return no(GROWN);
        }
        self.reply().await
    }
}

/// Una copia lasciata a metà non deve arrivare in fondo per conto suo.
impl Drop for Sending {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Codifica un valore per un indirizzo: restano com'erano solo lettere, cifre e `-._~`.
pub(crate) fn encode(text: &str, slash: bool) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) || slash && b == b'/' {
            out.push(b as char);
        } else {
            out += &format!("%{b:02X}");
        }
    }
    out
}

/// Il contrario di [`encode`]. `None` se non è UTF-8.
pub(crate) fn decode(text: &str) -> Option<String> {
    let (b, mut out, mut i) = (text.as_bytes(), vec![], 0);
    while i < b.len() {
        let hex = |i: usize| (*b.get(i)? as char).to_digit(16);
        match (b[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(a), Some(c)) => {
                out.push((a * 16 + c) as u8);
                i += 3;
            }
            (c, ..) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

/// Un elemento XML: il nome senza prefisso, il testo e gli elementi dentro.
#[derive(Default, Debug)]
pub(crate) struct Node {
    pub name: String,
    pub text: String,
    pub kids: Vec<Node>,
}

impl Node {
    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> {
        self.kids.iter().filter(move |k| k.name.eq_ignore_ascii_case(name))
    }

    pub fn get(&self, name: &str) -> Option<&Node> {
        self.kids.iter().find(|k| k.name.eq_ignore_ascii_case(name))
    }

    pub fn say(&self, name: &str) -> Option<&str> {
        self.get(name).map(|k| k.text.as_str())
    }
}

fn plain(text: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find('&') {
        out += &rest[..i];
        let (name, after) = rest[i + 1..].split_once(';')?;
        out.push(match name {
            "amp" => '&',
            "lt" => '<',
            "gt" => '>',
            "quot" => '"',
            "apos" => '\'',
            n => char::from_u32(match n.strip_prefix("#x").or(n.strip_prefix("#X")) {
                Some(h) => u32::from_str_radix(h, 16).ok()?,
                None => n.strip_prefix('#')?.parse().ok()?,
            })?,
        });
        rest = after;
    }
    Some(out + rest)
}

/// Legge un documento XML e ne dà la radice. Le entità definite nel documento non esistono:
/// chi le usa non è un server di file. `None` se non è scritto bene, è tagliato o ha più di [`MANY`] elementi.
pub(crate) fn xml(text: &str) -> Option<Node> {
    let mut open = vec![Node::default()];
    let (mut rest, mut left) = (text.trim_start_matches('\u{feff}'), MANY);
    while let Some(i) = rest.find('<') {
        open.last_mut()?.text += &plain(&rest[..i])?;
        rest = &rest[i..];
        if let Some(r) = rest.strip_prefix("<![CDATA[") {
            let (data, after) = r.split_once("]]>")?;
            open.last_mut()?.text += data;
            rest = after;
            continue;
        }
        if let Some(r) = rest.strip_prefix("<!--") {
            rest = r.split_once("-->")?.1;
            continue;
        }
        // Una parentesi angolare può stare anche in un attributo.
        let mut quoted = None;
        let end = rest.char_indices().find(|&(_, c)| match quoted {
            Some(q) => {
                if c == q {
                    quoted = None;
                }
                false
            }
            None => {
                if c == '"' || c == '\'' {
                    quoted = Some(c);
                }
                c == '>'
            }
        })?.0;
        let tag = &rest[1..end];
        rest = &rest[end + 1..];
        if tag.starts_with(['?', '!']) {
            continue;
        }
        let local = |t: &str| t.split([' ', '\t', '\r', '\n', '/']).next().and_then(|n| n.rsplit(':').next()).unwrap_or("").to_string();
        if let Some(t) = tag.strip_prefix('/') {
            let done = open.pop()?;
            if done.name != local(t) || open.is_empty() {
                return None;
            }
            open.last_mut()?.kids.push(done);
            continue;
        }
        left = left.checked_sub(1)?;
        let node = Node { name: local(tag), ..Default::default() };
        if tag.ends_with('/') {
            open.last_mut()?.kids.push(node);
        } else if open.len() < 64 {
            open.push(node);
        } else {
            return None;
        }
    }
    let mut root = open.pop()?;
    if !open.is_empty() || root.kids.len() != 1 { None } else { root.kids.pop() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indirizzi_con_caratteri_strani() {
        for (t, e) in [("a b", "a%20b"), ("caffè/è", "caff%C3%A8%2F%C3%A8"), ("100%+&=?#~", "100%25%2B%26%3D%3F%23~"), ("日本", "%E6%97%A5%E6%9C%AC")] {
            assert_eq!(encode(t, false), e);
            assert_eq!(decode(e).as_deref(), Some(t));
        }
        assert_eq!(encode("/a/b c", true), "/a/b%20c");
        assert_eq!(decode("%"), Some("%".into()));
        assert_eq!(decode("50%é"), Some("50%é".into()));
        assert_eq!(decode("%FF"), None);
    }

    #[test]
    fn xml_dei_server() {
        let n = xml("<?xml version=\"1.0\"?>\n<!-- ciao --><D:a xmlns:D='x>y'><D:b/><D:b k=\"/\"> 1 &amp; &#x32;&#51; </D:b><c><![CDATA[<x>]]></c></D:a>\n").unwrap();
        assert_eq!(n.name, "a");
        assert_eq!(n.all("b").map(|b| b.text.as_str()).collect::<Vec<_>>(), ["", " 1 & 23 "]);
        assert_eq!(n.say("c"), Some("<x>"));
        for t in ["", "ciao", "<a>", "<a></b>", "<a/><b/>", "</a>", "<a>&nota;</a>", "<a>&", "<a", "<a b='>"] {
            assert!(xml(t).is_none(), "{t}");
        }
        assert!(xml(&"<a>".repeat(100_000)).is_none());
        // Pochi byte per elemento diventerebbero molta memoria.
        let many = |n: usize| xml(&format!("<a>{}</a>", "<b/>".repeat(n)));
        assert!(many(1000).is_some_and(|a| a.kids.len() == 1000) && many(MANY).is_none());
    }
}
