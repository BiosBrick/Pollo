//! Prove delle strade verso un server (proxy, programmi), dell'agent SSH e dei
//! metodi vecchi, contro veri `sshd` e `ssh-agent` avviati qui su loopback.
#![cfg(unix)]

mod vero;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use shellhen_lib::proxy::Proxy;
use shellhen_lib::ssh::{connect, Answer, Ask, Conn, Env, Hop, Mode, Res};
use shellhen_lib::store::Session;
use shellhen_lib::tunnel::{self, TunnelSpec};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

struct Server {
    _server: vero::Kept,
    dir: tempfile::TempDir,
    port: u16,
}

fn keygen(path: &Path, extra: &[&str]) {
    let ok = Command::new("ssh-keygen").args(["-q", "-N", ""]).args(extra).arg("-f").arg(path).status().unwrap();
    assert!(ok.success());
}

impl Server {
    /// `host`: argomenti per creare la chiave del server; `extra`: righe di configurazione.
    async fn start(host: &[&str], extra: &str) -> Server {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        keygen(&d.join("host"), host);
        keygen(&d.join("user"), &["-t", "ed25519"]);
        std::fs::copy(d.join("user.pub"), d.join("authorized")).unwrap();
        let text = format!(
            "ListenAddress 127.0.0.1\nHostKey {0}/host\nAuthorizedKeysFile {0}/authorized\nPidFile none\nStrictModes no\n\
             UsePAM no\nPasswordAuthentication no\nKbdInteractiveAuthentication no\nSubsystem sftp internal-sftp -d {0}\n{extra}\nSetEnv ZDOTDIR={0} HISTFILE=/dev/null\n",
            d.display()
        );
        std::fs::write(d.join("config"), text).unwrap();
        let (server, port) = vero::sshd(&d.join("config")).await;
        Server { _server: server, dir, port }
    }

    fn path(&self, n: &str) -> PathBuf {
        self.dir.path().join(n)
    }

    fn session(&self) -> Session {
        Session {
            id: "t".into(),
            host: "127.0.0.1".into(),
            port: self.port,
            user: std::env::var("USER").unwrap(),
            auth: "key".into(),
            key_path: self.path("user").display().to_string(),
            ..Default::default()
        }
    }

    /// Si connette annotando quando un dispositivo chiede di essere toccato.
    async fn touching(&self, session: Session) -> (Res<Arc<Conn>>, Vec<(String, bool)>) {
        let log = Arc::new(Mutex::new(vec![]));
        let l = log.clone();
        let ask = Arc::new(|a: Ask| {
            assert_eq!(a.kind, "hostkey", "domanda inattesa: {a:?}");
            Box::pin(async { Some(Answer::default()) }) as _
        });
        let mode = Mode { touch: Some(Arc::new(move |who, on| l.lock().unwrap().push((who.to_string(), on)))), ..Default::default() };
        let env = Env { ask, known_hosts: self.path("known"), use_agent: false, notice: Arc::new(|_| {}), mode };
        let r = connect(vec![Hop { session, secret: None }], env).await;
        let seen = std::mem::take(&mut *log.lock().unwrap());
        (r, seen)
    }

    /// Si connette rispondendo `answers`; restituisce anche le domande diverse da quella sulla chiave.
    async fn go(&self, session: Session, answers: &[Option<&str>]) -> (Res<Arc<Conn>>, Vec<Ask>) {
        let log = Arc::new(Mutex::new(vec![]));
        let left = Mutex::new(answers.iter().rev().map(|a| a.map(String::from)).collect::<Vec<_>>());
        let l = log.clone();
        let ask = Arc::new(move |a: Ask| {
            let reply = if a.kind == "hostkey" {
                Some(String::new())
            } else {
                l.lock().unwrap().push(a);
                left.lock().unwrap().pop().expect("domanda inattesa")
            };
            Box::pin(async move { reply.map(|v| Answer { values: vec![v], remember: true }) }) as _
        });
        let mode = Mode { trusted: self.path("trusted.json"), ..Default::default() };
        let env = Env { ask, known_hosts: self.path("known"), use_agent: false, notice: Arc::new(|_| {}), mode };
        let r = connect(vec![Hop { session, secret: None }], env).await;
        let asks = std::mem::take(&mut *log.lock().unwrap());
        (r, asks)
    }
}

const NEW: &[&str] = &["-t", "ed25519"];

fn failed(r: Res<Arc<Conn>>) -> String {
    r.err().expect("doveva fallire")
}

#[tokio::test]
async fn dispositivi_vecchi_solo_con_la_compatibilita() {
    // Uno switch di quindici anni fa: SHA-1, CBC e chiave RSA corta.
    let sets = [
        "KexAlgorithms diffie-hellman-group1-sha1\nCiphers 3des-cbc\nMACs hmac-sha1",
        "KexAlgorithms diffie-hellman-group14-sha1\nCiphers aes128-cbc\nMACs hmac-sha1",
        "KexAlgorithms diffie-hellman-group-exchange-sha1\nCiphers aes256-cbc\nMACs hmac-sha1-etm@openssh.com",
    ];
    // Fino a OpenSSH 9.0 questa opzione non c'è, e il minimo è già 1024.
    let said = Command::new("/usr/sbin/sshd").args(["-t", "-f", "/dev/null", "-o", "RequiredRSASize=1024"]).output().unwrap().stderr;
    let size = if String::from_utf8_lossy(&said).contains("Bad configuration option") { "" } else { "RequiredRSASize 1024" };
    for set in sets {
        let s = Server::start(&["-t", "rsa", "-b", "1024"], &format!("{set}\nHostKeyAlgorithms ssh-rsa\n{size}")).await;
        let e = failed(s.go(s.session(), &[]).await.0);
        assert!(e.contains("No common"), "{e}");
        let c = s.go(Session { legacy: true, ..s.session() }, &[]).await.0.unwrap_or_else(|e| panic!("{set}: {e}"));
        assert_eq!(c.exec("echo ciao").await.unwrap(), "ciao\n");
        let i = &c.info()[0];
        assert!(i.legacy && !i.quantum && i.server.starts_with("SSH-2.0-OpenSSH"), "{i:?}");
        assert_eq!((i.host_key.as_str(), i.weak.len()), ("ssh-rsa", 4), "{i:?}");
    }
}

#[tokio::test]
async fn la_compatibilita_non_peggiora_un_server_nuovo() {
    let s = Server::start(NEW, "").await;
    let plain = s.go(s.session(), &[]).await.0.unwrap().info().remove(0);
    let old = s.go(Session { legacy: true, ..s.session() }, &[]).await.0.unwrap().info().remove(0);
    assert_eq!((&plain.kex, &plain.cipher, &plain.host_key), (&old.kex, &old.cipher, &old.host_key));
    assert!(plain.weak.is_empty() && old.weak.is_empty() && !plain.legacy && old.legacy);
    assert_eq!(plain.quantum, plain.kex.contains("mlkem") || plain.kex.contains("sntrup"));
    assert!(plain.fingerprint.starts_with("SHA256:"));
    assert_eq!((plain.access.kind, plain.access.name), ("key", s.path("user").display().to_string()));
}

#[tokio::test]
async fn una_chiave_sola_tra_dieci() {
    let s = Server::start(NEW, "MaxAuthTries 1").await;
    let sock = s.path("agent");
    let _agent = vero::Kept::start("ssh-agent", &["-D", "-a", sock.to_str().unwrap()], Stdio::null());
    while !sock.exists() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let add = |k: &str| {
        let ok = Command::new("ssh-add").arg("-q").arg(s.path(k)).env("SSH_AUTH_SOCK", &sock).status().unwrap();
        assert!(ok.success());
    };
    for i in 0..9 {
        keygen(&s.path(&format!("k{i}")), &["-t", "ed25519", "-C", &format!("chiave {i}")]);
        add(&format!("k{i}"));
    }
    std::fs::rename(s.path("user"), s.path("vera")).unwrap();
    add("vera");
    let agent = sock.display().to_string();
    let found = shellhen_lib::agent::describe("prova".into(), agent.clone()).await.unwrap();
    assert_eq!((found.keys.len(), found.keys[3].name.as_str()), (10, "chiave 3"));
    let last = &found.keys[9].fingerprint;

    // Offrendole tutte il server chiude alla prima sbagliata.
    let any = Session { auth: "agent".into(), agent: agent.clone(), ..s.session() };
    assert!(failed(s.go(any.clone(), &[]).await.0).contains("troppe chiavi"));
    let c = s.go(Session { agent_key: last.clone(), ..any.clone() }, &[]).await.0.unwrap();
    let access = &c.info()[0].access;
    assert_eq!((access.kind, &access.fingerprint), ("agent", last));
    // Come in ssh_config: il file .pub dice quale chiave dell'agent usare.
    let public = Session { key_path: s.path("user.pub").display().to_string(), agent: agent.clone(), ..s.session() };
    s.go(public, &[]).await.0.unwrap();
    let gone = Session { agent_key: "SHA256:altra".into(), ..any.clone() };
    assert!(failed(s.go(gone, &[]).await.0).contains("La chiave scelta non è nell'agent"));
    let none = Session { agent: s.path("manca").display().to_string(), ..any };
    assert!(failed(s.go(none, &[]).await.0).contains("Nessuna chiave dall'agent"));
}

fn text(b: &[u8]) -> Vec<u8> {
    [&(b.len() as u32).to_be_bytes()[..], b].concat()
}

/// Un dispositivo di sicurezza finto: firma come quelli veri (application, presenza, contatore), con una
/// chiave in memoria. Il vero `sshd` controlla la firma senza sapere la differenza.
struct Device {
    key: russh::keys::PrivateKey,
    public: russh::keys::PublicKey,
}

impl Device {
    fn new(kind: russh::keys::Algorithm) -> Device {
        use russh::keys::ssh_key::public::{EcdsaPublicKey, KeyData, SkEcdsaSha2NistP256, SkEd25519};
        let key = russh::keys::PrivateKey::random(&mut rand::rng(), kind).unwrap();
        let data = match key.public_key().key_data() {
            KeyData::Ed25519(k) => KeyData::SkEd25519(SkEd25519::new(*k, "ssh:")),
            KeyData::Ecdsa(EcdsaPublicKey::NistP256(k)) => KeyData::SkEcdsaSha2NistP256(SkEcdsaSha2NistP256::new(*k, "ssh:")),
            _ => unreachable!(),
        };
        Device { key, public: russh::keys::PublicKey::new(data, "dispositivo finto") }
    }

    fn sign(&self, data: &[u8]) -> Vec<u8> {
        use russh::keys::signature::Signer;
        use sha2::{Digest, Sha256};
        let tail = [1, 0, 0, 0, 7]; // toccato, settima firma
        let whole = [&Sha256::digest(b"ssh:")[..], &tail, &Sha256::digest(data)[..]].concat();
        let sig = self.key.try_sign(&whole).unwrap();
        [text(self.public.algorithm().as_str().as_bytes()), text(sig.as_bytes()), tail.to_vec()].concat()
    }

    /// Il file che `ssh-keygen` lascia sul computer: indica il dispositivo, non contiene il segreto.
    fn stub(&self) -> String {
        use russh::keys::ssh_key::{private::{KeypairData, SkEcdsaSha2NistP256, SkEd25519}, public::KeyData, LineEnding};
        let data = match self.public.key_data() {
            KeyData::SkEd25519(k) => KeypairData::SkEd25519(SkEd25519::new(k.clone(), 1, vec![7; 64]).unwrap()),
            KeyData::SkEcdsaSha2NistP256(k) => KeypairData::SkEcdsaSha2NistP256(SkEcdsaSha2NistP256::new(k.clone(), 1, vec![7; 64]).unwrap()),
            _ => unreachable!(),
        };
        russh::keys::PrivateKey::new(data, "dispositivo finto").unwrap().to_openssh(LineEnding::LF).unwrap().to_string()
    }
}

/// Un agent che ha i dispositivi dati; finché `there` è falso sono scollegati.
fn device_agent(sock: &Path, devices: Arc<Vec<Device>>, there: Arc<std::sync::atomic::AtomicBool>) {
    let l = tokio::net::UnixListener::bind(sock).unwrap();
    tokio::spawn(async move {
        while let Ok((mut c, _)) = l.accept().await {
            let (devices, there) = (devices.clone(), there.clone());
            tokio::spawn(async move {
                while let Ok(n) = c.read_u32().await {
                    let mut m = vec![0; n as usize];
                    c.read_exact(&mut m).await.unwrap();
                    let part = |at: usize| { let n = u32::from_be_bytes(m[at..at + 4].try_into().unwrap()) as usize; &m[at + 4..at + 4 + n] };
                    let reply = if m[0] == 11 {
                        let keys = devices.iter().flat_map(|d| [text(&d.public.to_bytes().unwrap()), text(b"dispositivo finto")].concat());
                        [&[12][..], &(devices.len() as u32).to_be_bytes()].concat().into_iter().chain(keys).collect()
                    } else {
                        // Il tempo di allungare la mano.
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        let blob = part(1);
                        let d = devices.iter().find(|d| d.public.to_bytes().unwrap() == blob).unwrap();
                        if there.load(std::sync::atomic::Ordering::SeqCst) { [vec![14], text(&d.sign(part(5 + blob.len())))].concat() } else { vec![5] }
                    };
                    c.write_all(&text(&reply)).await.unwrap();
                }
            });
        }
    });
}

#[tokio::test]
async fn chiavi_nei_dispositivi_di_sicurezza() {
    use russh::keys::{Algorithm, EcdsaCurve};
    use std::sync::atomic::{AtomicBool, Ordering};
    for kind in [Algorithm::Ed25519, Algorithm::Ecdsa { curve: EcdsaCurve::NistP256 }] {
        let s = Server::start(NEW, "").await;
        // Un secondo dispositivo, che il server non conosce: per lui non si deve chiedere niente.
        let devices = Arc::new(vec![Device::new(Algorithm::Ed25519), Device::new(kind)]);
        let mine = &devices[1];
        let there = Arc::new(AtomicBool::new(true));
        let sock = s.path("agent");
        device_agent(&sock, devices.clone(), there.clone());
        let line = mine.public.to_openssh().unwrap();
        std::fs::write(s.path("authorized"), format!("{line}\n")).unwrap();
        std::fs::write(s.path("id_sk"), mine.stub()).unwrap();
        std::fs::write(s.path("id_sk.pub"), format!("{line}\n")).unwrap();
        let agent = sock.display().to_string();
        let who = format!("{}@127.0.0.1", s.session().user);
        let once = vec![(who.clone(), true), (who, false)];

        // Dall'agent, e dal file che indica il dispositivo: privato o pubblico è lo stesso.
        let any = Session { auth: "agent".into(), agent: agent.clone(), ..s.session() };
        let file = |n: &str| Session { key_path: s.path(n).display().to_string(), agent: agent.clone(), ..s.session() };
        for session in [any.clone(), file("id_sk"), file("id_sk.pub")] {
            let (c, touches) = s.touching(session).await;
            let c = c.unwrap();
            assert_eq!((c.exec("echo ciao").await.unwrap().as_str(), &touches), ("ciao\n", &once));
            assert_eq!(c.info()[0].access.kind, "agent");
            c.disconnect().await;
        }

        // Scollegato: si capisce che cosa fare, e l'avviso di toccarlo se ne va.
        there.store(false, Ordering::SeqCst);
        for session in [any, file("id_sk")] {
            let (r, touches) = s.touching(session).await;
            assert!(failed(r).contains("Il dispositivo di sicurezza non ha firmato"));
            assert_eq!(touches, once);
        }
        // Un agent che non la conosce: il file da solo non basta.
        let (r, touches) = s.touching(Session { agent: s.path("manca").display().to_string(), ..file("id_sk") }).await;
        assert!(failed(r).contains("aggiungila con ssh-add") && touches.is_empty());
    }
}

#[tokio::test]
async fn certificato_della_chiave() {
    let s = Server::start(NEW, "").await;
    keygen(&s.path("ca"), NEW);
    keygen(&s.path("nuova"), NEW);
    let me = std::env::var("USER").unwrap();
    std::fs::write(s.path("authorized"), format!("cert-authority {}", std::fs::read_to_string(s.path("ca.pub")).unwrap())).unwrap();
    let ok = Command::new("ssh-keygen").args(["-q", "-I", "prova", "-n", &me, "-s"]).arg(s.path("ca")).arg(s.path("nuova.pub")).status().unwrap();
    assert!(ok.success());
    let session = Session { key_path: s.path("nuova").display().to_string(), ..s.session() };
    // Accanto alla chiave si trova da solo, altrove va indicato.
    assert!(s.go(session.clone(), &[]).await.0.unwrap().info()[0].access.certificate.as_ref().is_some_and(|c| c.id == "prova"));
    std::fs::rename(s.path("nuova-cert.pub"), s.path("c.pub")).unwrap();
    s.go(Session { certificate: s.path("c.pub").display().to_string(), ..session.clone() }, &[]).await.0.unwrap();
    assert!(failed(s.go(Session { certificate: "/manca".into(), ..session.clone() }, &[]).await.0).contains("Certificato /manca non leggibile"));
    assert!(s.go(session, &[]).await.0.is_err());
}

/// Un proxy SOCKS5 e HTTP insieme, con password facoltativa. Il nome "server"
/// esiste solo per lui: se si arriva, il nome non è stato risolto da questa parte.
async fn proxy(password: Option<&'static str>) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut c, _)) = l.accept().await {
            tokio::spawn(async move {
                let mut b = [0u8; 2];
                c.read_exact(&mut b).await?;
                let (host, to);
                let socks = b[0] == 5;
                if b[0] == 5 {
                    let mut m = vec![0; b[1] as usize];
                    c.read_exact(&mut m).await?;
                    if let Some(pw) = password {
                        if !m.contains(&2) {
                            return c.write_all(&[5, 255]).await;
                        }
                        c.write_all(&[5, 2]).await?;
                        c.read_exact(&mut b).await?;
                        let mut u = vec![0; b[1] as usize];
                        c.read_exact(&mut u).await?;
                        let mut p = vec![0; c.read_u8().await? as usize];
                        c.read_exact(&mut p).await?;
                        let ok = u == b"io" && p == pw.as_bytes();
                        c.write_all(&[1, !ok as u8]).await?;
                        if !ok {
                            return Ok(());
                        }
                    } else {
                        c.write_all(&[5, 0]).await?;
                    }
                    let mut h = [0; 4];
                    c.read_exact(&mut h).await?;
                    host = if h[3] == 1 {
                        let mut a = [0; 4];
                        c.read_exact(&mut a).await?;
                        std::net::Ipv4Addr::from(a).to_string()
                    } else {
                        let mut n = vec![0; c.read_u8().await? as usize];
                        c.read_exact(&mut n).await?;
                        String::from_utf8(n).unwrap()
                    };
                    to = c.read_u16().await?;
                } else {
                    let mut head = b.to_vec();
                    while !head.ends_with(b"\r\n\r\n") {
                        head.push(c.read_u8().await?);
                    }
                    let head = String::from_utf8(head).unwrap();
                    // "aW86Z2l1c3Rh" è "io:giusta".
                    if password.is_some() && !head.contains("Proxy-Authorization: Basic aW86Z2l1c3Rh\r\n") {
                        return c.write_all(b"HTTP/1.1 407 No\r\nContent-Length: 0\r\n\r\n").await;
                    }
                    let (h, p) = head.split_whitespace().nth(1).unwrap().rsplit_once(':').unwrap();
                    (host, to) = (h.to_string(), p.parse().unwrap());
                }
                let up = TcpStream::connect((if host == "server" { "127.0.0.1" } else { &host }, to)).await;
                let ok = up.is_ok();
                match (socks, ok) {
                    (true, _) => c.write_all(&[5, if ok { 0 } else { 5 }, 0, 1, 0, 0, 0, 0, 0, 0]).await?,
                    (_, true) => c.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await?,
                    (_, false) => c.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n").await?,
                }
                if let Ok(mut up) = up {
                    let _ = tokio::io::copy_bidirectional(&mut c, &mut up).await;
                }
                Ok::<_, std::io::Error>(())
            });
        }
    });
    port
}

/// Comandi, file e tunnel: ciò che usano Flotta, cruscotto, File e Tunnel.
async fn everything(c: &Arc<Conn>, port: u16) {
    assert_eq!(c.exec("echo ciao").await.unwrap(), "ciao\n");
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let term = c.shell(80, 24, move |o| drop(tx.send(o))).await.unwrap();
    assert!(matches!(rx.recv().await, Some(shellhen_lib::term::TermOut::Data(_))));
    let _ = term.tx.send(shellhen_lib::term::TermCmd::Close);
    assert!(c.sftp().await.unwrap().canonicalize(".").await.unwrap().starts_with(b"/"));
    let spec = TunnelSpec { id: "t".into(), kind: "local".into(), target_host: "127.0.0.1".into(), target_port: port, ..Default::default() };
    let t = tunnel::start(c.clone(), &spec).await.unwrap();
    let mut tcp = TcpStream::connect(("127.0.0.1", t.port)).await.unwrap();
    let mut b = [0; 4];
    tcp.read_exact(&mut b).await.unwrap();
    assert_eq!(&b, b"SSH-");
}

#[tokio::test]
async fn attraverso_un_proxy() {
    let s = Server::start(NEW, "").await;
    let (open, locked) = (proxy(None).await, proxy(Some("giusta")).await);
    for kind in ["socks5", "http"] {
        let with = |port, user: &str| Session {
            host: "server".into(),
            proxy: Proxy { kind: kind.into(), host: "127.0.0.1".into(), port, user: user.into(), ..Default::default() },
            ..s.session()
        };
        let (c, asks) = s.go(with(open, ""), &[]).await;
        everything(&c.unwrap(), s.port).await;
        assert!(asks.is_empty());

        // La password si chiede quando serve, e si ricorda per il proxy e non per il server.
        let (c, asks) = s.go(with(locked, "io"), &[Some("sbagliata"), Some("giusta")]).await;
        assert_eq!(*c.unwrap().remember.lock().unwrap(), [(format!("proxy:io@127.0.0.1:{locked}"), "giusta".to_string())]);
        assert_eq!((asks.len(), asks[1].message.as_str()), (2, "Password non accettata, riprova."));
        assert!(failed(s.go(with(locked, ""), &[]).await.0).contains("Il proxy chiede un nome utente"));

        // Chi non ha risposto?
        // La porta è presa ma nessuno ascolta: un altro programma non può arrivare a rispondere.
        let held = tokio::net::TcpSocket::new_v4().unwrap();
        held.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let shut = held.local_addr().unwrap().port();
        assert!(failed(s.go(with(shut, ""), &[]).await.0).contains(&format!("Il proxy 127.0.0.1:{shut} non risponde")));
        let e = failed(s.go(Session { port: shut, ..with(open, "") }, &[]).await.0);
        assert!(e.contains("Il proxy risponde, ma non raggiunge il server"), "{e}");
        // Un server che non parla: qui un altro programma chiude subito.
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mute = l.local_addr().unwrap().port();
        tokio::spawn(async move { while let Ok((c, _)) = l.accept().await { drop(c) } });
        let e = failed(s.go(Session { port: mute, ..with(open, "") }, &[]).await.0);
        assert!(e.contains("Il proxy funziona, ma il server non risponde"), "{e}");
        // E un proxy che è tutt'altro: risponde un server SSH.
        let e = failed(s.go(with(s.port, ""), &[]).await.0);
        assert!(e.contains("Il proxy non parla"), "{e}");
    }
}

#[tokio::test]
async fn attraverso_un_programma() {
    let s = Server::start(NEW, "").await;
    let mark = s.path("eseguito");
    let with = |command: String| Session { proxy: Proxy { kind: "command".into(), command, ..Default::default() }, ..s.session() };
    let nc = format!("sh -c 'touch {}; exec nc %h %p'", mark.display());

    // Mai eseguito senza un sì, e la domanda mostra il comando vero.
    let (r, asks) = s.go(with(nc.clone()), &[None]).await;
    assert!(failed(r).contains("non approvato") && !mark.exists());
    assert_eq!((asks[0].kind, asks[0].message.contains(&format!("nc 127.0.0.1 {}", s.port))), ("command", true));
    let (c, asks) = s.go(with(nc.clone()), &[Some("")]).await;
    everything(&c.unwrap(), s.port).await;
    assert_eq!(asks.len(), 1);
    // Approvato una volta non si chiede più; cambiato, sì.
    assert!(s.go(with(nc.clone()), &[]).await.1.is_empty());
    let (r, asks) = s.go(with(format!("{nc} ")), &[]).await;
    assert!(r.is_ok() && asks.is_empty());
    let (r, asks) = s.go(with(nc.replace("nc", "nc -4")), &[None]).await;
    assert!(r.is_err() && asks.len() == 1);

    // Un elenco rovinato è un errore, non un elenco vuoto: il sì cancellerebbe gli altri.
    let (file, good) = (s.path("trusted.json"), std::fs::read(s.path("trusted.json")).unwrap());
    std::fs::write(&file, "[").unwrap();
    let (r, asks) = s.go(with(nc.replace("nc", "nc -4")), &[Some("")]).await;
    assert!(failed(r).contains("è danneggiato") && asks.is_empty() && std::fs::read(&file).unwrap() == b"[");
    std::fs::write(&file, good).unwrap();

    let broken = with("echo tessera scaduta >&2".into());
    let e = failed(s.go(broken, &[Some("")]).await.0);
    assert!(e.contains("Il comando del proxy non raggiunge il server: tessera scaduta"), "{e}");
    // Chiusa la connessione il programma non resta in giro.
    let pid = s.path("pid");
    let (c, _) = s.go(with(format!("sh -c 'echo $$ > {}; exec nc %h %p; sleep 60'", pid.display())), &[Some("")]).await;
    let id = std::fs::read_to_string(&pid).unwrap();
    let alive = || Command::new("kill").args(["-0", id.trim()]).stderr(Stdio::null()).status().unwrap().success();
    assert!(alive());
    drop(c);
    for _ in 0..60 {
        if !alive() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(!alive());
    let e = failed(s.go(Session { host: "x;touch y".into(), ..with(nc) }, &[]).await.0);
    assert!(e.contains("non si può usare questo valore"), "{e}");
}

/// Una domanda lasciata lì non ferma chi usa un comando già approvato.
#[tokio::test]
async fn una_domanda_non_ferma_gli_altri() {
    let s = Server::start(NEW, "").await;
    let with = |command: &str| Session { proxy: Proxy { kind: "command".into(), command: command.into(), ..Default::default() }, ..s.session() };
    s.go(with("nc %h %p"), &[Some("")]).await.0.unwrap();

    let (tx, mut asked) = tokio::sync::mpsc::unbounded_channel();
    let ask = Arc::new(move |a: Ask| {
        let _ = tx.send(a.kind);
        Box::pin(std::future::pending()) as _
    });
    let slots = Arc::new(tokio::sync::Semaphore::new(2));
    let start = |command: &str| {
        let slot = Arc::new(Mutex::new(Some(slots.clone().try_acquire_owned().unwrap())));
        let mode = Mode { trusted: s.path("trusted.json"), slot, ..Default::default() };
        let env = Env { ask: ask.clone(), known_hosts: s.path("known"), use_agent: false, notice: Arc::new(|_| {}), mode };
        tokio::spawn(connect(vec![Hop { session: with(command), secret: None }], env))
    };
    let first = start("nc -4 %h %p");
    assert_eq!(asked.recv().await, Some("command"));
    // Chi aspetta la risposta di un altro lascia il posto tra le riconnessioni.
    let second = start("nc -n %h %p");
    let free = tokio::time::timeout(Duration::from_secs(5), slots.acquire_many(2)).await;
    assert!(free.is_ok() && asked.try_recv().is_err());
    let r = tokio::time::timeout(Duration::from_secs(10), s.go(with("nc %h %p"), &[])).await;
    r.expect("ferma dietro la domanda di un altro").0.unwrap();
    first.abort();
    second.abort();
}

/// Ciò che si approva dev'essere ciò che si legge.
#[tokio::test]
async fn un_comando_con_parti_nascoste_non_parte() {
    let s = Server::start(NEW, "").await;
    for command in ["nc %h %p \u{202e}x", "nc %h %p\ntouch y", "nc %h\u{200b} %p", "nc %h %p\rx"] {
        let session = Session { proxy: Proxy { kind: "command".into(), command: command.into(), ..Default::default() }, ..s.session() };
        let (r, asks) = s.go(session, &[None]).await;
        assert!(asks.is_empty(), "{command:?}");
        assert!(failed(r).contains("caratteri non ammessi"), "{command:?}");
    }
}

/// Processo figlio della prova qui sotto, con un ambiente suo: da solo non fa nulla.
#[tokio::test]
async fn inoltro_figlio() {
    if std::env::var_os("SHELLHEN_PROVA_INOLTRO").is_none() {
        return;
    }
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let s = Server::start(NEW, "").await;
    let agent = |sock: PathBuf| async move {
        let a = vero::Kept::start("ssh-agent", &["-D", "-a", sock.to_str().unwrap()], Stdio::null());
        while !sock.exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        a
    };
    let _empty = agent(home.join("vuoto")).await;
    std::fs::create_dir(home.join(".1password")).unwrap();
    let full = home.join(".1password/agent.sock");
    let _full = agent(full.clone()).await;
    assert!(Command::new("ssh-add").arg("-q").arg(s.path("user")).env("SSH_AUTH_SOCK", &full).status().unwrap().success());

    let session = Session { auth: "agent".into(), key_path: String::new(), agent_forward: true, ..s.session() };
    let c = s.go(session, &[]).await.0.unwrap();
    let print = c.info()[0].access.fingerprint.clone();
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let term = c.shell(200, 24, move |o| drop(tx.send(o))).await.unwrap();
    term.tx.send(shellhen_lib::term::TermCmd::Data(b"ssh-add -l; exit\n".to_vec())).ok().unwrap();
    let mut said = String::new();
    while let Some(shellhen_lib::term::TermOut::Data(d)) = rx.recv().await {
        said += &String::from_utf8_lossy(&d);
    }
    assert!(said.contains(&print), "{said}");
}

/// Al server arriva lo stesso agent con cui si è entrati, non quello vuoto del sistema.
#[test]
fn si_inoltra_l_agent_usato_per_entrare() {
    // Il percorso di un socket deve essere corto.
    let home = tempfile::tempdir_in("/tmp").unwrap();
    let out = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "inoltro_figlio"])
        .env("SHELLHEN_PROVA_INOLTRO", "1")
        .env("HOME", home.path())
        .env("SSH_AUTH_SOCK", home.path().join("vuoto"))
        .env_remove("XDG_RUNTIME_DIR")
        .output()
        .unwrap();
    assert!(out.status.success(), "{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
}
