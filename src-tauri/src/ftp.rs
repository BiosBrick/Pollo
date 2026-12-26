//! FTP protetto da TLS e, solo con il consenso della persona, in chiaro.
//!
//! Ogni file in viaggio occupa una connessione con il suo accesso: se ne tengono poche pronte,
//! e quante ne concede il server si scopre quando dice di no.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use bytes::Bytes;
use russh_sftp::protocol::{File, FileAttributes, StatusCode};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::place::{fair, no, plain, said, tidy, Can, Fail, Got, Place, Reader, Start, Writer};
use crate::put::DRAFT;
use crate::ssh::{Conn, Env, Res};
use crate::store::Session;
use crate::web::{GROWN, LONG, MANY, STILL};
use crate::wire::{date, epoch, month, Keys, Pipe, Wire};

/// Connessioni insieme, al massimo.
const LINES: usize = 4;
/// Nome e password di chi entra senza un nome suo.
const NOBODY: &str = "anonymous";
const TAKEN: &str = "Il nome è già usato";
const UNCLEAR: &str = "Il server ha dato un elenco che non si capisce";

/// Che cosa ha detto il server di saper fare.
#[derive(Clone, Default, Debug)]
struct Feats {
    mlst: bool,
    mfmt: bool,
    size: bool,
    chmod: bool,
}

struct Said {
    code: u16,
    text: String,
}

impl Said {
    fn good(&self) -> bool {
        (200..400).contains(&self.code)
    }
}

struct Line {
    io: BufReader<Pipe>,
    used: Instant,
}

/// La risposta può essere su più righe: comincia con "123-" e finisce con "123 ".
async fn hear(io: &mut BufReader<Pipe>) -> std::io::Result<Said> {
    let bad = |t: &str| std::io::Error::other(t.to_string());
    let (mut all, mut code) = (String::new(), None);
    loop {
        let mut line = vec![];
        (&mut *io).take(16 * 1024).read_until(b'\n', &mut line).await?;
        if line.last() != Some(&b'\n') || all.len() > 1 << 20 {
            return Err(bad(if line.is_empty() { "collegamento chiuso" } else { "risposta non valida" }));
        }
        let line = String::from_utf8_lossy(&line);
        let line = line.trim_end_matches(['\r', '\n']);
        let mine = line.get(..3).and_then(|c| c.parse::<u16>().ok());
        let first = code.is_none();
        let last = mine.is_some() && (first || mine == code) && matches!(line.as_bytes().get(3), None | Some(b' '));
        if first {
            code = Some(mine.filter(|c| (100..600).contains(c)).ok_or_else(|| bad("non risponde un server FTP"))?);
        }
        if first || last { all += line.get(4..).unwrap_or("") } else { all += line }
        if last {
            return Ok(Said { code: code.unwrap_or(0), text: all });
        }
        all.push('\n');
    }
}

fn odd_name(path: &str) -> bool {
    path.contains(['\r', '\n', '\0'])
}

fn refusal(s: &Said) -> Fail {
    let t = s.text.to_lowercase();
    let denied = t.contains("denied") || t.contains("permission") || t.contains("not allowed") || t.contains("not permitted");
    let (code, why) = match s.code {
        550 | 450 if denied => (StatusCode::PermissionDenied, String::new()),
        550 => (StatusCode::NoSuchFile, String::new()),
        452 | 552 => (StatusCode::Failure, "Spazio esaurito sul server".into()),
        530 | 532 => (StatusCode::PermissionDenied, format!("Il server non lo permette: {}", s.text)),
        500 | 502 | 504 => (StatusCode::OpUnsupported, String::new()),
        c => (StatusCode::Failure, format!("Il server ha risposto {c} {}", s.text.lines().next().unwrap_or(""))),
    };
    Fail::Said(code, why)
}

/// Che cosa c'è a un certo nome.
#[derive(Clone, Debug, PartialEq)]
struct Item {
    name: String,
    /// Bit del tipo e dei permessi.
    mode: u32,
    /// Assente se il server non la dice: non vuol dire che il file sia vuoto.
    size: Option<u64>,
    mtime: Option<u32>,
    link: Option<String>,
}

/// Una riga di MLSD: `type=file;size=12;modify=20240102030405;UNIX.mode=0644; nome`.
fn fact(line: &str) -> Option<(String, Item)> {
    let (facts, name) = line.trim_start_matches(' ').split_once(' ')?;
    let mut i = Item { name: name.into(), mode: 0, size: None, mtime: None, link: None };
    let (mut kind, mut mode) = (String::new(), None);
    for f in facts.split(';') {
        let Some((k, v)) = f.split_once('=') else { continue };
        match k.to_ascii_lowercase().as_str() {
            "type" => kind = v.into(),
            "size" => i.size = v.parse().ok(),
            "modify" => i.mtime = date(v),
            "unix.mode" => mode = u32::from_str_radix(v, 8).ok().map(|m| m & 0o7777),
            _ => {}
        }
    }
    let low = kind.to_ascii_lowercase();
    let dir = matches!(low.as_str(), "dir" | "cdir" | "pdir");
    if let Some(at) = low.find("slink:") {
        i.link = Some(kind[at + 6..].into());
    } else if low.contains("symlink") {
        i.link = Some(String::new());
    }
    i.mode = match (&i.link, dir) {
        (Some(_), _) => 0o120777,
        (_, true) => 0o040000 | mode.unwrap_or(0o755),
        _ => 0o100000 | mode.unwrap_or(0o644),
    };
    Some((low, i))
}

/// Una riga di LIST, come la scrive `ls -l` o come la scrive Windows. `now`: per l'anno, che spesso manca.
fn row(line: &str, now: u32) -> Option<Item> {
    let word = |s: &mut &str| {
        let t = s.trim_start_matches(' ');
        let (w, rest) = t.split_once(' ')?;
        *s = rest;
        Some(w.to_string())
    };
    let mut rest = line;
    let first = word(&mut rest)?;
    if first.as_bytes()[0].is_ascii_digit() {
        let mut d = first.split('-').map(|n| n.parse::<i64>().ok());
        let (m, day, y) = (d.next()??, d.next()??, d.next()??);
        let y = if y < 70 { 2000 + y } else if y < 100 { 1900 + y } else { y };
        let time = word(&mut rest)?;
        let (h, min) = time.get(..5)?.split_once(':')?;
        let (h, min): (i64, i64) = (h.parse().ok()?, min.parse().ok()?);
        let h = match time.get(5..)?.to_ascii_uppercase().as_str() { "PM" => h % 12 + 12, "AM" => h % 12, _ => h };
        let size = word(&mut rest)?;
        let dir = size == "<DIR>";
        let name = rest.trim_start_matches(' ').to_string();
        return Some(Item { name, mode: if dir { 0o040755 } else { 0o100644 }, size: Some(if dir { 0 } else { size.parse().ok()? }), mtime: epoch(y, m, day, h, min, 0), link: None });
    }
    let b = first.as_bytes();
    if b.len() < 10 || !b"-dlbcps".contains(&b[0]) {
        return None;
    }
    let mut mode = match b[0] { b'd' => 0o040000, b'l' => 0o120000, b'b' => 0o060000, b'c' => 0o020000, b'p' => 0o010000, b's' => 0o140000, _ => 0o100000 };
    for (i, c) in b[1..10].iter().enumerate() {
        if !matches!(c, b'-' | b'S' | b'T') {
            mode |= 1 << (8 - i);
        }
        if i % 3 == 2 && matches!(c, b's' | b'S' | b't' | b'T') {
            mode |= [0o4000, 0o2000, 0o1000][i / 3];
        }
    }
    // Il gruppo può mancare, e nei nomi può esserci uno spazio: fa fede il mese.
    let mut words = vec![];
    let day = loop {
        let w = word(&mut rest)?;
        if words.len() >= 2 && month(&w).is_some() && words.last().is_some_and(|s: &String| s.parse::<u64>().is_ok()) {
            words.push(w);
            break word(&mut rest)?.parse::<i64>().ok()?;
        }
        words.push(w);
        if words.len() > 8 {
            return None;
        }
    };
    let (m, size) = (month(words.last()?)?, words[words.len() - 2].parse().ok()?);
    let when = word(&mut rest)?;
    let mtime = match when.split_once(':') {
        Some((h, min)) => {
            let y = 1970 + i64::from(now) / 31_556_952;
            let (h, min) = (h.parse().ok()?, min.parse().ok()?);
            // Senza anno vuol dire negli ultimi mesi; un giorno di margine per i fusi.
            [y + 1, y, y - 1].into_iter().filter_map(|y| epoch(y, m, day, h, min, 0)).find(|t| *t <= now.saturating_add(86_400))
        }
        None => epoch(when.parse().ok()?, m, day, 0, 0, 0),
    };
    let (name, link) = match rest.split_once(" -> ").filter(|_| b[0] == b'l') {
        Some((n, to)) => (n, Some(to.to_string())),
        None => (rest, None),
    };
    Some(Item { name: name.into(), mode, size: Some(size), mtime, link })
}

fn now() -> u32 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as u32)
}

struct Host {
    wire: Wire,
    user: String,
    home: String,
    feats: Feats,
    idle: Mutex<Vec<Line>>,
    room: Arc<Semaphore>,
    /// Quante di [`LINES`] il server non concede.
    gone: AtomicUsize,
}

/// Una connessione in uso; finito bene torna tra quelle pronte.
struct Busy {
    host: Arc<Host>,
    line: Option<Line>,
    turn: Option<OwnedSemaphorePermit>,
}

impl Busy {
    async fn hear(&mut self, wait: u64) -> Got<Said> {
        let host = self.host.clone();
        let Some(line) = &mut self.line else { return Err(Fail::Lost) };
        match host.wire.guard(tokio::time::timeout(Duration::from_secs(wait), hear(&mut line.io))).await? {
            Ok(Ok(s)) if s.code != 421 => return Ok(s),
            Ok(r) => {
                let e = match r { Ok(s) => s.text, Err(e) => e.to_string() };
                self.line = None;
                Err(host.wire.guard(host.wire.blame(e)).await?)
            }
            Err(_) => {
                self.line = None;
                Err(host.wire.guard(host.wire.blame("tempo scaduto")).await?)
            }
        }
    }

    async fn say(&mut self, text: &str) -> Got<()> {
        // Una riga in più sarebbe un altro comando.
        if odd_name(text) {
            return no("Questo nome non si può usare con FTP");
        }
        let host = self.host.clone();
        let Some(line) = &mut self.line else { return Err(Fail::Lost) };
        let sent = async {
            line.io.write_all(format!("{text}\r\n").as_bytes()).await?;
            line.io.flush().await
        };
        match host.wire.guard(tokio::time::timeout(Duration::from_secs(STILL), sent)).await? {
            Ok(Ok(())) => Ok(()),
            _ => {
                self.line = None;
                Err(host.wire.guard(host.wire.blame("collegamento chiuso")).await?)
            }
        }
    }

    async fn try_(&mut self, text: &str) -> Got<Said> {
        self.say(text).await?;
        self.hear(STILL).await
    }

    async fn ask(&mut self, text: &str) -> Got<Said> {
        let s = self.try_(text).await?;
        if s.good() { Ok(s) } else { Err(refusal(&s)) }
    }

    /// Apre un collegamento per i dati e fa partire `text`. L'indirizzo che dice il server non
    /// conta: i dati passano sempre da quello della connessione.
    async fn data(&mut self, text: &str, from: u64) -> Got<Pipe> {
        let s = self.try_("EPSV").await?;
        let port = if s.code == 229 {
            s.text.rsplit_once('(').and_then(|(_, p)| p.split(|c: char| !c.is_ascii_digit()).find(|n| !n.is_empty())?.parse().ok())
        } else {
            let s = self.ask("PASV").await?;
            let from = s.text.find(|c: char| c.is_ascii_digit()).unwrap_or(0);
            let n: Vec<u16> = s.text[from..].split(',').filter_map(|n| n.trim().split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()).collect();
            match n[..] {
                [_, _, _, _, a, b] if a < 256 && b < 256 => Some(a * 256 + b),
                _ => None,
            }
        };
        let Some(port) = port.filter(|p| *p > 0) else { return no("Il server non dice dove passano i dati") };
        let host = self.host.clone();
        let pipe = host.wire.guard(host.wire.tcp(port)).await?;
        let Ok(pipe) = pipe else { return no(format!("La porta {port}, da cui passano i dati, non si raggiunge: può bloccarla un firewall")) };
        if from > 0 {
            self.ask(&format!("REST {from}")).await?;
        }
        let s = self.try_(text).await?;
        if !(100..200).contains(&s.code) {
            return Err(refusal(&s));
        }
        if host.wire.open() {
            return Ok(pipe);
        }
        match host.wire.guard(host.wire.secure(pipe)).await? {
            Ok(p) => Ok(p),
            Err(e) => {
                self.line = None;
                no(e)
            }
        }
    }

    /// Un elenco intero, a righe.
    async fn rows(&mut self, text: &str) -> Got<Vec<String>> {
        let mut pipe = self.data(text, 0).await?;
        let host = self.host.clone();
        let (mut all, mut buf, mut cut) = (vec![], vec![0; 64 * 1024], false);
        loop {
            match host.wire.guard(tokio::time::timeout(Duration::from_secs(STILL), pipe.read(&mut buf))).await? {
                Ok(Ok(0)) => break,
                Ok(Ok(n)) => all.extend_from_slice(&buf[..n]),
                // Qualche server chiude senza salutare: vale solo se poi dice di aver finito.
                Ok(Err(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
                    cut = true;
                    break;
                }
                _ => {
                    self.line = None;
                    return Err(host.wire.guard(host.wire.blame("elenco interrotto")).await?);
                }
            }
            if all.len() > 64 << 20 {
                self.line = None;
                return no("Risposta del server troppo lunga");
            }
        }
        drop(pipe);
        if all.iter().filter(|b| **b == b'\n').count() > MANY {
            self.line = None;
            return no("Risposta del server troppo lunga");
        }
        let s = self.hear(STILL).await?;
        // Senza saluto e senza una riga intera in fondo, può mancarne un pezzo.
        if !s.good() || cut && !all.is_empty() && !all.ends_with(b"\n") {
            return no("Il server non ha dato l'elenco completo");
        }
        Ok(String::from_utf8_lossy(&all).lines().map(|l| l.trim_end_matches('\r').to_string()).filter(|l| !l.is_empty()).collect())
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        if let Some(mut l) = self.line.take() {
            l.used = Instant::now();
            self.host.idle.lock().unwrap().push(l);
        }
        self.turn = None;
    }
}

/// Perché non si è entrati.
enum Enter {
    /// Il server ha detto di no: `true` se è colpa di nome o password.
    Refused(bool, String),
    Broken(String),
}

/// Apre una connessione ed entra. Dopo questo, comandi e dati sono protetti come vuole la persona.
async fn enter(wire: &Wire, user: &str, secret: &str) -> Result<(Line, Feats), Enter> {
    let broken = |e: std::io::Error| Enter::Broken(e.to_string());
    let s = &wire.session;
    if odd_name(secret) || odd_name(user) {
        return Err(Enter::Refused(false, "Nome e password non possono andare a capo".into()));
    }
    let mut pipe = wire.tcp(s.port).await.map_err(Enter::Broken)?;
    let steps = async {
        if s.tls == "implicit" {
            pipe = wire.secure(pipe).await.map_err(Enter::Broken)?;
        }
        let mut io = BufReader::new(pipe);
        let hello = hear(&mut io).await.map_err(broken)?;
        if hello.code != 220 {
            return Err(Enter::Refused(false, format!("Il server ha risposto {} {}", hello.code, hello.text)));
        }
        async fn ask(io: &mut BufReader<Pipe>, text: &str) -> Result<Said, Enter> {
            let r = async {
                io.write_all(format!("{text}\r\n").as_bytes()).await?;
                io.flush().await?;
                hear(io).await
            };
            r.await.map_err(|e| Enter::Broken(e.to_string()))
        }
        if !matches!(s.tls.as_str(), "implicit" | "none") {
            // Chi sta in mezzo può far sparire questa risposta: senza protezione la password non parte.
            if ask(&mut io, "AUTH TLS").await?.code != 234 {
                return Err(Enter::Refused(false, "Il server non offre una connessione protetta (TLS): la password non è stata inviata".into()));
            }
            // Ciò che è arrivato prima della cifratura può averlo scritto chiunque.
            if !io.buffer().is_empty() {
                return Err(Enter::Broken("risposta non valida".into()));
            }
            io = BufReader::new(wire.secure(io.into_inner()).await.map_err(Enter::Broken)?);
        }
        let mut r = ask(&mut io, &format!("USER {user}")).await?;
        if r.code == 331 {
            r = ask(&mut io, &format!("PASS {secret}")).await?;
        }
        match r.code {
            230 | 202 => {}
            332 => return Err(Enter::Refused(false, "Il server chiede anche un account, che qui non c'è".into())),
            c => {
                let many = r.text.to_lowercase();
                let many = c == 421 || many.contains("too many") || many.contains("maximum") || many.contains("limit");
                return Err(Enter::Refused(c == 530 && !many, format!("Il server ha risposto {c} {}", r.text)));
            }
        }
        let f = ask(&mut io, "FEAT").await?;
        let list: Vec<String> = f.text.lines().skip(1).map(|l| l.trim().to_uppercase()).filter(|_| f.code == 211).collect();
        let has = |n: &str| list.iter().any(|l| l == n || l.starts_with(&format!("{n} ")));
        let mut feats = Feats { mlst: has("MLST"), mfmt: has("MFMT"), size: has("SIZE"), chmod: list.iter().any(|l| l.contains("CHMOD")) };
        if !feats.chmod {
            feats.chmod = ask(&mut io, "SITE HELP").await?.text.to_uppercase().contains("CHMOD");
        }
        if has("UTF8") {
            ask(&mut io, "OPTS UTF8 ON").await?;
        }
        if s.tls != "none" {
            ask(&mut io, "PBSZ 0").await?;
            if !ask(&mut io, "PROT P").await?.good() {
                return Err(Enter::Refused(false, "Il server non protegge i file in viaggio".into()));
            }
        }
        if !ask(&mut io, "TYPE I").await?.good() {
            return Err(Enter::Refused(false, "Il server non copia i file così come sono".into()));
        }
        Ok((Line { io, used: Instant::now() }, feats))
    };
    tokio::time::timeout(Duration::from_secs(STILL), steps).await.unwrap_or_else(|_| Err(Enter::Broken("Tempo scaduto: il server non risponde".into())))
}

impl Host {
    /// Una connessione libera, o una nuova.
    async fn line(self: &Arc<Self>) -> Got<Busy> {
        let mut tries = 0;
        loop {
            let turn = self.wire.guard(tokio::time::timeout(Duration::from_secs(STILL), self.room.clone().acquire_owned())).await?;
            let Ok(Ok(turn)) = turn else { return no("Il server concede poche connessioni insieme, e sono tutte occupate: riprova tra poco") };
            let mut busy = Busy { host: self.clone(), line: None, turn: Some(turn) };
            loop {
                let Some(l) = self.idle.lock().unwrap().pop() else { break };
                let quiet = l.used.elapsed();
                busy.line = Some(l);
                if quiet < Duration::from_secs(10) {
                    return Ok(busy);
                }
                // Dopo un po' di silenzio il server può averla chiusa.
                let Some(line) = &mut busy.line else { break };
                let alive = async {
                    line.io.write_all(b"NOOP\r\n").await?;
                    line.io.flush().await?;
                    hear(&mut line.io).await
                };
                if matches!(self.wire.guard(tokio::time::timeout(Duration::from_secs(10), alive)).await?, Ok(Ok(s)) if s.good()) {
                    return Ok(busy);
                }
                busy.line = None;
            }
            let secret = if self.wire.session.user.is_empty() { zeroize::Zeroizing::new(NOBODY.into()) } else { self.wire.password().await? };
            match self.wire.guard(enter(&self.wire, &self.user, &secret)).await? {
                Ok((l, _)) => {
                    busy.line = Some(l);
                    return Ok(busy);
                }
                Err(Enter::Refused(true, _)) if !self.wire.session.user.is_empty() && self.wire.refused() => return said(StatusCode::PermissionDenied, "Password non accettata"),
                // Ne concede meno: si aspetta che se ne liberi una delle altre.
                Err(Enter::Refused(_, why)) => {
                    if self.room.available_permits() + 1 >= self.limit() {
                        // Un'altra può essersi liberata proprio adesso, o il server non sa ancora che è chiusa.
                        if tries == 3 {
                            return no(why);
                        }
                        tries += 1;
                        drop(busy);
                        self.wire.guard(tokio::time::sleep(Duration::from_millis(500))).await?;
                        continue;
                    }
                    if let Some(t) = busy.turn.take() {
                        t.forget();
                        self.gone.fetch_add(1, Ordering::Relaxed);
                    }
                }
                Err(Enter::Broken(_)) => return Err(Fail::Lost),
            }
        }
    }

    fn limit(&self) -> usize {
        LINES - self.gone.load(Ordering::Relaxed).min(LINES)
    }

    /// Dove non si possono cambiare, i permessi si mostrano uguali per tutti. `None`: un file di cui non si sa la dimensione.
    fn attrs(&self, i: &Item) -> Option<FileAttributes> {
        let kind = i.mode & 0o170000;
        let dir = kind == 0o040000;
        let size = if kind == 0o100000 { i.size? } else { i.size.filter(|_| !dir).unwrap_or(0) };
        let mut a = plain(dir, size, i.mtime);
        if self.feats.chmod || i.mode & 0o170000 != 0o100000 && !dir {
            a.permissions = Some(i.mode);
        }
        Some(a)
    }

    /// Ciò che c'è in una cartella, e le righe che non si sono capite.
    async fn all(self: &Arc<Self>, line: &mut Busy, path: &str) -> Got<(Vec<Item>, Vec<String>)> {
        if self.feats.mlst {
            let rows = line.rows(&format!("MLSD {path}")).await?;
            let mut out = vec![];
            for r in &rows {
                let Some((kind, i)) = fact(r) else { return no(UNCLEAR) };
                if !matches!(kind.as_str(), "cdir" | "pdir") && i.name != "." && i.name != ".." {
                    out.push(i);
                }
            }
            return Ok((out, vec![]));
        }
        // Un percorso con spazi o trattini, in LIST, può essere preso per qualcos'altro.
        line.ask(&format!("CWD {path}")).await?;
        let mut rows = match line.rows("LIST -a").await {
            Err(Fail::Said(..)) => vec![],
            r => r?,
        };
        if rows.is_empty() {
            rows = line.rows("LIST").await?;
        }
        let now = now();
        let (mut out, mut odd) = (vec![], vec![]);
        for r in rows.into_iter().filter(|r| !r.to_lowercase().starts_with("total ")) {
            match row(&r, now) {
                Some(i) if i.name == "." || i.name == ".." => {}
                Some(i) => out.push(i),
                None => odd.push(r),
            }
        }
        // Se non si capisce nulla non è una cartella vuota.
        if out.is_empty() && !odd.is_empty() {
            return no(UNCLEAR);
        }
        Ok((out, odd))
    }

    async fn one(self: &Arc<Self>, line: &mut Busy, path: &str) -> Got<Item> {
        let root = Item { name: String::new(), mode: 0o040755, size: None, mtime: None, link: None };
        if self.feats.mlst {
            let s = line.ask(&format!("MLST {path}")).await?;
            return match s.text.lines().skip(1).find_map(fact) {
                Some((_, i)) => Ok(i),
                None => no("Il server ha dato una risposta che non si capisce"),
            };
        }
        let Some((dir, name)) = path.rsplit_once('/').filter(|(_, n)| !n.is_empty()) else { return Ok(root) };
        let dir = if dir.is_empty() { "/" } else { dir };
        // Una cartella che non si può guardare, come quella che contiene la propria, può esserci lo stesso.
        let found = match self.all(line, dir).await {
            Ok((all, odd)) => match all.into_iter().find(|i| i.name == name) {
                // Può essere in una riga che non si capisce: dirlo assente lo farebbe sostituire senza chiedere.
                None if odd.iter().any(|r| r.contains(name) || r.contains('\u{fffd}')) => return no(UNCLEAR),
                i => i,
            },
            Err(Fail::Said(..)) if line.try_(&format!("CWD {path}")).await?.good() => Some(root),
            Err(e) => return Err(e),
        };
        // La data ha solo i minuti: MDTM direbbe di più, ma non sarebbe quella dell'elenco.
        found.map_or_else(|| said(StatusCode::NoSuchFile, ""), Ok)
    }

    /// Il percorso a cui porta un link, passando anche da altri link.
    async fn follow(self: &Arc<Self>, line: &mut Busy, path: String) -> Got<(String, Option<Item>)> {
        let mut path = path;
        for _ in 0..8 {
            let i = match self.one(line, &path).await {
                Ok(i) => i,
                Err(Fail::Said(StatusCode::NoSuchFile, _)) => return Ok((path, None)),
                Err(e) => return Err(e),
            };
            match &i.link {
                Some(to) if !to.is_empty() => path = tidy(path.rsplit_once('/').map_or("/", |p| p.0), to),
                // Il server non dice dove porta: almeno si sa se è una cartella.
                Some(_) => {
                    let dir = line.try_(&format!("CWD {path}")).await?.good();
                    return Ok((path, Some(Item { mode: if dir { 0o040755 } else { 0o100644 }, link: None, ..i })));
                }
                None => return Ok((path, Some(i))),
            }
        }
        no("Troppi link uno dentro l'altro")
    }

    fn at(&self, path: &str) -> Got<String> {
        let p = tidy(&self.home, path);
        if odd_name(&p) { no("Questo nome non si può usare con FTP") } else { Ok(p) }
    }

    async fn free(self: &Arc<Self>, line: &mut Busy, path: &str) -> Got<()> {
        match self.one(line, path).await {
            Ok(_) => no(TAKEN),
            Err(Fail::Said(StatusCode::NoSuchFile, _)) => Ok(()),
            Err(e) => Err(e),
        }
    }
}

pub(crate) struct Down {
    line: Option<Busy>,
    pipe: Option<Pipe>,
    /// Quanti byte mancano, se si sa.
    left: Option<u64>,
}

impl Reader for Down {
    async fn more(&mut self) -> Got<Option<Bytes>> {
        let (Some(pipe), Some(line)) = (&mut self.pipe, &mut self.line) else { return Ok(None) };
        let host = line.host.clone();
        let mut buf = vec![0; 128 * 1024];
        let cut = match host.wire.guard(tokio::time::timeout(Duration::from_secs(STILL), pipe.read(&mut buf))).await? {
            Ok(Ok(n)) if n > 0 => {
                buf.truncate(n);
                self.left = self.left.map(|l| l.saturating_sub(n as u64));
                return Ok(Some(buf.into()));
            }
            Ok(Ok(_)) => false,
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => true,
            _ => {
                line.line = None;
                return Err(host.wire.guard(host.wire.blame("il file si è interrotto a metà")).await?);
            }
        };
        self.pipe = None;
        let s = line.hear(STILL).await?;
        // La connessione serve ad altri appena il file è finito.
        self.line = None;
        if !s.good() || self.left.is_some_and(|l| l > 0) || cut && self.left.is_none() {
            return no("Il file si è interrotto a metà");
        }
        Ok(None)
    }

    async fn stop(mut self) {
        // Chiuso il collegamento dei dati, il server risponde e la connessione si può usare ancora.
        if self.pipe.take().is_some() {
            if let Some(line) = &mut self.line {
                let r = match &mut line.line {
                    Some(l) => tokio::time::timeout(Duration::from_secs(5), hear(&mut l.io)).await,
                    None => return,
                };
                if !matches!(r, Ok(Ok(s)) if s.code != 421) {
                    line.line = None;
                }
            }
        }
    }
}

impl Drop for Down {
    fn drop(&mut self) {
        // Interrotto senza aspettare la risposta: quella connessione non è più in ordine.
        if self.pipe.is_some() {
            if let Some(l) = &mut self.line {
                l.line = None;
            }
        }
    }
}

pub(crate) struct Up {
    line: Busy,
    pipe: Option<Pipe>,
    sent: u64,
    /// Quanto deve arrivare in tutto: chi rinuncia chiude prima.
    size: Option<u64>,
}

impl Writer for Up {
    async fn put(&mut self, data: Vec<u8>) -> Got<()> {
        let host = self.line.host.clone();
        let Some(pipe) = &mut self.pipe else { return no("") };
        let sent = tokio::time::timeout(Duration::from_secs(STILL), pipe.write_all(&data));
        match host.wire.guard(sent).await? {
            Ok(Ok(())) => {
                self.sent += data.len() as u64;
                Ok(())
            }
            r => {
                self.pipe = None;
                // Se ha chiuso lui, di solito dice perché.
                if matches!(r, Ok(Err(_))) {
                    let s = self.line.hear(10).await?;
                    if !s.good() {
                        return Err(refusal(&s));
                    }
                }
                self.line.line = None;
                Err(host.wire.guard(host.wire.blame("la copia si è interrotta")).await?)
            }
        }
    }

    fn attrs(&self) -> Option<FileAttributes> {
        Some(plain(false, self.sent, None))
    }

    async fn end(mut self) -> Got<()> {
        let host = self.line.host.clone();
        let Some(mut pipe) = self.pipe.take() else { return no("") };
        let closed = host.wire.guard(tokio::time::timeout(Duration::from_secs(STILL), async {
            pipe.flush().await?;
            pipe.shutdown().await?;
            // Il server può ancora scrivere qualcosa per TLS: chiudergli in faccia farebbe fallire la copia.
            let _ = tokio::time::timeout(Duration::from_secs(2), pipe.read(&mut [0; 64])).await;
            Ok::<_, std::io::Error>(())
        })).await?;
        drop(pipe);
        let s = self.line.hear(LONG).await?;
        if !s.good() {
            return Err(refusal(&s));
        }
        if !matches!(closed, Ok(Ok(()))) || self.size.is_some_and(|s| s != self.sent) {
            return no(GROWN);
        }
        Ok(())
    }
}

impl Drop for Up {
    fn drop(&mut self) {
        if self.pipe.is_some() {
            self.line.line = None;
        }
    }
}

impl Place for Arc<Host> {
    type Reader = Down;
    type Writer = Up;

    async fn real(&self, path: &str) -> Got<Vec<u8>> {
        let p = self.at(path)?;
        if p == self.home || p == "/" {
            return Ok(p.into_bytes());
        }
        Ok(self.follow(&mut self.line().await?, p).await?.0.into_bytes())
    }

    async fn stat(&self, path: &str, follow: bool) -> Got<FileAttributes> {
        let (p, mut line) = (self.at(path)?, self.line().await?);
        let i = if follow { self.follow(&mut line, p).await?.1 } else { Some(self.one(&mut line, &p).await?) };
        let Some(i) = i else { return said(StatusCode::NoSuchFile, "") };
        self.attrs(&i).map_or_else(|| no("Il server non dice quanto è grande il file"), Ok)
    }

    async fn list(&self, path: &str) -> Got<Vec<File>> {
        let (p, mut line) = (self.at(path)?, self.line().await?);
        let (all, unread) = self.all(&mut line, &p).await?;
        let (mut good, mut bad) = (vec![], vec![]);
        for i in all {
            match self.attrs(&i).filter(|_| fair(&i.name)) {
                Some(a) => good.push(File::new(i.name, a)),
                None => bad.push(i.name),
            }
        }
        self.wire.odd(&p, bad.len() + unread.len(), bad.first().map_or("?", |n| n));
        Ok(good)
    }

    async fn change(&self, path: &str, to: FileAttributes) -> Got<()> {
        let (p, mut line) = (self.at(path)?, self.line().await?);
        let mut missing = false;
        // Prima la data: con certi permessi non si potrebbe più.
        if let Some(t) = to.mtime {
            if self.feats.mfmt {
                let when: String = crate::diary::stamp(t.into()).chars().filter(char::is_ascii_digit).collect();
                line.ask(&format!("MFMT {when} {p}")).await?;
            } else {
                missing = true;
            }
        }
        if let Some(m) = to.permissions {
            if self.feats.chmod {
                line.ask(&format!("SITE CHMOD {:o} {p}", m & 0o7777)).await?;
            } else {
                missing = true;
            }
        }
        if missing { said(StatusCode::OpUnsupported, "Il server non lo sa fare") } else { Ok(()) }
    }

    async fn mkdir(&self, path: &str) -> Got<()> {
        let (p, mut line) = (self.at(path)?, self.line().await?);
        self.free(&mut line, &p).await?;
        line.ask(&format!("MKD {p}")).await.map(drop)
    }

    async fn rmdir(&self, path: &str) -> Got<()> {
        let (p, mut line) = (self.at(path)?, self.line().await?);
        // Qualche server toglierebbe anche ciò che contiene.
        if !matches!(self.all(&mut line, &p).await?, (all, odd) if all.is_empty() && odd.is_empty()) {
            return no("La cartella non è vuota");
        }
        // Da dentro, su Windows, non si può togliere.
        line.ask("CWD /").await?;
        line.ask(&format!("RMD {p}")).await.map(drop)
    }

    async fn remove(&self, path: &str) -> Got<()> {
        let p = self.at(path)?;
        self.line().await?.ask(&format!("DELE {p}")).await.map(drop)
    }

    async fn rename(&self, from: &str, to: &str, over: bool) -> Got<()> {
        let (from, to, mut line) = (self.at(from)?, self.at(to)?, self.line().await?);
        if from == to {
            return Ok(());
        }
        // Molti server sostituirebbero senza dirlo.
        if !over {
            self.free(&mut line, &to).await?;
        }
        line.ask(&format!("RNFR {from}")).await?;
        let s = line.try_(&format!("RNTO {to}")).await?;
        // Qui un 550 non vuol dire che il file non c'è.
        if s.good() { Ok(()) } else { no(format!("Il server ha risposto {} {}", s.code, s.text)) }
    }

    async fn read(&self, path: &str, from: u64) -> Got<Down> {
        let (p, mut line) = (self.at(path)?, self.line().await?);
        let mut size = None;
        if self.feats.size {
            let s = line.try_(&format!("SIZE {p}")).await?;
            size = s.text.trim().parse::<u64>().ok().filter(|_| s.code == 213);
        }
        if from > 0 && size.is_some_and(|s| s <= from) {
            return Ok(Down { line: None, pipe: None, left: None });
        }
        let pipe = line.data(&format!("RETR {p}"), from).await?;
        Ok(Down { line: Some(line), pipe: Some(pipe), left: size.map(|s| s - from) })
    }

    async fn write(&self, path: &str, how: Start, size: Option<u64>) -> Got<Up> {
        let (p, mut line) = (self.at(path)?, self.line().await?);
        let verb = match how {
            Start::Over => "STOR",
            Start::After => "APPE",
            Start::New(mode) => {
                if !p.rsplit('/').next().unwrap_or("").starts_with(DRAFT) {
                    self.free(&mut line, &p).await?;
                }
                // Un file riservato non si può leggere nemmeno mentre arriva.
                if self.feats.chmod && mode.is_some_and(|m| m & 0o077 == 0) {
                    let mut pipe = line.data(&format!("STOR {p}"), 0).await?;
                    let _ = pipe.shutdown().await;
                    drop(pipe);
                    line.hear(STILL).await?;
                    line.ask(&format!("SITE CHMOD {:o} {p}", mode.unwrap_or(0o600))).await?;
                }
                "STOR"
            }
        };
        let size = if verb == "APPE" { None } else { size };
        let pipe = line.data(&format!("{verb} {p}"), 0).await?;
        Ok(Up { line, pipe: Some(pipe), sent: 0, size })
    }
}

pub(crate) async fn open(s: &Session, way: &str, saved: Option<String>, parent: Option<Arc<Conn>>, env: &Env) -> Res<Arc<Conn>> {
    let wire = Wire::new(s.clone(), parent.clone(), env.clone()).await?;
    wire.consent(way, "Password e file viaggiano in chiaro: chi sta sulla stessa rete può leggerli e cambiarli.\n\nContinua solo su una rete di cui ti fidi. Vale per questo server, raggiunto in questo modo.").await?;
    let user = if s.user.is_empty() { NOBODY } else { &s.user };
    let mut keys = Keys::new(&wire, way, env, saved);
    let mut held = None;
    let (line, feats, secret, keep) = loop {
        let (secret, keep) = match held.take() {
            Some(k) => k,
            // Chi entra senza nome non ha una password: per abitudine se ne manda una qualunque.
            None if s.user.is_empty() => (NOBODY.into(), false),
            None => keys.next().await?,
        };
        match enter(&wire, user, &secret).await {
            Ok((l, f)) => break (l, f, secret, keep),
            Err(Enter::Refused(true, _)) if !s.user.is_empty() => {
                if !keys.again() {
                    return Err("Password non accettata".into());
                }
            }
            Err(Enter::Refused(_, why)) => return Err(why),
            Err(Enter::Broken(e)) => {
                wire.trust(e).await?;
                held = Some((secret, keep));
            }
        }
    };
    let keep = if s.user.is_empty() { wire.kept() } else { keys.accepted(&secret, keep) };
    let link = wire.link.clone();
    let can = Can { kind: "ftp", top: "/".into(), modes: feats.chmod, dates: feats.mfmt, folders: true, resume: true, whole: false, open: wire.open() };
    let mut host = Host { wire, user: user.into(), home: "/".into(), feats, idle: Mutex::default(), room: Arc::new(Semaphore::new(LINES)), gone: Default::default() };
    host.idle.lock().unwrap().push(line);
    let tmp = Arc::new(host);
    let mut home = tidy("/", &s.base);
    if s.base.trim().is_empty() {
        let mut l = tmp.line().await.map_err(|f| tmp.wire.told(f))?;
        // La risposta è il percorso tra virgolette, con quelle dentro raddoppiate.
        let said = l.try_("PWD").await.map_err(|f| tmp.wire.told(f))?;
        let path = said.text.split_once('"').and_then(|(_, r)| r.rsplit_once('"')).map(|(p, _)| p.replace("\"\"", "\""));
        home = path.filter(|p| p.starts_with('/')).map_or("/".into(), |p| tidy("/", &p));
    }
    host = Arc::into_inner(tmp).ok_or("Connessione annullata")?;
    host.home = home;
    crate::ssh::place(s, parent, env, link, Arc::new(host), can, keep).await
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u32 = 1_735_000_000; // 24 dicembre 2024

    #[test]
    fn righe_di_list() {
        let i = row("-rw-r--r--   1 mario staff   1234 Mar  3  2020 due  parole.txt", NOW).unwrap();
        assert_eq!((i.name.as_str(), i.mode, i.size, i.mtime), ("due  parole.txt", 0o100644, Some(1234), epoch(2020, 3, 3, 0, 0, 0)));
        let i = row("drwxrwsr-t 2 0 0 4096 Dec 20 10:15 Jan 1 2020", NOW).unwrap();
        assert_eq!((i.name.as_str(), i.mode, i.mtime), ("Jan 1 2020", 0o043775, epoch(2024, 12, 20, 10, 15, 0)));
        assert_eq!(row("-rw------- 1 u 5 Dec 30 10:15 senza-gruppo", NOW).unwrap().mtime, epoch(2023, 12, 30, 10, 15, 0));
        let i = row("lrwxrwxrwx 1 u g 3 Jan 02 2024 qui -> la", NOW).unwrap();
        assert_eq!((i.name.as_str(), i.link.as_deref(), i.mode), ("qui", Some("la"), 0o120777));
        let i = row("01-02-20  03:04PM       <DIR>          Program Files", NOW).unwrap();
        assert_eq!((i.name.as_str(), i.mode, i.mtime), ("Program Files", 0o040755, epoch(2020, 1, 2, 15, 4, 0)));
        assert_eq!(row("12-31-2019  12:04AM  77 a b.txt", NOW).unwrap(), Item { name: "a b.txt".into(), mode: 0o100644, size: Some(77), mtime: epoch(2019, 12, 31, 0, 4, 0), link: None });
        for t in ["", "ciao", "-rw-r--r--", "drwxr-xr-x 1 u g", "errore del server qui", "-rwé------ 1 a", "99é9-99 1:1PM 3 a", "01-02-20 aé:bcPM 3 x"] {
            assert_eq!(row(t, NOW), None, "{t}");
        }
    }

    #[test]
    fn righe_di_mlsd() {
        let (k, i) = fact("type=file;size=12;modify=20240102030405;UNIX.mode=0600; un nome; strano").unwrap();
        assert_eq!((k.as_str(), i.name.as_str(), i.mode, i.size, i.mtime), ("file", "un nome; strano", 0o100600, Some(12), epoch(2024, 1, 2, 3, 4, 5)));
        assert_eq!(fact(" Type=dir;Modify=20240102030405; /una/cartella").unwrap().1.mode, 0o040755);
        assert_eq!(fact("type=OS.unix=slink:/la/Cartella;size=1; l").unwrap().1.link.as_deref(), Some("/la/Cartella"));
        assert!(fact("boh").is_none());
        for t in ["type=file; a", "type=file;size=; a", "type=file;size=-1; a"] {
            assert_eq!(fact(t).unwrap().1.size, None, "{t}");
        }
    }

    #[tokio::test]
    async fn risposte_su_piu_righe() {
        let read = |t: &'static str| async move {
            let (mut a, b) = tokio::io::duplex(1024);
            a.write_all(t.as_bytes()).await.unwrap();
            drop(a);
            hear(&mut BufReader::new(Box::new(b) as Pipe)).await.map(|s| (s.code, s.text)).ok()
        };
        assert_eq!(read("220 ciao\r\n").await, Some((220, "ciao".into())));
        assert_eq!(read("211-Ecco\r\n MLST x;\r\n 211 finto\r\n211 fine\r\n").await, Some((211, "Ecco\n MLST x;\n 211 finto\nfine".into())));
        for t in ["", "ciao mondo\r\n", "211-a\r\nb\r\n", "220 senza fine"] {
            assert_eq!(read(t).await, None, "{t}");
        }
    }
}
