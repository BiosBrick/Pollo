//! Flotta e log contro server che eseguono davvero i comandi, con password e codice a due fattori.
#![cfg(unix)]

mod finto;

use std::collections::HashMap;
use std::path::Path;
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use finto::{connected, shared, Disk};
use russh::server::{Auth, ChannelOpenHandle, Handle, Msg, Response, Session as Ssh};
use russh::{Channel, ChannelId, MethodKind, MethodSet, Sig};
use shellhen_lib::fleet::{self, Board, Job, OpenFn, Outcome};
use shellhen_lib::flow::Pace;
use shellhen_lib::logs::{self, Kind};
use shellhen_lib::pool::Pool;
use shellhen_lib::queue::Speed;
use shellhen_lib::ssh::{connect, Answer, Conn, Env, Hop, Res};
use shellhen_lib::store::Session;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{watch, Notify};
use tokio::time::{sleep, timeout};

/// Un server che esegue i comandi con `sh`. `path` precede i programmi del sistema.
struct Host {
    port: u16,
    dir: tempfile::TempDir,
    /// Fa cadere la linea.
    cut: Arc<Notify>,
    entered: Arc<AtomicUsize>,
}

struct Handler {
    path: String,
    stdin: HashMap<ChannelId, tokio::process::ChildStdin>,
    kill: HashMap<ChannelId, Arc<Notify>>,
    entered: Arc<AtomicUsize>,
}

async fn copy(mut from: impl tokio::io::AsyncRead + Unpin, h: Handle, id: ChannelId, ext: bool) {
    let mut buf = vec![0; 32 << 10];
    while let Ok(n @ 1..) = from.read(&mut buf).await {
        let d = buf[..n].to_vec();
        let sent = if ext { h.extended_data(id, 1, d).await } else { h.data(id, d).await };
        if sent.is_err() {
            break;
        }
    }
}

impl russh::server::Handler for Handler {
    type Error = russh::Error;

    async fn auth_password(&mut self, _: &str, _: &str) -> Result<Auth, Self::Error> {
        Ok(Auth::Reject { proceed_with_methods: Some(MethodSet::from(&[MethodKind::KeyboardInteractive][..])), partial_success: true })
    }

    async fn auth_keyboard_interactive<'a>(&'a mut self, _: &str, _: &str, r: Option<Response<'a>>) -> Result<Auth, Self::Error> {
        if r.is_some_and(|mut r| r.next().is_some_and(|b| &b[..] == b"123456")) {
            self.entered.fetch_add(1, Ordering::SeqCst);
            return Ok(Auth::Accept);
        }
        Ok(Auth::Partial { name: "".into(), instructions: "".into(), prompts: vec![("Codice: ".into(), true)].into() })
    }

    async fn channel_open_session(&mut self, _: Channel<Msg>, reply: ChannelOpenHandle, _: &mut Ssh) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn exec_request(&mut self, id: ChannelId, data: &[u8], s: &mut Ssh) -> Result<(), Self::Error> {
        s.channel_success(id)?;
        let mut c = tokio::process::Command::new("sh")
            .args(["-c", std::str::from_utf8(data).unwrap()])
            .env("PATH", &self.path)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped())
            .spawn()
            .unwrap();
        self.stdin.insert(id, c.stdin.take().unwrap());
        let kill = Arc::new(Notify::new());
        self.kill.insert(id, kill.clone());
        let (out, errors, h) = (c.stdout.take().unwrap(), c.stderr.take().unwrap(), s.handle());
        tokio::spawn(async move {
            let ends = async { tokio::join!(copy(out, h.clone(), id, false), copy(errors, h.clone(), id, true)) };
            tokio::select! { _ = ends => {} _ = kill.notified() => { let _ = c.start_kill(); } }
            let code = c.wait().await.unwrap().code();
            if let Some(code) = code {
                let _ = h.exit_status_request(id, code as u32).await;
            }
            let _ = h.close(id).await;
        });
        Ok(())
    }

    async fn data(&mut self, id: ChannelId, data: &[u8], _: &mut Ssh) -> Result<(), Self::Error> {
        if let Some(i) = self.stdin.get_mut(&id) {
            let _ = i.write_all(data).await;
        }
        Ok(())
    }

    async fn channel_eof(&mut self, id: ChannelId, _: &mut Ssh) -> Result<(), Self::Error> {
        self.stdin.remove(&id);
        Ok(())
    }

    async fn channel_close(&mut self, id: ChannelId, _: &mut Ssh) -> Result<(), Self::Error> {
        self.stdin.remove(&id);
        Ok(())
    }

    async fn signal(&mut self, id: ChannelId, _: Sig, _: &mut Ssh) -> Result<(), Self::Error> {
        if let Some(k) = self.kill.get(&id) {
            k.notify_one();
        }
        Ok(())
    }
}

impl Host {
    /// `fakes`: programmi del server da sostituire.
    async fn start(fakes: &[(&str, &str)]) -> Host {
        let dir = tempfile::tempdir().unwrap();
        for (name, body) in fakes {
            use std::os::unix::fs::PermissionsExt;
            let f = dir.path().join(name);
            std::fs::write(&f, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let mut config = russh::server::Config::default();
        config.keys = vec![russh::keys::PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519).unwrap()];
        config.auth_rejection_time = Duration::from_millis(1);
        config.methods = MethodSet::from(&[MethodKind::Password, MethodKind::KeyboardInteractive][..]);
        let config = Arc::new(config);
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        let (cut, entered) = (Arc::new(Notify::new()), Arc::new(AtomicUsize::new(0)));
        let path = format!("{}:{}", dir.path().display(), std::env::var("PATH").unwrap());
        let (c, e) = (cut.clone(), entered.clone());
        tokio::spawn(async move {
            while let Ok((s, _)) = l.accept().await {
                let h = Handler { path: path.clone(), stdin: HashMap::new(), kill: HashMap::new(), entered: e.clone() };
                let (config, cut) = (config.clone(), c.clone());
                tokio::spawn(async move {
                    let Ok((_h, session)) = russh::server::start_stream(config, s, h).await else { return };
                    tokio::select! { _ = session => {} _ = cut.notified() => {} }
                });
            }
        });
        Host { port, dir, cut, entered }
    }

    /// Entra come farebbe una persona; `asks` conta le domande sul codice.
    async fn dial(&self, asks: Arc<AtomicUsize>) -> Res<Arc<Conn>> {
        let ask = Arc::new(move |a: shellhen_lib::ssh::Ask| {
            let code = a.fields.iter().any(|f| f.label.contains("Codice"));
            asks.fetch_add(code as usize, Ordering::SeqCst);
            Box::pin(async move {
                sleep(Duration::from_millis(30)).await;
                Some(Answer { values: vec![if code { "123456".into() } else { "".into() }], remember: false })
            }) as _
        });
        let env = Env { ask, known_hosts: self.dir.path().join("known"), use_agent: false, notice: Arc::new(|_| {}), mode: Default::default() };
        let session = Session { id: "h".into(), host: "127.0.0.1".into(), port: self.port, user: "u".into(), auth: "password".into(), ..Default::default() };
        connect(vec![Hop { session, secret: Some("x".into()) }], env).await
    }

    async fn conn(&self) -> Arc<Conn> {
        self.dial(Default::default()).await.unwrap()
    }
}

fn open(c: &Arc<Conn>) -> OpenFn {
    let c = c.clone();
    Box::new(move |_| {
        let c = c.clone();
        Box::pin(async move { Ok(c) })
    })
}

/// Un comando come nella Flotta, con tutto il suo output.
async fn run(c: &Arc<Conn>, command: &str, seconds: u64, stop: watch::Receiver<bool>) -> (Res<Outcome>, String) {
    let out = Mutex::new(vec![]);
    let r = fleet::work(open(c), Job::Command { command: command.into() }, "h", Arc::new(Speed::default()), seconds, stop, || {}, |d| out.lock().unwrap().extend_from_slice(d)).await;
    (r, String::from_utf8(out.into_inner().unwrap()).unwrap())
}

fn alive(mark: &str) -> bool {
    std::process::Command::new("pgrep").args(["-f", mark]).output().unwrap().status.success()
}

async fn gone(mark: &str) {
    for _ in 0..60 {
        if !alive(mark) {
            return;
        }
        sleep(Duration::from_millis(50)).await;
    }
    panic!("{mark} è rimasto sul server");
}

#[tokio::test]
async fn la_seconda_volta_non_si_chiede_nulla() {
    let h = Host::start(&[]).await;
    let (pool, asks) = (Pool::default(), Arc::new(AtomicUsize::new(0)));
    let (_tx, stop) = watch::channel(false);
    // Due richieste insieme: una sola domanda.
    let (a, b) = tokio::join!(pool.get("flotta", "s u@h", h.dial(asks.clone())), pool.get("log", "s u@h", h.dial(asks.clone())));
    let (a, b) = (a.unwrap(), b.unwrap());
    assert!(Arc::ptr_eq(&a, &b));
    for i in 0..3 {
        let c = pool.get("flotta", "s u@h", h.dial(asks.clone())).await.unwrap();
        let (r, out) = run(&c, &format!("echo {i}"), 10, stop.clone()).await;
        assert_eq!((r.unwrap().code, out), (Some(0), format!("{i}\n")));
    }
    assert_eq!((asks.load(Ordering::SeqCst), h.entered.load(Ordering::SeqCst)), (1, 1));

    // Resta aperta finché serve a qualcuno.
    pool.release("flotta").await;
    assert!(!a.handle.is_closed());
    pool.release("log").await;
    for _ in 0..100 {
        if a.handle.is_closed() { break }
        sleep(Duration::from_millis(20)).await;
    }
    assert!(a.handle.is_closed());

    // Caduta la linea se ne apre un'altra; se il catalogo ora porta altrove si chiude.
    let c = pool.get("flotta", "s u@h", h.dial(asks.clone())).await.unwrap();
    h.cut.notify_waiters();
    for _ in 0..100 {
        if c.handle.is_closed() { break }
        sleep(Duration::from_millis(20)).await;
    }
    let d = pool.get("flotta", "s u@h", h.dial(asks.clone())).await.unwrap();
    assert!(!Arc::ptr_eq(&c, &d) && asks.load(Ordering::SeqCst) == 3);
    pool.settle(|_| None).await;
    pool.settle(|_| Some("u@h".into())).await;
    assert!(!d.handle.is_closed());
    pool.settle(|_| Some("u@altrove".into())).await;
    sleep(Duration::from_millis(100)).await;
    assert!(d.handle.is_closed());

    // La scheda si chiude mentre si entra: la connessione non resta aperta per nessuno.
    let slow = async { sleep(Duration::from_millis(200)).await; h.dial(asks.clone()).await };
    let (r, _) = tokio::join!(pool.get("flotta", "s u@h", slow), async { sleep(Duration::from_millis(50)).await; pool.release("flotta").await });
    assert!(r.is_err());
}

#[tokio::test]
async fn comandi_che_non_finiscono() {
    let h = Host::start(&[]).await;
    let c = h.conn().await;
    let (tx, stop) = watch::channel(false);
    let (r, out) = run(&c, "echo sì; echo male >&2; exit 3", 10, stop.clone()).await;
    assert_eq!(r.unwrap().code, Some(3));
    assert!(out.contains("sì\n") && out.contains("male\n"));

    // Scaduto il tempo il programma si ferma anche sul server, e la connessione serve ancora.
    let mark = format!("30.{}", h.port);
    let (r, out) = run(&c, &format!("echo parte; exec sleep {mark}"), 1, stop.clone()).await;
    assert_eq!((r.unwrap_err().as_str(), out.as_str()), ("Tempo scaduto dopo 1 secondi", "parte\n"));
    gone(&mark).await;
    let text = format!("exec sleep {mark}");
    let (long, _) = tokio::join!(run(&c, &text, 60, stop.clone()), async { sleep(Duration::from_millis(300)).await; tx.send(true).unwrap() });
    assert_eq!(long.0.unwrap_err(), "Interrotto");
    gone(&mark).await;
    let (_tx, stop) = watch::channel(false);
    assert_eq!(run(&c, "echo ok", 5, stop.clone()).await.1, "ok\n");

    // Un output enorme non interrompe il comando: arriva il suo vero esito.
    let board = Board::new(["a".to_string()]);
    let r = fleet::work(open(&c), Job::Command { command: "head -c 50000000 /dev/zero | tr '\\0' x; echo fine; exit 4".into() }, "h", Default::default(), 60, stop, || {}, |d| board.push("a", d)).await;
    assert_eq!(r.as_ref().unwrap().code, Some(4));
    board.end("a", r);
    let got = Mutex::new((0, vec![]));
    let pace = Pace::default();
    board.deliver(&pace, |e| {
        let mut g = got.lock().unwrap();
        g.0 += e.iter().map(|e| e.text.len() + e.tail.len()).sum::<usize>();
        g.1.extend(e);
        pace.ack();
    }, async {}).await;
    let (size, events) = got.into_inner().unwrap();
    assert!(size <= 1 << 20, "{size}");
    assert!(events[0].tail.ends_with("xfine\n") && events[0].skipped == 50_000_005 - size as u64);
}

#[tokio::test]
async fn se_un_server_cade_gli_altri_proseguono() {
    let hosts = [Host::start(&[]).await, Host::start(&[]).await, Host::start(&[]).await];
    let mut conns = HashMap::new();
    for (i, h) in hosts.iter().enumerate() {
        conns.insert(i.to_string(), h.conn().await);
    }
    let ids: Vec<String> = (0..3).map(|i| i.to_string()).collect();
    let board = Arc::new(Board::new(ids.clone()));
    let (_tx, stop) = watch::channel(false);
    let (b, s) = (board.clone(), stop.clone());
    let each = move |id: String| {
        let (c, board, stop) = (conns[&id].clone(), b.clone(), s.clone());
        Box::pin(async move {
            let r = fleet::work(open(&c), Job::Command { command: "echo prima; sleep 1; echo dopo".into() }, "h", Default::default(), 20, stop, || board.state(&id, "running"), |d| board.push(&id, d)).await;
            board.end(&id, r)
        }) as _
    };
    let (events, pace) = (Mutex::new(vec![]), Pace::default());
    let cut = async { sleep(Duration::from_millis(500)).await; hosts[1].cut.notify_waiters() };
    let work = async { tokio::join!(fleet::waves(vec![ids], None, &board, &stop, each), cut); };
    board.deliver(&pace, |e| { events.lock().unwrap().extend(e); pace.ack() }, work).await;
    let events = events.into_inner().unwrap();
    // Le risposte si vedono prima della fine.
    assert!(events.iter().any(|e| e.state == "running" && e.text == "prima\n"));
    let last = |id: &str| {
        let mine: Vec<_> = events.iter().filter(|e| e.session_id == id).collect();
        (mine.last().unwrap().state, mine.last().unwrap().note.clone(), mine.iter().map(|e| e.text.as_str()).collect::<String>())
    };
    assert_eq!(last("1"), ("error", "Connessione interrotta".into(), "prima\n".into()));
    for id in ["0", "2"] {
        assert_eq!(last(id), ("done", "".into(), "prima\ndopo\n".into()));
    }
}

#[tokio::test]
async fn un_file_a_molti_e_da_molti() {
    let tmp = tempfile::tempdir().unwrap();
    let here = tmp.path().join("nginx.conf");
    std::fs::write(&here, "nuovo").unwrap();
    let mut d = Disk::new();
    d.file("/dati/nginx.conf", b"vecchio");
    d.file("/dati/logo", b"\x89PNG\0\x01");
    let d = shared(d);
    let c = connected(&d).await;
    let (_tx, stop) = watch::channel(false);
    let go = |job: Job| {
        let (c, stop) = (c.clone(), stop.clone());
        async move {
            let out = Mutex::new(vec![]);
            let r = fleet::work(open(&c), job, "Acme/web", Default::default(), 20, stop, || {}, |d| out.lock().unwrap().extend_from_slice(d)).await;
            (r, out.into_inner().unwrap())
        }
    };
    let send = |replace, dest: &str| Job::Send { path: here.clone(), dest: dest.into(), replace };
    let (r, _) = go(send(false, "/dati")).await;
    assert_eq!(r.unwrap().note, "C'era già: lasciato com'era");
    assert_eq!(d.lock().unwrap().data("/dati/nginx.conf"), b"vecchio");
    let (r, _) = go(send(true, "/dati")).await;
    assert_eq!(r.unwrap(), Outcome { code: Some(0), note: "Copiato".into() });
    // Un percorso relativo parte dalla cartella personale.
    go(send(true, "~/dati")).await.0.unwrap();
    assert_eq!(d.lock().unwrap().data("/dati/nginx.conf"), b"nuovo");
    assert!(go(send(true, "/non/esiste")).await.0.is_err());

    let copies = tmp.path().join("copie");
    let take = |path: &str| Job::Collect { path: path.into(), folder: Some(copies.clone()) };
    for _ in 0..2 {
        let (r, out) = go(take("/dati/nginx.conf")).await;
        assert_eq!((r.unwrap().code, out.as_slice()), (Some(0), &b"nuovo"[..]));
    }
    // Le copie non si sostituiscono tra loro, e il nome del server non esce dalla cartella.
    for n in ["nginx.conf", "nginx (1).conf"] {
        assert_eq!(std::fs::read(copies.join("Acme_web").join(n)).unwrap(), b"nuovo");
    }
    let (r, out) = go(Job::Collect { path: "/dati/logo".into(), folder: None }).await;
    assert_eq!(r.unwrap().note, "File binario");
    assert!(String::from_utf8(out).unwrap().starts_with("\n6 byte, SHA-256 "));
    assert!(go(take("/dati")).await.0.unwrap_err().contains("Non è un file"));
    assert!(go(take("/dati/manca")).await.0.is_err());
    assert_eq!(std::fs::read_dir(copies.join("Acme_web")).unwrap().count(), 2);
}

/// Righe ricevute da un log, con la pagina che risponde subito.
type Got = Arc<Mutex<Vec<logs::Line>>>;

fn follow(c: &Arc<Conn>, kind: Kind, name: &str, since: Option<f64>) -> (Got, watch::Sender<bool>, tokio::task::JoinHandle<logs::End>) {
    let (got, (tx, stop), c, name) = (Got::default(), watch::channel(false), c.clone(), name.to_string());
    let g = got.clone();
    let task = tokio::spawn(async move {
        let ch = c.handle.channel_open_session().await.unwrap();
        let pace = Pace::default();
        logs::follow(ch, kind, &name, 100, since, &pace, stop, |b| { g.lock().unwrap().extend(b.lines); pace.ack() }).await.unwrap()
    });
    (got, tx, task)
}

async fn until(got: &Got, text: &str) {
    for _ in 0..200 {
        if got.lock().unwrap().iter().any(|l| l.text.contains(text)) {
            return;
        }
        sleep(Duration::from_millis(50)).await;
    }
    panic!("{text:?} non arriva: {:?}", got.lock().unwrap());
}

fn append(p: &Path, t: &str) {
    use std::io::Write;
    std::fs::OpenOptions::new().append(true).create(true).open(p).unwrap().write_all(t.as_bytes()).unwrap();
}

#[tokio::test]
async fn log_di_piu_server() {
    let (a, b) = (Host::start(&[]).await, Host::start(&[]).await);
    let (ca, cb) = (a.conn().await, b.conn().await);
    let fa = a.dir.path().join("l'app $(id).log");
    let fb = b.dir.path().join("b.log");
    append(&fa, "prima\n");
    append(&fb, "altro\n");
    let (ga, stop, ta) = follow(&ca, Kind::File, fa.to_str().unwrap(), None);
    let (gb, _tx, tb) = follow(&cb, Kind::File, fb.to_str().unwrap(), None);
    until(&ga, "prima").await;
    until(&gb, "altro").await;

    // Cade un server: lo si sa, e l'altro continua.
    b.cut.notify_waiters();
    assert_eq!(timeout(Duration::from_secs(5), tb).await.unwrap().unwrap().why, "lost");
    append(&fa, "ancora\n");
    until(&ga, "ancora").await;

    // Il file viene sostituito da uno nuovo, come fa logrotate.
    std::fs::rename(&fa, a.dir.path().join("vecchio.log")).unwrap();
    append(&fa, "file nuovo\n");
    until(&ga, "file nuovo").await;

    // Ha soltanto letto, e fermandosi non lascia nulla sul server.
    assert_eq!(std::fs::read_to_string(&fa).unwrap(), "file nuovo\n");
    let mark = a.dir.path().file_name().unwrap().to_str().unwrap().to_string();
    assert!(alive(&mark));
    stop.send(true).unwrap();
    assert_eq!(ta.await.unwrap().why, "stopped");
    gone(&mark).await;
    gone(b.dir.path().file_name().unwrap().to_str().unwrap()).await;

    for (name, text) in [("/non/esiste.log", "non c'è"), ("/dev/null", "non c'è"), ("/tmp", "non c'è")] {
        let e = follow(&ca, Kind::File, name, None).2.await.unwrap();
        assert!(e.why == "failed" && e.text.contains(text), "{e:?}");
    }
}

#[tokio::test]
async fn servizi_container_e_orologio() {
    // Annotano come sono stati chiamati.
    let journal = r#"case $1 in --help) echo "  --output-fields=LIST"; exit;; esac
echo "$@" >"$0.args"; echo 'avviso' >&2
echo '{"__REALTIME_TIMESTAMP":"1709208000250000","PRIORITY":"4","MESSAGE":"dal servizio"}'; exec sleep 20"#;
    let docker = "echo \"$@\" >\"$0.args\"; echo '2024-02-29T12:00:00.5Z dal container' >&2; exit 0";
    let date = r#"case $1 in +%s.%N) echo "$(($(/bin/date +%s) + 3600)).N";; *) echo +0200;; esac"#;
    let h = Host::start(&[("journalctl", journal), ("docker", docker), ("date", date)]).await;
    let c = h.conn().await;
    let (got, stop, task) = follow(&c, Kind::Service, "web's.service", Some(12.5));
    until(&got, "dal servizio").await;
    until(&got, "avviso").await;
    let line = got.lock().unwrap().iter().find(|l| l.text == "dal servizio").unwrap().clone();
    assert_eq!((line.at, line.level, line.aside), (Some(1_709_208_000_250.0), Some(4), false));
    assert!(got.lock().unwrap().iter().find(|l| l.text == "avviso").unwrap().aside);
    let args = |n: &str| std::fs::read_to_string(h.dir.path().join(format!("{n}.args"))).unwrap();
    assert_eq!(args("journalctl"), "--no-pager -o json -f -n 100 --since=@12.500000 --output-fields=MESSAGE,PRIORITY -u web's.service\n");
    stop.send(true).unwrap();
    assert_eq!(task.await.unwrap().why, "stopped");

    // Il container si è fermato: il log è finito, non è un errore.
    let (got, _tx, task) = follow(&c, Kind::Docker, "web", None);
    assert_eq!(task.await.unwrap().why, "ended");
    assert_eq!(got.lock().unwrap()[0].at, Some(1_709_208_000_500.0));
    assert_eq!(args("docker"), "logs -f --timestamps --tail 100 web\n");

    let k = logs::clock(&c).await.unwrap();
    assert!((k.offset - 3_600_000.0).abs() < 2000.0 && k.zone == 120, "{k:?}");
}

#[tokio::test]
async fn un_log_che_corre_e_una_pagina_lenta() {
    let h = Host::start(&[("journalctl", "[ $1 = --help ] || exec yes '{\"MESSAGE\":\"riga che corre\",\"PRIORITY\":\"6\"}'")]).await;
    let c = h.conn().await;
    let ch = c.handle.channel_open_session().await.unwrap();
    let (tx, stop) = watch::channel(false);
    let pace = Pace::default();
    let (got, most, lost) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0));
    let work = logs::follow(ch, Kind::Service, "web", 100, None, &pace, stop, |b| {
        got.fetch_add(b.lines.len(), Ordering::SeqCst);
        most.fetch_max(b.lines.len(), Ordering::SeqCst);
        lost.fetch_add(b.lost as usize, Ordering::SeqCst);
    });
    let page = async {
        // Per un secondo la pagina non risponde: arriva un solo invio.
        sleep(Duration::from_secs(1)).await;
        assert!(got.load(Ordering::SeqCst) <= 2000);
        for _ in 0..10 {
            pace.ack();
            sleep(Duration::from_millis(100)).await;
        }
        tx.send(true).unwrap();
    };
    let (end, _) = timeout(Duration::from_secs(10), async { tokio::join!(work, page) }).await.unwrap();
    assert_eq!(end.unwrap().why, "stopped");
    assert!(most.load(Ordering::SeqCst) <= 2000 && lost.load(Ordering::SeqCst) > 0);
}
