//! Piccoli server veri per le prove: S3 (che ricalcola ogni firma), WebDAV su una cartella e FTP
//! su una cartella. Ascoltano solo su 127.0.0.1, con un certificato fatto sul momento.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::rustls::{self, pki_types, RootCertStore};
use tokio_rustls::TlsAcceptor;

pub trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}
type Wire = Box<dyn Io>;

pub struct Tls {
    pub accept: TlsAcceptor,
    pub roots: Arc<RootCertStore>,
}

/// Un'autorità e un certificato suo per `name`.
pub fn tls(name: &str) -> Tls {
    let ca_key = rcgen::KeyPair::generate().unwrap();
    let mut p = rcgen::CertificateParams::new(vec![]).unwrap();
    // Un nome diverso ogni volta: con lo stesso sembrerebbe un certificato falsificato.
    p.distinguished_name.push(rcgen::DnType::CommonName, format!("Prova {}", ca_key.serialize_der().iter().fold(0u64, |a, b| a.wrapping_mul(31) + u64::from(*b))));
    p.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
    let ca = p.self_signed(&ca_key).unwrap();
    let issuer = rcgen::Issuer::new(p, ca_key);
    let key = rcgen::KeyPair::generate().unwrap();
    let cert = rcgen::CertificateParams::new(vec![name.into()]).unwrap().signed_by(&key, &issuer).unwrap();
    let mut roots = RootCertStore::empty();
    roots.add(ca.der().clone()).unwrap();
    let crypto = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(crypto).with_safe_default_protocol_versions().unwrap()
        .with_no_client_auth().with_single_cert(vec![cert.der().clone()], pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into())).unwrap();
    Tls { accept: TlsAcceptor::from(Arc::new(config)), roots: Arc::new(roots) }
}

/// Che cosa sa fare il server, e che cosa va storto.
#[derive(Default)]
pub struct Knobs {
    /// Byte di file ancora accettati prima di chiudere ogni collegamento.
    pub cut: Option<AtomicUsize>,
    /// S3: `If-None-Match` non c'è.
    pub plain_put: bool,
    /// S3: quante volte dire "rallenta".
    pub slow: AtomicUsize,
    /// Non dice quanto è grande un file.
    pub mute: bool,
    /// S3: l'elenco non finisce mai.
    pub endless: bool,
    /// FTP: i file "tedesco…" hanno il mese in un'altra lingua.
    pub german: bool,
    /// FTP: un elenco di righe brevissime.
    pub crumbs: bool,
    /// S3: la regione del servizio.
    pub region: String,
    /// WebDAV: salva solo i file interi, come Nextcloud.
    pub cloud: bool,
    /// WebDAV: non sa partire da metà.
    pub no_range: bool,
    /// FTP: niente MLSD, MFMT e SITE CHMOD.
    pub old: bool,
    /// FTP: connessioni insieme, al massimo.
    pub max: Option<usize>,
    /// FTP: rifiuta TLS.
    pub no_tls: bool,
    /// FTP: chiude i dati senza salutare.
    pub rude: bool,
}

#[derive(Default)]
pub struct State {
    pub knobs: Knobs,
    /// S3: "contenitore/nome" con contenuto, intestazioni e data.
    pub objects: Mutex<BTreeMap<String, (Vec<u8>, Vec<(String, String)>)>>,
    pub uploads: Mutex<BTreeMap<String, BTreeMap<u32, Vec<u8>>>>,
    pub root: PathBuf,
    /// Richieste ricevute.
    pub log: Mutex<Vec<String>>,
    pub dead: std::sync::atomic::AtomicBool,
    pub now: AtomicUsize,
}

impl State {
    pub fn saw(&self, what: &str) -> usize {
        self.log.lock().unwrap().iter().filter(|l| l.starts_with(what)).count()
    }

    /// Conta i byte di un file; `false` quando la linea deve cadere.
    fn pass(&self, n: usize) -> bool {
        let Some(c) = &self.knobs.cut else { return true };
        let ok = c.load(Ordering::SeqCst) >= n;
        if ok {
            c.fetch_sub(n, Ordering::SeqCst);
        } else {
            self.dead.store(true, Ordering::SeqCst);
        }
        ok
    }

    fn dead(&self) -> bool {
        self.dead.load(Ordering::SeqCst)
    }
}

pub const USER: &str = "AKIDPROVA";
pub const SECRET: &str = "segreto/di+prova";

#[derive(Clone, Copy, PartialEq)]
pub enum Kind { S3, Dav, Ftp }

/// Avvia un server e restituisce la porta. Per FTP `implicit` protegge dal primo byte.
pub async fn start(kind: Kind, tls: Option<TlsAcceptor>, state: Arc<State>, implicit: bool) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (tcp, _) = l.accept().await.unwrap();
            // Dopo una caduta non risponde più nessuno.
            if state.dead() {
                continue;
            }
            let (state, tls) = (state.clone(), tls.clone());
            tokio::spawn(async move {
                if kind == Kind::Ftp {
                    let pipe: Wire = match &tls {
                        Some(t) if implicit => Box::new(match t.accept(tcp).await { Ok(s) => s, Err(_) => return }),
                        _ => Box::new(tcp),
                    };
                    state.now.fetch_add(1, Ordering::SeqCst);
                    let _ = ftp(pipe, &state, tls, implicit).await;
                    state.now.fetch_sub(1, Ordering::SeqCst);
                    return;
                }
                let pipe: Wire = match &tls {
                    Some(t) => Box::new(match t.accept(tcp).await { Ok(s) => s, Err(_) => return }),
                    None => Box::new(tcp),
                };
                let _ = http(BufReader::new(pipe), &state, kind, port).await;
            });
        }
    });
    port
}

struct Req {
    method: String,
    target: String,
    path: String,
    query: Vec<(String, String)>,
    headers: Vec<(String, String)>,
}

impl Req {
    fn head(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }

    fn q(&self, name: &str) -> Option<&str> {
        self.query.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

fn decode(t: &str) -> String {
    let (b, mut out, mut i) = (t.as_bytes(), vec![], 0);
    while i < b.len() {
        if b[i] == b'%' {
            out.push(u8::from_str_radix(&t[i + 1..i + 3], 16).unwrap());
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).unwrap()
}

fn encode(t: &str) -> String {
    t.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

struct Resp(u16, Vec<(String, String)>, Vec<u8>);

fn say(status: u16, body: impl Into<Vec<u8>>) -> Resp {
    Resp(status, vec![], body.into())
}

async fn http(mut io: BufReader<Wire>, st: &State, kind: Kind, port: u16) -> std::io::Result<()> {
    loop {
        let mut head = String::new();
        loop {
            if io.read_line(&mut head).await? == 0 {
                return Ok(());
            }
            if head.ends_with("\r\n\r\n") {
                break;
            }
        }
        let mut lines = head.trim_end().split("\r\n");
        let mut first = lines.next().unwrap().split(' ');
        let (method, target) = (first.next().unwrap().to_string(), first.next().unwrap().to_string());
        let headers: Vec<(String, String)> = lines.map(|l| l.split_once(':').unwrap()).map(|(k, v)| (k.to_lowercase(), v.trim().into())).collect();
        let (path, query) = target.split_once('?').unwrap_or((&target, ""));
        let query = query.split('&').filter(|q| !q.is_empty()).map(|q| q.split_once('=').unwrap()).map(|(k, v)| (decode(k), decode(v))).collect();
        let r = Req { path: decode(path), query, method, headers, target: target.clone() };
        st.log.lock().unwrap().push(format!("{} {}", r.method, r.target));
        let len: usize = r.head("content-length").map_or(0, |l| l.parse().unwrap());
        // WebDAV semplice: il file cresce con il suo nome mentre arriva, e a metà resta.
        let direct = kind == Kind::Dav && !st.knobs.cloud && r.method == "PUT" && st.root.join(&r.path[1..]).parent().is_some_and(Path::is_dir)
            && !(r.head("if-none-match").is_some() && st.root.join(&r.path[1..]).exists()) && allowed(&r);
        let mut file = if direct { Some(std::fs::File::create(st.root.join(&r.path[1..]))?) } else { None };
        let mut body = vec![];
        let mut buf = vec![0; 64 * 1024];
        let mut left = len;
        while left > 0 {
            let want = left.min(buf.len());
            let n = io.read(&mut buf[..want]).await?;
            if n == 0 || (r.method == "PUT" && !st.pass(n)) || st.dead() {
                return Ok(());
            }
            left -= n;
            match &mut file {
                Some(f) => std::io::Write::write_all(f, &buf[..n])?,
                None => body.extend_from_slice(&buf[..n]),
            }
        }
        drop(file);
        let Resp(status, mut extra, body) = if kind == Kind::S3 { s3(&r, body, st) } else { dav(&r, body, st, port, direct) };
        if !extra.iter().any(|(k, _)| k == "Content-Length") && !(st.knobs.mute && r.method == "HEAD") {
            extra.push(("Content-Length".into(), body.len().to_string()));
        }
        let lines: String = extra.iter().map(|(k, v)| format!("{k}: {v}\r\n")).collect();
        io.get_mut().write_all(format!("HTTP/1.1 {status} X\r\n{lines}\r\n").as_bytes()).await?;
        if r.method != "HEAD" {
            for chunk in body.chunks(64 * 1024) {
                if r.method == "GET" && (!st.pass(chunk.len()) || st.dead()) {
                    return Ok(());
                }
                io.get_mut().write_all(chunk).await?;
            }
        }
        io.get_mut().flush().await?;
    }
}

// ---- S3 ----

fn fault(status: u16, code: &str) -> Resp {
    say(status, format!("<?xml version=\"1.0\"?><Error><Code>{code}</Code><Message>{code}</Message></Error>"))
}

/// Rifà la firma da ciò che è arrivato, senza guardare come l'ha calcolata chi l'ha mandata.
fn signed(r: &Req, body: &[u8], region: &str) -> Result<(), Resp> {
    let auth = r.head("authorization").ok_or_else(|| fault(403, "AccessDenied"))?;
    let field = |n: &str| auth.split_once(&format!("{n}=")).unwrap().1.split([',', ' ']).next().unwrap().to_string();
    let (cred, names, sig) = (field("Credential"), field("SignedHeaders"), field("Signature"));
    let cred: Vec<&str> = cred.split('/').collect();
    if cred[0] != USER {
        return Err(fault(403, "InvalidAccessKeyId"));
    }
    if cred[2] != region {
        return Err(say(400, format!("<Error><Code>AuthorizationHeaderMalformed</Code><Message>x</Message><Region>{region}</Region></Error>")));
    }
    let sum = hex(&Sha256::digest(body));
    let mut params: Vec<&str> = r.target.split_once('?').map_or(vec![], |q| q.1.split('&').collect());
    params.sort_unstable();
    let lines: String = names.split(';').map(|n| format!("{n}:{}\n", r.head(n).unwrap())).collect();
    let canon = format!("{}\n{}\n{}\n{lines}\n{names}\n{sum}", r.method, r.target.split('?').next().unwrap(), params.join("&"));
    let date = r.head("x-amz-date").unwrap();
    let text = format!("AWS4-HMAC-SHA256\n{date}\n{}\n{}", cred[1..].join("/"), hex(&Sha256::digest(canon)));
    let mac = |k: &[u8], d: &str| { let mut m = Hmac::<Sha256>::new_from_slice(k).unwrap(); m.update(d.as_bytes()); m.finalize().into_bytes().to_vec() };
    let key = cred[1..].iter().fold(format!("AWS4{SECRET}").into_bytes(), |k, p| mac(&k, p));
    let amz = r.headers.iter().all(|(k, _)| !k.starts_with("x-amz-") || names.split(';').any(|n| n == k));
    if hex(&mac(&key, &text)) != sig || !names.split(';').any(|n| n == "host") || !amz || r.head("x-amz-content-sha256") != Some(&sum) {
        return Err(fault(403, "SignatureDoesNotMatch"));
    }
    Ok(())
}

fn s3(r: &Req, body: Vec<u8>, st: &State) -> Resp {
    if let Err(e) = signed(r, &body, &st.knobs.region) {
        return e;
    }
    if st.knobs.slow.load(Ordering::SeqCst) > 0 {
        st.knobs.slow.fetch_sub(1, Ordering::SeqCst);
        return fault(503, "SlowDown");
    }
    let name = r.path.trim_start_matches('/').to_string();
    let (bucket, key) = name.split_once('/').unwrap_or((&name, ""));
    let mut objects = st.objects.lock().unwrap();
    let mut uploads = st.uploads.lock().unwrap();
    let esc = |t: &str| t.replace('&', "&amp;").replace('<', "&lt;");
    if bucket.is_empty() {
        return say(200, "<ListAllMyBucketsResult><Buckets><Bucket><Name>dati</Name><CreationDate>2024-01-02T03:04:05.000Z</CreationDate></Bucket></Buckets></ListAllMyBucketsResult>");
    }
    if bucket != "dati" {
        return fault(404, "NoSuchBucket");
    }
    let tag = |d: &[u8]| format!("\"{}\"", &hex(&Sha256::digest(d))[..32]);
    let kept = || r.headers.iter().filter(|(k, _)| k == "content-type" || k == "cache-control" || k.starts_with("x-amz-meta-")).cloned().collect::<Vec<_>>();
    let once = r.head("if-none-match").is_some();
    if once && st.knobs.plain_put {
        return fault(501, "NotImplemented");
    }
    if once && objects.contains_key(&name) {
        return fault(412, "PreconditionFailed");
    }
    match r.method.as_str() {
        "GET" if key.is_empty() => {
            // Due nomi per pagina: chi non segue le pagine perde dei file.
            let (prefix, after) = (r.q("prefix").unwrap_or(""), r.q("continuation-token").unwrap_or(""));
            if st.knobs.endless && r.q("max-keys") == Some("1000") {
                let n = after.parse::<usize>().unwrap_or(0) + 1;
                let rows: String = (0..1000).map(|i| format!("<Contents><Key>{prefix}{n}-{i}-{}</Key><Size>1</Size></Contents>", "x".repeat(800))).collect();
                return say(200, format!("<ListBucketResult><IsTruncated>true</IsTruncated><NextContinuationToken>{n}</NextContinuationToken>{rows}</ListBucketResult>"));
            }
            let max = r.q("max-keys").unwrap().parse::<usize>().unwrap().min(2);
            let mut seen: Vec<(String, Option<usize>)> = vec![];
            for (n, (d, _)) in objects.iter() {
                let k = &n["dati/".len()..];
                let Some(rest) = k.strip_prefix(prefix) else { continue };
                let one = match rest.find('/').filter(|_| r.q("delimiter").is_some()) {
                    Some(i) => (format!("{prefix}{}", &rest[..=i]), None),
                    None => (k.to_string(), Some(d.len())),
                };
                if one.0.as_str() > after && seen.last().is_none_or(|l| l.0 != one.0) {
                    seen.push(one);
                }
            }
            let more = seen.len() > max;
            seen.truncate(max);
            let next = if more { format!("<NextContinuationToken>{}</NextContinuationToken>", esc(&seen[max - 1].0)) } else { String::new() };
            let rows: String = seen.iter().map(|(k, size)| match size {
                Some(n) => format!("<Contents><Key>{}</Key>{}<LastModified>2024-01-02T03:04:05.000Z</LastModified></Contents>", encode(k), if st.knobs.mute { String::new() } else { format!("<Size>{n}</Size>") }),
                None => format!("<CommonPrefixes><Prefix>{}</Prefix></CommonPrefixes>", encode(k)),
            }).collect();
            say(200, format!("<?xml version=\"1.0\"?><ListBucketResult xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\"><EncodingType>url</EncodingType><IsTruncated>{more}</IsTruncated>{next}{rows}</ListBucketResult>"))
        }
        "GET" | "HEAD" => {
            let Some((d, h)) = objects.get(&name) else { return if r.method == "HEAD" { say(404, "") } else { fault(404, "NoSuchKey") } };
            let mut h = h.clone();
            h.extend([("ETag".into(), tag(d)), ("Last-Modified".into(), "Tue, 02 Jan 2024 03:04:05 GMT".into())]);
            if r.method == "HEAD" {
                if !st.knobs.mute {
                    h.push(("Content-Length".into(), d.len().to_string()));
                }
                return Resp(200, h, vec![]);
            }
            match r.head("range").map(|v| v.trim_start_matches("bytes=").trim_end_matches('-').parse::<usize>().unwrap()) {
                Some(from) if from >= d.len() => fault(416, "InvalidRange"),
                Some(from) => Resp(206, h, d[from..].to_vec()),
                None => Resp(200, h, d.clone()),
            }
        }
        "PUT" if r.q("uploadId").is_some() => {
            let Some(u) = uploads.get_mut(r.q("uploadId").unwrap()) else { return fault(404, "NoSuchUpload") };
            let t = tag(&body);
            u.insert(r.q("partNumber").unwrap().parse().unwrap(), body);
            Resp(200, vec![("ETag".into(), t)], vec![])
        }
        "PUT" => {
            if let Some(from) = r.head("x-amz-copy-source") {
                let Some(o) = objects.get(decode(from).trim_start_matches('/')).cloned() else { return fault(404, "NoSuchKey") };
                if r.head("x-amz-copy-source-if-match").is_some_and(|t| t != tag(&o.0)) {
                    return fault(412, "PreconditionFailed");
                }
                objects.insert(name, o);
                return say(200, "<CopyObjectResult/>");
            }
            objects.insert(name, (body, kept()));
            say(200, "")
        }
        "POST" if r.q("uploads").is_some() => {
            let id = format!("u{}", uploads.len() + 1);
            uploads.insert(id.clone(), BTreeMap::new());
            objects.insert(format!("meta {id}"), (vec![], kept()));
            objects.remove(&format!("meta {id}"));
            say(200, format!("<InitiateMultipartUploadResult><UploadId>{id}</UploadId></InitiateMultipartUploadResult>"))
        }
        "POST" => {
            let Some(u) = uploads.remove(r.q("uploadId").unwrap()) else { return fault(404, "NoSuchUpload") };
            let text = String::from_utf8(body).unwrap();
            let sizes: Vec<_> = u.values().map(Vec::len).collect();
            let small = sizes.iter().rev().skip(1).any(|s| *s < 5 << 20);
            if small || !u.iter().all(|(n, d)| text.contains(&format!("<PartNumber>{n}</PartNumber><ETag>{}</ETag>", tag(d)))) {
                return say(200, "<Error><Code>InvalidPart</Code><Message>x</Message></Error>");
            }
            objects.insert(name, (u.into_values().flatten().collect(), vec![]));
            say(200, "<CompleteMultipartUploadResult/>")
        }
        "DELETE" => {
            match r.q("uploadId") {
                Some(u) => drop(uploads.remove(u)),
                None => drop(objects.remove(&name)),
            }
            say(204, "")
        }
        m => panic!("{m}"),
    }
}

// ---- WebDAV ----

pub const PASSWORD: &str = "pass:wörd";

fn allowed(r: &Req) -> bool {
    // "mario:pass:wörd"
    r.head("authorization") == Some("Basic bWFyaW86cGFzczp3w7ZyZA==")
}

fn dav(r: &Req, body: Vec<u8>, st: &State, port: u16, wrote: bool) -> Resp {
    if !allowed(r) {
        return Resp(401, vec![("WWW-Authenticate".into(), "Basic realm=\"x\"".into())], vec![]);
    }
    let real = |p: &str| st.root.join(p.trim_matches('/'));
    let at = real(&r.path);
    match r.method.as_str() {
        "OPTIONS" => Resp(200, vec![("DAV".into(), if st.knobs.cloud { "1, 3, nextcloud-checksum-update, oc-resource-sharing" } else { "1, 2" }.into())], vec![]),
        "PROPFIND" => {
            assert!(String::from_utf8(body).unwrap().contains("resourcetype"));
            let row = |p: &str, m: &std::fs::Metadata| {
                let kind = if m.is_dir() { "<D:resourcetype><D:collection/></D:resourcetype>".to_string() } else if st.knobs.mute { "<D:resourcetype/>".into() } else { format!("<D:resourcetype/><D:getcontentlength>{}</D:getcontentlength>", m.len()) };
                format!("<D:response><D:href>{}{}</D:href><D:propstat><D:prop>{kind}<D:getlastmodified>Tue, 02 Jan 2024 03:04:05 GMT</D:getlastmodified></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>", encode(p.trim_end_matches('/')), if m.is_dir() { "/" } else { "" })
            };
            let Ok(m) = at.metadata() else { return say(404, "") };
            if m.is_dir() && !r.path.ends_with('/') {
                return Resp(301, vec![("Location".into(), format!("https://localhost:{port}{}/", r.target))], vec![]);
            }
            let mut rows = row(&r.path, &m);
            if r.head("depth") == Some("1") && m.is_dir() {
                for e in at.read_dir().unwrap().map(Result::unwrap) {
                    rows += &row(&format!("{}/{}", r.path.trim_end_matches('/'), e.file_name().to_str().unwrap()), &e.metadata().unwrap());
                }
            }
            say(207, format!("<?xml version=\"1.0\"?><D:multistatus xmlns:D=\"DAV:\">{rows}</D:multistatus>"))
        }
        "GET" => {
            let Ok(d) = std::fs::read(&at) else { return say(404, "") };
            match r.head("range").filter(|_| !st.knobs.no_range).map(|v| v.trim_start_matches("bytes=").trim_end_matches('-').parse::<usize>().unwrap()) {
                Some(from) if from >= d.len() => say(416, ""),
                Some(from) => say(206, &d[from..]),
                None => say(200, d),
            }
        }
        "PUT" => {
            if wrote {
                return say(201, "");
            }
            if st.knobs.cloud && r.path.ends_with(".part") {
                return say(400, "");
            }
            if r.head("if-none-match").is_some() && at.exists() {
                return say(412, "");
            }
            if std::fs::write(&at, body).is_ok() { say(201, "") } else { say(409, "") }
        }
        "MKCOL" => if at.exists() { say(405, "") } else if std::fs::create_dir(&at).is_ok() { say(201, "") } else { say(409, "") },
        "DELETE" => {
            // Come vuole lo standard: una cartella sparisce con tutto ciò che contiene.
            let gone = if at.is_dir() { std::fs::remove_dir_all(&at) } else { std::fs::remove_file(&at) };
            say(if gone.is_ok() { 204 } else { 404 }, "")
        }
        "MOVE" => {
            let to = real(&decode(r.head("destination").unwrap().strip_prefix(&format!("https://localhost:{port}")).unwrap()));
            if to.exists() && r.head("overwrite") == Some("F") {
                return say(412, "");
            }
            if to.is_dir() {
                std::fs::remove_dir_all(&to).unwrap();
            }
            if std::fs::rename(&at, &to).is_ok() { say(201, "") } else { say(409, "") }
        }
        _ => say(501, ""),
    }
}

// ---- FTP ----

async fn ftp(pipe: Wire, st: &State, tls: Option<TlsAcceptor>, implicit: bool) -> std::io::Result<()> {
    let k = &st.knobs;
    let mut io = BufReader::new(pipe);
    async fn send(io: &mut BufReader<Wire>, t: &str) -> std::io::Result<()> {
        io.write_all(format!("{t}\r\n").as_bytes()).await?;
        io.flush().await
    }
    send(&mut io, "220-Prova\r\n220 pronto").await?;
    let (mut cwd, mut user, mut from, mut rest, mut private) = ("/".to_string(), false, None, 0u64, implicit);
    let mut data: Option<TcpListener> = None;
    let mut inside = false;
    loop {
        let mut line = String::new();
        if io.read_line(&mut line).await? == 0 || st.dead() {
            return Ok(());
        }
        let line = line.trim_end_matches(['\r', '\n']).to_string();
        let (verb, arg) = line.split_once(' ').unwrap_or((&line, ""));
        st.log.lock().unwrap().push(if verb == "PASS" { "PASS".into() } else { line.clone() });
        let path = |a: &str| if a.starts_with('/') { a.to_string() } else { format!("{}/{a}", cwd.trim_end_matches('/')) };
        let real = |a: &str| st.root.join(path(a).trim_matches('/'));
        let free = matches!(verb, "AUTH" | "USER" | "PASS" | "FEAT" | "PBSZ" | "PROT");
        if !free && !inside {
            send(&mut io, "530 prima entra").await?;
            continue;
        }
        let ok = |r: std::io::Result<()>| if r.is_ok() { "250 fatto" } else { "550 non si può" };
        match verb {
            "AUTH" => match &tls {
                Some(t) if !k.no_tls => {
                    send(&mut io, "234 via").await?;
                    let s = t.accept(io.into_inner()).await?;
                    (io, private) = (BufReader::new(Box::new(s) as Wire), true);
                }
                _ => send(&mut io, "502 no").await?,
            },
            "USER" => {
                // Senza cifratura il nome non doveva arrivare, se il server la offre.
                assert!(private || tls.is_none(), "nome mandato in chiaro");
                user = arg == "mario";
                send(&mut io, "331 password").await?;
            }
            "PASS" => {
                if k.max.is_some_and(|m| st.now.load(Ordering::SeqCst) > m) {
                    send(&mut io, "530 Too many connections").await?;
                    return Ok(());
                }
                inside = user && arg == PASSWORD;
                send(&mut io, if inside { "230 dentro" } else { "530 no" }).await?;
            }
            "FEAT" if k.old => send(&mut io, "211-Ecco\r\n UTF8\r\n SIZE\r\n211 fine").await?,
            "FEAT" => send(&mut io, "211-Ecco\r\n UTF8\r\n SIZE\r\n MFMT\r\n MLST type*;size*;modify*;UNIX.mode*;\r\n SITE CHMOD\r\n211 fine").await?,
            "OPTS" | "PBSZ" | "PROT" | "TYPE" | "NOOP" => send(&mut io, "200 ok").await?,
            "SITE" if k.old => send(&mut io, "500 no").await?,
            "SITE" => {
                let r = arg.strip_prefix("CHMOD ").and_then(|a| a.split_once(' ')).map(|(m, p)| {
                    #[cfg(unix)]
                    return std::fs::set_permissions(real(p), std::os::unix::fs::PermissionsExt::from_mode(u32::from_str_radix(m, 8).unwrap()));
                    #[cfg(not(unix))]
                    return { let _ = (m, p); Ok(()) };
                });
                send(&mut io, r.map_or("500 no", ok)).await?;
            }
            "PWD" => send(&mut io, "257 \"/casa\" qui").await?,
            "CWD" => {
                let yes = real(arg).is_dir();
                if yes {
                    cwd = path(arg);
                }
                send(&mut io, if yes { "250 ok" } else { "550 no" }).await?;
            }
            "EPSV" if k.old => send(&mut io, "500 no").await?,
            "EPSV" | "PASV" => {
                let l = TcpListener::bind("127.0.0.1:0").await?;
                let p = l.local_addr()?.port();
                data = Some(l);
                // L'indirizzo detto da PASV è sbagliato, come dietro certi router: non va usato.
                send(&mut io, &if verb == "EPSV" { format!("229 ok (|||{p}|)") } else { format!("227 ok (10,255,255,1,{},{})", p / 256, p % 256) }).await?;
            }
            "REST" => {
                rest = arg.parse().unwrap();
                send(&mut io, "350 ok").await?;
            }
            "SIZE" => {
                let t = real(arg).metadata().map_or("550 no".into(), |m| format!("213 {}", m.len()));
                send(&mut io, &t).await?;
            }
            "MLST" => {
                let t = real(arg).symlink_metadata().map_or("550 no".into(), |m| format!("250-ecco\r\n {} {arg}\r\n250 fine", facts(&m, &real(arg), k.mute)));
                send(&mut io, &t).await?;
            }
            "MFMT" => {
                let (w, p) = arg.split_once(' ').unwrap();
                let secs = stamp(w);
                let r = std::fs::File::options().append(true).open(real(p)).and_then(|f| f.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(secs)));
                send(&mut io, if r.is_ok() { "213 ok" } else { "550 no" }).await?;
            }
            "MKD" => send(&mut io, ok(std::fs::create_dir(real(arg)))).await?,
            // Un server che esagera: chi non controlla prima perde tutto.
            "RMD" => send(&mut io, ok(std::fs::remove_dir_all(real(arg)))).await?,
            "DELE" => send(&mut io, ok(std::fs::remove_file(real(arg)))).await?,
            "RNFR" => {
                from = Some(real(arg));
                send(&mut io, "350 ok").await?;
            }
            "RNTO" => send(&mut io, ok(std::fs::rename(from.take().unwrap(), real(arg)))).await?,
            "MLSD" | "LIST" | "RETR" | "STOR" | "APPE" => {
                let l = data.take().unwrap();
                let (tcp, _) = l.accept().await?;
                let old = std::fs::OpenOptions::new().append(verb == "APPE").write(true).create(true).truncate(verb == "STOR").open(if verb == "STOR" || verb == "APPE" { real(arg) } else { st.root.join(".nulla") });
                let bad = match verb { "RETR" => !real(arg).is_file(), "MLSD" => !real(arg).is_dir(), "LIST" => false, _ => old.is_err() };
                if bad {
                    send(&mut io, "550 no").await?;
                    continue;
                }
                send(&mut io, "150 via").await?;
                let mut d: Wire = match &tls { Some(t) if private => Box::new(t.accept(tcp).await?), _ => Box::new(tcp) };
                let mut fine = true;
                if verb == "STOR" || verb == "APPE" {
                    let mut f = old?;
                    let mut buf = vec![0; 32 * 1024];
                    loop {
                        match d.read(&mut buf).await {
                            Ok(0) => break,
                            Ok(n) if st.pass(n) => std::io::Write::write_all(&mut f, &buf[..n])?,
                            Ok(_) => return Ok(()),
                            Err(_) => { fine = false; break }
                        }
                    }
                } else {
                    let out = match verb {
                        "RETR" => std::fs::read(real(arg))?.split_off(std::mem::take(&mut rest) as usize),
                        _ if k.crumbs => b"a\n".repeat(1_100_000),
                        _ => list(&real(if verb == "MLSD" { arg } else { "" }), verb == "MLSD", k).into_bytes(),
                    };
                    for c in out.chunks(32 * 1024) {
                        if verb == "RETR" && !st.pass(c.len()) {
                            return Ok(());
                        }
                        if d.write_all(c).await.is_err() { fine = false; break }
                    }
                    if k.rude { let _ = d.flush().await; } else { let _ = d.shutdown().await; }
                }
                drop(d);
                send(&mut io, if fine { "226 fatto" } else { "426 interrotto" }).await?;
            }
            _ => send(&mut io, "500 che cosa?").await?,
        }
    }
}

fn mtime(m: &std::fs::Metadata) -> u64 {
    m.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
}

/// Da secondi a data civile e ritorno, contando i giorni uno a uno: lento, e diverso dal codice da provare.
fn civil(secs: u64) -> (u64, u64, u64) {
    let (mut days, mut y) = (secs / 86_400, 1970);
    loop {
        for (m, len) in months(y).into_iter().enumerate() {
            if days < len {
                return (y, m as u64 + 1, days + 1);
            }
            days -= len;
        }
        y += 1;
    }
}

fn months(y: u64) -> [u64; 12] {
    [31, if y.is_multiple_of(4) && !y.is_multiple_of(100) || y.is_multiple_of(400) { 29 } else { 28 }, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
}

fn stamp(w: &str) -> u64 {
    let n = |a: usize, b: usize| w[a..b].parse::<u64>().unwrap();
    let days: u64 = (1970..n(0, 4)).map(|y| months(y).iter().sum::<u64>()).sum::<u64>() + months(n(0, 4))[..n(4, 6) as usize - 1].iter().sum::<u64>() + n(6, 8) - 1;
    days * 86_400 + n(8, 10) * 3600 + n(10, 12) * 60 + n(12, 14)
}

fn mode(m: &std::fs::Metadata) -> u32 {
    #[cfg(unix)]
    return std::os::unix::fs::MetadataExt::mode(m) & 0o7777;
    #[cfg(not(unix))]
    return if m.is_dir() { 0o755 } else { 0o644 };
}

fn facts(m: &std::fs::Metadata, at: &Path, mute: bool) -> String {
    let (y, mo, d) = civil(mtime(m));
    let s = mtime(m) % 86_400;
    let kind = if m.is_symlink() { format!("OS.unix=slink:{}", std::fs::read_link(at).unwrap().display()) } else if m.is_dir() { "dir".into() } else { "file".into() };
    let size = if mute { String::new() } else { format!("size={};", m.len()) };
    format!("type={kind};{size}modify={y:04}{mo:02}{d:02}{:02}{:02}{:02};UNIX.mode={:04o};", s / 3600, s / 60 % 60, s % 60, mode(m))
}

fn list(dir: &Path, mlsd: bool, k: &Knobs) -> String {
    let mut out = if mlsd { "type=cdir;modify=20240102030405; .\r\n".to_string() } else { "total 1\r\n".to_string() };
    for e in dir.read_dir().unwrap().map(Result::unwrap) {
        // Una copia di lavoro può sparire mentre si guarda.
        let Ok(m) = e.path().symlink_metadata() else { continue };
        let name = e.file_name().into_string().unwrap();
        if mlsd {
            out += &format!("{} {name}\r\n", facts(&m, &e.path(), k.mute));
            continue;
        }
        let (y, mo, d) = civil(mtime(&m));
        let mon = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"][mo as usize - 1];
        let mon = if k.german && name.starts_with("tedesco") { "Mai" } else { mon };
        let old = std::time::SystemTime::now().duration_since(m.modified().unwrap()).is_ok_and(|a| a.as_secs() > 180 * 86_400);
        let s = mtime(&m) % 86_400;
        let when = if old { format!("{y:>5}") } else { format!("{:02}:{:02}", s / 3600, s / 60 % 60) };
        let bits: String = (0..9).rev().map(|i| if mode(&m) >> i & 1 == 1 { ["x", "w", "r"][i % 3] } else { "-" }).collect();
        let (k, to) = if m.is_symlink() { ("l", format!(" -> {}", std::fs::read_link(e.path()).unwrap().display())) } else if m.is_dir() { ("d", String::new()) } else { ("-", String::new()) };
        out += &format!("{k}{bits}    1 mario    staff {:>8} {mon} {d:>2} {when} {name}{to}\r\n", m.len());
    }
    out
}

/// Fa passare tutto verso `port`: serve per provare la strada da un proxy SOCKS5.
pub async fn socks() -> (u16, Arc<AtomicUsize>) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (at, count) = (l.local_addr().unwrap().port(), Arc::new(AtomicUsize::new(0)));
    let n = count.clone();
    tokio::spawn(async move {
        loop {
            let (mut a, _) = l.accept().await.unwrap();
            n.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let mut h = [0; 2];
                a.read_exact(&mut h).await?;
                a.read_exact(&mut vec![0; h[1] as usize]).await?;
                a.write_all(&[5, 0]).await?;
                let mut r = [0; 5];
                a.read_exact(&mut r).await?;
                let mut rest = vec![0; if r[3] == 3 { r[4] as usize + 2 } else { 5 }];
                a.read_exact(&mut rest).await?;
                let port = u16::from_be_bytes([rest[rest.len() - 2], rest[rest.len() - 1]]);
                a.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
                let mut b = TcpStream::connect(("127.0.0.1", port)).await?;
                tokio::io::copy_bidirectional(&mut a, &mut b).await
            });
        }
    });
    (at, count)
}
