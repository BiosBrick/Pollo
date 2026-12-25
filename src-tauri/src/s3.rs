//! S3 e i servizi compatibili: contenitori con dentro oggetti dal nome lungo, mostrati come cartelle.
//!
//! Un oggetto esiste solo intero e si sostituisce in un colpo solo. Le cartelle non ci sono
//! davvero: si vedono dalle barre nei nomi, e una vuota è un oggetto vuoto che finisce per `/`.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use hmac::{Hmac, KeyInit, Mac};
use hyper::Method;
use russh_sftp::protocol::{File, FileAttributes, StatusCode};
use sha2::{Digest, Sha256};
use tokio::task::JoinHandle;

use crate::place::{fair, no, plain, said, tidy, Can, Fail, Got, Place, Reader, Start, Writer};
use crate::ssh::{Conn, Env, Res, Turn};
use crate::store::Session;
use crate::web::{encode, xml, Load, Node, Reply, Web, GROWN, LONG, STILL};
use crate::wire::{date, Keys, Wire};

/// Un pezzo di un file grande: il servizio ne vuole almeno 5 MiB, e non più di 10 000 per file.
const PART: u64 = 8 << 20;
const PARTS: u64 = 10_000;
/// Oltre, un oggetto si copia solo a pezzi.
const COPY: u64 = 5 << 30;

/// Memoria per l'elenco di una cartella: circa un milione di voci. [`ENTRY`] è ciò che ognuna occupa
/// oltre al nome; anche una pagina vuota conta, o un elenco che non porta nulla non finirebbe mai.
const ROOM: usize = 256 << 20;
const ENTRY: usize = 256;

type Pairs = Vec<(String, String)>;

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn mac(key: &[u8], data: &str) -> Vec<u8> {
    let mut m = Hmac::<Sha256>::new_from_slice(key).expect("chiave di qualunque lunghezza");
    m.update(data.as_bytes());
    m.finalize().into_bytes().to_vec()
}

/// La firma versione 4: l'intestazione `Authorization` di una richiesta. `headers` ha i nomi in minuscolo.
fn sign(key: &str, secret: &str, region: &str, method: &str, path: &str, query: &str, headers: &[(String, String)], payload: &str) -> String {
    let now = headers.iter().find(|(k, _)| k == "x-amz-date").map_or("", |(_, v)| v.as_str());
    let day = now.get(..8).unwrap_or("");
    let mut sorted: Vec<_> = headers.iter().map(|(k, v)| (k.as_str(), v.split_whitespace().collect::<Vec<_>>().join(" "))).collect();
    sorted.sort();
    let names = sorted.iter().map(|(k, _)| *k).collect::<Vec<_>>().join(";");
    let lines: String = sorted.iter().map(|(k, v)| format!("{k}:{v}\n")).collect();
    let scope = format!("{day}/{region}/s3/aws4_request");
    let request = format!("{method}\n{path}\n{query}\n{lines}\n{names}\n{payload}");
    let text = format!("AWS4-HMAC-SHA256\n{now}\n{scope}\n{}", hex(&Sha256::digest(request)));
    let k = [day, region, "s3", "aws4_request"].iter().fold(format!("AWS4{secret}").into_bytes(), |k, part| mac(&k, part));
    format!("AWS4-HMAC-SHA256 Credential={key}/{scope}, SignedHeaders={names}, Signature={}", hex(&mac(&k, &text)))
}

/// I parametri di una richiesta, codificati e in ordine come li vuole la firma.
fn query(params: &[(&str, &str)]) -> String {
    let mut all: Vec<_> = params.iter().map(|(k, v)| format!("{}={}", encode(k, false), encode(v, false))).collect();
    all.sort();
    all.join("&")
}

/// L'istante di adesso, come `20130524T000000Z`.
fn now() -> String {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
    crate::diary::stamp(secs).replace(' ', "T").replace(['-', ':'], "")
}

/// La regione scritta nell'indirizzo di Amazon; gli altri servizi di solito accettano quella di base.
fn region(s: &Session) -> String {
    if !s.region.trim().is_empty() {
        return s.region.trim().into();
    }
    let host = s.host.to_lowercase();
    let amazon = host.strip_suffix(".amazonaws.com").or(host.strip_suffix(".amazonaws.com.cn"));
    amazon.and_then(|h| h.rsplit(['.']).next()).map(|p| p.strip_prefix("s3-").unwrap_or(p)).filter(|r| r.contains('-') && r.bytes().any(|b| b.is_ascii_digit()))
        .unwrap_or("us-east-1").into()
}

struct Cloud {
    web: Arc<Web>,
    key: String,
    region: Mutex<String>,
    /// Cartella di partenza.
    home: String,
}

/// Il contenitore e il nome dell'oggetto; vuoti dove il percorso finisce prima.
fn split(path: &str) -> (&str, &str) {
    let p = path.trim_start_matches('/');
    p.split_once('/').unwrap_or((p, ""))
}

fn parent(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |p| p.0)
}

const GONE: &str = "Il servizio non ha più i pezzi di questo caricamento";

/// Il motivo di un rifiuto. HEAD non ha un corpo: resta solo il numero.
fn refusal(status: u16, code: &str, message: &str) -> Fail {
    let (c, why) = match (status, code) {
        (_, "NoSuchBucket") => (StatusCode::NoSuchFile, "Il contenitore (bucket) non esiste".into()),
        (_, "NoSuchKey" | "NotFound") | (404, "") => (StatusCode::NoSuchFile, String::new()),
        (_, "NoSuchUpload") => (StatusCode::Failure, GONE.into()),
        (_, "InvalidAccessKeyId") => (StatusCode::PermissionDenied, "Chiave di accesso sconosciuta".into()),
        (_, "SignatureDoesNotMatch") => (StatusCode::PermissionDenied, "Chiave segreta sbagliata".into()),
        (_, "RequestTimeTooSkewed") => (StatusCode::PermissionDenied, "L'orologio di questo computer non è giusto: il servizio rifiuta la firma".into()),
        (_, "InvalidObjectState") => (StatusCode::Failure, "L'oggetto è in archivio: va ripristinato dal servizio prima di leggerlo".into()),
        (401 | 403, _) => (StatusCode::PermissionDenied, if message.is_empty() { String::new() } else { format!("Il servizio non lo permette: {message}") }),
        (301 | 307 | 308, _) => (StatusCode::Failure, "Il contenitore è in un'altra regione: usa l'indirizzo del servizio per quella regione".into()),
        _ => (StatusCode::Failure, format!("Il servizio ha risposto {status} {}", if message.is_empty() { code } else { message })),
    };
    Fail::Said(c, why)
}

impl Cloud {
    /// Una richiesta firmata. Ritenta se il servizio è affaticato o se la regione era un'altra.
    async fn call(&self, method: Method, bucket: &str, key: &str, params: &[(&str, &str)], extra: &[(String, String)], body: Bytes, wait: u64) -> Got<Reply> {
        let path = format!("/{}{}{}", encode(bucket, false), if key.is_empty() { "" } else { "/" }, encode(key, true));
        let q = query(params);
        let target = if q.is_empty() { path.clone() } else { format!("{path}?{q}") };
        let payload = hex(&Sha256::digest(&body));
        let (mut tries, mut moved) = (0, false);
        loop {
            let region = self.region.lock().unwrap().clone();
            let secret = self.web.wire.password().await?;
            let headers = self.signed(&secret, &region, &method, &path, &q, extra, &payload);
            let mut r = self.web.send(&method, &target, &headers, Load::Bytes(body.clone()), wait).await?;
            let status = r.status.as_u16();
            if status < 300 || status == 416 {
                return Ok(r);
            }
            let here = r.header("x-amz-bucket-region").map(String::from);
            let said = xml(&r.text().await?);
            let tell = |n: &str| said.as_ref().and_then(|x| x.say(n)).unwrap_or("").to_string();
            let right = here.or(Some(tell("Region"))).filter(|r| !r.is_empty() && *r != region);
            if let Some(right) = right.filter(|_| !moved) {
                *self.region.lock().unwrap() = right;
                moved = true;
                continue;
            }
            if matches!(status, 429 | 500 | 502 | 503 | 504) && tries < 4 {
                tries += 1;
                self.web.wire.guard(tokio::time::sleep(Duration::from_millis(250 << tries))).await?;
                continue;
            }
            if status == 412 || status == 409 && !extra.is_empty() {
                return no(TAKEN);
            }
            if status == 501 && extra.iter().any(|(k, _)| k == "if-none-match") {
                return Err(Fail::Said(StatusCode::OpUnsupported, String::new()));
            }
            if tell("Code") == "SignatureDoesNotMatch" {
                self.web.wire.refused();
            }
            return Err(refusal(status, &tell("Code"), &tell("Message")));
        }
    }

    /// Le intestazioni di una richiesta, con la firma.
    #[allow(clippy::too_many_arguments)]
    fn signed(&self, secret: &str, region: &str, method: &Method, path: &str, q: &str, extra: &[(String, String)], payload: &str) -> Pairs {
        let mut headers: Pairs = extra.to_vec();
        headers.extend([("host".into(), self.web.host.clone()), ("x-amz-date".into(), now()), ("x-amz-content-sha256".into(), payload.into())]);
        let auth = sign(&self.key, secret.trim(), region, method.as_str(), path, q, &headers, payload);
        headers.retain(|(k, _)| k != "host");
        headers.push(("authorization".into(), auth));
        headers
    }

    async fn page(&self, method: Method, bucket: &str, key: &str, params: &[(&str, &str)], extra: &[(String, String)], body: Bytes, wait: u64) -> Got<Node> {
        let text = self.call(method, bucket, key, params, extra, body, wait).await?.text().await?;
        let Some(x) = xml(&text) else { return no("Il servizio ha dato una risposta che non si capisce: l'indirizzo è di un servizio S3?") };
        // I lavori lunghi cominciano con "va bene", e il rifiuto arriva dopo.
        if x.name == "Error" {
            return Err(refusal(200, x.say("Code").unwrap_or(""), x.say("Message").unwrap_or("")));
        }
        Ok(x)
    }

    async fn head(&self, path: &str) -> Got<Option<Reply>> {
        let (bucket, key) = split(path);
        match self.call(Method::HEAD, bucket, key, &[], &[], Bytes::new(), STILL).await {
            Ok(mut r) => {
                r.text().await?;
                Ok(Some(r))
            }
            Err(Fail::Said(StatusCode::NoSuchFile, _)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Un pezzo dell'elenco di ciò che comincia con `prefix`.
    async fn some(&self, bucket: &str, prefix: &str, flat: bool, max: &str, next: Option<&str>) -> Got<Node> {
        let mut params = vec![("list-type", "2"), ("prefix", prefix), ("max-keys", max), ("encoding-type", "url")];
        if !flat {
            params.push(("delimiter", "/"));
        }
        params.extend(next.map(|n| ("continuation-token", n)));
        let x = self.page(Method::GET, bucket, "", &params, &[], Bytes::new(), STILL).await?;
        if x.name == "ListBucketResult" { Ok(x) } else { no("Il servizio ha dato una risposta che non si capisce: l'indirizzo è di un servizio S3?") }
    }

    /// C'è qualcosa in questa cartella, oltre al suo segno?
    async fn full(&self, bucket: &str, prefix: &str) -> Got<(bool, bool)> {
        let x = self.some(bucket, prefix, true, "2", None).await?;
        let keys: Vec<_> = x.all("Contents").filter_map(|c| c.say("Key").and_then(|k| unquote(&x, k))).collect();
        Ok((keys.iter().any(|k| k == prefix), keys.iter().any(|k| k != prefix)))
    }

    async fn sign_of(&self, bucket: &str, prefix: &str) -> Got<()> {
        self.call(Method::PUT, bucket, prefix, &[], &[], Bytes::new(), STILL).await?.text().await.map(drop)
    }

    /// Tolto l'ultimo oggetto la cartella sparirebbe da sotto gli occhi: resta il suo segno.
    async fn hold(&self, path: &str) -> Got<()> {
        let (bucket, key) = split(parent(path));
        if key.is_empty() {
            return Ok(());
        }
        let prefix = format!("{key}/");
        if self.full(bucket, &prefix).await? == (false, false) {
            // Chi può togliere e non scrivere ha comunque tolto ciò che voleva.
            match self.sign_of(bucket, &prefix).await {
                Err(Fail::Lost) => return Err(Fail::Lost),
                _ => return Ok(()),
            }
        }
        Ok(())
    }
}

const TAKEN: &str = "Il nome è già usato";

/// Un nome dell'elenco, che arriva codificato perché XML non ammette tutti i caratteri.
fn unquote(x: &Node, name: &str) -> Option<String> {
    if x.say("EncodingType").is_some_and(|e| e.eq_ignore_ascii_case("url")) {
        // Qui, a differenza del solito, lo spazio può essere un `+`.
        crate::web::decode(&name.replace('+', "%20"))
    } else {
        Some(name.into())
    }
}

/// Quanto è grande un oggetto. Non saperlo non vuol dire che sia vuoto.
fn length(r: &Reply) -> Got<u64> {
    r.header("content-length").and_then(|l| l.parse().ok()).map_or_else(|| no("Il servizio non ha detto quanto è grande il file"), Ok)
}

/// Una risposta che si legge a pezzi.
pub(crate) struct Page(pub Option<Reply>);

impl Reader for Page {
    async fn more(&mut self) -> Got<Option<Bytes>> {
        match &mut self.0 {
            Some(r) => r.more().await,
            None => Ok(None),
        }
    }

    async fn stop(self) {}
}

impl Place for Arc<Cloud> {
    type Reader = Page;
    type Writer = Store;

    async fn real(&self, path: &str) -> Got<Vec<u8>> {
        Ok(tidy(&self.home, path).into_bytes())
    }

    async fn stat(&self, path: &str, _: bool) -> Got<FileAttributes> {
        let path = tidy(&self.home, path);
        let (bucket, key) = split(&path);
        if bucket.is_empty() {
            return Ok(plain(true, 0, None));
        }
        if key.is_empty() {
            self.some(bucket, "", true, "1", None).await?;
            return Ok(plain(true, 0, None));
        }
        if let Some(r) = self.head(&path).await? {
            return Ok(plain(false, length(&r)?, r.header("last-modified").and_then(date)));
        }
        match self.full(bucket, &format!("{key}/")).await? {
            (false, false) => said(StatusCode::NoSuchFile, ""),
            _ => Ok(plain(true, 0, None)),
        }
    }

    async fn list(&self, path: &str) -> Got<Vec<File>> {
        let path = tidy(&self.home, path);
        let (bucket, key) = split(&path);
        if bucket.is_empty() {
            let x = self.page(Method::GET, "", "", &[], &[], Bytes::new(), STILL).await?;
            return Ok(x.get("Buckets").into_iter().flat_map(|b| b.all("Bucket")).filter_map(|b| {
                Some(File::new(b.say("Name").filter(|n| fair(n))?, plain(true, 0, b.say("CreationDate").and_then(date))))
            }).collect());
        }
        let prefix = if key.is_empty() { String::new() } else { format!("{key}/") };
        let (mut files, mut dirs, mut there, mut next) = (vec![], HashSet::new(), key.is_empty(), None::<String>);
        let (mut odd, mut first, mut room) = (0, String::new(), ROOM);
        loop {
            let x = self.some(bucket, &prefix, false, "1000", next.as_deref()).await?;
            let took = x.kids.iter().map(|k| ENTRY + k.say("Key").or(k.say("Prefix")).map_or(0, str::len)).sum::<usize>().max(32 * ENTRY);
            // Non si taglia in silenzio: chi copia o elimina crederebbe di avere visto tutto.
            let Some(rest) = room.checked_sub(took) else { return no("In questa cartella ci sono troppi elementi per elencarli tutti") };
            room = rest;
            let mut skip = |n: Option<&str>| {
                odd += 1;
                if first.is_empty() {
                    first = n.unwrap_or("?").into();
                }
            };
            for d in x.all("CommonPrefixes").filter_map(|c| c.say("Prefix")) {
                there = true;
                let full = unquote(&x, d);
                match full.as_deref().and_then(|d| d.strip_prefix(&prefix)?.strip_suffix('/')).filter(|n| fair(n)) {
                    Some(n) => drop(dirs.insert(n.to_string())),
                    None => skip(full.as_deref()),
                }
            }
            for c in x.all("Contents") {
                there = true;
                let full = c.say("Key").and_then(|k| unquote(&x, k));
                if full.as_deref() == Some(&prefix) {
                    continue;
                }
                let size = c.say("Size").and_then(|s| s.trim().parse().ok());
                match full.as_deref().and_then(|k| k.strip_prefix(&prefix)).filter(|n| fair(n)).zip(size) {
                    Some((n, size)) => files.push((n.to_string(), plain(false, size, c.say("LastModified").and_then(date)))),
                    None => skip(full.as_deref()),
                }
            }
            if x.say("IsTruncated") != Some("true") {
                break;
            }
            let more = x.say("NextContinuationToken").map(String::from);
            // Un elenco a metà non deve sembrare completo.
            if more.is_none() || more == next {
                return no("Il servizio non ha dato l'elenco completo");
            }
            next = more;
        }
        if !there {
            return said(StatusCode::NoSuchFile, "");
        }
        // Con lo stesso nome non si distinguerebbero: resta la cartella, che contiene altro.
        files.retain(|(n, _)| {
            let clash = dirs.contains(n);
            if clash {
                odd += 1;
                if first.is_empty() {
                    first = n.clone();
                }
            }
            !clash
        });
        self.web.wire.odd(&path, odd, &first);
        Ok(dirs.into_iter().map(|d| File::new(d, plain(true, 0, None))).chain(files.into_iter().map(|(n, a)| File::new(n, a))).collect())
    }

    async fn change(&self, _: &str, _: FileAttributes) -> Got<()> {
        said(StatusCode::OpUnsupported, "S3 non ha permessi né date da cambiare")
    }

    async fn mkdir(&self, path: &str) -> Got<()> {
        let path = tidy(&self.home, path);
        let (bucket, key) = split(&path);
        if key.is_empty() {
            return no("I contenitori (bucket) si creano dal sito del servizio");
        }
        match self.stat(&path, true).await {
            Ok(_) => no(TAKEN),
            Err(Fail::Said(StatusCode::NoSuchFile, _)) => self.sign_of(bucket, &format!("{key}/")).await,
            Err(e) => Err(e),
        }
    }

    async fn rmdir(&self, path: &str) -> Got<()> {
        let path = tidy(&self.home, path);
        let (bucket, key) = split(&path);
        if key.is_empty() {
            return no("I contenitori (bucket) si eliminano dal sito del servizio");
        }
        let prefix = format!("{key}/");
        match self.full(bucket, &prefix).await? {
            (_, true) => return no("La cartella non è vuota"),
            (true, _) => drop(self.call(Method::DELETE, bucket, &prefix, &[], &[], Bytes::new(), STILL).await?.text().await?),
            _ => {}
        }
        self.hold(&path).await
    }

    async fn remove(&self, path: &str) -> Got<()> {
        let path = tidy(&self.home, path);
        let (bucket, key) = split(&path);
        // Il servizio direbbe di sì anche per un nome che non c'è.
        if key.is_empty() || self.head(&path).await?.is_none() {
            return said(StatusCode::NoSuchFile, "");
        }
        self.call(Method::DELETE, bucket, key, &[], &[], Bytes::new(), STILL).await?.text().await?;
        self.hold(&path).await
    }

    async fn rename(&self, from: &str, to: &str, over: bool) -> Got<()> {
        let (from, to) = (tidy(&self.home, from), tidy(&self.home, to));
        let ((b1, k1), (b2, k2)) = (split(&from), split(&to));
        if k1.is_empty() || k2.is_empty() {
            return no("I contenitori (bucket) non si possono rinominare");
        }
        let Some(old) = self.head(&from).await? else {
            return match self.full(b1, &format!("{k1}/")).await? {
                (false, false) => said(StatusCode::NoSuchFile, ""),
                _ => said(StatusCode::OpUnsupported, "Su S3 una cartella non si può rinominare: copiala con il nuovo nome, poi elimina la vecchia"),
            };
        };
        if from == to {
            return Ok(());
        }
        match self.stat(&to, true).await {
            Ok(a) if !over || a.is_dir() => return no(TAKEN),
            Ok(_) | Err(Fail::Said(StatusCode::NoSuchFile, _)) => {}
            Err(e) => return Err(e),
        }
        let size = length(&old)?;
        let tag = old.header("etag").unwrap_or("").to_string();
        let mut source: Pairs = vec![("x-amz-copy-source".into(), format!("/{}/{}", encode(b1, false), encode(k1, true)))];
        // Se nel frattempo cambia, si toglierebbe una versione mai copiata.
        if !tag.is_empty() {
            source.push(("x-amz-copy-source-if-match".into(), tag.clone()));
        }
        if size <= COPY {
            self.page(Method::PUT, b2, k2, &[], &source, Bytes::new(), LONG).await?;
        } else {
            let part = size.div_ceil(PARTS).max(512 << 20);
            let turn = self.web.wire.link.turn();
            let id = self.begin(b2, k2, &traits(&old)).await?;
            let copied = async {
                let mut done = vec![];
                for i in 0..size.div_ceil(part) {
                    let mut h = source.clone();
                    h.push(("x-amz-copy-source-range".into(), format!("bytes={}-{}", i * part, ((i + 1) * part).min(size) - 1)));
                    let x = self.page(Method::PUT, b2, k2, &[("partNumber", &(i + 1).to_string()), ("uploadId", &id)], &h, Bytes::new(), LONG).await?;
                    done.push(x.say("ETag").unwrap_or("").to_string());
                }
                self.finish(b2, k2, &id, &done, false).await
            };
            if let Err(e) = copied.await {
                self.abandon(b2.into(), k2.into(), id, turn);
                return Err(e);
            }
        }
        // Copiato: l'originale si toglie solo se è ancora quello.
        if self.head(&from).await?.is_some_and(|r| r.header("etag").unwrap_or("") != tag) {
            return no("Il file è cambiato mentre veniva spostato: ci sono entrambi");
        }
        self.call(Method::DELETE, b1, k1, &[], &[], Bytes::new(), STILL).await?.text().await?;
        self.hold(&from).await
    }

    async fn read(&self, path: &str, from: u64) -> Got<Page> {
        let path = tidy(&self.home, path);
        let (bucket, key) = split(&path);
        let range: Pairs = if from > 0 { vec![("range".into(), format!("bytes={from}-"))] } else { vec![] };
        let r = self.call(Method::GET, bucket, key, &[], &range, Bytes::new(), STILL).await?;
        match r.status.as_u16() {
            416 => Ok(Page(None)),
            200 if from > 0 => no("Il servizio non sa leggere un file da metà"),
            _ => Ok(Page(Some(r))),
        }
    }

    async fn write(&self, path: &str, how: Start, size: Option<u64>) -> Got<Store> {
        let path = tidy(&self.home, path);
        let (bucket, key) = split(&path);
        if key.is_empty() {
            return no("I file stanno dentro un contenitore (bucket): aprine uno");
        }
        let old = self.head(&path).await?;
        let (new, headers) = match (how, old) {
            (Start::After, _) => return said(StatusCode::OpUnsupported, "Su S3 non si può continuare un file"),
            (Start::New(_), Some(_)) => return no(TAKEN),
            (Start::New(_), None) => {
                if self.full(bucket, &format!("{key}/")).await? != (false, false) {
                    return no(TAKEN);
                }
                (true, vec![])
            }
            (Start::Over, Some(r)) => (false, traits(&r)),
            (Start::Over, None) => return said(StatusCode::NoSuchFile, ""),
        };
        let part = size.unwrap_or(0).div_ceil(PARTS).max(PART).next_multiple_of(1 << 20);
        Ok(Store { cloud: self.clone(), bucket: bucket.into(), key: key.into(), new, headers, part, hold: vec![], sent: 0, parts: 0, id: None, busy: None, tags: vec![], sealed: false, turn: self.web.wire.link.turn() })
    }
}

/// Ciò che il servizio ripete a chi scarica: chi sostituisce il contenuto non deve perderlo.
fn traits(r: &Reply) -> Pairs {
    const KEEP: [&str; 7] = ["content-type", "cache-control", "content-disposition", "content-encoding", "content-language", "expires", "x-amz-website-redirect-location"];
    r.headers.iter().filter(|(k, _)| KEEP.contains(&k.as_str()) || k.as_str().starts_with("x-amz-meta-"))
        .filter_map(|(k, v)| Some((k.to_string(), v.to_str().ok()?.to_string()))).collect()
}

impl Cloud {
    async fn begin(&self, bucket: &str, key: &str, headers: &[(String, String)]) -> Got<String> {
        let x = self.page(Method::POST, bucket, key, &[("uploads", "")], headers, Bytes::new(), STILL).await?;
        match x.say("UploadId") {
            Some(id) if !id.is_empty() => Ok(id.into()),
            _ => no("Il servizio non accetta file grandi"),
        }
    }

    async fn finish(&self, bucket: &str, key: &str, id: &str, tags: &[String], new: bool) -> Got<()> {
        let parts: String = tags.iter().enumerate().map(|(i, t)| format!("<Part><PartNumber>{}</PartNumber><ETag>{}</ETag></Part>", i + 1, t.replace('&', "&amp;").replace('<', "&lt;"))).collect();
        let body = Bytes::from(format!("<CompleteMultipartUpload xmlns=\"http://s3.amazonaws.com/doc/2006-03-01/\">{parts}</CompleteMultipartUpload>"));
        self.once(new, |h| {
            let body = body.clone();
            async move { self.page(Method::POST, bucket, key, &[("uploadId", id)], &h, body, LONG).await.map(drop) }
        }).await
    }

    /// Con `new` il nome si prende solo se è ancora libero. Qualche servizio non lo sa
    /// garantire: lì vale il controllo fatto prima di cominciare.
    async fn once<F: std::future::Future<Output = Got<()>>>(&self, new: bool, act: impl Fn(Pairs) -> F) -> Got<()> {
        if !new {
            return act(vec![]).await;
        }
        match act(vec![("if-none-match".into(), "*".into())]).await {
            Err(Fail::Said(StatusCode::OpUnsupported, _)) => act(vec![]).await,
            r => r,
        }
    }

    /// I pezzi di un file mai finito occupano spazio, e si pagano. Vale anche se la scheda si chiude:
    /// `turn` fa aspettare chi la chiude, che dopo può togliere anche il jump host.
    fn abandon(self: &Arc<Self>, bucket: String, key: String, id: String, turn: Turn) {
        let me = self.clone();
        tokio::spawn(async move {
            let _turn = turn;
            let done = match me.call(Method::DELETE, &bucket, &key, &[("uploadId", &id)], &[], Bytes::new(), STILL).await {
                Err(Fail::Lost) => tokio::time::timeout(Duration::from_secs(10), me.farewell(&bucket, &key, &id)).await.unwrap_or(false),
                Err(Fail::Said(code, why)) => code == StatusCode::NoSuchFile || why == GONE,
                Ok(_) => true,
            };
            if !done {
                me.web.wire.say(format!("Un caricamento interrotto è rimasto a metà sul servizio, e può costare: /{bucket}/{key}. Toglilo dal sito del servizio"));
            }
        });
    }

    /// Lo stesso a luogo chiuso, quando le altre richieste non partono più: un solo tentativo, e senza domande.
    /// Risponde se i pezzi non ci sono più. Se la cassaforte si è bloccata la chiave non c'è: tenerla sarebbe peggio.
    async fn farewell(&self, bucket: &str, key: &str, id: &str) -> bool {
        let Some(secret) = self.web.wire.known() else { return false };
        let (path, q) = (format!("/{}/{}", encode(bucket, false), encode(key, true)), query(&[("uploadId", id)]));
        let region = self.region.lock().unwrap().clone();
        let headers = self.signed(&secret, &region, &Method::DELETE, &path, &q, &[], &hex(&Sha256::digest(b"")));
        let r = self.web.send_now(&Method::DELETE, &format!("{path}?{q}"), &headers, Load::Bytes(Bytes::new()), STILL).await;
        r.is_ok_and(|r| r.status.is_success() || r.status.as_u16() == 404)
    }
}

/// Un file in arrivo. I pezzi partono uno alla volta mentre si riempie il successivo.
pub(crate) struct Store {
    cloud: Arc<Cloud>,
    bucket: String,
    key: String,
    new: bool,
    headers: Pairs,
    part: u64,
    hold: Vec<u8>,
    sent: u64,
    parts: u64,
    id: Option<String>,
    busy: Option<JoinHandle<Got<String>>>,
    tags: Vec<String>,
    sealed: bool,
    turn: Turn,
}

impl Store {
    async fn settle(&mut self) -> Got<()> {
        if let Some(b) = self.busy.take() {
            let tag = b.await.map_err(|_| Fail::Lost)??;
            self.tags.push(tag);
        }
        Ok(())
    }

    async fn push(&mut self, data: Vec<u8>) -> Got<()> {
        self.settle().await?;
        if self.id.is_none() {
            self.id = Some(self.cloud.begin(&self.bucket, &self.key, &self.headers).await?);
        }
        self.parts += 1;
        if self.parts > PARTS {
            return no(GROWN);
        }
        let (c, bucket, key, id, n) = (self.cloud.clone(), self.bucket.clone(), self.key.clone(), self.id.clone().unwrap_or_default(), self.parts.to_string());
        self.busy = Some(tokio::spawn(async move {
            let mut r = c.call(Method::PUT, &bucket, &key, &[("partNumber", &n), ("uploadId", &id)], &[], data.into(), LONG).await?;
            r.text().await?;
            Ok(r.header("etag").unwrap_or("").to_string())
        }));
        Ok(())
    }
}

impl Writer for Store {
    async fn put(&mut self, data: Vec<u8>) -> Got<()> {
        self.sent += data.len() as u64;
        self.hold.extend_from_slice(&data);
        while self.hold.len() as u64 > self.part {
            let rest = self.hold.split_off(self.part as usize);
            let full = std::mem::replace(&mut self.hold, rest);
            self.push(full).await?;
        }
        Ok(())
    }

    fn seal(&mut self, size: u64) -> Got<()> {
        self.sealed = size == self.sent;
        if self.sealed { Ok(()) } else { no(GROWN) }
    }

    fn attrs(&self) -> Option<FileAttributes> {
        Some(plain(false, self.sent, None))
    }

    async fn end(mut self) -> Got<()> {
        if !self.sealed {
            return no("La copia è stata interrotta");
        }
        let last = std::mem::take(&mut self.hold);
        if self.id.is_none() {
            let me = &self;
            let body = Bytes::from(last);
            return me.cloud.once(me.new, |mut h| {
                h.extend(me.headers.clone());
                let body = body.clone();
                async move { me.cloud.call(Method::PUT, &me.bucket, &me.key, &[], &h, body, LONG).await?.text().await.map(drop) }
            }).await;
        }
        if !last.is_empty() {
            self.push(last).await?;
        }
        self.settle().await?;
        self.cloud.finish(&self.bucket, &self.key, self.id.as_deref().unwrap_or(""), &self.tags, self.new).await?;
        self.id = None;
        Ok(())
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        if let Some(b) = self.busy.take() {
            b.abort();
        }
        if let Some(id) = self.id.take() {
            self.cloud.abandon(self.bucket.clone(), self.key.clone(), id, self.turn.clone());
        }
    }
}

pub(crate) async fn open(s: &Session, way: &str, saved: Option<String>, parent: Option<Arc<Conn>>, env: &Env) -> Res<Arc<Conn>> {
    if s.user.trim().is_empty() {
        return Err("Manca la chiave di accesso".into());
    }
    let wire = Wire::new(s.clone(), parent.clone(), env.clone()).await?;
    wire.consent(way, "I file viaggiano in chiaro: chi sta sulla stessa rete può leggerli e cambiarli. La chiave segreta non viene inviata.\n\nContinua solo su una rete di cui ti fidi. Vale per questo server, raggiunto in questo modo.").await?;
    let home = tidy("/", &s.base);
    let top = match split(&home).0 {
        "" => "/".into(),
        b => format!("/{b}"),
    };
    let web = Web::new(wire);
    web.greet().await?;
    let mut keys = Keys::new(&web.wire, way, env, saved);
    loop {
        let (secret, keep) = keys.next().await?;
        let cloud = Arc::new(Cloud { web: web.clone(), key: s.user.trim().into(), region: Mutex::new(region(s)), home: home.clone() });
        // Una cartella di partenza che non c'è ancora si dice aprendola, non qui.
        let (bucket, _) = split(&home);
        let tried = if bucket.is_empty() { cloud.list("/").await.map(drop) } else { cloud.some(bucket, "", true, "1", None).await.map(drop) };
        match tried {
            Ok(()) => {
                let keep = keys.accepted(&secret, keep);
                let can = Can { kind: "s3", top, whole: true, open: web.wire.open(), ..Default::default() };
                return crate::ssh::place(s, parent, env, web.wire.link.clone(), cloud, can, keep).await;
            }
            Err(Fail::Said(StatusCode::PermissionDenied, why)) if why == "Chiave segreta sbagliata" => {
                if !keys.again() {
                    return Err(why);
                }
            }
            // Una chiave può valere solo per un contenitore.
            Err(Fail::Said(StatusCode::PermissionDenied, why)) if bucket.is_empty() => {
                return Err(format!("{}. Se la chiave vale per un solo contenitore, scrivine il nome nella connessione", if why.is_empty() { "Accesso negato" } else { &why }))
            }
            Err(e) => return Err(web.wire.told(e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "AKIAIOSFODNN7EXAMPLE";
    const SECRET: &str = "wJalrXUtnFEMI/K7MDENG/bPxRfiCYEXAMPLEKEY";
    const EMPTY: &str = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

    fn signature(method: &str, path: &str, q: &str, extra: &[(&str, &str)], payload: &str) -> String {
        let mut h: Pairs = [("host", "examplebucket.s3.amazonaws.com"), ("x-amz-date", "20130524T000000Z"), ("x-amz-content-sha256", payload)].iter().chain(extra).map(|(k, v)| (k.to_string(), v.to_string())).collect();
        h.reverse();
        sign(KEY, SECRET, "us-east-1", method, path, q, &h, payload).rsplit('=').next().unwrap().into()
    }

    /// Gli esempi pubblicati da Amazon nella documentazione della firma versione 4.
    #[test]
    fn firma_degli_esempi_pubblici() {
        assert_eq!(signature("GET", "/test.txt", "", &[("range", "bytes=0-9")], EMPTY), "f0e8bdb87c964420e857bd35b5d6ed310bd44f0170aba48dd91039c6036bdb41");
        let body = hex(&Sha256::digest("Welcome to Amazon S3."));
        let path = format!("/{}", encode("test$file.text", true));
        assert_eq!(signature("PUT", &path, "", &[("date", "Fri, 24 May 2013 00:00:00 GMT"), ("x-amz-storage-class", "REDUCED_REDUNDANCY")], &body), "98ad721746da40c64f1a55b78f14c238d841ea1380cd77a1b5971af0ece108bd");
        assert_eq!(signature("GET", "/", &query(&[("lifecycle", "")]), &[], EMPTY), "fea454ca298b7da1c68078a5d1bdbfbbe0d65c699e0f91ac7a200a0136783543");
        assert_eq!(signature("GET", "/", &query(&[("prefix", "J"), ("max-keys", "2")]), &[], EMPTY), "34b48302e7b5fa45bde8084f4b7868a86f0a534bc59db6670ed5711ef69dc6f7");
    }

    #[test]
    fn regione_dall_indirizzo() {
        for (host, set, want) in [
            ("s3.eu-south-1.amazonaws.com", "", "eu-south-1"),
            ("s3-eu-west-1.amazonaws.com", "", "eu-west-1"),
            ("s3.dualstack.eu-west-3.amazonaws.com", "", "eu-west-3"),
            ("s3.cn-north-1.amazonaws.com.cn", "", "cn-north-1"),
            ("s3.amazonaws.com", "", "us-east-1"),
            ("nas.casa", "", "us-east-1"),
            ("nas.casa", " garage ", "garage"),
        ] {
            assert_eq!(region(&Session { host: host.into(), region: set.into(), ..Default::default() }), want);
        }
    }

    #[test]
    fn percorsi() {
        assert_eq!(split("/"), ("", ""));
        assert_eq!(split("/b"), ("b", ""));
        assert_eq!(split("/b/c/d"), ("b", "c/d"));
        assert_eq!(parent("/b/c"), "/b");
        assert_eq!(tidy("/b/c", "../x/./y//"), "/b/x/y");
        assert_eq!(tidy("/b", "/../.."), "/");
        assert!(now().len() == 16 && now().ends_with('Z') && now().as_bytes()[8] == b'T', "{}", now());
    }
}
