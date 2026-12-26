//! Certificati e known_hosts: sugli stessi file l'app e il comando `ssh` devono
//! decidere allo stesso modo. Tutto su loopback, con autorità create sul momento.
#![cfg(unix)]

mod vero;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use shellhen_lib::proxy::Proxy;
use shellhen_lib::ssh::{connect, Answer, Ask, Conn, Env, Hop, Mode, Res};
use shellhen_lib::store::Session;

const NAME: &str = "web.example.com";

fn keygen(args: &[&str]) {
    // Le date sono UTC: la "Z" in fondo le versioni vecchie non la capiscono.
    let out = Command::new("ssh-keygen").env("TZ", "UTC").arg("-q").args(args).output().unwrap();
    assert!(out.status.success(), "{args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn new_key(path: &Path, kind: &str) {
    keygen(&["-t", kind, "-N", "", "-f", path.to_str().unwrap()]);
}

/// Tipo e corpo di una chiave pubblica.
fn public(path: &Path) -> String {
    let text = std::fs::read_to_string(path.with_extension("pub")).unwrap();
    text.split_whitespace().take(2).collect::<Vec<_>>().join(" ")
}

struct Server {
    _server: vero::Kept,
    port: u16,
}

async fn serve(dir: &Path, name: &str, extra: &str) -> Server {
    let config = dir.join(format!("{name}.config"));
    let text = format!(
        "ListenAddress 127.0.0.1\nHostKey {0}/host\nAuthorizedKeysFile {0}/authorized\nPidFile none\nStrictModes no\n\
         UsePAM no\nPasswordAuthentication no\nKbdInteractiveAuthentication no\nMaxStartups 100\nPerSourcePenalties no\n{extra}\n",
        dir.display()
    );
    // Le versioni vecchie di OpenSSH non conoscono le penalità.
    let old = Command::new("/usr/sbin/sshd").args(["-t", "-o", "PerSourcePenalties=no", "-h"]).arg(dir.join("host")).args(["-f", "/dev/null"]).output();
    let text = if old.is_ok_and(|o| o.status.success()) { text } else { text.replace("PerSourcePenalties no\n", "") };
    std::fs::write(&config, text).unwrap();
    let (server, port) = vero::sshd(&config).await;
    Server { _server: server, port }
}

/// Il nome non esiste davvero: ci si arriva con un programma, come con ProxyCommand.
fn session(dir: &Path, server: &Server, host: &str, port: u16) -> Session {
    Session {
        id: "t".into(),
        host: host.into(),
        port,
        user: std::env::var("USER").unwrap(),
        auth: "key".into(),
        key_path: dir.join("user").display().to_string(),
        proxy: Proxy { kind: "command".into(), command: format!("nc 127.0.0.1 {}", server.port), ..Default::default() },
        ..Default::default()
    }
}

/// Nessuno conferma impronte: ciò che non si riconosce da solo non passa.
async fn app(dir: &Path, known: &Path, session: Session) -> Res<Arc<Conn>> {
    let asked = Arc::new(Mutex::new(vec![]));
    let log = asked.clone();
    let ask = Arc::new(move |a: Ask| {
        let yes = a.kind == "command";
        log.lock().unwrap().push(a.kind);
        Box::pin(async move { yes.then(Answer::default) }) as _
    });
    let mode = Mode { trusted: dir.join("trusted.json"), ..Default::default() };
    connect(vec![Hop { session, secret: None }], Env { ask, known_hosts: known.into(), use_agent: false, notice: Arc::new(|_| {}), mode }).await
}

async fn ssh(known: &Path, s: &Session) -> (bool, String) {
    let out = tokio::process::Command::new("ssh")
        .args(["-F", "none", "-o", "StrictHostKeyChecking=yes", "-o", "GlobalKnownHostsFile=/dev/null", "-o", "BatchMode=yes", "-o", "IdentitiesOnly=yes", "-o", "IdentityAgent=none"])
        .args(["-o", &format!("UserKnownHostsFile={}", known.display()), "-o", &format!("ProxyCommand={}", s.proxy.command), "-i", &s.key_path])
        .args(["-p", &s.port.to_string(), "-l", &s.user, &s.host, "true"])
        .stdin(Stdio::null())
        .output()
        .await
        .unwrap();
    (out.status.success(), String::from_utf8_lossy(&out.stderr).into_owned())
}

struct Lab {
    dir: tempfile::TempDir,
}

impl Lab {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let lab = Lab { dir };
        for k in ["host", "user", "ca", "ca2", "altra"] {
            new_key(&lab.at(k), "ed25519");
        }
        std::fs::copy(lab.at("user.pub"), lab.at("authorized")).unwrap();
        lab
    }

    fn at(&self, n: &str) -> PathBuf {
        self.dir.path().join(n)
    }

    /// Firma la chiave del server e la mette in `{name}-cert.pub`.
    fn sign(&self, name: &str, ca: &str, args: &[&str]) {
        std::fs::copy(self.at("host.pub"), self.at(&format!("{name}.pub"))).unwrap();
        let (ca, key) = (self.at(ca), self.at(&format!("{name}.pub")));
        let mut all = vec!["-h", "-I", name, "-s", ca.to_str().unwrap()];
        all.extend(args);
        all.push(key.to_str().unwrap());
        keygen(&all);
    }

    async fn with(&self, name: &str) -> Server {
        serve(self.dir.path(), name, &format!("HostCertificate {}", self.at(&format!("{name}-cert.pub")).display())).await
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn come_il_comando_ssh() {
    let lab = Lab::new();
    new_key(&lab.at("rsa"), "rsa");
    let certs: [(&str, &str, &[&str]); 12] = [
        ("buono", "ca", &["-n", NAME]),
        ("tra-tanti", "ca", &["-n", "altro,web.example.com,db", "-V", "-1d:+1d"]),
        ("modello", "ca", &["-n", "*.example.com"]),
        ("senza-nomi", "ca", &[]),
        ("maiuscole", "ca", &["-n", "WEB.example.com"]),
        ("altro-nome", "ca", &["-n", "db.example.com"]),
        ("con-la-porta", "ca", &["-n", "[web.example.com]:2222"]),
        ("scaduto", "ca", &["-n", NAME, "-V", "-2d:-1d"]),
        ("futuro", "ca", &["-n", NAME, "-V", "+1d:+2d"]),
        ("condizioni", "ca", &["-n", NAME, "-O", "critical:prova@example.com=1"]),
        ("altra-autorita", "ca2", &["-n", NAME]),
        ("firma-debole", "rsa", &["-n", NAME, "-t", "ssh-rsa"]),
    ];
    let [ca, ca2, host, altra, rsa] = ["ca", "ca2", "host", "altra", "rsa"].map(|k| public(&lab.at(k)));
    let files = [
        format!("@cert-authority *.example.com {ca}\n"),
        format!("@cert-authority {NAME} {ca}\n"),
        format!("  @cert-authority   *.EXAMPLE.com,altro\t{ca}  una nota\r\n"),
        format!("@cert-authority\t* {ca}\n"),
        format!("@cert-authority * {}\n", ca.replace("ssh-ed25519", "ssh-rsa")),
        format!("web.example.com {}\n", host.replace("ssh-ed25519", "ssh-rsa")),
        format!("@cert-authority * ssh-ed25519 AAAArotto\nWEB.example.com {host}\n"),
        format!("@cert-authority *.example.com,!web.example.com {ca}\n"),
        format!("@cert-authority !web.example.com,* {ca}\n"),
        format!("@cert-authority *.example.org {ca}\n"),
        format!("@cert-authority web.example.co? {ca}\n"),
        format!("@cert-authority [web.example.com]:2222 {ca}\n"),
        format!("@cert-authority [*.example.com]:* {ca}\n"),
        format!("@cert-authority [web.example.com]:2222 {ca2}\n@cert-authority * {ca}\n"),
        format!("@cert-authority web.example.com {ca2}\n@cert-authority * {ca}\n"),
        format!("@cert-authority * {rsa}\n"),
        format!("@cert-authority * {ca}\n@revoked * {ca}\n"),
        format!("@cert-authority * {ca}\n@revoked * {host}\n"),
        format!("@cert-authority * {ca}\n@revoked web.example.com {altra}\n"),
        format!("@cert-authority * {ca}\n@revoked altro {ca}\n"),
        // L'autorità non è la chiave del server, e il contrario.
        format!("* {ca}\n"),
        format!("@cert-authority * {host}\n"),
        // Solo la chiave, come sempre.
        format!("web.example.com {host}\n"),
        format!("[web.example.com]:2222 {altra}\nweb.example.com {host}\n"),
        format!("*.example.com,!web.* {host}\n"),
        format!("web.example.com {host}\n@revoked * {ca}\n"),
        format!("@cert-authority * {ca}\nweb.example.com {host}\n"),
        format!("@cert-authority * {ca}\nweb.example.com {altra}\n"),
        format!("@altro * {host}\n#@cert-authority * {ca}\n"),
        String::new(),
    ];
    let (lab, files) = (Arc::new(lab), Arc::new(files));
    let mut tasks = tokio::task::JoinSet::new();
    for (name, by, args) in certs {
        lab.sign(name, by, args);
        let (lab, files) = (lab.clone(), files.clone());
        tasks.spawn(async move {
            let (mut wrong, mut seen) = (vec![], [0; 2]);
            let server = lab.with(name).await;
            let known = lab.at(&format!("known-{name}"));
            for (i, text) in files.iter().enumerate() {
                for port in [22, 2222] {
                    std::fs::write(&known, text).unwrap();
                    let s = session(lab.dir.path(), &server, NAME, port);
                    let (theirs, said) = ssh(&known, &s).await;
                    let ours = app(lab.dir.path(), &known, s).await;
                    // Il file si legge e basta.
                    assert_eq!(&std::fs::read_to_string(&known).unwrap(), text);
                    seen[theirs as usize] += 1;
                    // Se il server ha un certificato, `ssh` si accontenta della chiave scritta per il solo
                    // nome anche quando per la porta ce n'è un'altra. Qui è una chiave cambiata, e si dice.
                    if text.starts_with("[web.example.com]:2222 ") && port == 2222 {
                        assert!(ours.is_err(), "{name}");
                        continue;
                    }
                    // Le versioni vecchie di `ssh` accettavano un certificato senza nomi,
                    // e rifiutavano gli asterischi nei nomi del certificato.
                    let old = name == "senza-nomi" && theirs || name == "modello" && said.contains("not a listed principal");
                    if ours.is_ok() != theirs && !old {
                        wrong.push(format!("{name}, file {i}, porta {port}: ssh {theirs} ({}), app {:?}", said.trim(), ours.err()));
                    }
                }
            }
            (wrong, seen)
        });
    }
    let (mut wrong, mut seen) = (vec![], [0; 2]);
    while let Some(r) = tasks.join_next().await {
        let (w, s) = r.unwrap();
        wrong.extend(w);
        seen = [seen[0] + s[0], seen[1] + s[1]];
    }
    assert!(wrong.is_empty(), "{} diversi:\n{}", wrong.len(), wrong.join("\n"));
    assert!(seen[0] > 50 && seen[1] > 50, "prova poco varia: {seen:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn il_motivo_si_capisce() {
    let lab = Lab::new();
    let known = lab.at("known");
    let trust = format!("@cert-authority *.example.com {}\n", public(&lab.at("ca")));
    let cases: [(&str, &[&str], &str); 6] = [
        ("scaduto", &["-n", NAME, "-V", "20200101:20200202"], "Il certificato è scaduto il 2020-02-02 00:00:00 UTC"),
        ("futuro", &["-n", NAME, "-V", "20900101:20900202"], "Il certificato non vale ancora: comincia il 2090-01-01 00:00:00 UTC"),
        ("altri", &["-n", "db.example.com,nas"], "Il certificato vale per db.example.com, nas, non per web.example.com"),
        ("nessuno", &[], "Il certificato non dice per quali server vale"),
        ("condizioni", &["-n", NAME, "-O", "critical:x=1"], "Il certificato ha condizioni che Shellhen non conosce"),
        ("buono", &["-n", NAME, "-V", "20200101:20900202"], ""),
    ];
    for (name, args, why) in cases {
        lab.sign(name, "ca", args);
        let server = lab.with(name).await;
        let s = || session(lab.dir.path(), &server, NAME, 22);
        std::fs::write(&known, &trust).unwrap();
        let r = app(lab.dir.path(), &known, s()).await;
        if !why.is_empty() {
            let e = r.err().unwrap();
            assert!(e.contains(why) && e.contains("connessione rifiutata"), "{e}");
            continue;
        }
        let info = r.unwrap().info().remove(0);
        let c = info.certificate.unwrap();
        assert_eq!((c.id.as_str(), &c.names[..], c.until), ("buono", &[NAME.to_string()][..], Some(3_789_676_800)));
        assert!(c.authority.starts_with("SHA256:") && c.authority != info.fingerprint);
        // Firmato da chi è stato revocato: non si chiede neppure.
        std::fs::write(&known, format!("{trust}@revoked * {}\n", public(&lab.at("ca")))).unwrap();
        let e = app(lab.dir.path(), &known, s()).await.err().unwrap();
        assert!(e.contains("firmato da un'autorità revocata (known_hosts, riga 2)"), "{e}");
        // Riconosciuto dalla chiave e non dal certificato: non si vanta nessuna firma.
        std::fs::write(&known, format!("{NAME} {}\n", public(&lab.at("host")))).unwrap();
        assert!(app(lab.dir.path(), &known, s()).await.unwrap().info()[0].certificate.is_none());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn certificato_di_una_persona() {
    let lab = Lab::new();
    let server = serve(lab.dir.path(), "server", &format!("TrustedUserCAKeys {}", lab.at("ca.pub").display())).await;
    let known = lab.at("known");
    std::fs::write(&known, format!("* {}\n", public(&lab.at("host")))).unwrap();
    // Si entra solo con il certificato: la chiave da sola non basta.
    std::fs::write(lab.at("authorized"), "").unwrap();
    let me = std::env::var("USER").unwrap();
    let cases: [(&str, &[&str], &str); 6] = [
        ("ca", &["-n", &me], ""),
        ("ca", &["-n", &me, "-V", "20200101:20200202"], "Il certificato è scaduto il 2020-02-02"),
        ("ca", &["-n", &me, "-V", "20900101:20900202"], "Il certificato non vale ancora"),
        ("ca", &["-n", "un-altro"], &format!("vale per un-altro, non per {me}")),
        ("ca2", &["-n", &me], "forse non riconosce chi lo ha firmato"),
        ("ca", &["-h", "-n", &me], "Il certificato è per un server"),
    ];
    for (by, args, why) in cases {
        let (ca, key) = (lab.at(by), lab.at("user.pub"));
        let mut all = vec!["-I", "persona", "-s", ca.to_str().unwrap()];
        all.extend(args);
        all.push(key.to_str().unwrap());
        keygen(&all);
        let s = session(lab.dir.path(), &server, NAME, 22);
        let (theirs, said) = ssh(&known, &s).await;
        let ours = app(lab.dir.path(), &known, s).await;
        assert_eq!(theirs, why.is_empty(), "{args:?}: {said}");
        match ours {
            Ok(c) => assert!(why.is_empty() && c.info()[0].access.certificate.as_ref().is_some_and(|c| c.names == [me.clone()])),
            Err(e) => assert!(!why.is_empty() && e.contains(why), "{args:?}: {e}"),
        }
    }
    // Il certificato di un'altra chiave.
    keygen(&["-I", "x", "-n", &me, "-s", lab.at("ca").to_str().unwrap(), lab.at("altra.pub").to_str().unwrap()]);
    let s = Session { certificate: lab.at("altra-cert.pub").display().to_string(), ..session(lab.dir.path(), &server, NAME, 22) };
    let e = app(lab.dir.path(), &known, s).await.err().unwrap();
    assert!(e.contains("Il certificato è di un'altra chiave"), "{e}");
}

#[tokio::test(flavor = "multi_thread")]
async fn anche_con_chiavi_rsa_ed_ecdsa() {
    let lab = Lab::new();
    let known = lab.at("known");
    std::fs::write(&known, format!("@cert-authority * {}\n", public(&lab.at("ca")))).unwrap();
    for (kind, algorithm) in [("rsa", "rsa-sha2-512-cert-v01@openssh.com"), ("ecdsa", "ecdsa-sha2-nistp256-cert-v01@openssh.com")] {
        let key = lab.at(kind);
        new_key(&key, kind);
        keygen(&["-h", "-I", kind, "-n", NAME, "-s", lab.at("ca").to_str().unwrap(), key.with_extension("pub").to_str().unwrap()]);
        let extra = format!("HostKey {0}\nHostCertificate {0}-cert.pub\nHostKeyAlgorithms {algorithm}", key.display());
        let server = serve(lab.dir.path(), &format!("server-{kind}"), &extra).await;
        let s = session(lab.dir.path(), &server, NAME, 22);
        assert!(ssh(&known, &s).await.0, "{kind}");
        let c = app(lab.dir.path(), &known, s).await.unwrap();
        assert_eq!(c.info()[0].certificate.as_ref().unwrap().id, kind);
    }
}
