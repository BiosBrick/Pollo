//! Flotta e log contro un vero `sshd` su loopback: che cosa resta sul server quando si chiude.
#![cfg(unix)]

mod vero;

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use shellhen_lib::fleet::{self, Job, OpenFn, Outcome, STOPPED};
use shellhen_lib::flow::Pace;
use shellhen_lib::jobs::Jobs;
use shellhen_lib::logs::{self, Kind};
use shellhen_lib::pool::{key, roomy, Pool};
use shellhen_lib::ssh::{connect, Answer, Conn, Env, Hop, Res};
use shellhen_lib::store::Session;
use tokio::sync::watch;
use tokio::time::sleep;

struct Sshd {
    _server: vero::Kept,
    dir: tempfile::TempDir,
    port: u16,
}

fn keygen(path: &Path) {
    assert!(Command::new("ssh-keygen").args(["-q", "-t", "ed25519", "-N", "", "-f"]).arg(path).status().unwrap().success());
}

impl Sshd {
    /// `{casa}` in `extra` è la cartella del server.
    async fn start(extra: &str) -> Sshd {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        keygen(&d.join("host"));
        keygen(&d.join("user"));
        std::fs::copy(d.join("user.pub"), d.join("authorized")).unwrap();
        let config = format!(
            "ListenAddress 127.0.0.1\nHostKey {0}/host\nAuthorizedKeysFile {0}/authorized\nPidFile none\nStrictModes no\nUsePAM no\n\
             PasswordAuthentication no\nKbdInteractiveAuthentication no\nSubsystem sftp internal-sftp -d {0}\n{extra}\n",
            d.display()
        ).replace("{casa}", &d.display().to_string());
        std::fs::write(d.join("config"), config).unwrap();
        let (server, port) = vero::sshd(&d.join("config")).await;
        Sshd { _server: server, dir, port }
    }

    async fn dial(&self) -> Res<Arc<Conn>> {
        let ask = Arc::new(|_| Box::pin(async { Some(Answer { values: vec!["".into()], remember: false }) }) as _);
        let env = Env { ask, known_hosts: self.dir.path().join("known"), use_agent: false, notice: Arc::new(|_| {}), mode: Default::default() };
        let session = Session {
            id: "s".into(), host: "127.0.0.1".into(), port: self.port, user: std::env::var("USER").unwrap(), auth: "key".into(),
            key_path: self.dir.path().join("user").display().to_string(), ..Default::default()
        };
        connect(vec![Hop { session, secret: None }], env).await
    }
}

fn alive(mark: &str) -> bool {
    Command::new("pgrep").args(["-f", mark]).output().unwrap().status.success()
}

async fn becomes(mark: &str, want: bool) -> bool {
    for _ in 0..60 {
        if alive(mark) == want {
            return true;
        }
        sleep(Duration::from_millis(50)).await;
    }
    false
}

/// Le connessioni di una scheda, come le apre l'app.
fn opener(s: &Arc<Sshd>, pool: &Arc<Pool>, owner: &'static str) -> OpenFn {
    let (s, pool) = (s.clone(), pool.clone());
    Box::new(move |spare| {
        let (s, pool) = (s.clone(), pool.clone());
        Box::pin(async move { pool.get(owner, &key("s", "x", spare), s.dial()).await })
    })
}

/// Un comando come lo avvia la Flotta.
fn run(s: &Arc<Sshd>, pool: &Arc<Pool>, jobs: &Arc<Jobs>, owner: &'static str, command: String) -> tokio::task::JoinHandle<(Res<Outcome>, String)> {
    let (open, jobs) = (opener(s, pool, owner), jobs.clone());
    tokio::spawn(async move {
        let mut run = jobs.start(owner, &command);
        let _busy = run.busy.take();
        let out = Mutex::new(vec![]);
        let r = fleet::work(open, Job::Command { command }, "h", Default::default(), 60, run.stop.clone(), || {}, |d| out.lock().unwrap().extend_from_slice(d)).await;
        (r, String::from_utf8(out.into_inner().unwrap()).unwrap())
    })
}

#[tokio::test]
async fn chiudendo_i_comandi_si_fermano_sul_server() {
    let s = Arc::new(Sshd::start("").await);
    let (pool, jobs) = (Arc::new(Pool::default()), Arc::new(Jobs::default()));
    let mark = |n| format!("4{n}.{}", s.port);
    let go = |owner, n| run(&s, &pool, &jobs, owner, format!("sleep {}; echo fatto", mark(n)));
    let (one, two, other) = (go("una", 1), go("una", 2), go("altra", 3));
    for n in 1..4 {
        assert!(becomes(&mark(n), true).await);
    }
    // Una scheda che si chiude: il segnale arriva prima che la connessione cada.
    jobs.stop(Some("una"), Duration::from_secs(10)).await;
    pool.release("una").await;
    let ended = becomes(&mark(1), false).await && becomes(&mark(2), false).await;
    let kept = alive(&mark(3));
    // L'app che esce: dopo l'attesa la linea può cadere di colpo.
    let line = opener(&s, &pool, "altra")(0).await.unwrap();
    jobs.stop(None, Duration::from_secs(3)).await;
    line.cut();
    let all = becomes(&mark(3), false).await;
    let _ = Command::new("pkill").args(["-f", &format!("sleep 4[123].{}", s.port)]).status();
    assert!(ended, "i comandi della scheda chiusa proseguono");
    assert!(kept, "si è fermato il lavoro di un'altra scheda");
    assert!(all, "uscendo il comando prosegue");
    for t in [one, two, other] {
        assert_eq!(t.await.unwrap().0.unwrap_err(), STOPPED);
    }
    // Una richiesta arrivata dopo la chiusura non parte.
    assert!(jobs.closed("una") && go("una", 4).await.unwrap().0.is_err() && !alive(&mark(4)));
}

/// Anche il passo di una guida, che lavora nella sua shell.
#[tokio::test]
async fn chiudendo_si_ferma_anche_una_guida() {
    let s = Arc::new(Sshd::start("").await);
    let (pool, jobs) = (Arc::new(Pool::default()), Arc::new(Jobs::default()));
    // Il secondo programma non ascolta Ctrl+C.
    let marks = [format!("6.{}", s.port), format!("7.{}", s.port)];
    let mut tasks = vec![];
    for (mark, trap) in marks.iter().zip(["", "trap '' INT HUP; "]) {
        let (open, jobs, command) = (opener(&s, &pool, "guida"), jobs.clone(), format!("sh -c \"{trap}sleep 4{mark}; :\""));
        tasks.push(tokio::spawn(async move {
            let mut run = jobs.start("guida", &command);
            let _busy = run.busy.take();
            let mut slot = shellhen_lib::replay::Slot::default();
            shellhen_lib::replay::step(&mut slot, &open, &command, 60, &mut run.stop, || {}, |_| {}, |_| {}).await
        }));
    }
    for m in &marks {
        assert!(becomes(&format!("sleep 4{m}"), true).await);
    }
    jobs.stop(Some("guida"), Duration::from_secs(10)).await;
    pool.release("guida").await;
    let mut ended = true;
    for m in &marks {
        ended &= becomes(&format!("sleep 4{m}"), false).await;
        let _ = Command::new("pkill").args(["-KILL", "-f", &format!("sleep 4{m}")]).status();
    }
    assert!(ended, "un passo prosegue sul server");
    for t in tasks {
        assert_eq!(t.await.unwrap().unwrap_err(), STOPPED);
    }
}

/// La scheda dello stesso server (un terminale, i file) si chiude: il lavoro ha la sua connessione.
#[tokio::test]
async fn chiudere_un_altra_scheda_non_interrompe() {
    let s = Arc::new(Sshd::start("").await);
    let (pool, jobs) = (Arc::new(Pool::default()), Arc::new(Jobs::default()));
    let tab = s.dial().await.unwrap();
    let mark = format!("1.{}", s.port);
    let task = run(&s, &pool, &jobs, "una", format!("sleep {mark}; echo fatto"));
    assert!(becomes(&mark, true).await);
    tab.disconnect().await;
    let (r, out) = task.await.unwrap();
    assert_eq!((r.unwrap().code, out.as_str()), (Some(0), "fatto\n"));
}

/// Interrompere mentre la shell si apre, con impostazioni di accesso lente: non ne resta una in attesa.
#[tokio::test]
async fn interrompere_mentre_la_guida_apre_la_shell() {
    let s = Arc::new(Sshd::start("SetEnv HOME={casa} BASH_ENV=").await);
    let mark = format!("48.{}", s.port);
    for f in [".bash_profile", ".profile"] {
        std::fs::write(s.dir.path().join(f), format!("sleep {mark}\n")).unwrap();
    }
    let pool = Arc::new(Pool::default());
    let open = opener(&s, &pool, "guida");
    let mut slot = shellhen_lib::replay::Slot::default();
    let (tx, mut stop) = watch::channel(false);
    let (r, shell) = tokio::join!(shellhen_lib::replay::step(&mut slot, &open, "echo mai", 60, &mut stop, || {}, |_| {}, |_| {}), async {
        assert!(becomes(&mark, true).await);
        // La shell che sta leggendo le impostazioni, e che poi aspetterebbe un comando.
        let out = Command::new("sh").args(["-c", &format!("ps -o ppid= -p $(pgrep -f 'sleep {mark}')")]).output().unwrap();
        tx.send_replace(true);
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    });
    assert_eq!(r.unwrap_err(), STOPPED);
    let mut ended = false;
    for _ in 0..60 {
        ended = !alive(&mark) && !Command::new("kill").args(["-0", &shell]).stderr(Stdio::null()).status().unwrap().success();
        if ended { break }
        sleep(Duration::from_millis(50)).await;
    }
    let _ = Command::new("pkill").args(["-KILL", "-f", &mark]).status();
    assert!(ended, "la shell resta aperta sul server");
    // La connessione serve ancora, e il passo si può ripetere da capo.
    for f in [".bash_profile", ".profile"] {
        std::fs::remove_file(s.dir.path().join(f)).unwrap();
    }
    let (_tx, mut stop) = watch::channel(false);
    let again = async { Err("si doveva usare quella aperta".to_string()) };
    assert!(pool.get("guida", &key("s", "x", 0), again).await.is_ok());
    let r = shellhen_lib::replay::step(&mut slot, &open, "true", 60, &mut stop, || {}, |_| {}, |_| {}).await;
    assert_eq!(r.unwrap().code, Some(0));
}

/// L'indirizzo cambia nel catalogo mentre si lavora: il lavoro finisce dove era cominciato, poi la connessione si chiude.
#[tokio::test]
async fn cambiare_indirizzo_non_tronca_il_lavoro() {
    let s = Arc::new(Sshd::start("").await);
    let (pool, jobs) = (Arc::new(Pool::default()), Arc::new(Jobs::default()));
    let go = s.dir.path().join("prosegui");
    let mark = format!("1.{}", s.port);
    let task = run(&s, &pool, &jobs, "una", format!("sleep {mark}; until [ -e {} ]; do sleep 0.1; done; echo fatto", go.display()));
    assert!(becomes(&mark, true).await);
    let old = pool.of("s").pop().unwrap();
    let p = pool.clone();
    let settle = tokio::spawn(async move { p.settle(|_| Some("altrove".into())).await });
    while pool.get("altra", &key("s", "x", 0), async { Err(String::new()) }).await.is_ok() {
        sleep(Duration::from_millis(10)).await;
    }
    // Finché lavora si trova ancora: anche lì la password va dimenticata, se lo si chiede.
    assert!(pool.of("s").iter().any(|c| Arc::ptr_eq(c, &old)) && !settle.is_finished());
    std::fs::write(&go, "").unwrap();
    let (r, out) = task.await.unwrap();
    assert_eq!((r.unwrap().code, out.as_str()), (Some(0), "fatto\n"));
    settle.await.unwrap();
    for _ in 0..100 {
        if old.handle.is_closed() { break }
        sleep(Duration::from_millis(20)).await;
    }
    assert!(old.handle.is_closed(), "la connessione di prima resta aperta");
}

/// Lo stesso, ma intanto la scheda si chiude: il comando si ferma come sempre.
#[tokio::test]
async fn cambiare_indirizzo_e_poi_chiudere() {
    let s = Arc::new(Sshd::start("").await);
    let (pool, jobs) = (Arc::new(Pool::default()), Arc::new(Jobs::default()));
    let mark = format!("46.{}", s.port);
    let task = run(&s, &pool, &jobs, "una", format!("sleep {mark}"));
    assert!(becomes(&mark, true).await);
    let p = pool.clone();
    let settle = tokio::spawn(async move { p.settle(|_| Some("altrove".into())).await });
    jobs.stop(Some("una"), Duration::from_secs(10)).await;
    pool.release("una").await;
    let ended = becomes(&mark, false).await;
    let _ = Command::new("pkill").args(["-KILL", "-f", &mark]).status();
    assert!(ended, "il comando prosegue");
    assert_eq!(task.await.unwrap().0.unwrap_err(), STOPPED);
    settle.await.unwrap();
}

/// Una guida ferma tra un passo e l'altro non prosegue sul server di prima, e lo dice.
#[tokio::test]
async fn cambiare_indirizzo_tra_due_passi() {
    let s = Arc::new(Sshd::start("").await);
    let pool = Arc::new(Pool::default());
    let open = opener(&s, &pool, "guida");
    let mut slot = shellhen_lib::replay::Slot::default();
    let (_tx, mut stop) = watch::channel(false);
    shellhen_lib::replay::step(&mut slot, &open, "cd /", 60, &mut stop, || {}, |_| {}, |_| {}).await.unwrap();
    pool.settle(|_| Some("altrove".into())).await;
    let e = shellhen_lib::replay::step(&mut slot, &open, "true", 60, &mut stop, || {}, |_| {}, |_| {}).await.unwrap_err();
    assert_eq!(e, shellhen_lib::replay::RESTARTED);
}

/// Un programma che non ascolta il segnale non tiene in sospeso la chiusura.
#[tokio::test]
async fn chi_ignora_il_segnale_non_blocca() {
    let s = Arc::new(Sshd::start("").await);
    let (pool, jobs) = (Arc::new(Pool::default()), Arc::new(Jobs::default()));
    let mark = format!("5.{}", s.port);
    let task = run(&s, &pool, &jobs, "una", format!("trap '' TERM; sleep {mark}; sleep 1"));
    assert!(becomes(&mark, true).await);
    let began = std::time::Instant::now();
    jobs.stop(None, Duration::from_secs(3)).await;
    assert!(began.elapsed() < Duration::from_millis(2500), "{:?}", began.elapsed());
    assert_eq!(task.await.unwrap().0.unwrap_err(), STOPPED);
    let _ = Command::new("pkill").args(["-KILL", "-f", &mark]).status();
}

/// Più log di quanti canali accetta una connessione, con gli orologi e l'elenco chiesti intanto.
#[tokio::test]
async fn molti_log_dello_stesso_server() {
    let s = Arc::new(Sshd::start("MaxSessions 10").await);
    let pool = Arc::new(Pool::default());
    let (tx, stop) = watch::channel(false);
    let got = Arc::new(Mutex::new(vec![]));
    let mut tasks = vec![];
    for i in 0..23 {
        let file = s.dir.path().join(format!("{i}.log"));
        std::fs::write(&file, format!("riga {i}\n")).unwrap();
        let (open, stop, got) = (opener(&s, &pool, "log"), stop.clone(), got.clone());
        tasks.push(tokio::spawn(async move {
            let ch = roomy(&open, |c| async move { c.channel().await }).await?;
            let pace = Pace::default();
            logs::follow(ch, Kind::File, file.to_str().unwrap(), 10, None, &pace, stop, |b| {
                got.lock().unwrap().extend(b.lines.into_iter().map(|l| l.text));
                pace.ack();
            }).await
        }));
    }
    for _ in 0..200 {
        if got.lock().unwrap().len() == 23 { break }
        sleep(Duration::from_millis(50)).await;
    }
    let mut lines = got.lock().unwrap().clone();
    lines.sort();
    let mut want: Vec<_> = (0..23).map(|i| format!("riga {i}")).collect();
    want.sort();
    assert_eq!(lines, want);
    // Tutte si ritrovano dalla sessione: serve a far dimenticare la password.
    assert_eq!((pool.of("s").len(), pool.of("x").len()), (3, 0));
    // Un cambiamento nel catalogo che non le riguarda le lascia tutte aperte.
    pool.settle(|id| { assert_eq!(id, "s"); Some("x".into()) }).await;
    let open = opener(&s, &pool, "log");
    assert!(roomy(&open, |c| async move { logs::clock(&c).await }).await.unwrap().offset.abs() < 5000.0);
    assert!(roomy(&open, |c| async move { logs::files(&c).await }).await.is_ok());
    // Bastano tre connessioni: la quarta non è mai servita.
    assert!(pool.get("log", &key("s", "x", 3), async { Err("mai aperta".into()) }).await.is_err());
    tx.send(true).unwrap();
    for t in tasks {
        assert_eq!(t.await.unwrap().unwrap().why, "stopped");
    }
}

/// Chi non accetta nemmeno un canale non fa aprire connessioni senza fine.
#[tokio::test]
async fn un_server_che_non_apre_canali() {
    let s = Arc::new(Sshd::start("MaxSessions 0").await);
    let (pool, dials) = (Arc::new(Pool::default()), Arc::new(Mutex::new(0)));
    let (d, open) = (dials.clone(), opener(&s, &pool, "log"));
    let open: OpenFn = Box::new(move |spare| { *d.lock().unwrap() += 1; open(spare) });
    assert!(roomy(&open, |c| async move { logs::clock(&c).await }).await.unwrap_err().contains("MaxSessions"));
    assert_eq!(*dials.lock().unwrap(), 1);
}
