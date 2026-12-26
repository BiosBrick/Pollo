//! Lavorare come amministratore, con un vero `sshd` su loopback e un `sudo` o un `doas` finti:
//! quelli veri di questo computer non si toccano mai.
#![cfg(unix)]

mod vero;

use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use shellhen_lib::ssh::{connect, Answer, Ask, Conn, Env, Hop, Mode};
use shellhen_lib::store::Session;
use shellhen_lib::term::{TermCmd, TermOut};
use shellhen_lib::{admin, diary, past, put, record, server};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const SECRET: &str = "Giusta-%s\\0141 'è\"$HOME`42";

struct Server {
    _server: vero::Kept,
    dir: tempfile::TempDir,
    port: u16,
    asked: Arc<Mutex<Vec<Ask>>>,
    notices: Arc<Mutex<Vec<String>>>,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = std::fs::set_permissions(self.path("chiuso"), std::fs::Permissions::from_mode(0o700));
    }
}

fn has(tool: &str) -> Option<PathBuf> {
    ["/usr/bin", "/bin", "/usr/sbin", "/sbin"].iter().map(|d| Path::new(d).join(tool)).find(|p| p.exists())
}

impl Server {
    /// `None` se qui non si può provare senza rischiare di chiamare il programma vero.
    async fn start(tool: &str) -> Option<Server> {
        let dir = tempfile::tempdir().unwrap();
        let d = std::fs::canonicalize(dir.path()).unwrap();
        for k in ["host", "user"] {
            assert!(Command::new("ssh-keygen").args(["-q", "-t", "ed25519", "-N", "", "-f"]).arg(d.join(k)).status().unwrap().success());
        }
        for f in [tool, "rm"] {
            std::fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/finto/{f}.sh")), d.join(f)).unwrap();
            std::fs::set_permissions(d.join(f), std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::fs::write(d.join("giusta"), SECRET).unwrap();
        // Solo questi programmi: un sudo vero non si trova nemmeno per sbaglio.
        for t in ["sh", "cat", "chmod", "chown", "cp", "echo", "env", "find", "grep", "head", "id", "ln", "ls", "mkdir", "mv", "ps", "pwd", "readlink", "rmdir", "sed", "sha256sum", "shasum", "sleep", "stat", "stty", "uname", "wc"] {
            if let Some(p) = has(t) {
                symlink(p, d.join(t)).unwrap();
            }
        }
        std::fs::create_dir(d.join("chiuso")).unwrap();
        // Le bozze e la cronologia della shell non finiscono nella cartella personale di chi prova.
        std::fs::create_dir(d.join("casa")).unwrap();
        std::fs::write(d.join("config"), format!(
            "ListenAddress 127.0.0.1\nHostKey {0}/host\nAuthorizedKeysFile {0}/user.pub\nPidFile none\nStrictModes no\nUsePAM no\n\
             PasswordAuthentication no\nKbdInteractiveAuthentication no\nSubsystem sftp internal-sftp -d {0}/casa\n\
             SetEnv PATH={0} HOME={0}/casa ZDOTDIR={0}/casa HISTFILE=/dev/null\n", d.display())).unwrap();
        let (server, port) = vero::sshd(&d.join("config")).await;
        let s = Server { _server: server, dir, port, asked: Default::default(), notices: Default::default() };
        let c = s.conn(port, vec![]).await;
        // Le stesse cartelle in più che aggiunge il motore.
        let found = c.exec("sh -c 'PATH=\"$PATH:/usr/sbin:/sbin:/usr/local/sbin:/usr/local/bin:/opt/homebrew/bin:/opt/podman/bin\"; id -u; command -v rm; command -v sudo; command -v doas'").await.unwrap();
        let lines: Vec<_> = found.lines().collect();
        let safe = lines.len() == 3 && lines[0] != "0" && lines[1] == d.join("rm").display().to_string() && lines[2] == d.join(tool).display().to_string();
        if !safe {
            eprintln!("saltata, qui {tool} non sarebbe quello finto: {found}");
        }
        safe.then_some(s)
    }

    fn path(&self, n: &str) -> PathBuf {
        std::fs::canonicalize(self.dir.path()).unwrap().join(n)
    }

    /// Un file che si legge solo passando da `sudo` o `doas`.
    fn file(&self, n: &str, data: &[u8], mode: u32) -> String {
        self.open(true);
        let p = self.path("chiuso").join(n);
        std::fs::write(&p, data).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(mode)).unwrap();
        self.open(false);
        p.display().to_string()
    }

    fn open(&self, yes: bool) {
        std::fs::set_permissions(self.path("chiuso"), std::fs::Permissions::from_mode(if yes { 0o700 } else { 0 })).unwrap();
    }

    /// Contenuto, permessi, proprietario, gruppo e identità del file.
    fn look(&self, p: &str) -> (Vec<u8>, u32, u32, u32, u64) {
        self.open(true);
        let m = std::fs::metadata(p).unwrap();
        let data = std::fs::read(p).unwrap();
        self.open(false);
        (data, m.mode() & 0o7777, m.uid(), m.gid(), m.ino())
    }

    fn names(&self) -> Vec<String> {
        self.open(true);
        let mut v: Vec<_> = std::fs::read_dir(self.path("chiuso")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        self.open(false);
        v.sort();
        v
    }

    /// Una connessione. Le risposte alla password, in ordine, dicono anche se ricordarla.
    async fn conn(&self, port: u16, answers: Vec<(&str, bool)>) -> Arc<Conn> {
        let answers: Mutex<Vec<_>> = Mutex::new(answers.into_iter().rev().map(|(a, r)| (a.to_string(), r)).collect());
        let asked = self.asked.clone();
        let ask = Arc::new(move |a: Ask| {
            let reply = if a.kind == "hostkey" { Some(Answer::default()) } else {
                asked.lock().unwrap().push(a);
                answers.lock().unwrap().pop().map(|(v, remember)| Answer { values: vec![v], remember })
            };
            Box::pin(async move { reply }) as _
        });
        let n = self.notices.clone();
        let env = Env { ask, known_hosts: self.path("known"), use_agent: false, notice: Arc::new(move |m| n.lock().unwrap().push(m)), mode: Mode::default() };
        let session = Session { id: "t".into(), host: "127.0.0.1".into(), port, user: std::env::var("USER").unwrap(), auth: "key".into(), key_path: self.path("user").display().to_string(), ..Default::default() };
        let c = connect(vec![Hop { session, secret: None }], env).await.unwrap();
        let _ = c.past.set(past::Past { dir: self.path("dati"), id: "1".into(), address: "io@finto:22".into(), key: Arc::new(|| Ok([1; 32])) });
        c
    }

    fn asks(&self) -> usize {
        self.asked.lock().unwrap().len()
    }
}

/// Tutti i file, senza seguire i link.
fn walk(dir: &Path, f: &mut dyn FnMut(&Path)) {
    for p in std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| !p.is_symlink()) {
        if p.is_dir() { walk(&p, f) } else if p.is_file() { f(&p) }
    }
}

/// Tutto il giro di un file, uguale con i due programmi.
async fn whole_file(tool: &str) {
    let Some(s) = Server::start(tool).await else { return };
    let odd = "worker 1;\n.\n\\0101 %s %d\\n\n  spazi\t\n-n\nperché €\n\r\nfine senza a capo";
    let f = s.file("nginx.conf", odd.as_bytes(), 0o4640);
    s.open(true);
    std::fs::hard_link(&f, s.path("chiuso/altro")).unwrap();
    symlink("nginx.conf", s.path("chiuso/link")).unwrap();
    std::fs::create_dir(s.path("chiuso/dir")).unwrap();
    symlink("dir", s.path("chiuso/a\nb")).unwrap();
    s.open(false);
    let before = s.look(&f);
    let c = s.conn(s.port, vec![("sbagliata", true), (SECRET, true)]).await;
    assert!(shellhen_lib::files::read_text(&c, &f).await.is_err(), "l'utente da solo non deve leggerlo");
    // Un file che si legge e non si scrive, come quelli in /etc: l'interfaccia riconosce questo errore.
    let fixed = s.path("fermi");
    std::fs::create_dir(&fixed).unwrap();
    std::fs::write(fixed.join("x"), "uno").unwrap();
    for (p, m) in [(fixed.join("x"), 0o444), (fixed.clone(), 0o555)] {
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
    }
    let e = shellhen_lib::files::write_text(&c, &fixed.join("x").display().to_string(), "due", &put::mark(b"uno"), None, false).await.unwrap_err();
    assert!(e.contains("Permission denied"), "{e}");
    std::fs::set_permissions(&fixed, std::fs::Permissions::from_mode(0o755)).unwrap();
    let t = admin::read_text(&c, &f).await.unwrap();
    assert_eq!((t.text.as_str(), t.mode), (odd, Some(0o640)));
    {
        let asked = s.asked.lock().unwrap();
        assert_eq!((asked.len(), asked[0].kind, asked[0].can_remember, asked[0].fields[0].echo), (2, "admin", true, false));
        assert!(!asked[0].message.contains("non accettata") && asked[1].message.contains("non accettata"));
    }
    // Ricordata: da qui in poi non chiede più nulla. Passa dal link, che resta un link.
    let link = s.path("chiuso/link").display().to_string();
    let new = format!("{odd}\nriga nuova\n");
    let r = admin::write_as(&c, &link, &new, "utf-8", &t.mark, None).await.unwrap();
    assert_eq!((r.state, r.mark.as_str()), ("saved", put::mark(new.as_bytes()).as_str()));
    let after = s.look(&f);
    assert_eq!((after.0.as_slice(), after.1, after.2, after.3, after.4), (new.as_bytes(), before.1, before.2, before.3, before.4));
    assert_eq!(s.names(), ["a\nb", "altro", "dir", "link", "nginx.conf"], "niente avanzi");

    // Un altro lo cambia: non si tocca, e si vede com'è.
    s.file("nginx.conf", b"collega", 0o4640);
    let r = admin::write_as(&c, &f, "mio", "utf-8", &r.mark, None).await.unwrap();
    assert_eq!((r.state, r.text.as_deref()), ("changed", Some("collega")));
    assert_eq!(s.look(&f).0, b"collega");
    // La versione di prima c'è, una sola, e si ripristina senza toccare permessi e identità.
    let t = past::timeline(&c, &link, true).await.unwrap();
    assert_eq!((t.path.as_str(), t.text.as_deref(), t.touched, t.versions.len()), (f.as_str(), Some("collega"), true, 1));
    let first = t.versions[0].at;
    assert_eq!(past::text(&c, &t.path, first).await.unwrap().as_deref(), Some(odd));
    assert_eq!(past::restore(&c, &t.path, first, &t.now, false, true).await.unwrap().state, "saved");
    let back = s.look(&f);
    assert_eq!((back.0.as_slice(), back.1, back.4), (odd.as_bytes(), before.1, before.4));

    // Un file nuovo: solo se il nome è libero, con i permessi chiesti.
    let n = s.path("chiuso/nuovo").display().to_string();
    assert_eq!(admin::write_as(&c, &n, "ciao", "utf-16le", "", Some(0o600)).await.unwrap().state, "saved");
    assert_eq!((s.look(&n).0.as_slice(), s.look(&n).1), (&b"\xff\xfec\0i\0a\0o\0"[..], 0o600));
    assert_eq!(admin::write_as(&c, &n, "x", "utf-8", "", None).await.unwrap().state, "exists");
    assert_eq!(admin::write_as(&c, &s.path("chiuso/manca").display().to_string(), "x", "utf-8", "abc", None).await.unwrap().state, "gone");
    // Eliminato: torna con i suoi permessi.
    admin::change(&c, "delete", &f, "", 0).await.unwrap();
    let t = past::timeline(&c, &f, true).await.unwrap();
    assert!(t.now.is_empty());
    assert_eq!(past::restore(&c, &f, first, "", false, true).await.unwrap().state, "saved");
    assert_eq!((s.look(&f).0.as_slice(), s.look(&f).1), (odd.as_bytes(), 0o640));

    // Il pannello.
    let l = admin::list(&c, &s.path("chiuso").display().to_string()).await.unwrap();
    let seen: Vec<_> = l.entries.iter().map(|e| (e.name.as_str(), e.is_dir, e.is_link, e.mode.unwrap())).collect();
    assert_eq!(l.path, s.path("chiuso").display().to_string());
    let kind = |n: &str| seen.iter().find(|e| e.0 == n).map(|e| (e.1, e.2));
    assert!(seen.contains(&("nginx.conf", false, false, 0o640)), "{seen:?}");
    assert_eq!((kind("a\nb"), kind("link"), kind("dir")), (Some((true, true)), Some((false, true)), Some((true, false))));
    assert_eq!(l.entries.iter().find(|e| e.name == "nuovo").unwrap().size, 10);
    assert!(admin::list(&c, "/").await.unwrap().entries.iter().any(|e| e.path == "/usr" && e.is_dir));
    assert!(admin::list(&c, &n).await.is_err());
    let d = s.path("chiuso/due dir'").display().to_string();
    admin::change(&c, "mkdir", &d, "", 0).await.unwrap();
    assert!(admin::change(&c, "rename", &d, &n, 0).await.unwrap_err().contains("esiste già"));
    admin::change(&c, "rename", &d, &format!("{d}2"), 0).await.unwrap();
    admin::change(&c, "chmod", &n, "", 0o444).await.unwrap();
    admin::change(&c, "delete", &format!("{d}2"), "", 0).await.unwrap();
    assert_eq!(s.look(&n).1, 0o444);
    assert_eq!(s.names(), ["a\nb", "altro", "dir", "link", "nginx.conf", "nuovo"]);
    assert_eq!(s.asks(), 2);
    assert!(s.notices.lock().unwrap().is_empty(), "{:?}", s.notices.lock().unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn un_file_con_sudo() {
    whole_file("sudo").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn un_file_con_doas() {
    whole_file("doas").await;
}

/// Non ricordata si chiede a ogni operazione, una volta sola per ciascuna; annullare non fa nulla.
#[tokio::test(flavor = "multi_thread")]
async fn quando_si_chiede() {
    let Some(s) = Server::start("sudo").await else { return };
    let f = s.file("x", b"uno", 0o600);
    let c = s.conn(s.port, vec![(SECRET, false), (SECRET, false), (SECRET, true)]).await;
    let t = admin::read_text(&c, &f).await.unwrap();
    assert_eq!(s.asks(), 1);
    assert_eq!(admin::write_as(&c, &f, "due", "utf-8", &t.mark, None).await.unwrap().state, "saved");
    assert_eq!(s.asks(), 2);
    // Due richieste insieme: chi arriva seconda usa la risposta data alla prima.
    let (a, b) = tokio::join!(admin::read_text(&c, &f), admin::read_text(&c, &f));
    assert!(a.is_ok() && b.is_ok() && s.asks() == 3);
    c.admin.forget();
    assert!(admin::read_text(&c, &f).await.unwrap_err().contains("Annullato"));
    assert_eq!(s.look(&f).0, b"due");

    // Tre volte sbagliata, poi basta.
    let c = s.conn(s.port, vec![("a", true), ("b", true), ("c\nd", true), (SECRET, true)]).await;
    assert!(admin::read_text(&c, &f).await.unwrap_err().contains("non accettata"));
    // Se cambia sul server quella ricordata non vale più.
    let c = s.conn(s.port, vec![(SECRET, true), ("altra", true)]).await;
    admin::read_text(&c, &f).await.unwrap();
    std::fs::write(s.path("giusta"), "altra").unwrap();
    assert_eq!(admin::read_text(&c, &f).await.unwrap().text, "due");

    // Senza password non si chiede; e se sudo vuole un terminale lo ha.
    std::fs::write(s.path("libero"), "").unwrap();
    let c = s.conn(s.port, vec![]).await;
    assert_eq!(admin::read_text(&c, &f).await.unwrap().text, "due");
    std::fs::remove_file(s.path("libero")).unwrap();
    std::fs::write(s.path("tty"), "").unwrap();
    let c = s.conn(s.port, vec![("altra", true)]).await;
    let t = admin::read_text(&c, &f).await.unwrap();
    assert_eq!(admin::write_as(&c, &f, "tre\n", "utf-8", &t.mark, None).await.unwrap().state, "saved");
    std::fs::write(s.path("vietato"), "").unwrap();
    let e = admin::read_text(&c, &f).await.unwrap_err();
    assert!(e.contains("non può lavorare come amministratore"), "{e}");
}

/// Uscire mentre il server sta ancora rispondendo: la password non torna in memoria.
#[tokio::test(flavor = "multi_thread")]
async fn uscire_durante_un_operazione() {
    let Some(s) = Server::start("sudo").await else { return };
    let f = s.file("x", b"uno", 0o600);
    let slow = s.path("cat");
    std::fs::remove_file(&slow).unwrap();
    std::fs::write(&slow, format!("#!/bin/sh\n[ ! -e '{0}/piano' ] || sleep 2\nexec {1} \"$@\"\n", s.path("").display(), has("cat").unwrap().display())).unwrap();
    std::fs::set_permissions(&slow, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(s.path("piano"), "").unwrap();
    let c = s.conn(s.port, vec![(SECRET, true), (SECRET, true)]).await;
    let (first, _) = tokio::join!(admin::read_text(&c, &f), async {
        while s.asks() == 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        c.admin.forget();
    });
    assert_eq!((first.unwrap().text.as_str(), s.asks()), ("uno", 1));
    std::fs::remove_file(s.path("piano")).unwrap();
    // La si chiede di nuovo, e da qui si può ricordare come sempre.
    for _ in 0..2 {
        admin::read_text(&c, &f).await.unwrap();
        assert_eq!(s.asks(), 2);
    }
}

/// La password non finisce nei comandi, nell'ambiente, nel registro dell'app, nelle registrazioni,
/// nelle versioni precedenti né nei messaggi, nemmeno se è sbagliata.
#[tokio::test(flavor = "multi_thread")]
async fn la_password_non_resta_da_nessuna_parte() {
    for tool in ["sudo", "doas"] {
        let Some(s) = Server::start(tool).await else { continue };
        std::fs::create_dir_all(s.path("dati")).unwrap();
        diary::open(&s.path("registro"));
        let f = s.file("x", b"uno", 0o600);
        let c = s.conn(s.port, vec![("Errata-qwzkj", true), (SECRET, true)]).await;
        // Un terminale della stessa connessione, registrato.
        let rec = Arc::new(Mutex::new(record::Recorder::new(&s.path("dati/prova.cast"), 80, 24).unwrap()));
        let r = rec.clone();
        let term = c.shell(80, 24, move |o| if let TermOut::Data(d) = o { r.lock().unwrap().output(&d).unwrap() }).await.unwrap();
        term.tx.send(TermCmd::Data(b"echo nel-terminale\n".to_vec())).ok().unwrap();
        let mut said = vec![];
        let t = admin::read_text(&c, &f).await.unwrap();
        said.push(format!("{:?}", admin::write_as(&c, &f, "due", "utf-8", &t.mark, None).await));
        said.push(format!("{:?}", admin::list(&c, &s.path("chiuso").display().to_string()).await.map(|l| l.entries)));
        said.push(format!("{:?}", admin::change(&c, "mkdir", &f, "", 0).await));
        said.push(format!("{:?}", server::act(&c, "service", "finto", "restart", true).await));
        said.push(format!("{:?}", server::act(&c, "docker", "web", "restart", true).await));
        said.push(format!("{:?}", server::log(&c, "service", "finto").await));
        for e in &said {
            diary::add(e);
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
        let _ = term.tx.send(TermCmd::Close);
        c.disconnect().await;
        said.extend(s.notices.lock().unwrap().iter().cloned());
        said.push(format!("{:?}", s.asked.lock().unwrap()));
        assert_eq!(s.look(&f).0, b"due");

        let parts = [SECRET, "Errata-qwzkj", "Giusta-", "qwzkj"];
        let (mut seen, mut versions, mut cast, mut log) = (String::new(), 0, String::new(), String::new());
        walk(&s.path(""), &mut |p| {
            let name = p.file_name().unwrap().to_str().unwrap();
            if name == "giusta" {
                return;
            }
            let data = String::from_utf8_lossy(&std::fs::read(p).unwrap()).into_owned();
            for w in parts {
                assert!(!data.contains(w), "{tool}: la password è in {}: {:?}", p.display(), data.lines().find(|l| l.contains(w)));
            }
            versions += usize::from(p.components().any(|c| c.as_os_str() == "versions"));
            match name {
                "visto" => seen = data,
                "prova.cast" => cast = data,
                "shellhen.log" => log = data,
                _ => {}
            }
        });
        // La prova vale solo se quei posti sono stati davvero scritti.
        assert!(seen.contains("sh -c") && seen.contains("restart") && seen.contains("PATH="), "{seen}");
        assert!(versions == 1 && cast.contains("nel-terminale") && !log.is_empty(), "{versions} {cast} {log}");
        for w in parts {
            assert!(!said.join("\n").contains(w), "{said:?}");
        }
    }
}

/// `sudo` può permettere un solo comando: i servizi non passano da una shell.
#[tokio::test(flavor = "multi_thread")]
async fn servizi_container_e_log() {
    let Some(s) = Server::start("sudo").await else { return };
    let fake = |n: &str, body: &str| {
        let p = s.path(n);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    let d = s.path("chiuso").parent().unwrap().display().to_string();
    for n in ["systemctl", "service", "rc-service"] {
        fake(n, &format!("ls {d}/chiuso >/dev/null || exit 1; echo \"$@\" >>{d}/fatto"));
    }
    fake("docker", &format!("ls {d}/chiuso >/dev/null 2>&1 || {{ echo 'permission denied' >&2; exit 1; }}\ncase $1 in ps) printf 'web\\trunning\\tUp\\tnginx\\t\\n';; logs) echo riga; echo errore >&2;; restart) echo \"$@\" >>{d}/fatto;; esac"));
    fake("journalctl", "echo diario di \"$5\"");
    let c = s.conn(s.port, vec![(SECRET, true)]).await;
    // Il servizio chiede la password anche senza la modalità amministratore.
    server::act(&c, "service", "nginx", "restart", false).await.unwrap();
    let ran = std::fs::read_to_string(s.path("fatto")).unwrap();
    assert!(["restart nginx\n", "nginx restart\n"].contains(&ran.as_str()), "{ran}");
    assert!(!std::fs::read_to_string(s.path("visto")).unwrap().lines().any(|l| l.starts_with("-S sh")));
    // Docker con il solo utente non risponde, come amministratore sì.
    let list = |v| if let server::Data::Containers(c) = v { serde_json::to_value(c).unwrap() } else { panic!() };
    let plain = list(server::read(&c, "containers", false).await.unwrap());
    assert!(plain["items"].as_array().unwrap().is_empty(), "{plain}");
    assert_eq!(list(server::read(&c, "containers", true).await.unwrap())["items"][0]["name"], "web");
    assert!(server::act(&c, "docker", "web", "restart", false).await.is_err());
    server::act(&c, "docker", "web", "restart", true).await.unwrap();
    assert!(std::fs::read_to_string(s.path("fatto")).unwrap().ends_with("restart web\n"));
    let log = server::log(&c, "docker", "web").await.unwrap();
    assert!(log.contains("riga") && log.contains("errore"), "{log}");
    assert_eq!(server::log(&c, "service", "nginx.service").await.unwrap(), "diario di nginx.service\n");
    assert!(server::log(&c, "service", "a; b").await.is_err());
    assert_eq!(s.asks(), 1);
}

/// La linea cade dopo un certo numero di byte mandati al server: il file è sempre intero.
#[tokio::test(flavor = "multi_thread")]
async fn linea_caduta_mentre_si_salva() {
    for tool in ["sudo", "doas"] {
        let Some(s) = Server::start(tool).await else { continue };
        let old = vec![b'v'; 40_000];
        let new = "nuovo\n".repeat(20_000);
        let (mut cuts, mut saved) = (0, 0);
        for limit in [20_000u64, 60_000, 100_000, 140_000, 180_000, 200_000, 220_000, 600_000] {
            let f = s.file("x", &old, 0o640);
            let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let (port, to) = (l.local_addr().unwrap().port(), s.port);
            tokio::spawn(async move {
                let (a, _) = l.accept().await.unwrap();
                let b = TcpStream::connect(("127.0.0.1", to)).await.unwrap();
                let ((ar, mut aw), (mut br, mut bw)) = (a.into_split(), b.into_split());
                let mut ar = ar.take(limit);
                let up = async {
                    let mut buf = [0; 1024];
                    while let Ok(n @ 1..) = ar.read(&mut buf).await {
                        if bw.write_all(&buf[..n]).await.is_err() { break }
                    }
                };
                tokio::select! { _ = up => {} _ = tokio::io::copy(&mut br, &mut aw) => {} }
            });
            let c = s.conn(port, vec![(SECRET, true)]).await;
            let r = admin::write_as(&c, &f, &new, "utf-8", &put::mark(&old), None).await;
            // Ciò che è arrivato sul server può finire da solo un attimo dopo.
            tokio::time::sleep(Duration::from_millis(1500)).await;
            let now = s.look(&f);
            assert!(now.0 == old || now.0 == new.as_bytes(), "{tool} {limit}: {} byte, {r:?}", now.0.len());
            assert_eq!(now.1, 0o640);
            assert_eq!(s.names(), ["x"], "{tool} {limit}: avanzi");
            match r {
                Ok(r) => { assert_eq!(r.state, "saved"); assert_eq!(now.0, new.as_bytes()); saved += 1; }
                Err(_) => cuts += 1,
            }
        }
        assert!(cuts > 2 && saved > 0, "{tool}: {cuts} {saved}");
    }
}

/// Il controllo di un server passa davvero da SSH, con il proprio utente e come amministratore.
#[tokio::test(flavor = "multi_thread")]
async fn controllo_del_server() {
    use shellhen_lib::checkup;
    let Some(s) = Server::start("sudo").await else { return };
    for t in ["cut", "df", "sort"] {
        symlink(has(t).unwrap(), s.path(t)).unwrap();
    }
    // Su Linux le porte le dice uno di questi due.
    for t in ["ss", "netstat"] {
        if let Some(p) = has(t) { let _ = symlink(p, s.path(t)); }
    }
    // Il crontab vero di chi prova non si legge.
    std::fs::write(s.path("crontab"), "#!/bin/sh\necho '5 4 * * * copia'\n").unwrap();
    std::fs::set_permissions(s.path("crontab"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let before = s.names();
    let c = s.conn(s.port, vec![(SECRET, false)]).await;
    for (raised, asks) in [(false, 0), (true, 1)] {
        let all = checkup::look(&c, raised, &mut tokio::sync::watch::channel(false).1).await.unwrap();
        assert_eq!(all.len(), checkup::PROBES.len());
        let get = |id: &str| all.iter().find(|a| a.id == id).unwrap();
        for id in ["disks", "ports", "users", "files", "jobs"] {
            assert_eq!(get(id).state, "ok", "{id}, amministratore: {raised}");
        }
        let jobs = get("jobs").data.to_string();
        assert!(jobs.contains("5 4 * * * copia"), "{jobs}");
        assert!(get("users").data.to_string().contains("root:0:"));
        assert_eq!(s.asks(), asks);
    }
    assert_eq!(s.names(), before);
}

/// Interrompere il controllo ferma ciò che lavora sul server; come amministratore finisce solo la domanda in corso.
#[tokio::test(flavor = "multi_thread")]
async fn interrompere_il_controllo() {
    use shellhen_lib::checkup;
    let Some(s) = Server::start("sudo").await else { return };
    let fake = |n: &str, body: String| {
        std::fs::write(s.path(n), format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(s.path(n), std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    let (began, after) = (s.path("partito"), s.path("dopo"));
    fake("df", format!(": >'{}'; sleep 2; echo finito", began.display()));
    fake("crontab", format!(": >'{}'", after.display()));
    let c = s.conn(s.port, vec![(SECRET, false)]).await;
    for raised in [false, true] {
        let _ = std::fs::remove_file(&began);
        let (tx, mut stop) = tokio::sync::watch::channel(false);
        let (r, _) = tokio::join!(checkup::look(&c, raised, &mut stop), async {
            while !began.exists() { tokio::time::sleep(Duration::from_millis(20)).await }
            tx.send(true).unwrap();
        });
        assert_eq!(r.unwrap_err(), "Interrotto");
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert!(!after.exists(), "il controllo prosegue, amministratore: {raised}");
    }
}

/// Chi possiede la cartella mette link al posto dei file di lavoro, o del file stesso, mentre
/// l'amministratore salva: ciò che sta altrove non cambia, e il file resta quello, anche se è grande.
#[tokio::test(flavor = "multi_thread")]
async fn chi_ha_la_cartella_non_devia_la_scrittura() {
    let Some(s) = Server::start("sudo").await else { return };
    let c = s.conn(s.port, vec![(SECRET, true)]).await;
    let other = s.path("di-root");
    let new = "scelto da chi attacca\n".repeat(100_000);
    for swap in [false, true] {
        let dir = s.path(if swap { "scambio" } else { "riserva" });
        std::fs::create_dir(&dir).unwrap();
        let f = dir.join("x");
        for (p, text) in [(&f, "uno"), (&other, "di root")] {
            std::fs::write(p, text).unwrap();
        }
        std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o4751)).unwrap();
        let before = std::fs::metadata(&f).unwrap();
        let (d, to, kept) = (dir.clone(), other.clone(), s.path("messo-via"));
        let attack = std::thread::spawn(move || {
            for _ in 0..200_000 {
                let work = std::fs::read_dir(&d).unwrap().flatten().find(|e| e.file_name().to_string_lossy().starts_with(".shellhen-"));
                if let Some(w) = work.map(|w| w.path()) {
                    if swap {
                        std::fs::rename(d.join("x"), kept).unwrap();
                        return symlink(&to, d.join("x")).is_ok();
                    }
                    return symlink(&to, format!("{}.old", w.display())).is_ok();
                }
                std::thread::sleep(Duration::from_micros(50));
            }
            false
        });
        let r = admin::write_as(&c, &f.display().to_string(), &new, "utf-8", &put::mark(b"uno"), None).await;
        assert!(attack.join().unwrap(), "l'attacco non è partito");
        assert_eq!(std::fs::read_to_string(&other).unwrap(), "di root", "{swap} {r:?}");
        if swap {
            assert!(!r.is_ok_and(|r| r.state == "saved"));
            continue;
        }
        assert_eq!(r.unwrap().state, "saved");
        let now = std::fs::metadata(&f).unwrap();
        assert_eq!((now.ino(), now.mode(), now.uid(), now.gid(), now.nlink()), (before.ino(), before.mode(), before.uid(), before.gid(), 1));
        assert!(std::fs::read_to_string(&f).unwrap() == new);
        let left: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().filter(|e| !e.path().is_symlink()).map(|e| e.file_name()).collect();
        assert_eq!(left, ["x"], "niente avanzi");
    }
}

/// Tra l'elenco e il clic, chi possiede la cartella mette un link al posto del file o della cartella:
/// l'amministratore non cambia nulla altrove.
#[tokio::test(flavor = "multi_thread")]
async fn un_cambiamento_non_segue_i_link() {
    let Some(s) = Server::start("sudo").await else { return };
    let c = s.conn(s.port, vec![(SECRET, true)]).await;
    let mode = |p: &Path| std::fs::metadata(p).unwrap().mode() & 0o7777;
    let set = |p: &Path, m| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
    let real = s.path("di-root");
    std::fs::create_dir_all(real.join("sotto")).unwrap();
    for f in ["f", "sotto/x"] {
        std::fs::write(real.join(f), "di root").unwrap();
        set(&real.join(f), 0o600);
    }
    // Con la cartella solo nostra e con quella in cui scrivono anche altri.
    for open in [0o755, 0o777] {
        let dir = s.path(&format!("di-altri-{open:o}"));
        std::fs::create_dir_all(dir.join("sotto")).unwrap();
        std::fs::write(dir.join("f"), "uno").unwrap();
        set(&dir, open);
        let at = |n: &str| dir.join(n).display().to_string();
        assert!(admin::list(&c, &at("")).await.unwrap().entries.iter().all(|e| !e.is_link));

        for (n, m) in [("f", 0o640), ("sotto", 0o711), ("sotto", 0o755)] {
            admin::change(&c, "chmod", &at(n), "", m).await.unwrap();
            assert_eq!(mode(&dir.join(n)), m, "{n}");
        }
        admin::change(&c, "rename", &at("f"), &at("-g"), 0).await.unwrap();
        admin::change(&c, "rename", &at("-g"), &at("f"), 0).await.unwrap();
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2, "niente avanzi");

        // Il link al posto del file, e di una cartella dentro.
        for n in ["f", "sotto"] {
            std::fs::rename(dir.join(n), dir.join("via")).unwrap();
            symlink(real.join(n), dir.join(n)).unwrap();
            let was = mode(&real.join(n));
            assert!(admin::change(&c, "chmod", &at(n), "", 0o666).await.unwrap_err().contains("collegamento"));
            assert_eq!(mode(&real.join(n)), was, "{n}");
            admin::change(&c, "delete", &at(n), "", 0).await.unwrap();
            assert!(real.join(n).exists() && !dir.join(n).is_symlink());
            std::fs::rename(dir.join("via"), dir.join(n)).unwrap();
        }
        // Si cambia nome, non cartella.
        assert!(admin::change(&c, "rename", &at("f"), &real.join("g").display().to_string(), 0).await.is_err());
        // Il link al posto della cartella.
        std::fs::rename(&dir, s.path("messa-via")).unwrap();
        symlink(&real, &dir).unwrap();
        for (what, n, to) in [("rename", "f", at("f.bak")), ("chmod", "f", String::new()), ("chmod", "sotto", String::new()), ("delete", "sotto", String::new()), ("mkdir", "nuova", String::new())] {
            let e = admin::change(&c, what, &at(n), &to, 0o666).await.unwrap_err();
            assert!(e.contains("cambiata"), "{what}: {e}");
        }
        assert_eq!((mode(&real.join("f")), std::fs::read_dir(&real).unwrap().count()), (0o600, 2));
        std::fs::remove_file(&dir).unwrap();
        std::fs::rename(s.path("messa-via"), &dir).unwrap();
    }

    // Il nome nuovo diventa un link a una cartella proprio mentre si rinomina.
    let dir = s.path("di-altri-777");
    let mv = s.path("mv");
    std::fs::remove_file(&mv).unwrap();
    std::fs::write(&mv, format!("#!/bin/sh\ncase $* in *./g) ln -s '{}' ./g;; esac\nexec {} \"$@\"\n", real.display(), has("mv").unwrap().display())).unwrap();
    set(&mv, 0o755);
    let _ = admin::change(&c, "rename", &dir.join("f").display().to_string(), &dir.join("g").display().to_string(), 0).await;
    assert!(dir.join("g").exists());
    assert_eq!(std::fs::read(real.join("f")).unwrap(), b"di root");
    assert_eq!(std::fs::read_dir(&real).unwrap().count(), 2);
}
