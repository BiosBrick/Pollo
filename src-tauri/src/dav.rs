//! WebDAV: le cartelle di un sito o di un cloud come Nextcloud, raggiunte con richieste HTTP.

use std::sync::Arc;


use bytes::Bytes;
use hyper::Method;
use russh_sftp::protocol::{File, FileAttributes, StatusCode};

use crate::place::{fair, no, plain, said, tidy, Can, Fail, Got, Place, Reader, Start, Writer};
use crate::put::DRAFT;
use crate::ssh::{Conn, Env, Res};
use crate::store::Session;
use crate::web::{decode, encode, xml, Load, Node, Reply, Sending, Web, GROWN, LONG, STILL};
use crate::wire::{date, Keys, Wire};

type Pairs = Vec<(String, String)>;

const ASK: &str = r#"<?xml version="1.0" encoding="utf-8"?><propfind xmlns="DAV:"><prop><resourcetype/><getcontentlength/><getlastmodified/></prop></propfind>"#;
const TAKEN: &str = "Il nome è già usato";

struct Site {
    web: Arc<Web>,
    /// Cartella di partenza, e la più alta che si apre.
    home: String,
    /// Vedi [`Can::whole`].
    whole: bool,
}

fn verb(name: &'static str) -> Method {
    Method::from_bytes(name.as_bytes()).expect("metodo valido")
}

fn refusal(r: &Reply) -> Fail {
    let (c, why) = match r.status.as_u16() {
        404 | 410 => (StatusCode::NoSuchFile, String::new()),
        401 => (StatusCode::PermissionDenied, "Il server non accetta più la password".into()),
        403 => (StatusCode::PermissionDenied, String::new()),
        409 => (StatusCode::NoSuchFile, "La cartella non esiste".into()),
        412 => (StatusCode::Failure, TAKEN.into()),
        413 => (StatusCode::Failure, "Il server non accetta file così grandi".into()),
        423 => (StatusCode::Failure, "Il file è bloccato: qualcun altro lo sta usando".into()),
        507 => (StatusCode::Failure, "Spazio esaurito sul server".into()),
        s @ 300..=399 => (StatusCode::Failure, format!("Il server rimanda a un altro indirizzo ({s}): controlla indirizzo e cartella della connessione")),
        s => (StatusCode::Failure, format!("Il server ha risposto {s} {}", r.status.canonical_reason().unwrap_or(""))),
    };
    Fail::Said(c, why)
}

/// Una voce di una risposta: percorso, cartella o file, dimensione e data.
struct Item {
    path: Option<String>,
    /// `None`: c'è, ma il server non dice che cos'è o quanto è grande.
    attrs: Option<FileAttributes>,
}

/// Il percorso scritto in una risposta, che può essere un indirizzo intero.
fn path_of(href: &str) -> Option<String> {
    let href = href.trim();
    let path = match href.split_once("://") {
        Some((_, rest)) => &rest[rest.find('/')?..],
        None => href,
    };
    decode(path.split(['?', '#']).next()?).map(|p| format!("/{}", p.trim_matches('/')))
}

fn items(x: &Node) -> Vec<Item> {
    x.all("response").filter_map(|r| {
        // Le proprietà che il server non conosce arrivano a parte, con un altro numero.
        let ok = |s: &&Node| s.say("status").is_none_or(|s| s.split_whitespace().nth(1) == Some("200"));
        let props = r.all("propstat").filter(ok).filter_map(|s| s.get("prop")).collect::<Vec<_>>();
        if props.is_empty() {
            let gone = r.say("status").is_some_and(|s| s.split_whitespace().nth(1) == Some("404"));
            return (!gone).then(|| Some(Item { path: path_of(r.say("href")?), attrs: None }))?;
        }
        let say = |n: &str| props.iter().find_map(|p| p.say(n)).filter(|t| !t.trim().is_empty());
        let dir = props.iter().filter_map(|p| p.get("resourcetype")).any(|t| t.get("collection").is_some());
        // Non sapere quanto è grande un file non vuol dire che sia vuoto.
        let size = if dir { Some(0) } else { say("getcontentlength").and_then(|s| s.trim().parse().ok()) };
        Some(Item { path: path_of(r.say("href")?), attrs: size.map(|n| plain(dir, n, say("getlastmodified").and_then(date))) })
    }).collect()
}

/// Ciò che sta in `path`, che di solito è tra le voci anche lui. Dietro un altro server i
/// percorsi possono avere un inizio diverso: allora la cartella è la voce più corta.
fn inside(all: Vec<Item>, path: &str) -> Vec<(Option<String>, Option<FileAttributes>)> {
    let known = |p: &str| all.iter().any(|i| i.path.as_deref() == Some(p));
    let path = path.trim_end_matches('/');
    let root = if path.is_empty() { "/" } else { path };
    let me = if known(root) { root.to_string() } else {
        let short = all.iter().filter_map(|i| i.path.clone()).min_by_key(String::len).unwrap_or_default();
        let above = format!("{}/", short.trim_end_matches('/'));
        if all.iter().filter_map(|i| i.path.as_ref()).all(|p| *p == short || p.starts_with(&above)) && all.iter().any(|i| i.path.as_deref() == Some(&short) && i.attrs.as_ref().is_some_and(|a| a.is_dir())) { short } else { root.into() }
    };
    all.into_iter().filter(|i| i.path.as_deref() != Some(&me)).map(|i| (i.path.and_then(|p| p.rsplit('/').next().map(String::from)), i.attrs)).collect()
}

impl Site {
    /// `dir`: le cartelle vogliono una barra in fondo.
    async fn call(&self, method: &Method, path: &str, dir: bool, extra: &[(&str, &str)], body: &'static str, wait: u64) -> Got<Reply> {
        let mut target = self.target(path, dir);
        let mut headers = self.headers().await?;
        headers.extend(extra.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        loop {
            let mut r = self.web.send(method, &target, &headers, Load::Bytes(Bytes::from_static(body.as_bytes())), wait).await?;
            let slash = format!("{target}/");
            let same = r.status.is_redirection() && r.header("location").is_some_and(|l| l == slash || l.split_once("://").is_some_and(|(_, l)| l.strip_prefix(&self.web.host).or(l.strip_prefix(&*self.web.wire.session.host)) == Some(&slash)));
            if r.status == hyper::StatusCode::UNAUTHORIZED {
                self.web.wire.refused();
            }
            if target.ends_with('/') || !same {
                return Ok(r);
            }
            r.text().await?;
            target = slash;
        }
    }

    fn target(&self, path: &str, dir: bool) -> String {
        let t = encode(path, true);
        if dir && !t.ends_with('/') { t + "/" } else { t }
    }

    /// Chi entra senza nome non ha niente da dimostrare.
    async fn headers(&self) -> Got<Pairs> {
        let user = &self.web.wire.session.user;
        if user.is_empty() {
            return Ok(vec![]);
        }
        let secret = self.web.wire.password().await?;
        let both = zeroize::Zeroizing::new(format!("{user}:{}", *secret));
        Ok(vec![("authorization".into(), format!("Basic {}", crate::proxy::base64(both.as_bytes())))])
    }

    /// Come [`call`](Self::call), per chi vuole solo sapere se è andata bene.
    async fn done(&self, method: &Method, path: &str, dir: bool, extra: &[(&str, &str)], wait: u64) -> Got<()> {
        let mut r = self.call(method, path, dir, extra, "", wait).await?;
        let status = r.status;
        r.text().await?;
        match status.as_u16() {
            // Va bene solo in parte: un elemento dentro ha detto di no.
            207 => no("Il server ne ha fatto solo una parte"),
            200..300 => Ok(()),
            _ => Err(refusal(&r)),
        }
    }

    async fn look(&self, path: &str, depth: &str, dir: bool) -> Got<Vec<Item>> {
        let mut r = self.call(&verb("PROPFIND"), path, dir, &[("depth", depth), ("content-type", "application/xml; charset=utf-8")], ASK, STILL).await?;
        if r.status.as_u16() != 207 {
            r.text().await?;
            return Err(if r.status.is_success() || r.status.as_u16() == 405 { Fail::Said(StatusCode::Failure, NOT_DAV.into()) } else { refusal(&r) });
        }
        match xml(&r.text().await?).filter(|x| x.name == "multistatus") {
            Some(x) => Ok(items(&x)),
            None => no("Il server ha dato una risposta che non si capisce"),
        }
    }

    async fn facts(&self, path: &str) -> Got<FileAttributes> {
        match self.look(path, "0", path == self.home).await?.pop() {
            Some(i) => i.attrs.map_or_else(|| said(StatusCode::PermissionDenied, "Il server non dà informazioni su questo elemento"), Ok),
            None => said(StatusCode::NoSuchFile, ""),
        }
    }

    fn at(&self, path: &str) -> String {
        tidy(&self.home, path)
    }
}

const NOT_DAV: &str = "A questo indirizzo non risponde WebDAV: controlla la cartella della connessione";

pub(crate) struct Pages {
    reply: Option<Reply>,
    /// Il server non sa partire da metà: ciò che non serve si butta via.
    skip: u64,
}

impl Reader for Pages {
    async fn more(&mut self) -> Got<Option<Bytes>> {
        let Some(r) = &mut self.reply else { return Ok(None) };
        while let Some(mut b) = r.more().await? {
            if self.skip < b.len() as u64 {
                let b = b.split_off(self.skip as usize);
                self.skip = 0;
                return Ok(Some(b));
            }
            self.skip -= b.len() as u64;
        }
        Ok(None)
    }

    async fn stop(self) {}
}

impl Place for Arc<Site> {
    type Reader = Pages;
    type Writer = Upload;

    async fn real(&self, path: &str) -> Got<Vec<u8>> {
        Ok(self.at(path).into_bytes())
    }

    async fn stat(&self, path: &str, _: bool) -> Got<FileAttributes> {
        self.facts(&self.at(path)).await
    }

    async fn list(&self, path: &str) -> Got<Vec<File>> {
        let path = self.at(path);
        let all = self.look(&path, "1", true).await?;
        if all.is_empty() {
            return no("Il server ha dato una risposta che non si capisce");
        }
        let (mut odd, mut first, mut out) = (0, String::new(), vec![]);
        for (name, attrs) in inside(all, &path) {
            match (name, attrs) {
                (Some(n), Some(a)) if fair(&n) => out.push(File::new(n, a)),
                (n, _) => {
                    odd += 1;
                    if first.is_empty() {
                        first = n.unwrap_or_else(|| "?".into());
                    }
                }
            }
        }
        self.web.wire.odd(&path, odd, &first);
        Ok(out)
    }

    async fn change(&self, _: &str, _: FileAttributes) -> Got<()> {
        said(StatusCode::OpUnsupported, "WebDAV non ha permessi né date da cambiare")
    }

    async fn mkdir(&self, path: &str) -> Got<()> {
        match self.done(&verb("MKCOL"), &self.at(path), true, &[], STILL).await {
            Err(Fail::Said(_, w)) if w.contains(" 405 ") => no(TAKEN),
            r => r,
        }
    }

    async fn rmdir(&self, path: &str) -> Got<()> {
        let path = self.at(path);
        if path == self.home {
            return no("È la cartella di partenza: non si può eliminare");
        }
        if !self.facts(&path).await?.is_dir() {
            return no("Non è una cartella");
        }
        // Per il server eliminare una cartella vuol dire eliminare anche ciò che contiene.
        if !inside(self.look(&path, "1", true).await?, &path).is_empty() {
            return no("La cartella non è vuota");
        }
        self.done(&Method::DELETE, &path, true, &[], STILL).await
    }

    async fn remove(&self, path: &str) -> Got<()> {
        let path = self.at(path);
        if self.facts(&path).await?.is_dir() {
            return no("È una cartella");
        }
        self.done(&Method::DELETE, &path, false, &[], STILL).await
    }

    async fn rename(&self, from: &str, to: &str, over: bool) -> Got<()> {
        let (from, to) = (self.at(from), self.at(to));
        let dir = self.facts(&from).await?.is_dir();
        if from == to {
            return Ok(());
        }
        if over {
            // Una cartella sostituita sparirebbe con tutto il suo contenuto.
            match self.facts(&to).await {
                Ok(a) if a.is_dir() || dir => return no(TAKEN),
                Ok(_) | Err(Fail::Said(StatusCode::NoSuchFile, _)) => {}
                Err(e) => return Err(e),
            }
        }
        let path = self.target(&to, dir);
        let full = format!("{}://{}{path}", if self.web.wire.open() { "http" } else { "https" }, self.web.host);
        let over = if over { "T" } else { "F" };
        match self.done(&verb("MOVE"), &from, dir, &[("destination", &full), ("overwrite", over)], LONG).await {
            // Dietro un altro server l'indirizzo intero può non sembrargli il suo.
            Err(Fail::Said(_, w)) if w.contains(" 502 ") => self.done(&verb("MOVE"), &from, dir, &[("destination", &path), ("overwrite", over)], LONG).await,
            r => r,
        }
    }

    async fn read(&self, path: &str, from: u64) -> Got<Pages> {
        let range = format!("bytes={from}-");
        let extra = [("range", range.as_str())];
        let mut r = self.call(&Method::GET, &self.at(path), false, if from > 0 { &extra } else { &[] }, "", STILL).await?;
        match r.status.as_u16() {
            416 => {
                r.text().await?;
                Ok(Pages { reply: None, skip: 0 })
            }
            206 if from > 0 => Ok(Pages { reply: Some(r), skip: 0 }),
            200 => Ok(Pages { reply: Some(r), skip: from }),
            _ => {
                r.text().await?;
                Err(refusal(&r))
            }
        }
    }

    async fn write(&self, path: &str, how: Start, size: Option<u64>) -> Got<Upload> {
        let path = self.at(path);
        let Some(size) = size else { return no("Serve sapere prima quanto è lungo il file") };
        let mut headers = self.headers().await?;
        match how {
            Start::After => return said(StatusCode::OpUnsupported, "Con WebDAV non si può continuare un file"),
            Start::New(_) => {
                // Le copie di lavoro hanno un nome che non può esserci già.
                if !path.rsplit('/').next().unwrap_or("").starts_with(DRAFT) {
                    match self.facts(&path).await {
                        Err(Fail::Said(StatusCode::NoSuchFile, _)) => {}
                        Err(e) => return Err(e),
                        Ok(_) => return no(TAKEN),
                    }
                }
                headers.push(("if-none-match".into(), "*".into()));
            }
            Start::Over => {
                if self.facts(&path).await?.is_dir() {
                    return no("È una cartella");
                }
            }
        }
        let mut w = Upload { site: self.clone(), target: self.target(&path, false), headers, size, sent: 0, hold: Bytes::new(), go: None, sealed: false };
        if !self.whole {
            w.start();
        }
        Ok(w)
    }
}

/// Un file in arrivo. Dove prende subito il suo nome, l'ultimo pezzo parte solo quando è sicuro.
pub(crate) struct Upload {
    site: Arc<Site>,
    target: String,
    headers: Pairs,
    size: u64,
    sent: u64,
    hold: Bytes,
    go: Option<Sending>,
    sealed: bool,
}

async fn judge(mut r: Reply) -> Got<()> {
    r.text().await?;
    if r.status.is_success() && r.status.as_u16() != 207 { Ok(()) } else { Err(refusal(&r)) }
}

impl Upload {
    fn start(&mut self) -> &mut Sending {
        let me = &self.site;
        self.go.get_or_insert_with(|| Sending::start(&me.web, Method::PUT, self.target.clone(), std::mem::take(&mut self.headers), self.size))
    }

    async fn push(&mut self, data: Bytes) -> Got<()> {
        match self.start().put(data).await? {
            None => Ok(()),
            Some(r) => {
                judge(r).await?;
                no("Il server ha risposto prima di ricevere tutto il file")
            }
        }
    }
}

impl Writer for Upload {
    async fn put(&mut self, data: Vec<u8>) -> Got<()> {
        self.sent += data.len() as u64;
        if self.sent > self.size {
            return no(GROWN);
        }
        let data = if self.site.whole { std::mem::replace(&mut self.hold, data.into()) } else { data.into() };
        if data.is_empty() { Ok(()) } else { self.push(data).await }
    }

    fn seal(&mut self, size: u64) -> Got<()> {
        self.sealed = size == self.sent && size == self.size;
        if self.sealed { Ok(()) } else { no(GROWN) }
    }

    fn attrs(&self) -> Option<FileAttributes> {
        Some(plain(false, self.sent, None))
    }

    async fn end(mut self) -> Got<()> {
        if self.site.whole && !self.sealed {
            return no("La copia è stata interrotta");
        }
        let last = std::mem::take(&mut self.hold);
        if !last.is_empty() {
            self.push(last).await?;
        }
        self.start();
        match self.go.take() {
            Some(g) => judge(g.end().await?).await,
            None => Ok(()),
        }
    }
}

pub(crate) async fn open(s: &Session, way: &str, saved: Option<String>, parent: Option<Arc<Conn>>, env: &Env) -> Res<Arc<Conn>> {
    let wire = Wire::new(s.clone(), parent.clone(), env.clone()).await?;
    wire.consent(way, "Password e file viaggiano in chiaro: chi sta sulla stessa rete può leggerli e cambiarli.\n\nContinua solo su una rete di cui ti fidi. Vale per questo server, raggiunto in questo modo.").await?;
    let web = Web::new(wire);
    web.greet().await?;
    let home = tidy("/", &s.base);
    let mut keys = Keys::new(&web.wire, way, env, saved);
    loop {
        let (secret, keep) = if s.user.is_empty() { Default::default() } else { keys.next().await? };
        let mut site = Site { web: web.clone(), home: home.clone(), whole: false };
        let tell = |f| web.wire.told(f);
        let mut r = site.call(&verb("PROPFIND"), &home, true, &[("depth", "0"), ("content-type", "application/xml; charset=utf-8")], ASK, STILL).await.map_err(tell)?;
        let body = r.text().await.map_err(tell)?;
        match r.status.as_u16() {
            207 if xml(&body).is_some_and(|x| items(&x).iter().any(|i| i.attrs.as_ref().is_some_and(|a| a.is_dir()))) => {}
            401 => {
                let kinds = r.headers.get_all("www-authenticate").iter().filter_map(|v| v.to_str().ok()).collect::<Vec<_>>().join(",").to_lowercase();
                if !kinds.contains("basic") {
                    return Err("Il server chiede un tipo di accesso che qui non c'è: serve quello con nome e password (Basic)".into());
                }
                if s.user.is_empty() {
                    return Err("Il server chiede un utente: scrivilo nella connessione".into());
                }
                if !keys.again() {
                    return Err("Password non accettata".into());
                }
                continue;
            }
            404 => return Err("La cartella della connessione non esiste sul server".into()),
            200..300 | 405 | 501 => return Err(NOT_DAV.into()),
            _ => return Err(tell(refusal(&r))),
        }
        let mut r = site.call(&Method::OPTIONS, &home, true, &[], "", STILL).await.map_err(tell)?;
        r.text().await.map_err(tell)?;
        // Nextcloud e simili salvano un file solo quando è arrivato tutto, e vietano nomi come quelli delle copie di lavoro.
        let traits = r.headers.get_all("dav").iter().filter_map(|v| v.to_str().ok()).collect::<Vec<_>>().join(",").to_lowercase();
        site.whole = traits.split(',').any(|t| t.trim().starts_with("oc-") || t.trim().starts_with("nextcloud"));
        let keep = if s.user.is_empty() { web.wire.kept() } else { keys.accepted(&secret, keep) };
        let can = Can { kind: "webdav", top: home, folders: true, whole: site.whole, open: web.wire.open(), ..Default::default() };
        return crate::ssh::place(s, parent, env, web.wire.link.clone(), Arc::new(site), can, keep).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(body: &str, path: &str) -> Vec<(Option<String>, bool, u64)> {
        let x = xml(&format!("<d:multistatus xmlns:d='DAV:'>{body}</d:multistatus>")).unwrap();
        inside(items(&x), path).into_iter().map(|(n, a)| a.map_or((n.clone(), false, u64::MAX), |a| (n, a.is_dir(), a.len()))).collect()
    }

    fn one(href: &str, dir: bool, size: &str) -> String {
        let t = if dir { "<d:collection/>" } else { "" };
        format!("<d:response><d:href>{href}</d:href><d:propstat><d:prop><d:resourcetype>{t}</d:resourcetype>{size}</d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response>")
    }

    #[test]
    fn elenchi_dei_server() {
        let size = "<d:getcontentlength>12</d:getcontentlength>";
        let body = one("/dav/x/", true, "") + &one("/dav/x/a%20b%26.txt", false, size) + &one("https://casa/dav/x/s%C3%AC/", true, "");
        let want = vec![(Some("a b&.txt".into()), false, 12), (Some("sì".into()), true, 0)];
        assert_eq!(names(&body, "/dav/x"), want);
        // Dietro un altro server il percorso comincia in un altro modo.
        assert_eq!(names(&body, "/"), want);
        // Un nome che non è UTF-8 c'è, ma non si può mostrare.
        assert_eq!(names(&(one("/x", true, "") + &one("/x/%FF", false, size)), "/x"), vec![(None, false, 12)]);
        // Senza la cartella stessa, l'unica voce resta una voce.
        assert_eq!(names(&one("/x/a", false, size), "/x"), vec![(Some("a".into()), false, 12)]);
        assert_eq!(names(&one("/x/", true, ""), "/x"), vec![]);
        // Ciò che il server non fa leggere c'è lo stesso: senza dirlo l'elenco sembrerebbe completo.
        let shut = |s: &str| format!("<d:response><d:href>/x/chiuso</d:href><d:status>HTTP/1.1 {s}</d:status></d:response>");
        assert_eq!(names(&(one("/x/", true, "") + &shut("403 Forbidden")), "/x"), vec![(Some("chiuso".into()), false, u64::MAX)]);
        assert_eq!(names(&(one("/x/", true, "") + &shut("404 Not Found")), "/x"), vec![]);
        for size in ["", "<d:getcontentlength>?</d:getcontentlength>"] {
            assert_eq!(names(&(one("/x/", true, "") + &one("/x/a", false, size)), "/x"), vec![(Some("a".into()), false, u64::MAX)]);
        }
        assert_eq!(names(&(one("/", true, "") + &one("/a", false, size)), "/"), vec![(Some("a".into()), false, 12)]);
    }
}
