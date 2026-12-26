//! S3, WebDAV e FTPS: le stesse azioni, la stessa coda e le stesse conferme, con server veri
//! avviati qui su 127.0.0.1.

mod finto;
#[path = "luoghi/server.rs"]
mod server;

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use finto::{big, go, remember};
use server::{start, tls, Kind, Knobs, State, PASSWORD, SECRET, USER};
use shellhen_lib::queue::{Answer, Exists, Transfer};
use shellhen_lib::ssh::{self, connect, Conn, Env, Hop, Mode};
use shellhen_lib::store::Session;
use shellhen_lib::{files, past, sync};

struct Set {
    _tmp: tempfile::TempDir,
    kind: Kind,
    st: Arc<State>,
    session: Session,
    env: Env,
    asked: Arc<Mutex<Vec<String>>>,
    notices: Arc<Mutex<Vec<String>>>,
}

/// Un server acceso e una connessione pronta da aprire. La persona risponde sempre di sì.
async fn set(kind: Kind, knobs: Knobs, how: &str) -> Set {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("server");
    std::fs::create_dir_all(root.join("casa")).unwrap();
    let st = Arc::new(State { knobs: Knobs { region: if knobs.region.is_empty() { "us-east-1".into() } else { knobs.region.clone() }, ..knobs }, root, ..Default::default() });
    let t = tls("localhost");
    let port = start(kind, (how != "none").then(|| t.accept.clone()), st.clone(), how == "implicit").await;
    let (asked, notices) = (Arc::new(Mutex::new(vec![])), Arc::new(Mutex::new(vec![])));
    let (a, n) = (asked.clone(), notices.clone());
    let ask: ssh::AskFn = Arc::new(move |q| {
        a.lock().unwrap().push(format!("{}: {}", q.kind, q.message));
        Box::pin(async { Some(ssh::Answer { values: vec!["sbagliata".into()], remember: true }) })
    });
    let env = Env {
        ask,
        known_hosts: tmp.path().join("known"),
        use_agent: false,
        notice: Arc::new(move |m| n.lock().unwrap().push(m)),
        mode: Mode { roots: Some(t.roots), trusted: tmp.path().join("trusted.json"), ..Default::default() },
    };
    let (protocol, user, base) = match kind {
        Kind::S3 => ("s3", USER, "dati/casa"),
        Kind::Dav => ("webdav", "mario", "/casa"),
        Kind::Ftp => ("ftp", "mario", ""),
    };
    let session = Session { id: "l".into(), protocol: protocol.into(), host: "localhost".into(), port, user: user.into(), base: base.into(), tls: how.into(), ..Default::default() };
    Set { _tmp: tmp, kind, st, session, env, asked, notices }
}

impl Set {
    fn secret(&self) -> String {
        if self.kind == Kind::S3 { SECRET } else { PASSWORD }.into()
    }

    async fn dial(&self) -> Result<Arc<Conn>, String> {
        connect(vec![Hop { session: self.session.clone(), secret: Some(self.secret()) }], self.env.clone()).await
    }

    /// La cartella di partenza, come la vede il server.
    fn file(&self, name: &str) -> Option<Vec<u8>> {
        match self.kind {
            Kind::S3 => self.st.objects.lock().unwrap().get(&format!("dati/casa/{name}")).map(|o| o.0.clone()),
            _ => std::fs::read(self.st.root.join("casa").join(name)).ok(),
        }
    }

    fn put(&self, name: &str, data: &[u8]) {
        match self.kind {
            Kind::S3 => drop(self.st.objects.lock().unwrap().insert(format!("dati/casa/{name}"), (data.into(), vec![]))),
            _ => std::fs::write(self.st.root.join("casa").join(name), data).unwrap(),
        }
    }

    /// Copie di lavoro rimaste.
    fn left(&self) -> usize {
        match self.kind {
            Kind::S3 => self.st.uploads.lock().unwrap().len(),
            _ => std::fs::read_dir(self.st.root.join("casa")).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().starts_with(".shellhen-")).count(),
        }
    }
}

/// Ogni tipo di luogo, anche con i server meno capaci.
async fn sets() -> Vec<Set> {
    vec![
        set(Kind::S3, Knobs { region: "eu-prova-1".into(), slow: AtomicUsize::new(2), ..Default::default() }, "").await,
        set(Kind::S3, Knobs { plain_put: true, ..Default::default() }, "").await,
        set(Kind::Dav, Knobs::default(), "").await,
        set(Kind::Dav, Knobs { cloud: true, no_range: true, ..Default::default() }, "").await,
        set(Kind::Ftp, Knobs::default(), "").await,
        set(Kind::Ftp, Knobs { old: true, ..Default::default() }, "implicit").await,
        set(Kind::Ftp, Knobs { rude: true, max: Some(2), ..Default::default() }, "").await,
    ]
}

#[tokio::test(flavor = "multi_thread")]
async fn le_stesse_operazioni() {
    for (n, s) in sets().await.into_iter().enumerate() {
        let c = s.dial().await.unwrap_or_else(|e| panic!("{n} {e}"));
        let can = c.place.clone().unwrap();
        let sftp = c.sftp().await.unwrap();
        if s.kind == Kind::S3 {
            // Su S3 una cartella vuota esiste solo se qualcuno l'ha creata.
            sftp.create_dir("/dati/casa").await.unwrap();
        }
        let l = files::list(&c, "").await.unwrap();
        let base = l.path;
        assert!(l.entries.is_empty() && base == if s.kind == Kind::S3 { "/dati/casa" } else { "/casa" }, "{n} {base} {:?}", l.entries);
        assert!(!c.has_shell().await && c.exec("ls").await.is_err() && c.info()[0].host == "localhost");

        // Nomi difficili, tutti presenti anche se arrivano a pagine.
        // Su Windows il server di prova li tiene in una cartella vera, che alcuni non li accetta.
        let odd = ["è strano+", if cfg!(windows) { "100% & #" } else { "100% & <b>?#" }, if cfg!(windows) { "'apici'" } else { "'apici' \"doppi\"" }, "-n", "a;b=c, d", ".nascosto", "日本", "x"];
        for name in odd {
            s.put(name, name.as_bytes());
        }
        let l = files::list(&c, &base).await.unwrap().entries;
        assert_eq!(l.len(), odd.len(), "{n} {l:?}");
        for name in odd {
            let e = l.iter().find(|e| e.name == name).unwrap_or_else(|| panic!("{n} {name} {l:?}"));
            assert!(e.size == name.len() as u64 && !e.is_dir && e.mtime.is_some(), "{n} {e:?}");
            assert_eq!(files::read_text(&c, &files::join(&base, name)).await.unwrap().text, name);
        }

        // Editor: nuovo, cambiato, cambiato da altri, già presente.
        let f = files::join(&base, "nota ü.txt");
        let one = files::write_text(&c, &f, "uno", "", None, false).await.unwrap_or_else(|e| panic!("{n} {e}"));
        assert_eq!((one.state, s.file("nota ü.txt")), ("saved", Some(b"uno".to_vec())), "{n}");
        assert_eq!(files::write_text(&c, &f, "due!", &one.mark, None, false).await.unwrap().state, "saved", "{n}");
        assert_eq!(s.file("nota ü.txt").unwrap(), b"due!");
        assert_eq!(files::write_text(&c, &f, "tre", &one.mark, None, false).await.unwrap().state, "changed");
        assert_eq!(files::write_text(&c, &f, "", "", None, false).await.unwrap().state, "exists");
        assert_eq!((s.file("nota ü.txt").unwrap(), s.left()), (b"due!".to_vec(), 0), "{n}");

        // Rinominare non copre mai un altro file.
        assert!(sftp.rename(f.as_str(), files::join(&base, "x")).await.is_err(), "{n}");
        sftp.rename(f.as_str(), files::join(&base, "altro ü")).await.unwrap();
        assert!(s.file("nota ü.txt").is_none() && s.file("altro ü").unwrap() == b"due!" && s.file("x").unwrap() == b"x");
        let d = files::join(&base, "nuova è");
        sftp.create_dir(d.as_str()).await.unwrap();
        assert!(sftp.create_dir(d.as_str()).await.is_err() && files::list(&c, &d).await.unwrap().entries.is_empty(), "{n}");
        files::write_text(&c, &files::join(&d, "dentro"), "", "", None, false).await.unwrap();
        assert_eq!(files::list(&c, &d).await.unwrap().entries[0].size, 0);
        // Una cartella piena non si elimina per sbaglio, e si rinomina solo dove si può.
        assert!(sftp.remove_dir(d.as_str()).await.is_err() && s.file("nuova è/dentro").is_some(), "{n}");
        let r = sftp.rename(d.as_str(), files::join(&base, "vecchia")).await;
        assert_eq!(r.is_ok(), can.folders, "{n} {r:?}");
        let d = if can.folders { files::join(&base, "vecchia") } else { d };
        assert_eq!(files::list(&c, &d).await.unwrap().entries.len(), 1);

        // Permessi: dove non ci sono, l'errore dice perché.
        let r = files::chmod(&c, &files::join(&base, "x"), 0o600).await;
        assert_eq!(r.is_ok(), can.modes, "{n} {r:?}");
        assert!(r.is_ok() || r.unwrap_err().len() > 10);

        // Tolto l'ultimo file la cartella resta, e poi si elimina.
        sftp.remove_file(files::join(&d, "dentro")).await.unwrap();
        assert!(files::list(&c, &d).await.unwrap().entries.is_empty(), "{n}");
        files::delete(&c, &d).await.unwrap();
        assert!(files::list(&c, &d).await.is_err() && files::delete(&c, &d).await.is_err(), "{n}");
        assert!(files::list(&c, &files::join(&base, "manca/davvero")).await.is_err());
        assert!(files::read_text(&c, &files::join(&base, "manca")).await.is_err());
        assert_eq!(files::list(&c, &base).await.unwrap().entries.len(), odd.len() + 1);
        assert!(s.notices.lock().unwrap().is_empty() && s.asked.lock().unwrap().is_empty(), "{n} {:?}", s.notices);
        c.disconnect().await;
        assert!(c.handle.is_closed() && files::list(&c, &base).await.is_err());
    }
}

fn tree(dir: &Path) {
    std::fs::create_dir_all(dir.join("sotto cartella")).unwrap();
    for i in 0..15 {
        std::fs::write(dir.join("sotto cartella").join(format!("f {i}")), vec![i as u8; i * 1000]).unwrap();
    }
    std::fs::write(dir.join("grande"), big(3)).unwrap();
}

fn same(a: &Path, b: &Path) {
    for e in a.read_dir().unwrap().map(Result::unwrap) {
        let to = b.join(e.file_name());
        if e.path().is_dir() { same(&e.path(), &to) } else { assert!(std::fs::read(e.path()).unwrap() == std::fs::read(&to).unwrap(), "{to:?}") }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn la_stessa_coda() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("sito");
    tree(&src);
    for (n, s) in sets().await.into_iter().enumerate() {
        let c = s.dial().await.unwrap();
        let base = c.sftp().await.unwrap().canonicalize(".").await.unwrap().to_string_lossy().into_owned();
        if s.kind == Kind::S3 {
            s.put("", b"");
        }
        let mut t = Transfer::upload(vec![src.clone()], base.clone(), true, None);
        let r = go(&mut t, &c, Answer::default()).await;
        assert!(r.copied == 16 && r.failed.is_empty() && !r.lost, "{n} {r:?}");
        assert!(s.file("sito/grande").unwrap() == big(3) && s.file("sito/sotto cartella/f 7").unwrap() == vec![7; 7000] && s.left() == 0, "{n}");

        // Ci sono già: si chiede, e si sostituisce conservando la versione di prima.
        s.put("sito/sotto cartella/f 3", b"vecchio");
        let data = tempfile::tempdir().unwrap();
        remember(&c, data.path(), Ok([1; 32]));
        let mut t = Transfer::upload(vec![src.join("sotto cartella/f 3")], files::join(&base, "sito/sotto cartella"), true, None);
        assert_eq!(go(&mut t, &c, Answer::default()).await.clash.len(), 1, "{n}");
        assert_eq!(s.file("sito/sotto cartella/f 3").unwrap(), b"vecchio");
        let r = go(&mut t, &c, Answer { rest: Some(Exists::Replace), ..Default::default() }).await;
        assert!(r.copied == 1 && r.failed.is_empty() && r.ask.is_empty(), "{n} {r:?}");
        let path = files::join(&base, "sito/sotto cartella/f 3");
        let line = past::timeline(&c, &path, false).await.unwrap();
        assert_eq!(past::text(&c, &line.path, line.versions[0].at).await.unwrap().as_deref(), Some("vecchio"));
        assert_eq!(s.file("sito/sotto cartella/f 3").unwrap(), vec![3; 3000]);

        // Con lo stesso nome, tenendo tutti e due.
        let r = go(&mut Transfer::upload(vec![src.join("grande")], files::join(&base, "sito"), true, None), &c, Answer { rest: Some(Exists::Both), ..Default::default() }).await;
        assert!(r.copied == 1 && s.file("sito/grande (1)").unwrap() == big(3), "{n} {r:?}");
        files::delete(&c, &files::join(&base, "sito/grande (1)")).await.unwrap();

        let here = tmp.path().join(format!("qui{n}"));
        std::fs::create_dir(&here).unwrap();
        let mut t = Transfer::download(vec![files::join(&base, "sito")], here.clone(), true);
        let r = go(&mut t, &c, Answer::default()).await;
        assert!(r.copied == 16 && r.failed.is_empty(), "{n} {r:?}");
        same(&src, &here.join("sito"));
        // Sincronizzazione: appena copiato, non c'è nulla da fare in nessuno dei due versi.
        let far = files::join(&base, "sito");
        let p = sync::plan(&c, here.join("sito").to_str().unwrap(), &far, false, vec![], &AtomicBool::new(false)).await.unwrap();
        assert!(p.changes.is_empty() && p.same == 16, "{n} {}", p.changes.len());
        std::fs::write(here.join("sito/grande"), "corto").unwrap();
        let p = sync::plan(&c, here.join("sito").to_str().unwrap(), &far, true, vec![], &AtomicBool::new(false)).await.unwrap();
        assert_eq!((p.changes.len(), p.same), (1, 15), "{n}");
        let picks: Vec<sync::Pick> = p.changes.iter().map(|c| serde_json::from_value(serde_json::json!({ "path": c.path, "new": false, "was": c.was })).unwrap()).collect();
        let r = sync::run(&c, here.join("sito").to_str().unwrap(), &far, true, &picks, &[], &AtomicBool::new(false), &|_| {}).await.unwrap();
        assert!(r.copied == 1 && s.file("sito/grande").unwrap() == b"corto", "{n} {r:?}");
        assert!(s.left() == 0 && s.notices.lock().unwrap().is_empty(), "{n} {:?}", s.notices);
    }
}

/// La linea cade a metà: con il nome vero non c'è mai un file a metà, e dopo si riprende.
#[tokio::test(flavor = "multi_thread")]
async fn caduta_a_meta() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("grande"), big(0)).unwrap();
    for (kind, cloud) in [(Kind::S3, false), (Kind::Dav, false), (Kind::Dav, true), (Kind::Ftp, false)] {
        let cut = || Some(AtomicUsize::new(2_000_000));
        let mut s = set(kind, Knobs { cut: cut(), cloud, ..Default::default() }, "").await;
        let c = s.dial().await.unwrap();
        let base = c.sftp().await.unwrap().canonicalize(".").await.unwrap().to_string_lossy().into_owned();
        s.put("prima", b"com'era");
        let mut t = Transfer::upload(vec![tmp.path().join("grande")], base.clone(), true, None);
        let r = tokio::time::timeout(Duration::from_secs(60), go(&mut t, &c, Answer::default())).await.unwrap();
        assert!(r.lost && r.copied == 0 && s.file("grande").is_none() && c.handle.is_closed(), "{r:?}");
        // Torna la linea: stesso posto, connessione nuova.
        let left = if kind == Kind::Ftp { cut() } else { None };
        let st = Arc::new(State { knobs: Knobs { cut: left, cloud, region: "us-east-1".into(), ..Default::default() }, root: s.st.root.clone(), ..Default::default() });
        let t2 = tls("localhost");
        s.session.port = start(kind, Some(t2.accept), st.clone(), false).await;
        (s.st, s.env.mode.roots) = (st, Some(t2.roots));
        let c = s.dial().await.unwrap();
        // Con FTP, se dovesse ricominciare, i byte non basterebbero e cadrebbe di nuovo. La verifica rilegge i primi.
        if kind == Kind::Ftp {
            s.st.knobs.cut.as_ref().unwrap().store(2_000_000 + 1_100_000, Ordering::SeqCst);
        }
        let r = go(&mut t, &c, Answer::default()).await;
        assert!(r.copied == 1 && !r.lost && s.file("grande").unwrap() == big(0) && s.left() == 0, "{r:?} {}", s.left());
    }
}

/// S3 a pezzi, intestazioni conservate, file interrotti che non lasciano nulla da pagare.
#[tokio::test(flavor = "multi_thread")]
async fn file_grandi_su_s3() {
    let tmp = tempfile::tempdir().unwrap();
    let data: Vec<u8> = big(1).into_iter().cycle().take(20 << 20).collect();
    std::fs::write(tmp.path().join("g"), &data).unwrap();
    let s = set(Kind::S3, Knobs::default(), "").await;
    let c = s.dial().await.unwrap();
    let r = go(&mut Transfer::upload(vec![tmp.path().join("g")], "/dati/casa".into(), true, None), &c, Answer::default()).await;
    assert!(r.copied == 1 && s.file("g").unwrap() == data && s.left() == 0, "{r:?}");
    assert_eq!(s.st.log.lock().unwrap().iter().filter(|l| l.contains("partNumber")).count(), 3);
    // Chi serve un sito da qui non deve perdere tipo e durata.
    let traits = vec![("content-type".to_string(), "text/html".to_string()), ("x-amz-meta-di".into(), "mario".into())];
    s.st.objects.lock().unwrap().insert("dati/casa/p.html".into(), (b"a".to_vec(), traits.clone()));
    let mark = files::read_text(&c, "/dati/casa/p.html").await.unwrap().mark;
    files::write_text(&c, "/dati/casa/p.html", "b", &mark, None, false).await.unwrap();
    assert_eq!(s.st.objects.lock().unwrap()["dati/casa/p.html"], (b"b".to_vec(), traits));
    // Annullato a metà.
    let stop = AtomicBool::new(false);
    let mut t = Transfer::upload(vec![tmp.path().join("g")], "/dati/casa/due".into(), true, None);
    let tell = |p: files::Progress| stop.store(p.done > 12 << 20, Ordering::SeqCst);
    let _ = t.run(&c, &stop, &Default::default(), &tell, &Answer::default()).await;
    for _ in 0..50 {
        if s.left() == 0 { break }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(s.left() == 0 && s.file("due/g").is_none());
    // Un file e una cartella con lo stesso nome: si vede la cartella, e lo si dice una volta.
    s.put("doppio", b"1");
    s.put("doppio/dentro", b"2");
    for _ in 0..2 {
        assert_eq!(files::list(&c, "/dati/casa").await.unwrap().entries.iter().filter(|e| e.name == "doppio").count(), 1);
    }
    assert_eq!(s.notices.lock().unwrap().len(), 1);
    // Dai contenitori.
    assert_eq!(files::list(&c, "/").await.unwrap().entries[0].name, "dati");
    assert!(c.sftp().await.unwrap().create_dir("/nuovo").await.is_err());
}

/// Un certificato sconosciuto passa solo con un sì, che vale per quel server e quel certificato.
#[tokio::test(flavor = "multi_thread")]
async fn certificati() {
    for kind in [Kind::S3, Kind::Dav, Kind::Ftp] {
        let mut s = set(kind, Knobs::default(), "").await;
        s.env.mode.roots = Some(tls("localhost").roots);
        // Nessuno guarda: no, senza chiedere e senza mandare la password.
        s.env.mode.automatic = true;
        let e = s.dial().await.err().unwrap();
        assert!(e.contains("autorità") && s.asked.lock().unwrap().is_empty() && s.st.saw("") == s.st.saw("AUTH"), "{e}");
        s.env.mode.automatic = false;
        s.dial().await.unwrap();
        assert!(matches!(&s.asked.lock().unwrap()[..], [a] if a.starts_with("certificate:") && a.contains("Impronta SHA-256")), "{:?}", s.asked);
        // Ricordato, anche quando nessuno guarda.
        s.env.mode.automatic = true;
        s.dial().await.unwrap();
        assert_eq!(s.asked.lock().unwrap().len(), 1);
        // Sulla stessa porta un altro certificato: non è più quello accettato.
        let old = s.session.port;
        s.session.port = start(kind, Some(tls("localhost").accept), s.st.clone(), false).await;
        let file = s.env.mode.trusted.with_file_name("places.json");
        let text = std::fs::read_to_string(&file).unwrap().replace(&old.to_string(), &s.session.port.to_string());
        std::fs::write(&file, text).unwrap();
        assert!(s.dial().await.is_err());
        s.env.mode.automatic = false;
        s.dial().await.unwrap();
        assert!(s.asked.lock().unwrap()[1].contains("ATTENZIONE"));
        // Un elenco rovinato è un errore, non un elenco vuoto: il sì non cancella gli altri.
        let good = std::fs::read(&file).unwrap();
        std::fs::write(&file, "{").unwrap();
        assert!(s.dial().await.err().unwrap().contains("è danneggiato"));
        assert_eq!((s.asked.lock().unwrap().len(), std::fs::read(&file).unwrap()), (2, b"{".to_vec()));
        std::fs::write(&file, good).unwrap();
        // Di un altro indirizzo.
        let t = tls("altrove.test");
        s.session.port = start(kind, Some(t.accept), s.st.clone(), false).await;
        (s.env.mode.roots, s.env.mode.automatic) = (Some(t.roots), true);
        let e = s.dial().await.err().unwrap();
        assert!(e.contains("altro indirizzo"), "{e}");
        // La persona dice di no.
        s.env.mode.automatic = false;
        s.env.ask = Arc::new(|_| Box::pin(async { None }));
        assert!(s.dial().await.err().unwrap().contains("non accettato"));
    }
}

/// In chiaro solo con il consenso, dato una volta; e mai al posto di TLS.
#[tokio::test(flavor = "multi_thread")]
async fn senza_cifratura() {
    for kind in [Kind::S3, Kind::Dav, Kind::Ftp] {
        let mut s = set(kind, Knobs::default(), "none").await;
        let yes = std::mem::replace(&mut s.env.ask, Arc::new(|_| Box::pin(async { None })));
        assert!(s.dial().await.is_err() && s.st.saw("") == 0);
        s.env.ask = yes;
        let c = s.dial().await.unwrap();
        assert!(c.place.as_ref().unwrap().open);
        s.dial().await.unwrap();
        assert!(matches!(&s.asked.lock().unwrap()[..], [a] if a.starts_with("open:") && a.contains("in chiaro")), "{:?}", s.asked);
    }
    let s = set(Kind::Ftp, Knobs { no_tls: true, ..Default::default() }, "").await;
    let e = s.dial().await.err().unwrap();
    assert!(e.contains("non è stata inviata") && s.st.saw("USER") == 0, "{e}");
}

/// La password di un luogo aperto si legge da dove è salvata, e con la cassaforte bloccata non resta in memoria.
#[tokio::test(flavor = "multi_thread")]
async fn cassaforte_bloccata() {
    for kind in [Kind::S3, Kind::Dav, Kind::Ftp] {
        let s = set(kind, Knobs::default(), "").await;
        s.put("x", b"ciao");
        // Ciò che c'è nella cassaforte, quante volte lo si legge, e che cosa scrive la persona.
        let (stored, reads) = (Arc::new(Mutex::new(Some(s.secret()))), Arc::new(AtomicUsize::new(0)));
        let (inside, n) = (stored.clone(), reads.clone());
        let mut env = s.env.clone();
        env.mode.secrets = Some(Arc::new(move |id, need, _| {
            assert!(id == "l" && need == ssh::Need::Secret);
            n.fetch_add(1, Ordering::SeqCst);
            let v = inside.lock().unwrap().clone().map(Into::into);
            Box::pin(async move { Ok(v) })
        }));
        let (hand, asked) = (Arc::new(Mutex::new(vec![])), Arc::new(Mutex::new(vec![])));
        let (h, a) = (hand.clone(), asked.clone());
        env.ask = Arc::new(move |q| {
            a.lock().unwrap().push(q.can_remember);
            let v: Option<String> = h.lock().unwrap().pop();
            Box::pin(async { v.map(|v| ssh::Answer { values: vec![v], remember: true }) })
        });
        let dial = || connect(vec![Hop { session: s.session.clone(), secret: None }], env.clone());
        let look = |c: Arc<Conn>| async move { files::list(&c, "").await.map(|l| l.entries.iter().any(|e| e.name == "x")) };
        // Un file aperto occupa il collegamento con cui si è entrati: anche FTP deve aprirne un altro.
        let busy = |c: Arc<Conn>| async move {
            let at = files::join(&files::list(&c, "").await.unwrap().path, "x");
            c.sftp().await.unwrap().open(at).await.unwrap()
        };

        let c = dial().await.unwrap();
        assert!(c.remember.lock().unwrap().is_empty() && look(c.clone()).await.unwrap());
        assert_eq!(reads.load(Ordering::SeqCst), 1);
        c.disconnect().await;

        let c = dial().await.unwrap();
        let _open = busy(c.clone()).await;
        env.mode.typed.lock();
        assert!(look(c.clone()).await.unwrap());
        assert_eq!((reads.load(Ordering::SeqCst), asked.lock().unwrap().len()), (3, 0));
        c.disconnect().await;

        // Chi non la sblocca la scrive a mano. Sbagliata, si può riscrivere; non si promette di ricordarla.
        let c = dial().await.unwrap();
        let _open = busy(c.clone()).await;
        env.mode.typed.lock();
        *stored.lock().unwrap() = None;
        *hand.lock().unwrap() = vec![s.secret(), "sbagliata".into()];
        assert!(look(c.clone()).await.is_err());
        assert!(look(c.clone()).await.unwrap());
        assert_eq!(*asked.lock().unwrap(), [false, false]);
        c.disconnect().await;

        // Rinunciare chiude il luogo: non lo si chiede a ogni richiesta.
        *stored.lock().unwrap() = Some(s.secret());
        let c = dial().await.unwrap();
        let _open = busy(c.clone()).await;
        env.mode.typed.lock();
        *stored.lock().unwrap() = None;
        let (a, b) = tokio::join!(look(c.clone()), look(c.clone()));
        assert!(a.is_err() && b.is_err() && c.handle.is_closed());
        assert_eq!(asked.lock().unwrap().len(), 3);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn password_e_strada() {
    for kind in [Kind::S3, Kind::Dav, Kind::Ftp] {
        // Sbagliata: si chiede, e dopo tre volte ci si ferma.
        let s = set(kind, Knobs::default(), "").await;
        let e = connect(vec![Hop { session: s.session.clone(), secret: Some("no".into()) }], s.env.clone()).await.err().unwrap();
        assert!(s.asked.lock().unwrap().len() == 3 && (e.contains("non accettata") || e.contains("sbagliata")), "{e}");
        // Giusta: si ricorda solo quella, e solo se la persona vuole.
        let right = s.secret();
        let ask: ssh::AskFn = Arc::new(move |_| { let v = vec![right.clone()]; Box::pin(async { Some(ssh::Answer { values: v, remember: true }) }) });
        let c = connect(vec![Hop { session: s.session.clone(), secret: None }], Env { ask, ..s.env.clone() }).await.unwrap();
        assert_eq!(*c.remember.lock().unwrap(), [("l".to_string(), s.secret())]);
        // Da un proxy passa tutto, dati di FTP compresi.
        let (port, count) = server::socks().await;
        let mut s = set(kind, Knobs::default(), "").await;
        s.session.proxy = serde_json::from_value(serde_json::json!({ "kind": "socks5", "host": "127.0.0.1", "port": port })).unwrap();
        s.put("x", b"ciao");
        let c = s.dial().await.unwrap();
        let base = files::list(&c, "").await.unwrap().path;
        assert_eq!(files::read_text(&c, &files::join(&base, "x")).await.unwrap().text, "ciao");
        assert!(count.load(Ordering::SeqCst) >= if kind == Kind::Ftp { 3 } else { 1 });
    }
}

/// Una password scritta a mano non va allo stesso indirizzo per un'altra strada: lì può esserci un altro computer.
#[tokio::test(flavor = "multi_thread")]
async fn password_scritta_e_altra_strada() {
    for kind in [Kind::S3, Kind::Dav, Kind::Ftp] {
        let mut s = set(kind, Knobs::default(), "").await;
        let (right, times) = (s.secret(), Arc::new(AtomicUsize::new(0)));
        let n = times.clone();
        s.env.ask = Arc::new(move |_| {
            n.fetch_add(1, Ordering::SeqCst);
            let v = vec![right.clone()];
            Box::pin(async { Some(ssh::Answer { values: v, remember: false }) })
        });
        // Riconnettendosi vale ciò che si è già scritto.
        s.env.mode.again = true;
        let dial = |s: &Set| connect(vec![Hop { session: s.session.clone(), secret: None }], s.env.clone());
        for _ in 0..2 {
            dial(&s).await.unwrap();
            assert_eq!(times.load(Ordering::SeqCst), 1);
        }
        let (port, _) = server::socks().await;
        s.session.proxy = serde_json::from_value(serde_json::json!({ "kind": "socks5", "host": "127.0.0.1", "port": port })).unwrap();
        dial(&s).await.unwrap();
        assert_eq!(times.load(Ordering::SeqCst), 2);
    }
}

/// Una dimensione che manca non è un file vuoto.
#[tokio::test(flavor = "multi_thread")]
async fn dimensione_non_detta() {
    for kind in [Kind::S3, Kind::Dav, Kind::Ftp] {
        let s = set(kind, Knobs { mute: true, ..Default::default() }, "").await;
        s.put("x", b"ciao");
        let c = s.dial().await.unwrap();
        let l = files::list(&c, "").await.unwrap();
        assert!(l.entries.is_empty() && s.notices.lock().unwrap().len() == 1, "{:?} {:?}", l.entries, s.notices);
        let (sftp, x) = (c.sftp().await.unwrap(), files::join(&l.path, "x"));
        assert!(sftp.metadata(x.as_str()).await.is_err());
        // Il nome resta occupato.
        assert_ne!(files::write_text(&c, &x, "altro", "", None, false).await.ok().map(|w| w.state), Some("saved"));
        assert_eq!(s.file("x").unwrap(), b"ciao");
        // FTP cambia il nome senza copiare: la dimensione non serve.
        assert!(kind == Kind::Ftp || sftp.rename(x, files::join(&l.path, "y")).await.is_err() && s.file("x").is_some() && s.file("y").is_none());
    }
}

/// Una riga che non si capisce può essere proprio il file cercato: il suo nome non è libero.
#[tokio::test(flavor = "multi_thread")]
async fn righe_illeggibili_in_un_elenco_ftp() {
    let s = set(Kind::Ftp, Knobs { old: true, german: true, ..Default::default() }, "").await;
    for n in ["normale", "tedesco1", "tedesco2", "tedesco3"] {
        s.put(n, b"ORIGINALE");
    }
    let c = s.dial().await.unwrap();
    let base = files::list(&c, "").await.unwrap().path;
    let at = |n: &str| files::join(&base, n);
    assert_ne!(files::write_text(&c, &at("tedesco1"), "nuovo", "", None, false).await.ok().map(|w| w.state), Some("saved"));
    let e = c.sftp().await.unwrap().rename(at("normale"), at("tedesco2")).await.err().map(|e| e.to_string());
    assert!(e.as_ref().is_some_and(|e| e.contains("non si capisce")), "{e:?}");
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("tedesco3"), "copiato").unwrap();
    let r = go(&mut Transfer::upload(vec![tmp.path().join("tedesco3")], base.clone(), true, None), &c, Answer::default()).await;
    assert_eq!(r.copied, 0, "{r:?}");
    for n in ["normale", "tedesco1", "tedesco2", "tedesco3"] {
        assert_eq!(s.file(n).unwrap(), b"ORIGINALE", "{n}");
    }
    // Un nome che non compare in nessuna riga è libero davvero.
    assert_eq!(files::write_text(&c, &at("nuovo"), "ciao", "", None, false).await.unwrap().state, "saved");
    c.sftp().await.unwrap().rename(at("normale"), at("altro")).await.unwrap();
    assert!(s.file("altro").is_some() && s.file("nuovo").unwrap() == b"ciao");
}

/// Un elenco che non finisce, o fatto di briciole, si ferma con un errore e non riempie la memoria.
#[tokio::test(flavor = "multi_thread")]
async fn elenchi_senza_fine() {
    let s = set(Kind::S3, Knobs { endless: true, ..Default::default() }, "").await;
    let c = s.dial().await.unwrap();
    let e = tokio::time::timeout(Duration::from_secs(90), files::list(&c, "")).await.expect("l'elenco non finisce").err().unwrap();
    assert!(e.contains("troppi elementi"), "{e}");
    let s = set(Kind::Ftp, Knobs { crumbs: true, ..Default::default() }, "").await;
    let c = s.dial().await.unwrap();
    let e = files::list(&c, "").await.err().unwrap();
    assert!(e.contains("troppo lunga"), "{e}");
}

/// Chiusa la scheda, i pezzi di un file mai finito si tolgono lo stesso: si pagano. Anche da un proxy.
#[tokio::test(flavor = "multi_thread")]
async fn scheda_chiusa_a_meta_su_s3() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("g"), big(1).into_iter().cycle().take(60 << 20).collect::<Vec<u8>>()).unwrap();
    for proxy in [false, true] {
        let mut s = set(Kind::S3, Knobs::default(), "").await;
        if proxy {
            s.session.proxy = serde_json::from_value(serde_json::json!({ "kind": "socks5", "host": "127.0.0.1", "port": server::socks().await.0 })).unwrap();
        }
        let c = s.dial().await.unwrap();
        let (c2, from) = (c.clone(), tmp.path().join("g"));
        let copy = tokio::spawn(async move { go(&mut Transfer::upload(vec![from], "/dati/casa".into(), true, None), &c2, Answer::default()).await });
        for _ in 0..1000 {
            if s.st.uploads.lock().unwrap().values().any(|u| u.len() >= 2) { break }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(s.left(), 1);
        c.disconnect().await;
        // Già fatto quando la chiusura è finita: dopo può non esserci più la strada, o l'app.
        assert_eq!((s.left(), s.st.log.lock().unwrap().iter().filter(|l| l.starts_with("DELETE")).count()), (0, 1), "proxy {proxy}");
        assert!(copy.await.unwrap().copied == 0 && s.file("g").is_none());
    }
}

/// Con la cassaforte bloccata la chiave non c'è più: i pezzi restano sul servizio, e la persona lo sa.
#[tokio::test(flavor = "multi_thread")]
async fn cassaforte_bloccata_a_meta_di_un_caricamento() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("g"), big(1).into_iter().cycle().take(60 << 20).collect::<Vec<u8>>()).unwrap();
    let s = set(Kind::S3, Knobs::default(), "").await;
    let stored = Arc::new(Mutex::new(Some(s.secret())));
    let inside = stored.clone();
    let mut env = s.env.clone();
    env.mode.secrets = Some(Arc::new(move |_, _, _| {
        let v = inside.lock().unwrap().clone().map(Into::into);
        Box::pin(async move { Ok(v) })
    }));
    env.ask = Arc::new(|_| Box::pin(async { None }));
    let c = connect(vec![Hop { session: s.session.clone(), secret: None }], env.clone()).await.unwrap();
    let (c2, from) = (c.clone(), tmp.path().join("g"));
    let copy = tokio::spawn(async move { go(&mut Transfer::upload(vec![from], "/dati/casa".into(), true, None), &c2, Answer::default()).await });
    for _ in 0..1000 {
        if s.st.uploads.lock().unwrap().values().any(|u| u.len() >= 2) { break }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    *stored.lock().unwrap() = None;
    env.mode.typed.lock();
    assert!(copy.await.unwrap().copied == 0);
    c.disconnect().await;
    assert_eq!(s.left(), 1);
    let told = s.notices.lock().unwrap().clone();
    assert!(matches!(&told[..], [n] if n.contains("rimasto a metà") && n.contains("/dati/casa/g")), "{told:?}");
}

/// Il sì a una linea in chiaro vale per quella strada: per un'altra può esserci un altro computer, e un'altra rete.
#[tokio::test(flavor = "multi_thread")]
async fn in_chiaro_per_un_altra_strada() {
    for kind in [Kind::S3, Kind::Dav, Kind::Ftp] {
        let mut s = set(kind, Knobs::default(), "none").await;
        let direct = s.session.proxy.clone();
        s.session.proxy = serde_json::from_value(serde_json::json!({ "kind": "socks5", "host": "127.0.0.1", "port": server::socks().await.0 })).unwrap();
        for _ in 0..2 {
            s.dial().await.unwrap();
            assert_eq!(s.asked.lock().unwrap().len(), 1);
        }
        s.session.proxy = direct;
        let (yes, before) = (std::mem::replace(&mut s.env.ask, Arc::new(|_| Box::pin(async { None }))), s.st.saw(""));
        assert!(s.dial().await.err().is_some_and(|e| e.contains("non accettata")) && s.st.saw("") == before);
        s.env.ask = yes;
        s.dial().await.unwrap();
        assert_eq!(s.asked.lock().unwrap().len(), 2);
    }
}

/// WebDAV con il vero Apache, dove c'è: macOS lo ha già.
#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn webdav_di_apache() {
    use std::os::unix::process::CommandExt;
    let modules = Path::new("/usr/libexec/apache2");
    if !Path::new("/usr/sbin/httpd").exists() || !modules.join("mod_dav_fs.so").exists() {
        return;
    }
    struct Stop(std::process::Child);
    impl Drop for Stop {
        fn drop(&mut self) {
            // Così si ferma anche chi ha avviato lui.
            let _ = std::process::Command::new("kill").arg(self.0.id().to_string()).status();
            let _ = self.0.wait();
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let at = tmp.path().canonicalize().unwrap();
    std::fs::create_dir_all(at.join("www/casa")).unwrap();
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let load: String = [("mpm_prefork", "mpm_prefork"), ("authz_core", "authz_core"), ("authz_host", "authz_host"), ("unixd", "unixd"), ("dav", "dav"), ("dav_fs", "dav_fs")].iter()
        .filter(|(f, _)| modules.join(format!("mod_{f}.so")).exists())
        .map(|(f, m)| format!("LoadModule {m}_module {}/mod_{f}.so\n", modules.display())).collect();
    let d = at.display();
    std::fs::write(at.join("c.conf"), format!("{load}ServerName localhost\nListen 127.0.0.1:{port}\nServerRoot {d}\nPidFile {d}/pid\nErrorLog {d}/log\nMutex file:{d}\nDocumentRoot {d}/www\nDavLockDB {d}/lock\n<Directory {d}/www>\nDav On\nRequire all granted\n</Directory>\n")).unwrap();
    // In un gruppo suo: fermandosi, Apache ferma tutto il gruppo in cui si trova.
    let mut child = Stop(std::process::Command::new("/usr/sbin/httpd").args(["-DFOREGROUND", "-f"]).arg(at.join("c.conf")).process_group(0).spawn().unwrap());
    for _ in 0..100 {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() { break }
        assert!(child.0.try_wait().unwrap().is_none(), "{}", std::fs::read_to_string(at.join("log")).unwrap_or_default());
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let mut s = set(Kind::Dav, Knobs::default(), "none").await;
    (s.session.host, s.session.port, s.session.user) = ("127.0.0.1".into(), port, String::new());
    let c = s.dial().await.unwrap();
    let src = at.join("sito");
    tree(&src);
    let r = go(&mut Transfer::upload(vec![src.clone()], "/casa".into(), true, None), &c, Answer::default()).await;
    assert!(r.copied == 16 && r.failed.is_empty(), "{r:?}");
    same(&src, &at.join("www/casa/sito"));
    let r = go(&mut Transfer::upload(vec![src.clone()], "/casa".into(), true, None), &c, Answer { rest: Some(Exists::Replace), ..Default::default() }).await;
    assert!(r.copied == 16 && r.failed.is_empty() && r.ask.is_empty(), "{r:?}");
    std::fs::create_dir(at.join("qui")).unwrap();
    let r = go(&mut Transfer::download(vec!["/casa/sito".into()], at.join("qui"), true), &c, Answer::default()).await;
    assert!(r.copied == 16, "{r:?}");
    same(&src, &at.join("qui/sito"));
    let sftp = c.sftp().await.unwrap();
    assert!(sftp.rename("/casa/sito/grande", "/casa/sito/sotto cartella/f 1").await.is_err() && sftp.create_dir("/casa/sito").await.is_err());
    sftp.rename("/casa/sito", "/casa/è un'altra & via").await.unwrap();
    assert!(at.join("www/casa/è un'altra & via/grande").exists() && sftp.remove_dir("/casa/è un'altra & via").await.is_err());
    files::delete(&c, "/casa/è un'altra & via").await.unwrap();
    assert_eq!(std::fs::read_dir(at.join("www/casa")).unwrap().filter(|e| e.as_ref().unwrap().file_name() != ".DAV").count(), 0);
}
