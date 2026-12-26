//! Flotta: lo stesso lavoro su molti server, a ondate, con le risposte mentre arrivano.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::client::Msg;
use russh::{Channel, ChannelMsg, Sig};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::AsyncReadExt;
use tokio::sync::{watch, OwnedSemaphorePermit};
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};

use crate::disk;
use crate::flow::{stopped, Clip, Pace};
use crate::pool::roomy;
use crate::queue::{self, Control, Exists, Transfer};
use crate::ssh::{err, BoxFut, Conn, Res, REFUSED};

pub const STOPPED: &str = "Interrotto";
pub const LOST: &str = "Connessione interrotta";
/// Server su cui si lavora nello stesso momento.
const TOGETHER: usize = 8;
/// Output che si tiene in tutto, inizio e fine di ogni server compresi.
const MEMORY: usize = 32 << 20;
/// Più di così in un solo invio la pagina si fermerebbe.
const BATCH: usize = 2 << 20;
const COLLECT: u64 = 100 << 20;

#[derive(Deserialize, Clone)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Job {
    Command { command: String },
    /// Copia un file di questo computer nella cartella `dest` di ogni server.
    Send { path: PathBuf, dest: String, replace: bool },
    /// Legge lo stesso file da ogni server; con `folder` ne tiene anche una copia.
    Collect { path: String, folder: Option<PathBuf> },
}

/// Novità di un server: `text` si aggiunge, il resto sostituisce ciò che c'era.
#[derive(Clone, Serialize, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    pub session_id: String,
    /// "waiting", "connecting", "running", "asking", "done", "error" oppure "skipped"
    pub state: &'static str,
    pub code: Option<u32>,
    pub text: String,
    pub tail: String,
    pub skipped: u64,
    /// Impronta di tutto l'output.
    pub mark: String,
    /// Messaggio dell'app, non del server.
    pub note: String,
}

struct Row {
    state: &'static str,
    code: Option<u32>,
    note: String,
    clip: Clip,
    changed: bool,
}

/// Lo stato di tutti i server. La pagina riceve solo ciò che è cambiato, a intervalli.
pub struct Board(Mutex<Vec<(String, Row)>>);

fn ended(state: &str) -> bool {
    matches!(state, "done" | "error" | "skipped")
}

impl Board {
    pub fn new(ids: impl IntoIterator<Item = String>) -> Self {
        let ids: Vec<_> = ids.into_iter().collect();
        let max = (MEMORY / 2 / ids.len().max(1)).clamp(16 << 10, 512 << 10);
        Board(Mutex::new(ids.into_iter().map(|id| (id, Row { state: "waiting", code: None, note: String::new(), clip: Clip::new(max), changed: false })).collect()))
    }

    fn row(&self, id: &str, f: impl FnOnce(&mut Row)) {
        if let Some((_, r)) = self.0.lock().unwrap().iter_mut().find(|(i, _)| i == id) {
            f(r);
            r.changed = true;
        }
    }

    pub fn state(&self, id: &str, state: &'static str) {
        self.row(id, |r| r.state = state);
    }

    pub fn push(&self, id: &str, data: &[u8]) {
        self.row(id, |r| r.clip.push(data));
    }

    pub fn end(&self, id: &str, result: Res<Outcome>) -> bool {
        let (state, code, note) = match result {
            Ok(o) => ("done", o.code, o.note),
            Err(e) => ("error", None, e),
        };
        self.row(id, |r| (r.state, r.code, r.note) = (state, code, note));
        state == "done" && code == Some(0)
    }

    fn take(&self) -> Vec<Event> {
        let (mut out, mut size) = (vec![], 0);
        for (id, r) in self.0.lock().unwrap().iter_mut().filter(|(_, r)| r.changed) {
            if size > BATCH {
                break;
            }
            r.changed = false;
            let p = r.clip.take(ended(r.state)).unwrap_or_default();
            size += p.text.len() + p.tail.len();
            out.push(Event {
                session_id: id.clone(), state: r.state, code: r.code, text: p.text, tail: p.tail, skipped: p.skipped, mark: r.clip.mark(), note: r.note.clone(),
            });
        }
        out
    }

    /// Consegna le novità finché `work` non finisce, e poi tutto ciò che resta.
    pub async fn deliver(&self, pace: &Pace, send: impl Fn(Vec<Event>), work: impl std::future::Future<Output = ()>) {
        let mut work = pin!(work);
        let mut busy = true;
        // Una pagina che non risponde più non deve tenere tutto in sospeso.
        let mut patience = 0;
        while busy || patience < 200 {
            if busy {
                tokio::select! { _ = &mut work => busy = false, _ = sleep(Duration::from_millis(150)) => {} }
            }
            if !pace.ready() {
                patience += !busy as u32;
                sleep(Duration::from_millis(if busy { 0 } else { 50 })).await;
                continue;
            }
            patience = 0;
            let news = self.take();
            if !news.is_empty() {
                pace.sent();
                send(news);
            } else if !busy {
                break;
            }
        }
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct Outcome {
    pub code: Option<u32>,
    pub note: String,
}

/// Esegue `each` su ogni server, un'ondata dopo l'altra. Nella prima basta un errore
/// per fermarsi; dopo se ne accettano `spare` in tutto. Senza `spare` non si ferma mai.
pub async fn waves(waves: Vec<Vec<String>>, spare: Option<usize>, board: &Board, stop: &watch::Receiver<bool>, each: impl Fn(String) -> BoxFut<bool>) {
    let mut bad = 0;
    let mut halted = false;
    for (i, wave) in waves.into_iter().enumerate() {
        let limit = if i == 0 { spare.map(|_| 0) } else { spare };
        let mut left = wave.into_iter();
        let mut tasks = JoinSet::new();
        loop {
            halted |= *stop.borrow() || limit.is_some_and(|l| bad > l);
            while !halted && tasks.len() < TOGETHER {
                match left.next() {
                    Some(id) => drop(tasks.spawn(each(id))),
                    None => break,
                }
            }
            match tasks.join_next().await {
                Some(r) => bad += !r.unwrap_or(false) as usize,
                None => break,
            }
        }
        left.for_each(|id| board.state(&id, "skipped"));
    }
}

/// Esegue `command` su un canale già aperto. Se si interrompe o scade il tempo
/// chiede anche al programma sul server di fermarsi.
pub async fn command(mut ch: Channel<Msg>, command: &str, seconds: u64, stop: &mut watch::Receiver<bool>, out: impl Fn(&[u8])) -> Res<Outcome> {
    ch.exec(true, command).await.map_err(err)?;
    // Nessun input: un comando che lo aspetta termina invece di bloccarsi.
    let _ = ch.eof().await;
    let mut time = pin!(sleep(Duration::from_secs(seconds)));
    let mut end = None;
    let why = loop {
        let msg = tokio::select! {
            m = ch.wait() => m,
            _ = &mut time => break format!("Tempo scaduto dopo {seconds} secondi"),
            _ = stopped(stop) => break STOPPED.into(),
        };
        match msg {
            Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => out(&data),
            Some(ChannelMsg::ExitStatus { exit_status }) => end = Some(Some(exit_status)),
            // Ucciso da un segnale: è finito, ma senza un codice.
            Some(ChannelMsg::ExitSignal { .. }) => end = Some(None),
            Some(ChannelMsg::Failure) => return Err(REFUSED.into()),
            Some(_) => {}
            None => return end.map(|code| Outcome { code, ..Default::default() }).ok_or(LOST.into()),
        }
    };
    let _ = ch.signal(Sig::TERM).await;
    let _ = ch.close().await;
    // Chi chiude la connessione aspetta questa fine: prima il server deve avere ricevuto il segnale.
    let _ = timeout(Duration::from_secs(1), async { while ch.wait().await.is_some() {} }).await;
    Err(why)
}

/// Percorso completo: via SFTP "~" non ha significato, e i relativi partono dalla cartella personale.
async fn absolute(conn: &Conn, path: &str) -> Res<String> {
    if path.starts_with('/') {
        return Ok(path.into());
    }
    let home = conn.sftp().await?.canonicalize(".").await.map_err(err)?.to_string_lossy().into_owned();
    let rest = path.strip_prefix('~').unwrap_or(path).trim_start_matches('/');
    Ok(format!("{}/{rest}", home.trim_end_matches('/')))
}

async fn send(conn: &Conn, path: PathBuf, dest: &str, replace: bool, speed: Arc<queue::Speed>, seconds: u64, stop: &mut watch::Receiver<bool>) -> Res<Outcome> {
    let dest = absolute(conn, dest).await?;
    let mut t = Transfer::upload(vec![path], dest, false, Some(if replace { Exists::Replace } else { Exists::Skip }));
    let (cancel, ctl, tell, answer) = (AtomicBool::new(false), Control::new(speed), |_| {}, queue::Answer::default());
    let (r, why) = {
        let mut work = pin!(t.run(conn, &cancel, &ctl, &tell, &answer));
        let why = tokio::select! {
            r = &mut work => Ok(r),
            _ = sleep(Duration::from_secs(seconds)) => Err(format!("Tempo scaduto dopo {seconds} secondi")),
            _ = stopped(stop) => Err(STOPPED.to_string()),
        };
        match why {
            Ok(r) => (r, None),
            Err(why) => {
                cancel.store(true, Ordering::Relaxed);
                (timeout(Duration::from_secs(10), work).await.unwrap_or_else(|_| Err(why.clone())), Some(why))
            }
        }
    };
    let result = match r {
        // Può essere arrivato in fondo proprio mentre si interrompeva.
        Ok(r) if r.copied > 0 && r.failed.is_empty() => return Ok(Outcome { code: Some(0), note: "Copiato".into() }),
        Ok(r) if r.lost => Err(LOST.into()),
        Ok(r) if !r.failed.is_empty() => Err(r.failed[0].reason.clone()),
        Ok(r) if !r.ask.is_empty() => Err("Si può solo scrivere sopra il file, senza protezione: fallo dal gestore file, che chiede conferma".into()),
        Ok(r) if r.kept > 0 => return Ok(Outcome { code: Some(0), note: "C'era già: lasciato com'era".into() }),
        Ok(_) => Err("Non copiato".into()),
        Err(e) => Err(e),
    };
    if !matches!(&result, Err(e) if e == LOST) {
        let _ = timeout(Duration::from_secs(10), t.clean(conn)).await;
    }
    why.map_or(result, Err)
}

/// Il nome del server come cartella: non deve poter uscire da quella scelta.
fn folder_name(label: &str) -> String {
    let n: String = label.chars().map(|c| if c == '/' || c == '\\' || c.is_control() { '_' } else { c }).collect();
    let n = n.trim().trim_start_matches('.');
    disk::local_name(if n.is_empty() { "server" } else { n })
}

/// Legge `path`. Se è di testo il contenuto va in `out`, ma l'impronta è sempre quella di tutto il file.
async fn collect(conn: &Conn, path: &str, folder: Option<PathBuf>, label: &str, out: impl Fn(&[u8])) -> Res<Outcome> {
    let path = absolute(conn, path).await?;
    let sftp = conn.sftp().await?;
    let meta = sftp.metadata(path.as_str()).await.map_err(err)?;
    // Un dispositivo o una pipe non finirebbero mai.
    if !meta.is_regular() {
        return Err("Non è un file".into());
    }
    const BIG: &str = "File troppo grande per la Flotta (massimo 100 MB)";
    if meta.len() > COLLECT {
        return Err(BIG.into());
    }
    let mut copy = match folder {
        Some(f) => {
            let dir = f.join(folder_name(label));
            std::fs::create_dir_all(&dir).map_err(err)?;
            let (draft, file) = disk::Draft::new(&dir, true)?;
            Some((dir, draft, file))
        }
        None => None,
    };
    let mut file = sftp.open(path.as_str()).await.map_err(err)?;
    let (mut buf, mut size, mut binary, mut hash) = (vec![0; 256 << 10], 0, false, Sha256::new());
    loop {
        let n = file.read(&mut buf).await.map_err(err)?;
        if n == 0 {
            break;
        }
        size += n as u64;
        if size > COLLECT {
            return Err(BIG.into());
        }
        binary |= buf[..n].contains(&0);
        hash.update(&buf[..n]);
        if !binary {
            out(&buf[..n]);
        }
        if let Some((_, _, f)) = &mut copy {
            f.write_all(&buf[..n]).map_err(err)?;
        }
    }
    if let Some((dir, draft, f)) = copy {
        f.sync_all().map_err(err)?;
        drop(f);
        disk::free(&dir, path.rsplit('/').next().unwrap_or("file"), |p| draft.claim(p))?;
    }
    // Il contenuto non si legge, ma si vede se è lo stesso ovunque.
    if binary {
        let mark: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
        out(format!("\n{size} byte, SHA-256 {mark}\n").as_bytes());
    }
    Ok(Outcome { code: Some(0), note: if binary { "File binario".into() } else { String::new() } })
}

/// Apre una connessione: la prima, o una delle successive se quelle prima hanno tutti i canali occupati.
pub type OpenFn = Box<dyn Fn(usize) -> BoxFut<Res<Arc<Conn>>> + Send + Sync>;

/// Una connessione con SFTP pronto, e il suo posto di lavoro.
async fn files(open: &OpenFn, stop: &mut watch::Receiver<bool>) -> Res<(Arc<Conn>, OwnedSemaphorePermit)> {
    tokio::select! {
        r = roomy(open, |c| async move { let busy = c.working()?; c.sftp().await.map(drop)?; Ok((c, busy)) }) => r,
        _ = stopped(stop) => Err(STOPPED.into()),
    }
}

/// Il lavoro su un server.
pub async fn work(open: OpenFn, job: Job, label: &str, speed: Arc<queue::Speed>, seconds: u64, mut stop: watch::Receiver<bool>, start: impl Fn(), out: impl Fn(&[u8])) -> Res<Outcome> {
    let mut halt = stop.clone();
    let (open, mut wait) = (&open, stop.clone());
    match job {
        Job::Command { command: text } => {
            let (_conn, _busy, ch) = tokio::select! {
                r = roomy(open, |c| async move { let busy = c.working()?; c.channel().await.map(|ch| (c, busy, ch)) }) => r?,
                _ = stopped(&mut wait) => return Err(STOPPED.into()),
            };
            start();
            command(ch, &text, seconds, &mut stop, out).await
        }
        Job::Send { path, dest, replace } => {
            let (conn, _busy) = files(open, &mut wait).await?;
            start();
            send(&conn, path, &dest, replace, speed, seconds, &mut stop).await
        }
        Job::Collect { path, folder } => {
            let (conn, _busy) = files(open, &mut wait).await?;
            start();
            tokio::select! {
                r = collect(&conn, &path, folder, label, out) => r.map_err(|e| if conn.handle.is_closed() { LOST.into() } else { e }),
                _ = sleep(Duration::from_secs(seconds)) => Err(format!("Tempo scaduto dopo {seconds} secondi")),
                _ = stopped(&mut halt) => Err(STOPPED.into()),
            }
        }
    }
}

// ---- risultati salvati ----

/// Un file per esecuzione: la prima riga è il riassunto da elencare, il resto i risultati.
pub fn save(dir: &Path, summary: &serde_json::Value, run: &serde_json::Value) -> Res<String> {
    let id = uuid::Uuid::new_v4().simple().to_string();
    disk::write(&dir.join("flotta").join(format!("{id}.json")), format!("{summary}\n{run}").as_bytes())?;
    Ok(id)
}

fn file(dir: &Path, id: &str) -> Res<PathBuf> {
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("Risultati non trovati".into());
    }
    Ok(dir.join("flotta").join(format!("{id}.json")))
}

/// Riassunti per nome di file; quelli illeggibili non nascondono gli altri.
pub fn saved(dir: &Path) -> HashMap<String, serde_json::Value> {
    use std::io::BufRead;
    let first = |p: &Path| {
        let mut line = String::new();
        std::io::BufReader::new(std::fs::File::open(p).ok()?).read_line(&mut line).ok()?;
        Some((p.file_stem()?.to_str()?.to_string(), serde_json::from_str(&line).ok()?))
    };
    std::fs::read_dir(dir.join("flotta")).into_iter().flatten().flatten().filter_map(|e| first(&e.path())).filter(|(id, _)| file(dir, id).is_ok()).collect()
}

pub fn load(dir: &Path, id: &str) -> Res<serde_json::Value> {
    let text = std::fs::read_to_string(file(dir, id)?).map_err(|_| "Risultati non trovati")?;
    serde_json::from_str(text.split_once('\n').map_or("", |t| t.1)).map_err(err)
}

pub fn delete(dir: &Path, id: &str) -> Res<()> {
    std::fs::remove_file(file(dir, id)?).map_err(err)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(v: &[&[&str]]) -> Vec<Vec<String>> {
        v.iter().map(|w| w.iter().map(|s| s.to_string()).collect()).collect()
    }

    /// Server partiti, e quelli saltati.
    async fn go(plan: Vec<Vec<String>>, spare: Option<usize>, bad: &'static [&'static str]) -> (Vec<String>, Vec<String>) {
        let board = Board::new(plan.concat());
        let started = Arc::new(Mutex::new(vec![]));
        let (_tx, stop) = watch::channel(false);
        let s = started.clone();
        waves(plan, spare, &board, &stop, move |id| {
            s.lock().unwrap().push(id.clone());
            Box::pin(async move {
                sleep(Duration::from_millis(5)).await;
                !bad.contains(&id.as_str())
            })
        })
        .await;
        let skipped = board.take().into_iter().filter(|e| e.state == "skipped").map(|e| e.session_id).collect();
        let started = started.lock().unwrap().clone();
        (started, skipped)
    }

    #[tokio::test]
    async fn un_errore_nella_prima_ondata_ferma_le_altre() {
        let plan = ids(&[&["a"], &["b", "c"], &["d", "e"]]);
        // Anche se dopo si accetterebbero molti errori.
        let (started, skipped) = go(plan.clone(), Some(100), &["a"]).await;
        assert_eq!((started, skipped), (vec!["a".to_string()], ["b", "c", "d", "e"].map(String::from).to_vec()));
        let (started, skipped) = go(plan.clone(), Some(0), &["c"]).await;
        assert_eq!((started.len(), skipped), (3, ["d", "e"].map(String::from).to_vec()));
        assert_eq!(go(plan.clone(), Some(1), &["c"]).await.0.len(), 5);
        // Tutti insieme, senza limiti: è una scelta della persona.
        assert_eq!(go(ids(&[&["a", "b"]]), None, &["a", "b"]).await.1.len(), 0);
    }

    #[tokio::test]
    async fn troppi_errori_a_meta_ondata() {
        let many: Vec<String> = (0..50).map(|i| format!("s{i}")).collect();
        let plan = vec![vec!["primo".to_string()], many];
        let (started, skipped) = go(plan, Some(2), &["s0", "s1", "s2", "s3"]).await;
        // Chi era già partito finisce, gli altri non partono.
        assert!(started.len() < 25 && started.len() + skipped.len() == 51, "{}", started.len());
    }

    #[tokio::test]
    async fn la_pagina_riceve_tutto_ma_con_calma() {
        let board = Board::new(["a".to_string()]);
        let (pace, got) = (Pace::default(), Mutex::new(Vec::<Event>::new()));
        let work = async {
            for i in 0..50 {
                board.push("a", format!("riga {i}\n").as_bytes());
                sleep(Duration::from_millis(10)).await;
            }
            board.end("a", Ok(Outcome { code: Some(0), ..Default::default() }));
        };
        let p = pace.clone();
        board
            .deliver(&pace, |e| {
                assert!(!p.ready());
                got.lock().unwrap().extend(e);
                p.ack();
            }, work)
            .await;
        let got = got.into_inner().unwrap();
        assert!(got.len() < 10, "{}", got.len());
        assert_eq!(got.iter().map(|e| e.text.as_str()).collect::<String>(), (0..50).map(|i| format!("riga {i}\n")).collect::<String>());
        assert_eq!((got.last().unwrap().state, got.last().unwrap().code), ("done", Some(0)));
    }

    #[test]
    fn nomi_delle_cartelle() {
        for (a, b) in [("web 1", "web 1"), ("../../etc", "_.._etc"), ("Acme/web", "Acme_web"), ("..", "server"), ("", "server")] {
            assert_eq!(folder_name(a), b);
        }
    }

    #[test]
    fn salvati() {
        let d = tempfile::tempdir().unwrap();
        assert!(saved(d.path()).is_empty());
        let run = serde_json::json!({ "groups": [{ "text": "a\nb" }] });
        let id = save(d.path(), &serde_json::json!({ "title": "df -h\nls" }), &run).unwrap();
        std::fs::write(d.path().join("flotta/rotto.json"), "{").unwrap();
        assert_eq!(saved(d.path())[&id]["title"], "df -h\nls");
        assert_eq!((saved(d.path()).len(), load(d.path(), &id).unwrap()), (1, run));
        for bad in ["../sessions", "", "/etc/passwd"] {
            assert!(load(d.path(), bad).is_err() && delete(d.path(), bad).is_err());
        }
        delete(d.path(), &id).unwrap();
        assert!(saved(d.path()).is_empty());
    }
}
