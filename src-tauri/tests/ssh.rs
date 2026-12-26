//! Prove contro un vero `sshd` avviato dall'utente corrente su loopback, e
//! contro un piccolo server russh per password e keyboard-interactive.
#![cfg(unix)]

mod finto;
mod vero;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use shellhen_lib::line::{self, Net};
use shellhen_lib::ssh::{connect, Answer, Ask, Conn, Env, Hop, Mode, Need};
use shellhen_lib::store::Session;
use shellhen_lib::term::{self, TermCmd, TermOut};
use shellhen_lib::tunnel::{self, ChangedFn, DialFn, Keeper, TunnelSpec};
use shellhen_lib::{files, keep};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

struct Sshd {
    server: vero::Kept,
    dir: tempfile::TempDir,
    port: u16,
}

fn keygen(path: &Path, pass: &str) {
    let ok = Command::new("ssh-keygen")
        .args(["-q", "-t", "ed25519", "-N", pass, "-f"])
        .arg(path)
        .status()
        .unwrap();
    assert!(ok.success());
}

/// Un tunnel sul server a una porta scelta da noi: se intanto la prende un altro programma se ne sceglie un'altra.
async fn remote_tunnel(c: &Arc<Conn>, spec: &mut TunnelSpec) -> tunnel::Tunnel {
    for _ in 0..10 {
        spec.listen_port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        if let Ok(t) = tunnel::start(c.clone(), spec).await {
            return t;
        }
    }
    panic!("nessun tunnel sul server");
}

/// La porta liberata può prenderla per un momento un'altra prova; un tunnel rimasto aperto risponderebbe sempre.
async fn closes(port: u16) {
    let closed = async { while TcpStream::connect(("127.0.0.1", port)).await.is_ok() { tokio::time::sleep(Duration::from_millis(50)).await } };
    tokio::time::timeout(Duration::from_secs(20), closed).await.unwrap();
}

impl Sshd {
    async fn start() -> Sshd {
        Self::with("", "").await
    }

    /// `sftp`: opzioni del server SFTP; `extra`: altre righe di configurazione.
    /// Di `SetEnv` vale la prima riga: l'ultima tiene pulita la cronologia di chi esegue le prove.
    async fn with(sftp: &str, extra: &str) -> Sshd {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path().to_path_buf();
        keygen(&d.join("host"), "");
        keygen(&d.join("user"), "");
        keygen(&d.join("locked"), "segreta");
        let keys = ["user.pub", "locked.pub"].map(|f| std::fs::read_to_string(d.join(f)).unwrap());
        std::fs::write(d.join("authorized"), keys.concat()).unwrap();
        std::fs::write(
            d.join("config"),
            format!(
                "ListenAddress 127.0.0.1\nHostKey {0}/host\nAuthorizedKeysFile {0}/authorized\n\
                 PidFile none\nStrictModes no\nUsePAM no\nPasswordAuthentication no\n\
                 KbdInteractiveAuthentication no\nAcceptEnv PERMESSA\nSubsystem sftp internal-sftp -d {0} {sftp}\n{extra}\nSetEnv ZDOTDIR={0} HISTFILE=/dev/null\n",
                d.display()
            ),
        )
        .unwrap();
        let (server, port) = vero::sshd(&d.join("config")).await;
        Sshd { server, dir, port }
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
        l.lock().unwrap().push(a.clone());
        let reply = answers.lock().unwrap().pop().unwrap_or_else(|| panic!("domanda inattesa: {a:?}"));
        Box::pin(async move { reply.map(|v| Answer { values: vec![v], remember: true }) }) as _
    });
    (Env { ask, known_hosts: known.into(), use_agent: false, notice: Arc::new(|_| {}), mode: Mode::default() }, log)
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
}

#[tokio::test]
async fn il_segreto_di_un_identita_e_uno_solo() {
    let s = Sshd::start().await;
    let known = s.path("known");
    s.conn().await.disconnect().await;
    // Due connessioni con la stessa identità: ciò che si ricorda per una vale per l'altra.
    let with = |id: &str| Session { id: id.into(), identity: "i1".into(), ..s.session("locked") };
    let (e, _) = env(&known, vec![Some("segreta")]);
    let c = connect(vec![hop(with("a"))], e).await.unwrap();
    let (at, secret) = c.remember.lock().unwrap()[0].clone();
    assert_eq!((&at, secret.as_str()), (&with("b").secret_id(), "segreta"));
    let (e, log) = env(&known, vec![]);
    connect(vec![Hop { session: with("b"), secret: Some(secret) }], e).await.unwrap();
    assert!(log.lock().unwrap().is_empty());
}

#[tokio::test]
async fn chiave_host_cambiata() {
    let s = Sshd::start().await;
    let known = s.path("known");
    let name = format!("[127.0.0.1]:{}", s.port);
    let pubkey = |f: &str| {
        let t = std::fs::read_to_string(s.path(f)).unwrap();
        t.split_whitespace().take(2).collect::<Vec<_>>().join(" ")
    };
    let (old, new) = (pubkey("user.pub"), pubkey("host.pub"));
    let before = format!("# mie note\n\naltro.it {old}\n{name} {old}\n");
    std::fs::write(&known, &before).unwrap();
    let go = |env| connect(vec![hop(s.session("user"))], env);

    // Riconnessione da sola o Flotta: rifiuto senza chiedere nulla.
    let (mut e, log) = env(&known, vec![]);
    e.mode.automatic = true;
    let text = go(e).await.err().unwrap();
    assert!(text.contains("è cambiata (known_hosts, riga 4)"), "{text}");
    assert!(log.lock().unwrap().is_empty());

    // Una persona vede le due impronte; se dice di no non cambia nulla.
    let (e, log) = env(&known, vec![None]);
    assert!(go(e).await.err().unwrap().contains("non accettata"));
    let ask = log.lock().unwrap()[0].clone();
    let change = ask.change.unwrap();
    assert_eq!((ask.kind, change.known[0].0), ("hostchange", 4));
    assert!(change.new.starts_with("SHA256:") && change.new != change.known[0].1);
    assert_eq!(std::fs::read_to_string(&known).unwrap(), before);

    // Se conferma, cambia solo quella voce e poi non si chiede più.
    let (e, _) = env(&known, vec![Some("")]);
    go(e).await.unwrap().disconnect().await;
    assert_eq!(std::fs::read_to_string(&known).unwrap(), format!("# mie note\n\naltro.it {old}\n{name} {new}\n"));
    let (e, _) = env(&known, vec![]);
    go(e).await.unwrap().disconnect().await;

    // Una chiave revocata blocca sempre, anche se è pure tra quelle conosciute.
    for hosts in [name.as_str(), "*", "127.0.0.1"] {
        std::fs::write(&known, format!("{name} {new}\n@revoked {hosts} {new}\n")).unwrap();
        let (e, log) = env(&known, vec![]);
        let text = go(e).await.err().unwrap();
        assert!(text.contains("revocata (known_hosts, riga 2)"), "{text}");
        assert!(log.lock().unwrap().is_empty());
    }
    // Una revoca che riguarda altri non c'entra.
    std::fs::write(&known, format!("{name} {new}\n@revoked altro.it {new}\n@revoked * {old}\n")).unwrap();
    let (e, _) = env(&known, vec![]);
    go(e).await.unwrap();
}

#[tokio::test]
async fn chiave_host_di_un_altro_tipo() {
    let s = Sshd::start().await;
    let known = s.path("known");
    let ec = |f: &str| {
        let ok = Command::new("ssh-keygen").args(["-q", "-t", "ecdsa", "-N", "", "-f"]).arg(s.path(f)).status().unwrap();
        assert!(ok.success());
        let t = std::fs::read_to_string(s.path(&format!("{f}.pub"))).unwrap();
        t.split_whitespace().take(2).collect::<Vec<_>>().join(" ")
    };
    let old = ec("vecchia");
    let before = format!("altro.it {old}\n[127.0.0.1]:{} {old}\n", s.port);
    std::fs::write(&known, &before).unwrap();
    let go = |env, port| connect(vec![hop(Session { port, ..s.session("user") })], env);

    // Il server non ha più la chiave conosciuta: è cambiata, anche se il tipo è un altro.
    let (mut e, log) = env(&known, vec![]);
    e.mode.automatic = true;
    let text = go(e, s.port).await.err().unwrap();
    assert!(text.contains("è cambiata (known_hosts, riga 2)"), "{text}");
    assert!(log.lock().unwrap().is_empty());
    let (e, log) = env(&known, vec![None]);
    assert!(go(e, s.port).await.is_err());
    let ask = log.lock().unwrap()[0].clone();
    assert_eq!((ask.kind, ask.change.unwrap().known[0].0), ("hostchange", 2));
    assert_eq!(std::fs::read_to_string(&known).unwrap(), before);
    let (e, _) = env(&known, vec![Some("")]);
    go(e, s.port).await.unwrap().disconnect().await;
    let after = std::fs::read_to_string(&known).unwrap();
    assert!(after.starts_with(&format!("altro.it {old}\n")) && after.contains("ssh-ed25519") && after.matches(&old).count() == 1, "{after}");

    // Se il server ha anche la chiave conosciuta si chiede quella: nessuna domanda.
    let mine = ec("host-ec");
    let two = Sshd::with("", &format!("HostKey {}", s.path("host-ec").display())).await;
    std::fs::write(two.path("authorized"), std::fs::read_to_string(s.path("user.pub")).unwrap()).unwrap();
    std::fs::write(&known, format!("[127.0.0.1]:{} {mine}\n", two.port)).unwrap();
    let (mut e, _) = env(&known, vec![]);
    e.mode.automatic = true;
    let c = go(e, two.port).await.unwrap();
    assert!(c.info()[0].host_key.starts_with("ecdsa"));
}

/// Chiavi create apposta, passphrase "segreta".
#[tokio::test]
async fn chiavi_putty_con_passphrase() {
    let s = Sshd::start().await;
    s.conn().await.disconnect().await;
    for name in ["ed25519-v2", "ed25519-v3", "rsa-v2", "rsa-v3"] {
        let from = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/ppk/{name}.ppk"));
        let key = russh::keys::load_secret_key(&from, Some("segreta")).unwrap();
        std::fs::write(s.path("authorized"), key.public_key().to_openssh().unwrap()).unwrap();
        let mut session = s.session("");
        session.key_path = from.display().to_string();
        let go = |env, secret: Option<&str>| {
            connect(vec![Hop { session: session.clone(), secret: secret.map(String::from) }], env)
        };

        let (e, log) = env(&s.path("known"), vec![Some("no"), Some(""), Some("segreta")]);
        let c = go(e, None).await.unwrap();
        assert_eq!(c.remember.lock().unwrap()[0], ("t".into(), "segreta".into()), "{name}");
        let log = log.lock().unwrap();
        assert!(log.len() == 3 && log.iter().all(|a| a.title == "Chiave protetta" && a.can_remember));

        // Dopo tre errori basta; con quella salvata non si chiede nulla.
        let (e, _) = env(&s.path("known"), vec![Some("a"), Some("b"), Some("c")]);
        assert!(go(e, None).await.err().unwrap().contains("passphrase errata"), "{name}");
        let (e, _) = env(&s.path("known"), vec![]);
        go(e, Some("segreta")).await.unwrap();
    }
}

/// Passaggio verso `port` che si può "staccare": i dati non arrivano più, ma
/// nessuno dei due lati se ne accorge, come quando sparisce la rete.
async fn cable(port: u16) -> (u16, tokio::sync::watch::Sender<bool>) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = l.local_addr().unwrap().port();
    let (tx, on) = tokio::sync::watch::channel(true);
    tokio::spawn(async move {
        while let Ok((a, _)) = l.accept().await {
            let b = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            let ((ar, aw), (br, bw)) = (a.into_split(), b.into_split());
            for (mut r, mut w) in [(ar, bw), (br, aw)] {
                let mut on = on.clone();
                tokio::spawn(async move {
                    let mut buf = [0; 4096];
                    while let Ok(n @ 1..) = r.read(&mut buf).await {
                        if on.wait_for(|x| *x).await.is_err() || w.write_all(&buf[..n]).await.is_err() {
                            break;
                        }
                    }
                });
            }
        }
    });
    (at, tx)
}

/// Sorveglia la connessione e registra ciò che direbbe all'interfaccia.
fn guard(c: &Arc<Conn>, net: &Arc<Net>) -> (Arc<Mutex<Vec<u64>>>, tokio::task::JoinHandle<()>) {
    let said = Arc::new(Mutex::new(vec![]));
    let s = said.clone();
    let task = line::watch(Arc::downgrade(c), net.clone(), move |n| s.lock().unwrap().push(n));
    (said, tokio::spawn(task))
}

#[tokio::test]
async fn linea_muta() {
    let s = Sshd::start().await;
    let (port, plug) = cable(s.port).await;
    let (e, _) = env(&s.path("known"), vec![Some("")]);
    let session = Session { port, ..s.session("user") };
    // Il valore predefinito: 10 secondi.
    let c = connect(vec![hop(session)], e).await.unwrap();
    let (said, _task) = guard(&c, &Arc::default());
    let (buf, out) = sink();
    let t = c.shell(80, 24, out).await.unwrap();

    // Ferma ma viva: nessun avviso.
    tokio::time::sleep(Duration::from_secs(16)).await;
    assert!(said.lock().unwrap().is_empty(), "{:?}", said.lock().unwrap());

    plug.send_replace(false);
    let start = std::time::Instant::now();
    while said.lock().unwrap().is_empty() {
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(start.elapsed() < Duration::from_secs(15), "avviso in ritardo");
    }
    assert!(said.lock().unwrap()[0] >= 10);

    // La linea torna: l'avviso sparisce e la shell è la stessa.
    plug.send_replace(true);
    t.tx.send(TermCmd::Data(b"echo viva-$((40+2))\n".to_vec())).ok().unwrap();
    wait_for(&buf, "viva-42").await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(said.lock().unwrap().last(), Some(&0));
    assert!(!c.handle.is_closed());
}

#[tokio::test]
async fn risveglio_del_computer() {
    let s = Sshd::start().await;
    let (port, plug) = cable(s.port).await;
    let net = Arc::<Net>::default();
    let direct = s.conn().await;
    let (e, _) = env(&s.path("known"), vec![Some("")]);
    // Anche dietro un jump host: è il primo tratto a cadere.
    let far = connect(vec![hop(Session { port, ..s.session("user") }), hop(s.session("user"))], e).await.unwrap();
    let (_, alive) = guard(&direct, &net);
    let (_, lost) = guard(&far, &net);
    let (buf, out) = sink();
    let _t = far.shell(80, 24, out).await.unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;

    plug.send_replace(false);
    net.changed();
    // Chi non risponde viene chiuso subito, chi risponde resta aperto.
    tokio::time::timeout(Duration::from_secs(4), lost).await.expect("ancora aperta").unwrap();
    wait_for(&buf, "<<Connessione interrotta>>").await;
    assert!(!alive.is_finished() && direct.exec("echo ok").await.unwrap() == "ok\n");
}

#[tokio::test]
async fn password_chiesta_una_volta_sola() {
    let dir = tempfile::tempdir().unwrap();
    let port = fake_server(false, dir.path()).await;
    let session = Session {
        host: "127.0.0.1".into(),
        port,
        user: "u".into(),
        auth: "password".into(),
        ..Default::default()
    };
    let known = dir.path().join("known");
    let (e, _) = env(&known, vec![Some(""), Some("giusta")]);
    connect(vec![hop(session.clone())], e.clone()).await.unwrap();
    let typed = e.mode.typed.clone();

    // Una connessione nuova la chiede; quelle cadute la riprendono da sole.
    let (mut e, log) = env(&known, vec![Some("giusta")]);
    e.mode.typed = typed.clone();
    connect(vec![hop(session.clone())], e.clone()).await.unwrap();
    assert_eq!(log.lock().unwrap().len(), 1);
    e.mode.again = true;
    connect(vec![hop(session.clone())], e.clone()).await.unwrap();
    assert_eq!(log.lock().unwrap().len(), 1);

    // Se non è più nota, con tante schede insieme la domanda è una sola.
    typed.clear();
    let (mut e, log) = env(&known, vec![Some("giusta")]);
    e.mode = Mode { automatic: true, again: true, typed, ..Default::default() };
    let all: Vec<_> = (0..6).map(|_| tokio::spawn(connect(vec![hop(session.clone())], e.clone()))).collect();
    for t in all {
        t.await.unwrap().unwrap();
    }
    assert_eq!(log.lock().unwrap().len(), 1);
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
        TermOut::Note(_) => {}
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
async fn tipo_di_terminale_e_variabili() {
    let s = Sshd::start().await;
    let (mut e, _) = env(&s.path("known"), vec![Some("")]);
    let notices = Arc::new(Mutex::new(vec![]));
    let n = notices.clone();
    e.notice = Arc::new(move |m| n.lock().unwrap().push(m));
    let session = Session {
        term_type: "vt100".into(),
        env_vars: vec!["PERMESSA=con spazi = e uguale".into(), "VIETATA=x".into()],
        ..s.session("user")
    };
    let c = connect(vec![hop(session)], e).await.unwrap();
    for _ in 0..2 {
        let (buf, out) = sink();
        let t = c.shell(80, 24, out).await.unwrap();
        t.tx.send(TermCmd::Data(b"echo \"[$TERM|$PERMESSA|$VIETATA]\"\n".to_vec())).ok().unwrap();
        wait_for(&buf, "[vt100|con spazi = e uguale|]").await;
    }
    // Un avviso solo, anche con due pannelli.
    let notices = notices.lock().unwrap();
    assert_eq!(notices.len(), 1);
    assert!(notices[0].contains("VIETATA") && !notices[0].contains("PERMESSA"), "{}", notices[0]);
}

/// Un server con tmux vero, o con il sostituto di `finto/` se qui non c'è.
/// Mai quello dell'utente: ha la sua cartella. `None` se manca anche screen.
async fn with_tmux() -> Option<(Sshd, vero::Sessions, PathBuf)> {
    use std::os::unix::fs::PermissionsExt;
    let has = |c: &str| Command::new("sh").args(["-c", &format!("command -v {c}")]).stdout(Stdio::null()).status().is_ok_and(|s| s.success());
    // Il percorso di un socket deve essere corto.
    let dir = tempfile::tempdir_in("/tmp").unwrap().keep();
    let sessions = vero::Sessions::new(&dir);
    let d = dir.display();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::create_dir(dir.join("s")).unwrap();
    std::fs::set_permissions(dir.join("s"), std::fs::Permissions::from_mode(0o700)).unwrap();
    if !has("tmux") {
        if !has("screen") {
            return None;
        }
        let f = dir.join("tmux");
        std::fs::copy(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/finto/tmux.sh"), &f).unwrap();
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let path = std::env::var("PATH").unwrap();
    // Anche la cronologia è a parte: su macOS HISTFILE non basta, e se quella dell'utente è
    // bloccata da un'altra shell zsh aspetta 10 secondi prima di partire.
    let s = Sshd::with("", &format!("SetEnv \"PATH={d}:{path}\" TMUX_TMPDIR={d} SCREENDIR={d}/s HISTFILE=/dev/null ZDOTDIR={d}")).await;
    Some((s, sessions, dir))
}

#[tokio::test]
async fn il_lavoro_continua_senza_linea() {
    let Some((s, _sessions, _)) = with_tmux().await else { return };
    let (at, plug) = cable(s.port).await;
    let known = s.path("known");
    let go = |port| {
        let session = Session { port, env_vars: vec!["NOSTRA=con 'apici' e spazi".into()], ..s.session("user") };
        connect(vec![hop(session)], env(&known, vec![Some("")]).0)
    };
    let c = go(at).await.unwrap();
    assert_eq!(keep::list(&c).await.unwrap(), Some(vec![]));
    let (buf, out) = sink();
    let (t, there) = c.shell_kept("sprova-1", 90, 30, out).await.unwrap();
    assert_eq!(there, Some(false));
    let send = |t: &term::Term, d: &str| t.tx.send(TermCmd::Data(d.into())).ok().unwrap();
    send(&t, "mia=$((40+2)); echo \"[$NOSTRA]\"; for i in 1 2 3 4 5 6; do echo passo-$i-$((i*i)); sleep 1; done; echo fine-$mia\n");
    wait_for(&buf, "[con 'apici' e spazi]").await;
    wait_for(&buf, "passo-2-4").await;

    // La rete sparisce senza saluti a metà del comando.
    plug.send(false).unwrap();
    c.cut();
    wait_for(&buf, "<<Connessione interrotta>>").await;
    assert!(!String::from_utf8_lossy(&buf.lock().unwrap()).contains("fine-42"));
    tokio::time::sleep(Duration::from_secs(5)).await;

    // Con una connessione nuova si ritrova tutto, anche ciò che è uscito nel frattempo.
    std::fs::remove_file(&known).ok();
    let c = go(s.port).await.unwrap();
    let open = keep::list(&c).await.unwrap().unwrap();
    assert_eq!((open.len(), open[0].name.as_str()), (1, "sprova-1"));
    let (buf, out) = sink();
    let (t, there) = c.shell_kept("sprova-1", 90, 30, out).await.unwrap();
    assert_eq!(there, Some(true));
    for w in ["passo-1-1", "passo-3-9", "passo-4-16", "passo-6-36", "fine-42"] {
        wait_for(&buf, w).await;
    }

    // Chiudendo l'app la shell resta la stessa.
    t.close();
    c.disconnect().await;
    std::fs::remove_file(&known).ok();
    let c = go(s.port).await.unwrap();
    let (buf, out) = sink();
    let (t, there) = c.shell_kept("sprova-1", 90, 30, out).await.unwrap();
    assert_eq!(there, Some(true));
    send(&t, "echo ancora-$((mia+1))\n");
    wait_for(&buf, "ancora-43").await;

    // Ripresa da un altro terminale: il primo lo dice.
    let (buf2, out) = sink();
    let (t2, _) = c.shell_kept("sprova-1", 90, 30, out).await.unwrap();
    wait_for(&buf, "<<Terminale aperto altrove: il lavoro continua sul server>>").await;
    // Uscire dalla shell chiude anche la sessione sul server.
    send(&t2, "exit\n");
    wait_for(&buf2, "<<Sessione terminata (codice 0)>>").await;
    assert_eq!(keep::list(&c).await.unwrap(), Some(vec![]));

    // Chiusa dall'elenco.
    let (buf, out) = sink();
    let _t = c.shell_kept("sprova-2", 90, 30, out).await.unwrap();
    for _ in 0..50 {
        if !keep::list(&c).await.unwrap().unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    keep::end(&c, "sprova-2").await.unwrap();
    wait_for(&buf, "<<Sessione terminata").await;
    assert_eq!(keep::list(&c).await.unwrap(), Some(vec![]));
}

/// Le variabili finiscono in un comando: una che non ha un nome valido sarebbe un'opzione di `env`.
#[tokio::test]
async fn una_variabile_non_e_un_comando() {
    let Some((s, _sessions, _)) = with_tmux().await else { return };
    let mark = s.path("eseguito");
    let bad = format!("-Ssh -c \"touch {}\" x=1", mark.display());
    let (e, _) = env(&s.path("known"), vec![Some("")]);
    let session = Session { env_vars: vec![bad, "BUONA=si".into()], ..s.session("user") };
    let c = connect(vec![hop(session)], e).await.unwrap();
    let (buf, out) = sink();
    let (t, _) = c.shell_kept("sprova-3", 80, 24, out).await.unwrap();
    t.tx.send(TermCmd::Data(b"echo \"[$BUONA]\"; exit\n".to_vec())).ok().unwrap();
    wait_for(&buf, "[si]").await;
    assert!(!mark.exists());
}

/// Un server lento non è un server senza tmux: aprire un'altra shell ripeterebbe il comando iniziale.
#[tokio::test]
async fn tmux_che_non_risponde() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let f = dir.path().join("tmux");
    std::fs::write(&f, "#!/bin/sh\nexec sleep 25\n").unwrap();
    std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
    let s = Sshd::with("", &format!("SetEnv PATH={}:/usr/bin:/bin", dir.path().display())).await;
    let c = s.conn().await;
    let e = keep::there(&c, "sprova-4").await.unwrap_err();
    assert!(e.contains("Nessuna risposta dal server") && !c.handle.is_closed(), "{e}");
}

#[tokio::test]
async fn senza_tmux_una_shell_normale() {
    if ["/usr/bin/tmux", "/bin/tmux", "/usr/local/bin/tmux", "/opt/homebrew/bin/tmux", "/opt/local/bin/tmux"].iter().any(|p| Path::new(p).exists()) {
        return;
    }
    let s = Sshd::with("", "SetEnv PATH=/usr/bin:/bin ZDOTDIR=/var/empty HISTFILE=/dev/null").await;
    let c = s.conn().await;
    assert_eq!(keep::list(&c).await.unwrap(), None);
    let (buf, out) = sink();
    let (t, there) = c.shell_kept("sprova-1", 80, 24, out).await.unwrap();
    assert_eq!(there, None);
    t.tx.send(TermCmd::Data(b"echo vivo-$((1+1)); exit 3\n".to_vec())).ok().unwrap();
    wait_for(&buf, "vivo-2").await;
    wait_for(&buf, "(codice 3)").await;
}

#[tokio::test]
async fn terminale_locale() {
    // La shell è quella di chi esegue le prove, ma con una cartella personale finta: serve un altro processo.
    if std::env::var_os("SHELLHEN_PROVA_LOCALE").is_none() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(home.path().join(".zshrc"), "").unwrap();
        let ok = Command::new(std::env::current_exe().unwrap()).args(["--exact", "terminale_locale"]).envs([("HOME", home.path()), ("ZDOTDIR", home.path()), ("SHELLHEN_PROVA_LOCALE", home.path())]).env("HISTFILE", "/dev/null").status().unwrap();
        return assert!(ok.success());
    }
    let (buf, out) = sink();
    let t = term::local(&Default::default(), 90, 20, out).unwrap();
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
    let p = files::upload(&c, &[src.clone()], &base, &Default::default(), &go, &quiet).await.unwrap();
    assert_eq!(p.done, 5_000_004);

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
    let first = files::write_text(&c, &f, "uno", "", None, false).await.unwrap();
    assert_eq!(first.state, "saved");
    assert_eq!(files::write_text(&c, &f, "2", &first.mark, None, false).await.unwrap().state, "saved");
    assert_eq!(files::read_text(&c, &f).await.unwrap().text, "2");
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

#[tokio::test]
async fn riconnessioni_a_turno() {
    let s = Sshd::start().await;
    s.conn().await.disconnect().await;
    let one = Arc::new(tokio::sync::Semaphore::new(1));
    let mut open = vec![];
    // Con un turno solo entrano tutte: chi è connesso, o aspetta una persona, lo lascia.
    for key in ["user", "locked", "user"] {
        let (e, _) = env(&s.path("known"), if key == "locked" { vec![Some("segreta")] } else { vec![] });
        let turn = tokio::time::timeout(Duration::from_secs(5), one.clone().acquire_owned());
        *e.mode.slot.lock().unwrap() = Some(turn.await.expect("turno mai lasciato").unwrap());
        let free = one.clone();
        let ask = e.ask.clone();
        let e = Env {
            ask: Arc::new(move |a| {
                assert_eq!(free.available_permits(), 1);
                ask(a)
            }),
            ..e
        };
        open.push(connect(vec![hop(s.session(key))], e).await.unwrap());
    }
    assert_eq!(one.available_permits(), 1);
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
    s.write_all(b"prova").await.unwrap();
    let mut b = [0; 5];
    s.read_exact(&mut b).await.unwrap();
    assert_eq!(&b, b"prova");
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
        auto_start: false,
    };

    let t = tunnel::start(c.clone(), &spec("local", 0)).await.unwrap();
    echoes(TcpStream::connect(("127.0.0.1", t.port)).await.unwrap()).await;
    let port = t.port;
    tunnel::stop(&c, t).await;
    closes(port).await;

    for chosen in [false, true] {
        let mut spec = spec("remote", 0);
        let t = if chosen { remote_tunnel(&c, &mut spec).await } else { tunnel::start(c.clone(), &spec).await.unwrap() };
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

#[tokio::test]
async fn due_tunnel_sulla_stessa_porta_del_server() {
    let s = Sshd::start().await;
    let c = s.conn().await;
    let mut spec = TunnelSpec {
        id: "a".into(), kind: "remote".into(), target_host: "127.0.0.1".into(), target_port: echo_server().await, ..Default::default()
    };
    let first = remote_tunnel(&c, &mut spec).await;
    let call = || async { echoes(TcpStream::connect(("localhost", spec.listen_port)).await.unwrap()).await };
    call().await;
    assert!(tunnel::start(c.clone(), &TunnelSpec { id: "b".into(), ..spec.clone() }).await.is_err());
    // Il rifiuto del secondo non tocca il primo.
    call().await;
    tunnel::stop(&c, first).await;
    let _again = tunnel::start(c.clone(), &spec).await.unwrap();
    call().await;
}

/// Il server vero, ma la linea cade dopo `limit` byte arrivati da lui.
async fn short_line(to: u16, limit: u64) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut a, _)) = l.accept().await {
            tokio::spawn(async move {
                let mut b = TcpStream::connect(("127.0.0.1", to)).await.unwrap();
                let ((mut ar, mut aw), (br, mut bw)) = (a.split(), b.split());
                let mut br = br.take(limit);
                tokio::select! {
                    _ = tokio::io::copy(&mut ar, &mut bw) => {}
                    _ = tokio::io::copy(&mut br, &mut aw) => {}
                }
            });
        }
    });
    port
}

#[tokio::test(flavor = "multi_thread")]
async fn linea_caduta_durante_l_accesso() {
    let s = Sshd::with("", "MaxStartups 200").await;
    s.conn().await.disconnect().await;
    // I byte dello scambio di chiavi cambiano con la versione di OpenSSH: si prova lungo tutto l'accesso.
    let mut tasks = tokio::task::JoinSet::new();
    for limit in (1000..4400).step_by(40) {
        let port = short_line(s.port, limit).await;
        let host = std::fs::read_to_string(s.path("host.pub")).unwrap();
        let known = s.path(&format!("known-{limit}"));
        std::fs::write(&known, format!("[127.0.0.1]:{port} {host}")).unwrap();
        let (mut e, _) = env(&known, vec![]);
        e.mode.automatic = true;
        let session = Session { port, ..s.session("user") };
        tasks.spawn(async move { tokio::time::timeout(Duration::from_secs(20), connect(vec![hop(session)], e)).await.map(|r| r.err()) });
    }
    while let Some(r) = tasks.join_next().await {
        let r = r.unwrap().expect("bloccata");
        let Some(text) = r else { continue };
        assert!(!text.contains("negato"), "{text}");
    }

    // Mentre il server controlla la password: è la risposta che manca, non un rifiuto.
    let dir = tempfile::tempdir().unwrap();
    let port = fake_server(false, dir.path()).await;
    let session = Session { host: "127.0.0.1".into(), port, user: "u".into(), auth: "password".into(), ..Default::default() };
    let (e, _) = env(&dir.path().join("known"), vec![Some(""), Some("cade")]);
    let text = connect(vec![hop(session)], e).await.err().unwrap();
    assert!(text.contains("Connessione interrotta durante l'accesso"), "{text}");

    // Un server che saluta e chiude dopo troppi errori ha rifiutato davvero.
    let strict = Sshd::with("", "MaxAuthTries 1").await;
    let (e, _) = env(&strict.path("known"), vec![Some("")]);
    std::fs::write(strict.path("authorized"), "").unwrap();
    let text = connect(vec![hop(strict.session("user"))], e).await.err().unwrap();
    assert!(text.contains("Accesso negato"), "{text}");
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
            // Come una linea che cade: la connessione finisce senza un saluto.
            ("cade", _) => return Err(russh::Error::Disconnect),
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

/// Un posto per i segreti finto: annota che cosa gli si chiede, e quando nessuno può sbloccarlo.
type Asked = Arc<Mutex<Vec<(String, Need, bool)>>>;
fn safe(secret: &'static str, code: &'static str) -> (Option<shellhen_lib::ssh::SecretFn>, Asked) {
    let asked = Asked::default();
    let a = asked.clone();
    let read = move |id: String, need: Need, alone: bool| {
        a.lock().unwrap().push((id, need, alone));
        let r = match if need == Need::Code { code } else { secret } {
            "" => Ok(None),
            "!" => Err("La cassaforte è bloccata".to_string()),
            s => Ok(Some(s.to_string().into())),
        };
        Box::pin(async move { r }) as _
    };
    (Some(Arc::new(read)), asked)
}

#[tokio::test]
async fn segreti_letti_solo_quando_servono() {
    let dir = tempfile::tempdir().unwrap();
    let port = fake_server(true, dir.path()).await;
    let session = Session { id: "p".into(), host: "127.0.0.1".into(), port, user: "u".into(), auth: "password".into(), ..Default::default() };
    let known = dir.path().join("known");
    let go = |answers, from| {
        let (mut e, log) = env(&known, answers);
        e.mode.secrets = from;
        let said = Arc::new(Mutex::new(vec![]));
        let s = said.clone();
        e.notice = Arc::new(move |m| s.lock().unwrap().push(m));
        (e, log, said)
    };
    // Password e codice dal gestore: nessuna domanda, e in memoria non resta nulla.
    let (from, asked) = safe("giusta", "123456");
    let (e, log, _) = go(vec![Some("")], from);
    connect(vec![hop(session.clone())], e.clone()).await.unwrap();
    assert_eq!(*asked.lock().unwrap(), [("p".into(), Need::Secret, false), ("p".into(), Need::Code, false)]);
    let (mut again, _, _) = go(vec![Some("giusta"), Some("123456")], None);
    (again.mode.typed, again.mode.again) = (e.mode.typed.clone(), true);
    connect(vec![hop(session.clone())], again).await.unwrap();
    assert_eq!(log.lock().unwrap().len(), 1);

    // Sbagliati: si provano una volta sola, poi li scrive la persona.
    let (from, asked) = safe("vecchia", "000000");
    let (e, log, _) = go(vec![Some("giusta"), Some("123456")], from);
    connect(vec![hop(session.clone())], e).await.unwrap();
    assert_eq!((asked.lock().unwrap().len(), log.lock().unwrap().len()), (2, 2));

    // Non si leggono: si dice perché, e si chiede. Da soli non si avvisa a ogni tentativo.
    let (from, _) = safe("!", "");
    let (e, _, said) = go(vec![Some("giusta"), Some("123456")], from);
    connect(vec![hop(session.clone())], e).await.unwrap();
    assert_eq!(*said.lock().unwrap(), ["La cassaforte è bloccata"]);
    let (from, asked) = safe("!", "");
    let (mut e, _, said) = go(vec![], from);
    let needed = tunnel::alone(&mut e);
    assert!(connect(vec![hop(session)], e).await.is_err() && needed.load(std::sync::atomic::Ordering::SeqCst));
    assert!(asked.lock().unwrap()[0].2 && said.lock().unwrap().is_empty());

    // Una chiave senza passphrase e una connessione rapida non chiedono nulla.
    let s = Sshd::start().await;
    let (from, asked) = safe("segreta", "");
    let (mut e, log) = env(&s.path("known"), vec![Some("")]);
    e.mode.secrets = from;
    connect(vec![hop(s.session("user"))], e.clone()).await.unwrap();
    assert!(asked.lock().unwrap().is_empty());
    connect(vec![hop(s.session("locked"))], e).await.unwrap();
    assert_eq!((asked.lock().unwrap().len(), log.lock().unwrap().len()), (1, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn sincronizzazione() {
    use shellhen_lib::sync;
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

    let pick = |path: &str, new| sync::Pick { path: path.into(), new, was: None };
    let picks = [pick("a.txt", true), pick("sub/due/b.txt", true)];
    sync::run(&c, &l, &r, true, &picks, &[], &go, &quiet).await.unwrap();
    assert_eq!(std::fs::read(there.join("sub/due/b.txt")).unwrap(), b"due");
    let p = plan().await.unwrap();
    assert_eq!((p.changes.len(), p.same), (1, 2), "{:?}", p.changes);
    assert!(sync::run(&c, &l, &r, true, &[pick("config.php", false)], &[], &go, &quiet).await.is_err());
    assert_eq!(std::fs::read(s.path("condiviso.php")).unwrap(), b"prezioso");

    // Direzione opposta: sostituisce, conserva l'orario, non elimina.
    std::fs::write(there.join("a.txt"), "cambiato").unwrap();
    let old = std::time::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    std::fs::File::options().write(true).open(here.join("a.txt")).unwrap().set_modified(old).unwrap();
    let p = sync::plan(&c, &l, &r, false, vec![], &go).await.unwrap();
    assert!(p.changes.iter().any(|x| x.path == "a.txt" && x.kind == "changed"));
    sync::run(&c, &l, &r, false, &[pick("a.txt", false), pick("solo-la", true)], &[], &go, &quiet).await.unwrap();
    assert_eq!(std::fs::read(here.join("a.txt")).unwrap(), b"cambiato");
    let p = sync::plan(&c, &l, &r, false, vec![], &go).await.unwrap();
    assert!(p.changes.iter().all(|x| x.path != "a.txt"), "{:?}", p.changes);
    assert!(sync::run(&c, &l, &r, false, &[pick("../fuori", true)], &[], &go, &quiet).await.is_err());
}

#[tokio::test]
async fn ricerca_e_spazio() {
    use shellhen_lib::server;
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
    let server::Data::Snapshot(x) = server::read(&c, "snapshot", false).await.unwrap() else { panic!() };
    assert!(!x.system.is_empty() && !x.disks.is_empty() && !x.processes.is_empty(), "{x:?}");
    assert!(x.cpus.is_some() && x.uptime.is_some() && x.load.is_some() && x.cpu.is_some() && x.mem.is_some() && x.net.is_some(), "{x:?}");
    if cfg!(target_os = "macos") {
        let server::Data::Ports(ports) = server::read(&c, "ports", false).await.unwrap() else { panic!() };
        assert!(ports.iter().any(|p| p.port == s.port && p.address == "127.0.0.1"), "{ports:?}");
        let server::Data::Services(list) = server::read(&c, "services", false).await.unwrap() else { panic!() };
        assert!(list.manager == "launchd" && !list.items.is_empty());
    }
    assert!(server::act(&c, "process", "999999999", "stop", false).await.is_err());
}

/// Modo, inode e contenuto di un file.
fn look(p: &Path) -> (u32, u64, String) {
    use std::os::unix::fs::MetadataExt;
    let m = std::fs::symlink_metadata(p).unwrap();
    (m.mode() & 0o7777, m.ino(), std::fs::read_to_string(p).unwrap())
}

fn chmod(p: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(mode)).unwrap();
}

/// Senza opzioni; senza rinomina; solo SFTP; solo SFTP e senza rinomina.
#[tokio::test(flavor = "multi_thread")]
async fn sostituire_conserva_il_file() {
    let only = "ForceCommand internal-sftp -d /";
    for (sftp, extra, rename, shell) in [("", "", true, true), ("-P posix-rename", "", false, true), ("", only, true, false), ("-P posix-rename", "ForceCommand internal-sftp -d / -P posix-rename", false, false)] {
        let s = Sshd::with(sftp, extra).await;
        let c = s.conn().await;
        assert_eq!((c.has_rename().await.unwrap(), c.has_shell().await), (rename, shell));
        let (go, quiet) = (AtomicBool::new(false), |_| {});
        let d = s.path("remoto");
        std::fs::create_dir(&d).unwrap();
        let src = s.path("qui");
        std::fs::create_dir(&src).unwrap();
        let dest = d.display().to_string();
        for (n, mode) in [("a", 0o640), ("b", 0o755), ("suid", 0o4755), ("con 'apice' e $HOME", 0o600), ("vero", 0o644)] {
            std::fs::write(d.join(n), "vecchio").unwrap();
            chmod(&d.join(n), mode);
            std::fs::write(src.join(n), "nuovo").unwrap();
        }
        // Un link resta un link, e cambia il file a cui porta.
        std::fs::remove_file(src.join("vero")).unwrap();
        std::fs::write(src.join("link"), "nuovo").unwrap();
        std::fs::write(src.join("rotto"), "nuovo").unwrap();
        std::os::unix::fs::symlink("vero", d.join("link")).unwrap();
        std::os::unix::fs::symlink("nascerà", d.join("rotto")).unwrap();
        let before = look(&d.join("a"));

        let paths: Vec<_> = std::fs::read_dir(&src).unwrap().map(|e| e.unwrap().path()).collect();
        let mut agreed = files::Agreed::default();
        let mut r = files::upload(&c, &paths, &dest, &agreed, &go, &quiet).await.unwrap();
        if !rename && !shell {
            assert_eq!(r.ask.len(), 5, "{r:?}");
            assert!(!r.late && !d.join("nascerà").exists());
            assert_eq!(look(&d.join("a")), before);
            agreed.direct = r.ask;
            r = files::upload(&c, &paths, &dest, &agreed, &go, &quiet).await.unwrap();
        }
        assert!(r.ask.is_empty() && r.missed.is_empty(), "{r:?}");
        for (n, mode) in [("a", 0o640), ("b", 0o755), ("suid", 0o4755), ("con 'apice' e $HOME", 0o600), ("vero", 0o644)] {
            let now = look(&d.join(n));
            assert_eq!((now.0, now.2.as_str()), (mode, "nuovo"), "{n} {sftp} {extra}");
        }
        assert!(d.join("link").is_symlink() && d.join("rotto").is_symlink());
        assert_eq!(std::fs::read_to_string(d.join("nascerà")).unwrap(), "nuovo");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 8, "avanzi");

        // Nell'editor il file resta proprio lo stesso, se c'è una shell.
        std::fs::hard_link(d.join("a"), d.join("gemello")).unwrap();
        let f = files::join(&dest, "a");
        let (ino, t) = (look(&d.join("a")).1, files::read_text(&c, &f).await.unwrap());
        assert_eq!(t.mode, Some(0o640));
        let r = files::write_text(&c, &f, "dall'editor", &t.mark, None, true).await.unwrap();
        assert_eq!(r.state, "saved");
        assert_eq!(look(&d.join("a")).2, "dall'editor");
        if shell {
            assert_eq!(look(&d.join("a")).1, ino);
            assert_eq!(look(&d.join("gemello")).2, "dall'editor");
            // Cartella non scrivibile: si passa da quella personale.
            chmod(&d, 0o555);
            let r = files::write_text(&c, &f, "ancora", &r.mark, None, false).await.unwrap();
            chmod(&d, 0o755);
            assert_eq!((r.state, look(&d.join("a")).2.as_str()), ("saved", "ancora"));
        }
        // Un file in sola lettura resta com'è.
        chmod(&d.join("a"), 0o440);
        std::fs::write(src.join("a"), "di nascosto").unwrap();
        assert!(files::upload(&c, &[src.join("a")], &dest, &agreed, &go, &quiet).await.is_err());
        assert_ne!(look(&d.join("a")).2, "di nascosto");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 9, "avanzi");
    }
}

/// La linea cade davvero, a metà di un file grande.
#[tokio::test(flavor = "multi_thread")]
async fn linea_caduta_su_un_file_grande() {
    let s = Sshd::start().await;
    let d = s.path("remoto");
    std::fs::create_dir(&d).unwrap();
    std::fs::write(d.join("grande"), "vecchio").unwrap();
    std::fs::create_dir(s.path("qui")).unwrap();
    std::fs::write(s.path("qui/grande"), vec![b'n'; 20_000_000]).unwrap();
    let c = s.conn().await;
    let go = AtomicBool::new(false);
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let report = move |p: files::Progress| {
        let _ = tx.send(p.done);
    };
    let paths = [s.path("qui/grande")];
    let dest = d.display().to_string();
    let none = Default::default();
    let up = files::upload(&c, &paths, &dest, &none, &go, &report);
    let cut = async {
        while rx.recv().await.is_some_and(|n| n == 0) {}
        c.disconnect().await;
    };
    let (r, _) = tokio::join!(up, cut);
    let now = std::fs::read(d.join("grande")).unwrap();
    assert!(if r.is_ok() { now.len() == 20_000_000 } else { now == b"vecchio" }, "{r:?} {}", now.len());
}

#[tokio::test]
async fn ricerca_nei_file() {
    use shellhen_lib::server;
    let s = Sshd::start().await;
    let c = s.conn().await;
    let base = s.path("dir con 'apice'");
    std::fs::create_dir_all(&base).unwrap();
    std::fs::write(base.join("a.conf"), "uno\nhost = 10.0.0.1 # \"l'app\" -e $(id)\n").unwrap();
    let path = base.display().to_string();
    let never = std::future::pending::<()>;
    let r = server::grep(&c, &path, "# \"L'APP\" -e $(id)", never()).await.unwrap();
    assert_eq!((r.end, r.hits.len(), r.hits[0].line, r.hits[0].path.as_str()), ("done", 1, 2, format!("{path}/a.conf").as_str()));
    assert!(server::grep(&c, &format!("{path}/manca"), "x", never()).await.is_err());
    assert!(server::grep(&c, &path, "", never()).await.is_err());
    // Troppi risultati: ci si ferma ai primi.
    std::fs::write(base.join("tanti"), "ripetuto\n".repeat(200_000)).unwrap();
    let r = server::grep(&c, &path, "ripetuto", never()).await.unwrap();
    assert_eq!((r.end, r.hits.len()), ("limit", 500));
    // Interrotta dall'utente.
    let r = server::grep(&c, &path, "ripetuto", std::future::ready(())).await.unwrap();
    assert_eq!(r.end, "stopped");
}

/// Inoltra a `sshd` e si può spegnere o congelare, come una linea vera.
struct Wire {
    port: u16,
    /// 0 = passa, 1 = rifiuta e interrompe, 2 = tace senza chiudere
    mode: Arc<tokio::sync::watch::Sender<u8>>,
}

async fn wire(to: u16) -> Wire {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let mode = Arc::new(tokio::sync::watch::channel(0).0);
    let m = mode.clone();
    tokio::spawn(async move {
        while let Ok((mut a, _)) = l.accept().await {
            if *m.borrow() != 0 {
                continue;
            }
            let mut m = m.subscribe();
            tokio::spawn(async move {
                let mut b = TcpStream::connect(("127.0.0.1", to)).await.unwrap();
                let cut = tokio::select! {
                    _ = tokio::io::copy_bidirectional(&mut a, &mut b) => 1,
                    c = m.wait_for(|m| *m != 0) => *c.unwrap(),
                };
                if cut == 2 {
                    // La connessione resta aperta ma non passa più nulla.
                    tokio::time::sleep(Duration::from_secs(3600)).await;
                }
            });
        }
    });
    Wire { port, mode }
}

fn dialer(session: Session, known: PathBuf) -> DialFn {
    Arc::new(move |attended| {
        let (mut env, _) = env(&known, vec![Some("")]);
        env.mode.automatic = !attended;
        Box::pin(connect(vec![hop(session.clone())], env))
    })
}

async fn state(k: &Keeper, want: &str) {
    for _ in 0..400 {
        if k.list().first().is_some_and(|s| s.state == want) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("mai {want:?}: {:?}", k.list().iter().map(|s| (s.state, s.error.clone())).collect::<Vec<_>>());
}

fn quiet() -> ChangedFn {
    Arc::new(|_| {})
}

#[tokio::test]
async fn tunnel_senza_terminale_si_riconnette() {
    let s = Sshd::start().await;
    let w = wire(s.port).await;
    let target = echo_server().await;
    let session = Session { port: w.port, ..s.session("user") };
    let dial = dialer(session, s.path("known"));
    let k = Keeper::default();
    let spec = |id: &str, kind: &str| TunnelSpec {
        id: id.into(), kind: kind.into(), target_host: "127.0.0.1".into(), target_port: target, ..Default::default()
    };
    let port = k.start("s", "", spec("a", "local"), dial.clone(), quiet(), true).await.unwrap();
    // La porta accetta già mentre la connessione si apre.
    echoes(TcpStream::connect(("127.0.0.1", port)).await.unwrap()).await;
    let row = &k.list()[0];
    assert_eq!((row.state, row.up, row.down, row.port), ("on", 5, 5, port));
    assert_eq!(k.start("s", "", spec("a", "local"), dial.clone(), quiet(), true).await.unwrap(), port);

    // Un secondo tunnel usa la stessa connessione, anche al contrario.
    k.start("s", "", spec("b", "remote"), dial, quiet(), true).await.unwrap();
    let back = async || {
        for _ in 0..400 {
            if let Some(t) = k.list().iter().find(|t| t.spec.id == "b" && t.state == "on") {
                return t.port;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("tunnel remoto mai aperto");
    };
    echoes(TcpStream::connect(("localhost", back().await)).await.unwrap()).await;

    // Cade la linea: la porta resta, e chi si collega aspetta invece di fallire.
    w.mode.send_replace(1);
    state(&k, "wait").await;
    let early = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let early = tokio::spawn(echoes(early));
    tokio::time::sleep(Duration::from_millis(500)).await;
    w.mode.send_replace(0);
    early.await.unwrap();
    echoes(TcpStream::connect(("localhost", back().await)).await.unwrap()).await;

    k.stop("s", "a").await;
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_err());
    k.stop("s", "b").await;
    assert!(k.list().is_empty());
}

#[tokio::test]
async fn tunnel_che_si_arrende() {
    let s = Sshd::start().await;
    let known = s.path("known");
    s.conn().await.disconnect().await;
    let other = std::fs::read_to_string(s.path("user.pub")).unwrap();
    std::fs::write(&known, format!("[127.0.0.1]:{} {other}", s.port)).unwrap();
    let said = Arc::new(Mutex::new(vec![]));
    let log = said.clone();
    let changed: ChangedFn = Arc::new(move |e| log.lock().unwrap().extend(e));
    let k = Keeper::default();
    let spec = TunnelSpec { id: "a".into(), kind: "local".into(), target_host: "x".into(), target_port: 1, ..Default::default() };
    let port = k.start("s", "", spec, dialer(s.session("user"), known), changed, false).await.unwrap();
    state(&k, "off").await;
    assert!(k.list()[0].error.contains("è cambiata"));
    assert_eq!(said.lock().unwrap().len(), 1);
    closes(port).await;
}

#[tokio::test]
async fn tunnel_verso_un_socket() {
    let s = Sshd::start().await;
    let c = s.conn().await;
    // Il percorso di un socket è corto per forza: quello di prova sta in /tmp.
    let dir = tempfile::tempdir_in("/tmp").unwrap();
    let path = dir.path().join("db.sock");
    let l = tokio::net::UnixListener::bind(&path).unwrap();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            tokio::spawn(async move {
                let (mut r, mut w) = s.split();
                let _ = tokio::io::copy(&mut r, &mut w).await;
            });
        }
    });
    let mut spec = TunnelSpec { id: "x".into(), kind: "local".into(), target_host: path.display().to_string(), ..Default::default() };
    let t = tunnel::start(c.clone(), &spec).await.unwrap();
    echoes(TcpStream::connect(("127.0.0.1", t.port)).await.unwrap()).await;
    spec.kind = "remote".into();
    assert!(tunnel::start(c, &spec).await.is_err());
}

/// Una linea che tace con dei dati fermi in uscita: solo la sorveglianza se ne accorge.
#[tokio::test]
async fn tunnel_senza_terminale_sorvegliato() {
    let s = Sshd::start().await;
    let w = wire(s.port).await;
    let net = Arc::<Net>::default();
    let k = Keeper::new(net.clone());
    let spec = TunnelSpec { id: "a".into(), kind: "local".into(), target_host: "127.0.0.1".into(), target_port: echo_server().await, ..Default::default() };
    let session = Session { port: w.port, ..s.session("user") };
    let port = k.start("s", "", spec, dialer(session, s.path("known")), quiet(), true).await.unwrap();
    echoes(TcpStream::connect(("127.0.0.1", port)).await.unwrap()).await;
    w.mode.send_replace(2);
    let mut busy = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    tokio::spawn(async move { while busy.write_all(&[0; 65536]).await.is_ok() {} });
    tokio::time::sleep(Duration::from_millis(500)).await;
    net.changed();
    let lost = async { while k.list()[0].state == "on" { tokio::time::sleep(Duration::from_millis(20)).await } };
    tokio::time::timeout(Duration::from_secs(5), lost).await.expect("ancora attivo");
    w.mode.send_replace(0);
    let back = echoes(TcpStream::connect(("127.0.0.1", port)).await.unwrap());
    tokio::time::timeout(Duration::from_secs(10), back).await.expect("non si riconnette");
}

/// La password scritta all'avvio vale anche dopo una caduta.
#[tokio::test]
async fn tunnel_con_la_password_scritta() {
    let dir = tempfile::tempdir().unwrap();
    let w = wire(fake_server(false, dir.path()).await).await;
    let session = Session { host: "127.0.0.1".into(), port: w.port, user: "u".into(), auth: "password".into(), ..Default::default() };
    let (first, _) = env(&dir.path().join("known"), vec![Some(""), Some("giusta")]);
    let dial: DialFn = Arc::new(move |attended| {
        let mut e = first.clone();
        if !attended {
            tunnel::alone(&mut e);
        }
        Box::pin(connect(vec![hop(session.clone())], e))
    });
    let k = Keeper::default();
    let spec = TunnelSpec { id: "a".into(), kind: "dynamic".into(), ..Default::default() };
    k.start("s", "", spec, dial, quiet(), true).await.unwrap();
    state(&k, "on").await;
    w.mode.send_replace(1);
    state(&k, "wait").await;
    w.mode.send_replace(0);
    state(&k, "on").await;
}

/// Una connessione modificata non deve lasciare aperti tunnel verso il server di prima.
#[tokio::test]
async fn tunnel_di_una_connessione_modificata() {
    let (old, new) = (Sshd::start().await, Sshd::start().await);
    let k = Keeper::default();
    let spec = |id: &str, to: &Sshd| TunnelSpec { id: id.into(), kind: "local".into(), target_host: "127.0.0.1".into(), target_port: to.port, ..Default::default() };
    let dial = |s: &Sshd| dialer(s.session("user"), s.path("known"));
    let said = Arc::new(Mutex::new(vec![]));
    let log = said.clone();
    let changed: ChangedFn = Arc::new(move |e| log.lock().unwrap().extend(e));
    let port = k.start("s", "vecchio", spec("a", &old), dial(&old), changed.clone(), true).await.unwrap();
    state(&k, "on").await;
    // La strada è la stessa, o non si sa: non cambia nulla.
    k.settle(|_| Ok(Some("vecchio".into()))).await;
    k.settle(|_| Err("illeggibile".into())).await;
    assert_eq!((k.list()[0].state, k.port("s", "vecchio", "a"), k.port("s", "nuovo", "a")), ("on", Some(port), None));

    k.settle(|_| Ok(Some("nuovo".into()))).await;
    assert!(k.list()[0].state == "off" && k.list()[0].error == tunnel::MOVED);
    assert_eq!(said.lock().unwrap().len(), 1);
    closes(port).await;

    // Anche se nessuno ha avvisato del cambiamento, un tunnel nuovo passa dal server nuovo.
    k.start("s", "vecchio", spec("a", &old), dial(&old), quiet(), true).await.unwrap();
    state(&k, "on").await;
    k.start("s", "nuovo", spec("b", &new), dial(&new), changed, true).await.unwrap();
    state(&k, "on").await;
    assert_eq!(k.list().iter().map(|t| t.spec.id.clone()).collect::<Vec<_>>(), ["b"]);
    assert!(new.path("known").exists());

    // Eliminata: non resta nulla, e non c'è nulla da dire.
    k.settle(|_| Ok(None)).await;
    assert!(k.list().is_empty() && said.lock().unwrap().len() == 1);
}

/// Tutti gli indirizzi non loopback di questo computer devono rifiutare.
#[tokio::test]
async fn in_ascolto_solo_su_questo_computer() {
    let s = Sshd::start().await;
    let k = Keeper::default();
    let spec = TunnelSpec { id: "a".into(), kind: "dynamic".into(), ..Default::default() };
    let port = k.start("s", "", spec, dialer(s.session("user"), s.path("known")), quiet(), true).await.unwrap();
    // Nessun pacchetto parte: serve solo a sapere l'indirizzo di rete locale.
    let udp = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
    if udp.connect("192.0.2.1:9").is_ok() {
        let ip = udp.local_addr().unwrap().ip();
        assert!(!ip.is_loopback());
        let r = tokio::time::timeout(Duration::from_secs(2), TcpStream::connect((ip, port))).await;
        assert!(!matches!(r, Ok(Ok(_))), "raggiungibile da {ip}");
    }
    assert!(TcpStream::connect(("127.0.0.1", port)).await.is_ok());
}

#[tokio::test]
async fn porta_occupata() {
    let s = Sshd::start().await;
    let c = s.conn().await;
    // Anche quando l'altro programma ascolta su tutte le interfacce.
    for addr in ["127.0.0.1", "0.0.0.0"] {
        let l = TcpListener::bind((addr, 0)).await.unwrap();
        let port = l.local_addr().unwrap().port();
        let spec = TunnelSpec { id: "x".into(), kind: "dynamic".into(), listen_port: port, ..Default::default() };
        let e = tunnel::start(c.clone(), &spec).await.err().unwrap();
        // In queste prove l'altro programma è lo stesso processo.
        assert!(e.starts_with(&format!("La porta {port} è già usata da un altro tunnel di Shellhen.")), "{e}");
        // Si segue il consiglio, come farebbe la persona. Se intanto un altro programma ha
        // preso la porta il consiglio cambia: qui le prove insieme ne aprono di continuo.
        let mut said = e;
        let mut open = None;
        for _ in 0..10 {
            let free: u16 = said.split_once("Puoi usare la ").and_then(|s| s.1.split_once(',')).unwrap().0.parse().unwrap();
            // La prima libera dopo, salvo in cima all'elenco delle porte.
            assert!(free != port && (port > 65_000 || (port..port + 200).contains(&free)), "{port}: {said}");
            match tunnel::start(c.clone(), &TunnelSpec { listen_port: free, ..spec.clone() }).await {
                Ok(t) => open = Some(t.port == free),
                Err(e) => said = e,
            }
            if open.is_some() {
                break;
            }
        }
        assert_eq!(open, Some(true), "{said}");
    }
}

/// Da lanciare da sola: ferma l'intero processo per 17 secondi, come il sonno
/// del computer, mentre la linea muore senza avvisare.
/// `cargo test --test ssh dopo_il_sonno -- --ignored`
#[tokio::test]
#[ignore]
async fn dopo_il_sonno() {
    let s = Sshd::start().await;
    let w = wire(s.port).await;
    let target = echo_server().await;
    let net = Arc::<Net>::default();
    let k = Keeper::new(net.clone());
    tokio::spawn(async move { net.run(|| {}).await });
    let spec = TunnelSpec { id: "a".into(), kind: "local".into(), target_host: "127.0.0.1".into(), target_port: target, ..Default::default() };
    let session = Session { port: w.port, ..s.session("user") };
    let port = k.start("s", "", spec, dialer(session, s.path("known")), quiet(), true).await.unwrap();
    echoes(TcpStream::connect(("127.0.0.1", port)).await.unwrap()).await;
    w.mode.send_replace(2);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let me = std::process::id();
    let mut alarm = Command::new("sh").args(["-c", &format!("kill -STOP {me}; sleep 17; kill -CONT {me}")]).spawn().unwrap();
    tokio::time::sleep(Duration::from_millis(500)).await;
    alarm.wait().unwrap();
    w.mode.send_replace(0);
    let awake = std::time::Instant::now();
    echoes(TcpStream::connect(("127.0.0.1", port)).await.unwrap()).await;
    assert!(awake.elapsed() < Duration::from_secs(15), "{:?}", awake.elapsed());
}

/// Data e permessi restano nei due versi, per file, cartelle e sincronizzazione.
#[tokio::test(flavor = "multi_thread")]
async fn date_e_permessi() {
    use shellhen_lib::queue::{Answer, Control, Exists, Transfer};
    use shellhen_lib::sync;
    use std::os::unix::fs::MetadataExt;
    const OLD: u64 = 1_000_000_000;
    let s = Sshd::start().await;
    let c = s.conn().await;
    let (go, quiet) = (AtomicBool::new(false), |_| {});
    let age = |p: &Path| std::fs::File::open(p).unwrap().set_modified(std::time::UNIX_EPOCH + Duration::from_secs(OLD)).unwrap();
    let see = |p: PathBuf| {
        let m = std::fs::metadata(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()));
        (m.mode() & 0o7777, m.mtime() as u64)
    };
    let src = s.path("dati");
    std::fs::create_dir_all(src.join("sotto/chiusa")).unwrap();
    let files = [("deploy.sh", 0o755), ("segreto", 0o600), ("sotto/fermo", 0o444), ("sotto/suid", 0o4755), ("sotto/chiusa/x", 0o640)];
    for (n, mode) in files {
        std::fs::write(src.join(n), "#!/bin/sh\necho ciao\n").unwrap();
        chmod(&src.join(n), mode);
        age(&src.join(n));
    }
    let dirs = [("sotto/chiusa", 0o555), ("sotto", 0o750), ("", 0o700)];
    for (n, mode) in dirs {
        age(&src.join(n));
        chmod(&src.join(n), mode);
    }
    let check = |root: &Path, folders: bool| {
        for (n, mode) in files {
            assert_eq!(see(root.join(n)), (mode & 0o777, OLD), "{n} in {}", root.display());
        }
        for (n, mode) in dirs.iter().filter(|d| folders && !d.0.is_empty()) {
            assert_eq!(see(root.join(n)), (*mode, OLD), "{n} in {}", root.display());
        }
    };
    let (there, back) = (s.path("la"), s.path("indietro"));
    std::fs::create_dir(&there).unwrap();
    std::fs::create_dir(&back).unwrap();
    let text = |p: &Path| p.display().to_string();
    files::upload(&c, &[src.clone(), src.join("deploy.sh")], &text(&there), &Default::default(), &go, &quiet).await.unwrap();
    check(&there.join("dati"), true);
    assert_eq!((see(there.join("deploy.sh")), see(there.join("dati"))), ((0o755, OLD), (0o700, OLD)));
    assert_eq!(Command::new(there.join("deploy.sh")).output().unwrap().stdout, b"ciao\n");
    files::download(&c, &[text(&there.join("dati")), text(&there.join("deploy.sh"))], &back, &go, &quiet).await.unwrap();
    check(&back.join("dati"), true);
    assert_eq!((see(back.join("deploy.sh")), see(back.join("dati"))), ((0o755, OLD), (0o700, OLD)));

    // La sincronizzazione fa lo stesso, nei due versi.
    let picks = files.map(|f| sync::Pick { path: f.0.into(), new: true, was: None });
    for (up, to) in [(true, s.path("sync-su")), (false, s.path("sync-giù"))] {
        std::fs::create_dir(&to).unwrap();
        let (l, r) = if up { (&src, &to) } else { (&to, &src) };
        sync::run(&c, &text(l), &text(r), up, &picks, &[], &go, &quiet).await.unwrap();
        check(&to, true);
    }

    // Chi viene sostituito tiene i permessi che ha, e prende la data.
    let to = there.join("deploy.sh");
    chmod(&to, 0o700);
    std::fs::write(&to, "vecchio").unwrap();
    files::upload(&c, &[src.join("deploy.sh")], &text(&there), &Default::default(), &go, &quiet).await.unwrap();
    assert_eq!(see(to), (0o700, OLD));

    // Spento: valgono i permessi e la data di un file nuovo.
    std::fs::create_dir(s.path("spento")).unwrap();
    let mut t = Transfer::upload(vec![src.join("deploy.sh")], text(&s.path("spento")), false, Some(Exists::Replace));
    t.run(&c, &go, &Control::default(), &quiet, &Answer::default()).await.unwrap();
    let mut t = Transfer::download(vec![text(&src.join("segreto"))], s.path("spento"), false);
    t.run(&c, &go, &Control::default(), &quiet, &Answer::default()).await.unwrap();
    std::fs::write(s.path("normale"), "").unwrap();
    for n in ["deploy.sh", "segreto"] {
        let (mode, t) = see(s.path("spento").join(n));
        assert_eq!(mode, see(s.path("normale")).0);
        assert!(t > OLD);
    }
    for d in ["dati", "la/dati", "indietro/dati", "sync-su", "sync-giù"] {
        chmod(&s.path(d).join("sotto/chiusa"), 0o755);
    }
}

/// La linea cade a metà di un file grande: con un vero server si riprende, non si ricomincia.
#[tokio::test(flavor = "multi_thread")]
async fn ripresa_con_un_vero_server() {
    use shellhen_lib::queue::{Answer, Control, Transfer};
    let s = Sshd::start().await;
    std::fs::create_dir(s.path("la")).unwrap();
    std::fs::create_dir(s.path("qui")).unwrap();
    let data: Vec<u8> = (0..40_000_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
    std::fs::write(s.path("grande"), &data).unwrap();
    for up in [true, false] {
        let to = s.path(if up { "la" } else { "qui" });
        let mut t = if up { Transfer::upload(vec![s.path("grande")], to.display().to_string(), true, None) } else { Transfer::download(vec![s.path("grande").display().to_string()], to.clone(), true) };
        let (go, ctl, none) = (AtomicBool::new(false), Control::default(), Answer::default());
        // Un disco veloce finirebbe prima che la linea cada.
        ctl.speed.set(30_000_000);
        let c = s.conn().await;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let tell = move |p: files::Progress| {
            let _ = tx.send(p.done);
        };
        let (r, _) = tokio::join!(t.run(&c, &go, &ctl, &tell, &none), async {
            while rx.recv().await.is_some_and(|n| n < 15_000_000) {}
            c.disconnect().await;
        });
        let r = r.unwrap();
        assert!(r.lost, "caricando: {up} {r:?}");
        assert!(!to.join("grande").exists(), "a metà con il nome vero");
        ctl.speed.set(0);
        let first = Mutex::new(None);
        let r = t.run(&*s.conn().await, &go, &ctl, &|p: files::Progress| { first.lock().unwrap().get_or_insert(p.done); }, &none).await.unwrap();
        assert_eq!((r.copied, r.done), (1, data.len() as u64));
        assert!(first.lock().unwrap().unwrap() > 5_000_000, "ricominciato da capo: {first:?}");
        assert!(std::fs::read(to.join("grande")).unwrap() == data);
        assert_eq!(std::fs::read_dir(&to).unwrap().count(), 1, "avanzi");
    }
}

/// La misura con un vero OpenSSH e 40 ms di distanza:
/// `cargo test --test ssh velocita -- --ignored --nocapture`
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn velocita_con_un_vero_server() {
    let s = Sshd::start().await;
    let port = finto::far(s.port, Duration::from_millis(40)).await;
    let (e, _) = env(&s.path("known"), vec![Some("")]);
    let c = connect(vec![hop(Session { port, ..s.session("user") })], e).await.unwrap();
    let (tanti, grande) = (s.path("tanti"), s.path("grande"));
    std::fs::create_dir(&tanti).unwrap();
    for i in 0..200 {
        std::fs::write(tanti.join(i.to_string()), [b'x'; 1024]).unwrap();
        std::fs::create_dir_all(s.path("link")).unwrap();
        std::os::unix::fs::symlink(&tanti, s.path("link").join(i.to_string())).unwrap();
    }
    std::fs::write(&grande, vec![b'x'; 60_000_000]).unwrap();
    let (go, quiet) = (AtomicBool::new(false), |_| {});
    files::list(&c, "/").await.unwrap();
    for (what, src) in [("200 file da 1 KB", tanti), ("60 MB", grande)] {
        let (la, qui) = (s.path("la"), s.path("qui"));
        std::fs::create_dir_all(&la).unwrap();
        std::fs::create_dir_all(&qui).unwrap();
        let t = std::time::Instant::now();
        files::upload(&c, &[src.clone()], &la.display().to_string(), &Default::default(), &go, &quiet).await.unwrap();
        println!("{what}, caricare: {:.2} s", t.elapsed().as_secs_f32());
        let t = std::time::Instant::now();
        files::download(&c, &[src.display().to_string()], &qui, &go, &quiet).await.unwrap();
        println!("{what}, scaricare: {:.2} s", t.elapsed().as_secs_f32());
    }
    let t = std::time::Instant::now();
    assert_eq!(files::list(&c, &s.path("link").display().to_string()).await.unwrap().entries.iter().filter(|e| e.is_dir).count(), 200);
    println!("200 link: {:.2} s", t.elapsed().as_secs_f32());
}

/// Tutto ciò che la persona scrive o riceve durante un accesso raccontato passo
/// per passo non deve mai finire nel registro dell'app.
#[tokio::test]
async fn registro_senza_segreti() {
    use shellhen_lib::diary;
    let dir = tempfile::tempdir().unwrap();
    diary::open(dir.path());
    let port = fake_server(true, dir.path()).await;
    let session = Session { host: "localhost".into(), port, user: "utente-riservato".into(), auth: "password".into(), ..Default::default() };
    let steps = Arc::new(Mutex::new(vec![]));
    let traced = |answers| {
        let (mut e, _) = env(&dir.path().join("known"), answers);
        let s = steps.clone();
        e.mode.trace = Some(Arc::new(move |x| s.lock().unwrap().push(x)));
        e
    };
    let first = traced(vec![Some(""), Some("password-errata"), Some("giusta"), Some("123456")]);
    connect(vec![hop(session)], first).await.unwrap().disconnect().await;

    // Una chiave con passphrase, comandi e risposte di un vero server.
    let s = Sshd::start().await;
    let c = connect(vec![hop(s.session("locked"))], traced(vec![Some(""), Some("segreta")])).await.unwrap();
    assert_eq!(c.exec("echo risposta-riservata").await.unwrap(), "risposta-riservata\n");
    c.disconnect().await;
    diary::add("Accesso negato per anna@db.example.it, 10.0.0.7");

    // A schermo i valori ci sono.
    let seen = steps.lock().unwrap().iter().map(|x| format!("{} {:?}", x.text, x.values)).collect::<Vec<_>>().join("\n");
    for w in ["utente-riservato", "localhost", "SHA256:", "Provo con la password", "Non accettata dal server", "Giusta, ma il server chiede altro", "Il server fa le sue domande", "Accesso riuscito"] {
        assert!(seen.contains(w), "manca {w}:\n{seen}");
    }
    let log = diary::last(1000).join("\n");
    assert!(log.contains("Provo con la password") && log.contains("Canale cifrato aperto: accedo come {0}"), "{log}");
    let user = std::env::var("USER").unwrap();
    for secret in ["password-errata", "giusta", "123456", "segreta", "utente-riservato", "localhost", "127.0.0.1", "SHA256", "riservata", "echo", "anna", "10.0.0.7", &port.to_string(), &s.port.to_string(), s.dir.path().to_str().unwrap(), &format!(" {user}")] {
        assert!(!log.contains(secret), "{secret} nel registro:\n{log}");
        assert!(!seen.contains("password-errata") && !seen.contains("123456"));
    }
}

/// Il processo delle prove muore di colpo, come quando lo si interrompe: non resta acceso nulla.
#[test]
fn le_prove_non_lasciano_processi() {
    use std::os::unix::process::ExitStatusExt;
    let tmp = tempfile::tempdir().unwrap();
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "prova_che_muore", "--include-ignored"])
        .env("SHELLHEN_PROVA_MUORE", tmp.path())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap();
    assert_eq!(out.signal(), Some(9));
    let ids = std::fs::read_to_string(tmp.path().join("accesi")).unwrap();
    assert!(!ids.is_empty());
    let left = || ids.split(' ').filter(|p| Command::new("kill").args(["-0", p]).stderr(Stdio::null()).status().unwrap().success()).count();
    for _ in 0..200 {
        if left() == 0 {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("restano {} processi di {ids}", left());
}

/// La esegue [`le_prove_non_lasciano_processi`].
#[tokio::test]
#[ignore]
async fn prova_che_muore() {
    let Some(at) = std::env::var_os("SHELLHEN_PROVA_MUORE") else { return };
    let plain = Sshd::start().await;
    let mut ids = vec![plain.server.child.id().to_string()];
    let tmux = with_tmux().await;
    if let Some((s, _, dir)) = &tmux {
        let c = s.conn().await;
        let (buf, out) = sink();
        let (t, _) = c.shell_kept("sprova-5", 80, 24, out).await.unwrap();
        t.tx.send(TermCmd::Data(b"echo vivo-$((1+1))\n".to_vec())).ok().unwrap();
        wait_for(&buf, "vivo-2").await;
        ids.push(s.server.child.id().to_string());
        // Con screen al posto di tmux il nome del socket comincia con il numero del processo.
        let names = std::fs::read_dir(dir.join("s")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap());
        ids.extend(names.filter_map(|n| n.split('.').next()?.parse::<u32>().ok()).map(|n| n.to_string()));
    }
    std::fs::write(Path::new(&at).join("accesi"), ids.join(" ")).unwrap();
    let _ = Command::new("kill").args(["-KILL", &std::process::id().to_string()]).status();
}

/// Il file comune su un server: due computer che scrivono insieme non si coprono.
#[tokio::test]
async fn file_comune_su_un_server() {
    use shellhen_lib::{devices, put};
    let s = Sshd::start().await;
    let (a, b) = (s.conn().await, s.conn().await);
    let path = s.path("shellhen.age").display().to_string();
    assert_eq!(files::read_bytes(&a, &path, 1000).await.unwrap(), None);
    let one = devices::lock(b"uno", "quattro parole a caso").unwrap();
    assert!(files::write_bytes(&a, &path, &one, "").await.unwrap());
    // L'altro aveva letto prima: credeva che il file non ci fosse.
    assert!(!files::write_bytes(&b, &path, b"due", "").await.unwrap());
    let there = files::read_bytes(&b, &path, 1000).await.unwrap().unwrap();
    assert_eq!(devices::unlock(&there, "quattro parole a caso").unwrap(), b"uno");
    assert!(files::write_bytes(&b, &path, b"due", &put::mark(&there)).await.unwrap());
    assert!(!files::write_bytes(&a, &path, b"tre", &put::mark(&there)).await.unwrap());
    assert_eq!(std::fs::read(&path).unwrap(), b"due");
    assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&path).unwrap().permissions()) & 0o777, 0o600);
    assert!(files::read_bytes(&a, &path, 2).await.is_err());
    // Una cartella che manca è un errore, non un file da creare.
    assert!(files::write_bytes(&a, &s.path("manca/x").display().to_string(), b"x", "").await.is_err());
}
