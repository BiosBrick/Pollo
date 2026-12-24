//! Prove contro un vero `sshd` avviato dall'utente corrente su loopback, e
//! contro un piccolo server russh per password e keyboard-interactive.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use pollossh_lib::ssh::{connect, Answer, Ask, Conn, Env, Hop};
use pollossh_lib::store::Session;
use pollossh_lib::term::{self, TermCmd, TermOut};
use pollossh_lib::tunnel::{self, TunnelSpec};
use pollossh_lib::files;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

struct Sshd {
    child: Child,
    dir: tempfile::TempDir,
    port: u16,
}

impl Drop for Sshd {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn keygen(path: &Path, pass: &str) {
    let ok = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", pass, "-f"])
        .arg(path)
        .status()
        .unwrap();
    assert!(ok.success());
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

impl Sshd {
    async fn start() -> Sshd {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().to_path_buf();
        keygen(&d.join("host"), "");
        keygen(&d.join("user"), "");
        keygen(&d.join("locked"), "segreta");
        let keys = ["user.pub", "locked.pub"].map(|f| std::fs::read_to_string(d.join(f)).unwrap());
        std::fs::write(d.join("authorized"), keys.concat()).unwrap();
        let port = free_port();
        std::fs::write(
            d.join("config"),
            format!(
                "ListenAddress 127.0.0.1\nPort {port}\nHostKey {0}/host\nAuthorizedKeysFile {0}/authorized\n\
                 PidFile none\nStrictModes no\nUsePAM no\nPasswordAuthentication no\n\
                 KbdInteractiveAuthentication no\nSubsystem sftp internal-sftp\n",
                d.display()
            ),
        )
        .unwrap();
        let child = Command::new("/usr/sbin/sshd")
            .args(["-D", "-e", "-f"])
            .arg(d.join("config"))
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        for _ in 0..100 {
            if TcpStream::connect(("127.0.0.1", port)).await.is_ok() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        Sshd { child, dir, port }
    }

    fn path(&self, n: &str) -> PathBuf {
        self.dir.path().join(n)
    }

    fn session(&self, key: &str) -> Session {
        Session {
            id: "t".into(),
            host: "127.0.0.1".into(),
            port: self.port,
            user: std::env::var("USER").unwrap(),
            auth: "key".into(),
            key_path: self.path(key).display().to_string(),
            ..Default::default()
        }
    }

    async fn conn(&self) -> Arc<Conn> {
        let (env, _) = env(&self.path("known"), vec![Some("")]);
        connect(vec![hop(self.session("user"))], env).await.unwrap()
    }
}

fn hop(session: Session) -> Hop {
    Hop { session, secret: None }
}

/// Risponde alle domande nell'ordine dato e le registra.
fn env(known: &Path, answers: Vec<Option<&str>>) -> (Env, Arc<Mutex<Vec<Ask>>>) {
    let log = Arc::new(Mutex::new(vec![]));
    let answers: Mutex<Vec<Option<String>>> =
        Mutex::new(answers.into_iter().rev().map(|a| a.map(String::from)).collect());
    let l = log.clone();
    let ask = Arc::new(move |a: Ask| {
        l.lock().unwrap().push(a);
        let reply = answers.lock().unwrap().pop().expect("domanda inattesa");
        Box::pin(async move { reply.map(|v| Answer { values: vec![v], remember: true }) }) as _
    });
    (Env { ask, known_hosts: known.into(), use_agent: false, notice: Arc::new(|_| {}) }, log)
}

#[tokio::test]
async fn chiave_host_e_passphrase() {
    let s = Sshd::start().await;
    let known = s.path("known");

    // Rifiuto dell'utente: niente connessione e niente salvato.
    let (e, log) = env(&known, vec![None]);
    assert!(connect(vec![hop(s.session("user"))], e).await.is_err());
    assert_eq!(log.lock().unwrap()[0].kind, "hostkey");
    assert!(!known.exists());

    // Accettata una volta, poi non viene più chiesta.
    s.conn().await.disconnect().await;
    let (e, log) = env(&known, vec![Some("sbagliata"), Some("segreta")]);
    let c = connect(vec![hop(s.session("locked"))], e).await.unwrap();
    assert!(log.lock().unwrap().iter().all(|a| a.kind == "secret"));
    assert_eq!(c.remember.lock().unwrap()[0], ("t".into(), "segreta".into()));

    // Chiave cambiata: rifiuto senza chiedere nulla.
    let other = std::fs::read_to_string(s.path("user.pub")).unwrap();
    std::fs::write(&known, format!("[127.0.0.1]:{} {other}", s.port)).unwrap();
    let (e, _) = env(&known, vec![]);
    let e = connect(vec![hop(s.session("user"))], e).await.err().unwrap();
    assert!(e.contains("è cambiata"), "{e}");
}

async fn wait_for(buf: &Arc<Mutex<Vec<u8>>>, needle: &str) {
    for _ in 0..200 {
        if String::from_utf8_lossy(&buf.lock().unwrap()).contains(needle) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{needle:?} non trovato in {:?}", String::from_utf8_lossy(&buf.lock().unwrap()));
}

fn sink() -> (Arc<Mutex<Vec<u8>>>, impl Fn(TermOut) + Send + 'static) {
    let buf = Arc::new(Mutex::new(vec![]));
    let b = buf.clone();
    (buf, move |o| match o {
        TermOut::Data(d) => b.lock().unwrap().extend(d),
        TermOut::Exit(r) => b.lock().unwrap().extend(format!("<<{r}>>").bytes()),
    })
}

#[tokio::test]
async fn shell_e_controllo_di_flusso() {
    let s = Sshd::start().await;
    let c = s.conn().await;
    let (buf, out) = sink();
    let t = c.shell(80, 24, out).await.unwrap();
    let send = |d: &str| t.tx.send(TermCmd::Data(d.into())).unwrap();
    t.tx.send(TermCmd::Resize(123, 45)).ok().unwrap();
    send("stty size; echo fatto-$((40+2))\n");
    wait_for(&buf, "fatto-42").await;
    assert!(String::from_utf8_lossy(&buf.lock().unwrap()).contains("45 123"));

    // Senza conferme l'output si ferma poco oltre 1 MB, poi riprende.
    send("head -c 6000000 /dev/zero | tr '\\0' x; echo; echo fine-$((1+1))\n");
    tokio::time::sleep(Duration::from_secs(2)).await;
    let stopped = buf.lock().unwrap().len();
    assert!((1 << 20..3 << 20).contains(&stopped), "{stopped}");
    let flow = t.flow.clone();
    let acks = tokio::spawn(async move {
        loop {
            flow.ack(1 << 20);
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    });
    wait_for(&buf, "fine-2").await;
    acks.abort();

    // Seconda shell sulla stessa connessione.
    let (buf2, out) = sink();
    let t2 = c.shell(80, 24, out).await.unwrap();
    t2.tx.send(TermCmd::Data(b"exit 7\n".to_vec())).ok().unwrap();
    wait_for(&buf2, "(codice 7)").await;
    assert_eq!(c.exec("echo ciao").await.unwrap(), "ciao\n");
}

#[tokio::test]
async fn terminale_locale() {
    let (buf, out) = sink();
    let t = term::local(90, 20, out).unwrap();
    t.tx.send(TermCmd::Data(b"stty size; echo ok-$((3*3)); exit\n".to_vec())).ok().unwrap();
    wait_for(&buf, "ok-9").await;
    wait_for(&buf, "<<Shell terminata>>").await;
    assert!(String::from_utf8_lossy(&buf.lock().unwrap()).contains("20 90"));
}

#[tokio::test]
async fn sftp_completo() {
    let s = Sshd::start().await;
    let c = s.conn().await;
    let base = s.path("remoto");
    std::fs::create_dir(&base).unwrap();
    let base = base.display().to_string();
    let go = AtomicBool::new(false);
    let quiet = |_| {};

    let src = s.path("dati");
    std::fs::create_dir_all(src.join("sub/vuota")).unwrap();
    let big: Vec<u8> = (0..5_000_000u32).map(|i| (i * 7 % 251) as u8).collect();
    std::fs::write(src.join("grande.bin"), &big).unwrap();
    std::fs::write(src.join("sub/è strano.txt"), "ciao").unwrap();
    let p = files::upload(&c, &[src.clone()], &base, &go, &quiet).await.unwrap();
    assert_eq!((p.done, p.total), (5_000_004, 5_000_004));

    let dest = s.path("scaricati");
    std::fs::create_dir(&dest).unwrap();
    let remote = files::join(&base, "dati");
    for _ in 0..2 {
        files::download(&c, &[remote.clone()], &dest, &go, &quiet).await.unwrap();
    }
    for d in ["dati", "dati (1)"] {
        assert!(std::fs::read(dest.join(d).join("grande.bin")).unwrap() == big);
        assert_eq!(std::fs::read(dest.join(d).join("sub/è strano.txt")).unwrap(), b"ciao");
        assert!(dest.join(d).join("sub/vuota").is_dir());
    }

    // Annullamento: errore e nessun file parziale.
    let stop = AtomicBool::new(true);
    let one = [files::join(&remote, "grande.bin")];
    assert!(files::download(&c, &one, &dest, &stop, &quiet).await.is_err());
    assert_eq!(std::fs::read_dir(&dest).unwrap().count(), 2);

    let f = files::join(&remote, "sub/nota.txt");
    files::write_text(&c, &f, "uno").await.unwrap();
    files::write_text(&c, &f, "2").await.unwrap();
    assert_eq!(files::read_text(&c, &f).await.unwrap(), "2");
    assert!(files::read_text(&c, &one[0]).await.is_err());
    files::chmod(&c, &f, 0o600).await.unwrap();
    let l = files::list(&c, &files::join(&remote, "sub")).await.unwrap();
    let names: Vec<_> = l.entries.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names[0], "vuota");
    let nota = l.entries.iter().find(|e| e.name == "nota.txt").unwrap();
    assert_eq!((nota.perms.as_str(), nota.size), ("rw-------", 1));

    // L'eliminazione ricorsiva non segue i link simbolici.
    let safe = s.path("intoccabile");
    std::fs::create_dir(&safe).unwrap();
    std::fs::write(safe.join("f"), "x").unwrap();
    std::os::unix::fs::symlink(&safe, Path::new(&remote).join("link")).unwrap();
    files::delete(&c, &remote).await.unwrap();
    assert!(!Path::new(&remote).exists() && safe.join("f").exists());
}

async fn echo_server() -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            tokio::spawn(async move {
                let (mut r, mut w) = s.split();
                let _ = tokio::io::copy(&mut r, &mut w).await;
            });
        }
    });
    port
}

async fn echoes(mut s: TcpStream) {
    s.write_all(b"pollo").await.unwrap();
    let mut b = [0; 5];
    s.read_exact(&mut b).await.unwrap();
    assert_eq!(&b, b"pollo");
}

#[tokio::test]
async fn tunnel_dei_tre_tipi_e_jump() {
    let s = Sshd::start().await;
    let c = s.conn().await;
    let target = echo_server().await;
    let spec = |kind: &str, listen_port| TunnelSpec {
        id: "x".into(),
        kind: kind.into(),
        listen_port,
        target_host: "127.0.0.1".into(),
        target_port: target,
    };

    let t = tunnel::start(c.clone(), &spec("local", 0)).await.unwrap();
    echoes(TcpStream::connect(("127.0.0.1", t.port)).await.unwrap()).await;
    let port = t.port;
    tunnel::stop(&c, t).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());

    for port in [0, free_port()] {
        let t = tunnel::start(c.clone(), &spec("remote", port)).await.unwrap();
        assert_ne!(t.port, 0);
        echoes(TcpStream::connect(("localhost", t.port)).await.unwrap()).await;
        tunnel::stop(&c, t).await;
    }

    let t = tunnel::start(c.clone(), &spec("dynamic", 0)).await.unwrap();
    let mut k = TcpStream::connect(("127.0.0.1", t.port)).await.unwrap();
    k.write_all(&[5, 1, 0]).await.unwrap();
    let mut b = [0; 2];
    k.read_exact(&mut b).await.unwrap();
    assert_eq!(b, [5, 0]);
    let mut req = vec![5, 1, 0, 3, 9];
    req.extend(b"127.0.0.1");
    req.extend(target.to_be_bytes());
    k.write_all(&req).await.unwrap();
    let mut b = [0; 10];
    k.read_exact(&mut b).await.unwrap();
    assert_eq!(b[1], 0);
    echoes(k).await;

    let s2 = Sshd::start().await;
    let (e, _) = env(&s.path("known"), vec![Some("")]);
    let j = connect(vec![hop(s.session("user")), hop(s2.session("user"))], e).await.unwrap();
    assert_eq!(j.exec("echo salto").await.unwrap(), "salto\n");
}

// ---- password e 2FA ----

struct FakeServer {
    otp: bool,
}

impl russh::server::Handler for FakeServer {
    type Error = russh::Error;

    async fn auth_password(&mut self, _: &str, p: &str) -> Result<russh::server::Auth, Self::Error> {
        use russh::server::Auth;
        let next = |m: russh::MethodKind, partial| Auth::Reject {
            proceed_with_methods: Some(russh::MethodSet::from(&[m][..])),
            partial_success: partial,
        };
        Ok(match (p, self.otp) {
            ("giusta", false) => Auth::Accept,
            ("giusta", true) => next(russh::MethodKind::KeyboardInteractive, true),
            _ => next(russh::MethodKind::Password, false),
        })
    }

    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        _: &str,
        _: &str,
        response: Option<russh::server::Response<'a>>,
    ) -> Result<russh::server::Auth, Self::Error> {
        use russh::server::Auth;
        Ok(match response {
            None => Auth::Partial {
                name: "".into(),
                instructions: "Secondo fattore".into(),
                prompts: vec![("Codice: ".into(), true)].into(),
            },
            Some(mut r) => match r.next() {
                Some(b) if &b[..] == b"123456" => Auth::Accept,
                _ => Auth::reject(),
            },
        })
    }
}

async fn fake_server(otp: bool, dir: &Path) -> u16 {
    keygen(&dir.join("host"), "");
    let mut config = russh::server::Config::default();
    config.keys = vec![russh::keys::load_secret_key(dir.join("host"), None).unwrap()];
    config.auth_rejection_time = Duration::from_millis(10);
    config.methods = russh::MethodSet::from(
        &[russh::MethodKind::Password, russh::MethodKind::KeyboardInteractive][..],
    );
    let config = Arc::new(config);
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((s, _)) = l.accept().await {
            let session = russh::server::run_stream(config.clone(), s, FakeServer { otp }).await;
            tokio::spawn(async move { session.unwrap().await });
        }
    });
    port
}

#[tokio::test]
async fn password_e_due_fattori() {
    for otp in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let port = fake_server(otp, dir.path()).await;
        let session = Session {
            id: "p".into(),
            host: "127.0.0.1".into(),
            port,
            user: "u".into(),
            auth: "password".into(),
            ..Default::default()
        };
        let known = dir.path().join("known");
        let mut answers = vec![Some(""), Some("errata"), Some("giusta")];
        if otp {
            answers.push(Some("123456"));
        }
        let (e, log) = env(&known, answers);
        let c = connect(vec![hop(session.clone())], e).await.unwrap();
        assert_eq!(c.remember.lock().unwrap()[0].1, "giusta");
        assert_eq!(log.lock().unwrap().len(), if otp { 4 } else { 3 });

        // Con il segreto salvato la password non viene più chiesta.
        let (e, _) = env(&known, if otp { vec![Some("123456")] } else { vec![] });
        let h = Hop { session, secret: Some("giusta".into()) };
        connect(vec![h], e).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn sincronizzazione() {
    use pollossh_lib::sync;
    let s = Sshd::start().await;
    let c = s.conn().await;
    let go = AtomicBool::new(false);
    let quiet = |_| {};
    let (here, there) = (s.path("qui"), s.path("la"));
    std::fs::create_dir_all(here.join("sub/due")).unwrap();
    std::fs::create_dir_all(here.join("salta")).unwrap();
    std::fs::create_dir_all(&there).unwrap();
    std::fs::write(here.join("a.txt"), "uno").unwrap();
    std::fs::write(here.join("sub/due/b.txt"), "due").unwrap();
    std::fs::write(here.join("salta/x"), "x").unwrap();
    std::fs::write(here.join("config.php"), "nuovo").unwrap();
    // Sul server config.php è un link a un file condiviso, fuori dalla cartella.
    std::fs::write(s.path("condiviso.php"), "prezioso").unwrap();
    std::os::unix::fs::symlink(s.path("condiviso.php"), there.join("config.php")).unwrap();
    std::fs::write(there.join("solo-la"), "z").unwrap();
    let (l, r) = (here.display().to_string(), there.display().to_string());

    let plan = || sync::plan(&c, &l, &r, true, vec!["salta".into()], &go);
    let p = plan().await.unwrap();
    let kinds: Vec<_> = p.changes.iter().map(|x| (x.path.as_str(), x.kind)).collect();
    assert_eq!(kinds, [("a.txt", "new"), ("config.php", "link"), ("sub/due/b.txt", "new")]);
    assert_eq!(p.extra, 1);

    let paths = ["a.txt".to_string(), "sub/due/b.txt".to_string()];
    sync::run(&c, &l, &r, true, &paths, &go, &quiet).await.unwrap();
    assert_eq!(std::fs::read(there.join("sub/due/b.txt")).unwrap(), b"due");
    let p = plan().await.unwrap();
    assert_eq!((p.changes.len(), p.same), (1, 2), "{:?}", p.changes);
    let link = ["config.php".to_string()];
    assert!(sync::run(&c, &l, &r, true, &link, &go, &quiet).await.is_err());
    assert_eq!(std::fs::read(s.path("condiviso.php")).unwrap(), b"prezioso");

    // Direzione opposta: sostituisce, conserva l'orario, non elimina.
    std::fs::write(there.join("a.txt"), "cambiato").unwrap();
    let old = std::time::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    std::fs::File::options().write(true).open(here.join("a.txt")).unwrap().set_modified(old).unwrap();
    let p = sync::plan(&c, &l, &r, false, vec![], &go).await.unwrap();
    assert!(p.changes.iter().any(|x| x.path == "a.txt" && x.kind == "changed"));
    sync::run(&c, &l, &r, false, &["a.txt".into(), "solo-la".into()], &go, &quiet).await.unwrap();
    assert_eq!(std::fs::read(here.join("a.txt")).unwrap(), b"cambiato");
    let p = sync::plan(&c, &l, &r, false, vec![], &go).await.unwrap();
    assert!(p.changes.iter().all(|x| x.path != "a.txt"), "{:?}", p.changes);
    assert!(sync::run(&c, &l, &r, false, &["../fuori".into()], &go, &quiet).await.is_err());
}

#[tokio::test]
async fn ricerca_e_spazio() {
    use pollossh_lib::server;
    let s = Sshd::start().await;
    let c = s.conn().await;
    let base = s.path("dir con 'apice'");
    std::fs::create_dir_all(base.join("Sotto")).unwrap();
    std::fs::write(base.join("Sotto/Nota[1].TXT"), vec![b'x'; 50_000]).unwrap();
    std::fs::write(base.join("Sotto/nota1.txt"), "x").unwrap();
    let path = base.display().to_string();
    let found = server::find(&c, &path, "nota[1]").await.unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    assert!(found[0].ends_with("Sotto/Nota[1].TXT"));
    let usage = server::usage(&c, &path).await.unwrap();
    assert!(usage.lines().any(|l| l.ends_with("/Sotto") && l.split('\t').next().unwrap().parse::<u64>().unwrap() >= 48), "{usage}");
    // Lo stato si legge sempre, anche dove mancano /proc e systemd.
    let snapshot = server::read(&c, "snapshot").await.unwrap();
    assert!(snapshot.contains("@os") && snapshot.contains("@df\nFilesystem"), "{snapshot}");
    assert!(server::act(&c, "process", "999999999", "stop").await.is_err());
}
