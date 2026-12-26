//! Server senza SFTP: le stesse operazioni passano dalla shell. Un piccolo server russh esegue
//! davvero gli script con `sh`, anche con i soli comandi di un dispositivo piccolo.
#![cfg(unix)]

mod finto;

use std::collections::HashMap;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use finto::{big, go, remember};
use russh::server::{Auth, ChannelOpenHandle, Msg, Session as Ssh};
use russh::{Channel, ChannelId, ChannelOpenFailure};
use shellhen_lib::queue::{Answer, Control, Exists, Transfer};
use shellhen_lib::ssh::{connect, Conn, Env, Hop};
use shellhen_lib::store::Session;
use shellhen_lib::{admin, files, past, sync};
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;
use tokio::sync::Notify;

/// Che cosa sa fare il server.
#[derive(Clone, Default)]
struct Kind {
    /// Cartella con i soli comandi permessi; vuota = quelli del sistema.
    path: Option<PathBuf>,
    /// Il comando `sftp-server` manca: la richiesta è accettata, e poi non risponde nessuno.
    missing: bool,
    /// Sessioni insieme, come `MaxSessions`.
    sessions: Option<usize>,
    /// Taglia la linea dopo questi byte ricevuti in scrittura.
    cut: Option<usize>,
    /// Testo stampato all'avvio dalla shell.
    noise: bool,
}

struct Server {
    kind: Kind,
    home: PathBuf,
    channels: HashMap<ChannelId, Channel<Msg>>,
    open: Arc<AtomicUsize>,
    got: Arc<AtomicUsize>,
    cut: Arc<Notify>,
}

impl russh::server::Handler for Server {
    type Error = russh::Error;

    async fn auth_password(&mut self, _: &str, _: &str) -> Result<Auth, Self::Error> {
        Ok(Auth::Accept)
    }

    async fn channel_open_session(&mut self, channel: Channel<Msg>, reply: ChannelOpenHandle, _: &mut Ssh) -> Result<(), Self::Error> {
        if self.kind.sessions.is_some_and(|m| self.open.load(Ordering::SeqCst) >= m) {
            reply.reject(ChannelOpenFailure::ConnectFailed).await;
            return Ok(());
        }
        self.open.fetch_add(1, Ordering::SeqCst);
        self.channels.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    async fn subsystem_request(&mut self, id: ChannelId, _: &str, session: &mut Ssh) -> Result<(), Self::Error> {
        self.channels.remove(&id);
        self.open.fetch_sub(1, Ordering::SeqCst);
        if !self.kind.missing {
            // Come OpenSSH: rifiuta, e lascia aperto il canale.
            return session.channel_failure(id);
        }
        session.channel_success(id)?;
        session.exit_status_request(id, 127)?;
        session.close(id)
    }

    async fn exec_request(&mut self, id: ChannelId, data: &[u8], session: &mut Ssh) -> Result<(), Self::Error> {
        session.channel_success(id)?;
        let mut cmd = tokio::process::Command::new("/bin/sh");
        cmd.arg("-c").arg(String::from_utf8(data.into()).unwrap()).current_dir(&self.home).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        if let Some(p) = &self.kind.path {
            cmd.env("PATH", p);
        }
        let mut child = cmd.spawn().unwrap();
        let (mut r, w) = self.channels.remove(&id).unwrap().split();
        let (mut stdin, mut out, mut err) = (child.stdin.take(), child.stdout.take().unwrap(), child.stderr.take().unwrap());
        let (open, got, cut, max, noise) = (self.open.clone(), self.got.clone(), self.cut.clone(), self.kind.cut, self.kind.noise);
        tokio::spawn(async move {
            let feed = async {
                loop {
                    match r.wait().await {
                        Some(russh::ChannelMsg::Data { data }) => {
                            if got.fetch_add(data.len(), Ordering::SeqCst) + data.len() > max.unwrap_or(usize::MAX) {
                                cut.notify_one();
                                // Il comando non sa subito che la linea è caduta: finisce di scrivere ciò che aveva.
                                for some in data.chunks(data.len() / 12 + 1) {
                                    tokio::time::sleep(Duration::from_millis(50)).await;
                                    if let Some(s) = &mut stdin { let _ = s.write_all(some).await; }
                                }
                                std::future::pending::<()>().await;
                            }
                            if let Some(s) = &mut stdin {
                                if s.write_all(&data).await.is_err() {
                                    stdin = None;
                                }
                            }
                        }
                        Some(russh::ChannelMsg::Eof) => stdin = None,
                        None | Some(russh::ChannelMsg::Close) => return,
                        _ => {}
                    }
                }
            };
            let run = async {
                if noise {
                    let _ = w.data(&b"Benvenuto!\nsenza a capo"[..]).await;
                }
                let (mut a, mut b) = (w.make_writer(), w.make_writer_ext(Some(1)));
                let _ = tokio::join!(tokio::io::copy(&mut out, &mut a), tokio::io::copy(&mut err, &mut b));
                child.wait().await.unwrap().code().unwrap_or(255) as u32
            };
            tokio::pin!(feed, run);
            let code = tokio::select! {
                c = &mut run => Some(c),
                _ = feed => None,
            };
            if let Some(c) = code {
                let _ = w.exit_status(c).await;
            }
            open.fetch_sub(1, Ordering::SeqCst);
            let _ = w.eof().await;
            let _ = w.close().await;
        });
        Ok(())
    }
}

async fn conn(home: &Path, kind: Kind) -> Arc<Conn> {
    let mut config = russh::server::Config::default();
    config.keys = vec![russh::keys::PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519).unwrap()];
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let cut = Arc::new(Notify::new());
    let server = Server { kind, home: home.into(), channels: HashMap::new(), open: Default::default(), got: Default::default(), cut: cut.clone() };
    tokio::spawn(async move {
        let (stream, _) = l.accept().await.unwrap();
        let (_handle, session) = russh::server::start_stream(Arc::new(config), stream, server).await.unwrap();
        tokio::select! { _ = session => {} _ = cut.notified() => {} }
    });
    let dir = tempfile::tempdir().unwrap();
    let ask = Arc::new(|_| Box::pin(async { Some(shellhen_lib::ssh::Answer { values: vec!["".into()], remember: false }) }) as _);
    let env = Env { ask, known_hosts: dir.path().join("known"), use_agent: false, notice: Arc::new(|n| panic!("{n}")), mode: Default::default() };
    let session = Session { id: "p".into(), host: "127.0.0.1".into(), port, user: "u".into(), auth: "password".into(), ..Default::default() };
    connect(vec![Hop { session, secret: Some("x".into()) }], env).await.unwrap()
}

/// Solo i comandi di un dispositivo piccolo: niente `stat` e niente `readlink`.
fn small(dir: &Path) -> PathBuf {
    let bin = dir.join("bin");
    std::fs::create_dir(&bin).unwrap();
    for c in ["cat", "ls", "mv", "rm", "ln", "dd", "chmod", "chown", "mkdir", "rmdir", "touch", "date", "wc", "head", "sh"] {
        let find = |c: &str| ["/bin", "/usr/bin", "/usr/sbin"].iter().map(|d| Path::new(d).join(c)).find(|p| p.exists());
        // dash è parente della shell di busybox, e più severa di bash.
        let from = find(if c == "sh" { "dash" } else { c }).or_else(|| find(c)).unwrap();
        std::os::unix::fs::symlink(from, bin.join(c)).unwrap();
    }
    bin
}

/// Ogni caso con i comandi del sistema e con quelli di un dispositivo piccolo.
fn kinds(dir: &Path) -> Vec<Kind> {
    vec![Kind::default(), Kind { path: Some(small(dir)), missing: true, noise: true, ..Default::default() }]
}

fn left(dir: &Path) -> usize {
    std::fs::read_dir(dir).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().contains(".shellhen-")).count()
}

#[tokio::test(flavor = "multi_thread")]
async fn le_stesse_operazioni_senza_sftp() {
    let tmp = tempfile::tempdir().unwrap();
    let tmp = tmp.path().canonicalize().unwrap();
    for (n, kind) in kinds(&tmp).into_iter().enumerate() {
        let home = tmp.join(format!("casa{n}"));
        std::fs::create_dir(&home).unwrap();
        let c = conn(&home, kind).await;
        let base = files::list(&c, "").await.unwrap();
        assert!(c.by_shell() && base.path == home.to_str().unwrap() && base.entries.is_empty(), "{}", base.path);
        let base = base.path;

        // Nomi difficili, link, permessi, date.
        let odd = ["è strano", "a\nb", "$(touch x)", "'apici'", "-n", "*", ".nascosto", "x"];
        for name in odd {
            std::fs::write(home.join(name), name).unwrap();
        }
        std::os::unix::fs::symlink("x", home.join("link")).unwrap();
        std::os::unix::fs::symlink("manca", home.join("rotto")).unwrap();
        std::fs::create_dir(home.join("vuota")).unwrap();
        std::os::unix::fs::symlink("vuota", home.join("porta")).unwrap();
        for i in 0..250 {
            std::fs::write(home.join("vuota").join(i.to_string()), "").unwrap();
        }
        files::chmod(&c, &files::join(&base, "x"), 0o640).await.unwrap();
        let l = files::list(&c, &base).await.unwrap().entries;
        assert_eq!(l.len(), odd.len() + 4, "{l:?}");
        for name in odd {
            let e = l.iter().find(|e| e.name == name).unwrap_or_else(|| panic!("{name:?} {l:?}"));
            let m = std::fs::metadata(home.join(name)).unwrap();
            assert_eq!((e.size, e.mtime, e.mode), (m.len(), Some(m.mtime() as u32), Some(m.mode() & 0o7777)), "{name}");
        }
        let of = |n: &str| l.iter().find(|e| e.name == n).map(|e| (e.is_dir, e.is_link)).unwrap();
        assert_eq!([of("link"), of("rotto"), of("vuota"), of("porta")], [(false, true), (false, true), (true, false), (true, true)]);
        assert_eq!(files::list(&c, &files::join(&base, "porta")).await.unwrap().path, files::join(&base, "vuota"));
        assert_eq!(files::list(&c, &files::join(&base, "vuota")).await.unwrap().entries.len(), 250);
        assert!(files::list(&c, "/manca/davvero").await.is_err());

        // Editor: un file nuovo, uno cambiato da altri, uno che c'è già.
        let f = files::join(&base, "nota.txt");
        let one = files::write_text(&c, &f, "uno", "", None, false).await.unwrap();
        assert_eq!((one.state, std::fs::read_to_string(&f).unwrap().as_str()), ("saved", "uno"));
        std::fs::set_permissions(&f, PermissionsExt::from_mode(0o600)).unwrap();
        assert_eq!(files::write_text(&c, &f, "due", &one.mark, None, false).await.unwrap().state, "saved");
        assert_eq!((files::read_text(&c, &f).await.unwrap().text.as_str(), std::fs::metadata(&f).unwrap().mode() & 0o777), ("due", 0o600));
        assert_eq!(files::write_text(&c, &f, "tre", &one.mark, None, false).await.unwrap().state, "changed");
        assert_eq!(files::write_text(&c, &f, "", "", None, false).await.unwrap().state, "exists");

        // Rinominare non copre mai un altro file.
        let sftp = c.sftp().await.unwrap();
        assert!(sftp.rename(f.as_str(), files::join(&base, "x")).await.is_err());
        sftp.rename(f.as_str(), files::join(&base, "-altro")).await.unwrap();
        sftp.rename(files::join(&base, "vuota"), files::join(&base, "piena")).await.unwrap();
        assert!(!Path::new(&f).exists() && home.join("-altro").exists() && home.join("piena/7").exists());
        assert!(sftp.create_dir(files::join(&base, "piena")).await.is_err() && sftp.create_dir("/manca/x").await.is_err());

        // L'eliminazione non segue i link.
        std::os::unix::fs::symlink("../x", home.join("piena/fuori")).unwrap();
        files::delete(&c, &files::join(&base, "piena")).await.unwrap();
        assert!(!home.join("piena").exists() && home.join("x").exists());
        assert!(files::delete(&c, &files::join(&base, "piena")).await.is_err());
    }
}

/// Come amministratore si passa sempre dai comandi: senza quelli che servono lo si dice, invece di
/// mostrare una cartella vuota. `id` è finto e dice root: nessun `sudo` viene chiamato.
#[tokio::test(flavor = "multi_thread")]
async fn amministratore_senza_sftp() {
    let tmp = tempfile::tempdir().unwrap();
    let tmp = tmp.path().canonicalize().unwrap();
    let (home, bin) = (tmp.join("casa"), small(&tmp));
    std::fs::create_dir(&home).unwrap();
    std::fs::write(bin.join("id"), "#!/bin/sh\necho 0\n").unwrap();
    std::fs::set_permissions(bin.join("id"), PermissionsExt::from_mode(0o755)).unwrap();
    std::fs::write(home.join("nota"), "uno").unwrap();
    let c = conn(&home, Kind { path: Some(bin.clone()), ..Default::default() }).await;
    let base = files::list(&c, "").await.unwrap().path;
    assert!(c.by_shell());
    let e = admin::list(&c, &base).await.err().unwrap();
    assert!(e.contains("mancano i comandi"), "{e}");

    for t in ["stat", "find", "readlink", "cp"] {
        let from = ["/usr/bin", "/bin"].iter().map(|d| Path::new(d).join(t)).find(|p| p.exists()).unwrap();
        std::os::unix::fs::symlink(from, bin.join(t)).unwrap();
    }
    assert_eq!(admin::list(&c, &base).await.unwrap().entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["nota"]);
    let f = files::join(&base, "nota");
    let t = admin::read_text(&c, &f).await.unwrap();
    assert_eq!(admin::write_as(&c, &f, "due", "utf-8", &t.mark, None).await.unwrap().state, "saved");
    admin::change(&c, "rename", &f, &files::join(&base, "altra"), 0).await.unwrap();
    assert_eq!(std::fs::read_to_string(home.join("altra")).unwrap(), "due");
}

fn tree(dir: &Path) {
    std::fs::create_dir_all(dir.join("sotto/vuota")).unwrap();
    std::fs::write(dir.join("grande"), big(0)).unwrap();
    std::fs::write(dir.join("sotto/è"), "ciao").unwrap();
    for i in 0..40 {
        std::fs::write(dir.join(format!("sotto/{i}")), i.to_string()).unwrap();
    }
    std::fs::set_permissions(dir.join("sotto/7"), PermissionsExt::from_mode(0o750)).unwrap();
    let old = std::time::UNIX_EPOCH + Duration::from_secs(1_600_000_000);
    std::fs::File::options().write(true).open(dir.join("grande")).unwrap().set_modified(old).unwrap();
}

fn same(a: &Path, b: &Path) {
    assert!(std::fs::read(a.join("grande")).unwrap() == std::fs::read(b.join("grande")).unwrap());
    let of = |p: &Path| std::fs::metadata(p).map(|m| (m.mtime(), m.mode())).unwrap();
    assert_eq!((of(&a.join("grande")), of(&a.join("sotto/7"))), (of(&b.join("grande")), of(&b.join("sotto/7"))));
    for i in 0..40 {
        assert_eq!(std::fs::read_to_string(b.join(format!("sotto/{i}"))).unwrap(), i.to_string());
    }
    assert!(b.join("sotto/vuota").is_dir() && left(b) + left(&b.join("sotto")) == 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn coda_senza_sftp() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("sito");
    tree(&src);
    let mut all = kinds(tmp.path());
    // Un server che concede poche sessioni: si va più piano, senza errori.
    all.push(Kind { sessions: Some(3), ..Default::default() });
    for (n, kind) in all.into_iter().enumerate() {
        let (home, here) = (tmp.path().join(format!("casa{n}")), tmp.path().join(format!("qui{n}")));
        std::fs::create_dir(&home).unwrap();
        std::fs::create_dir(&here).unwrap();
        let c = conn(&home, kind).await;
        let base = home.to_str().unwrap().to_string();
        let mut t = Transfer::upload(vec![src.clone()], base.clone(), true, None);
        let r = go(&mut t, &c, Answer::default()).await;
        assert!(r.copied == 42 && r.failed.is_empty() && !r.lost, "{n} {r:?}");
        same(&src, &home.join("sito"));

        // Di nuovo: ci sono già, e si sostituiscono conservando la versione di prima.
        std::fs::write(home.join("sito/sotto/3"), "vecchio").unwrap();
        let data = tempfile::tempdir().unwrap();
        remember(&c, data.path(), Ok([1; 32]));
        let mut t = Transfer::upload(vec![src.join("sotto/3")], files::join(&base, "sito/sotto"), true, None);
        assert_eq!(go(&mut t, &c, Answer::default()).await.clash.len(), 1);
        let r = go(&mut t, &c, Answer { rest: Some(Exists::Replace), ..Default::default() }).await;
        assert!(r.copied == 1 && r.failed.is_empty(), "{r:?}");
        let line = past::timeline(&c, &files::join(&base, "sito/sotto/3"), false).await.unwrap();
        assert_eq!(past::text(&c, &line.path, line.versions[0].at).await.unwrap().as_deref(), Some("vecchio"));

        let mut t = Transfer::download(vec![files::join(&base, "sito")], here.clone(), true);
        let r = go(&mut t, &c, Answer::default()).await;
        assert!(r.copied == 42 && r.failed.is_empty(), "{n} {r:?}");
        same(&src, &here.join("sito"));
        let p = sync::plan(&c, src.to_str().unwrap(), &files::join(&base, "sito"), true, vec![], &AtomicBool::new(false)).await.unwrap();
        assert!(p.changes.is_empty(), "le date devono tornare uguali: {}", p.changes.len());
    }
}

/// Tra un server con SFTP e uno senza, nei due versi, passando dalla stessa coda.
#[tokio::test(flavor = "multi_thread")]
async fn copia_tra_server_senza_sftp() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("uno/sito");
    tree(&src);
    let (one, two) = (tmp.path().join("uno"), tmp.path().join("due"));
    std::fs::create_dir(&two).unwrap();
    let (a, b) = (conn(&one, Kind::default()).await, conn(&two, Kind::default()).await);
    let disk = finto::shared(finto::Disk::new());
    let mid = finto::connected(&disk).await;
    let (never, ctl) = (AtomicBool::new(false), Control::default());
    let mut t = Transfer::between(vec![src.to_str().unwrap().into()], "/".into(), true, None);
    let r = t.run_from(&mid, &a, &never, &ctl, &|_| {}, &Answer::default()).await.unwrap();
    assert!(r.copied == 42 && r.failed.is_empty() && !r.lost, "{r:?}");
    let mut t = Transfer::between(vec!["/sito".into()], two.to_str().unwrap().into(), true, None);
    let r = t.run_from(&b, &mid, &never, &ctl, &|_| {}, &Answer::default()).await.unwrap();
    assert!(r.copied == 42 && r.failed.is_empty() && !r.lost, "{r:?}");
    same(&src, &two.join("sito"));
}

/// La linea cade a metà: si riprende da dove era arrivata, e il file è giusto.
#[tokio::test(flavor = "multi_thread")]
async fn ripresa_senza_sftp() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("grande"), big(0)).unwrap();
    for (n, kind) in kinds(tmp.path()).into_iter().enumerate() {
        let home = tmp.path().join(format!("casa{n}"));
        std::fs::create_dir(&home).unwrap();
        let c = conn(&home, Kind { cut: Some(2_000_000), ..kind.clone() }).await;
        let mut t = Transfer::upload(vec![tmp.path().join("grande")], home.to_str().unwrap().into(), true, None);
        let r = go(&mut t, &c, Answer::default()).await;
        assert!(r.lost && !home.join("grande").exists() && left(&home) == 1, "{r:?}");
        // Se dovesse ricominciare, i byte non basterebbero e cadrebbe di nuovo.
        let c = conn(&home, Kind { cut: Some(2_000_000), ..kind }).await;
        let r = go(&mut t, &c, Answer::default()).await;
        assert!(r.copied == 1 && !r.lost && left(&home) == 0, "{r:?}");
        assert!(std::fs::read(home.join("grande")).unwrap() == big(0));
    }
}

/// Ciò che non si può fare è un errore con il suo motivo, e non lascia nulla a metà.
#[tokio::test(flavor = "multi_thread")]
async fn rifiuti_senza_sftp() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("casa");
    std::fs::create_dir_all(home.join("chiusa")).unwrap();
    std::fs::write(home.join("segreto"), "x").unwrap();
    std::fs::write(tmp.path().join("a"), "a").unwrap();
    std::fs::set_permissions(home.join("segreto"), PermissionsExt::from_mode(0)).unwrap();
    std::fs::set_permissions(home.join("chiusa"), PermissionsExt::from_mode(0o555)).unwrap();
    // root può tutto: per lui il caso non esiste.
    if std::fs::read(home.join("segreto")).is_ok() {
        return;
    }
    let c = conn(&home, Kind::default()).await;
    let base = home.to_str().unwrap().to_string();
    let e = files::read_text(&c, &files::join(&base, "segreto")).await.unwrap_err();
    assert!(e.contains("Permission denied"), "{e}");
    let never = AtomicBool::new(false);
    let e = files::upload(&c, &[tmp.path().join("a")], &files::join(&base, "chiusa"), &Default::default(), &never, &|_| {}).await.unwrap_err();
    assert!(e.contains("Permission denied"), "{e}");
    let mut t = Transfer::download(vec![files::join(&base, "segreto"), files::join(&base, "manca")], tmp.path().into(), true);
    let r = go(&mut t, &c, Answer::default()).await;
    assert_eq!((r.copied, r.failed.len()), (0, 2), "{r:?}");
    std::fs::set_permissions(home.join("chiusa"), PermissionsExt::from_mode(0o755)).unwrap();
}

/// Senza SFTP e senza i comandi che servono lo si dice subito, invece di aspettare.
#[tokio::test]
async fn ne_sftp_ne_comandi() {
    let tmp = tempfile::tempdir().unwrap();
    let nothing = tmp.path().join("bin");
    std::fs::create_dir(&nothing).unwrap();
    let c = conn(tmp.path(), Kind { path: Some(nothing), ..Default::default() }).await;
    let start = std::time::Instant::now();
    let e = files::list(&c, "").await.err().unwrap();
    assert!(e.contains("SFTP non disponibile") && start.elapsed() < Duration::from_secs(5), "{e} {:?}", start.elapsed());
}

/// Un a capo alla fine del nome conta: senza, sarebbe un'altra cartella.
#[tokio::test(flavor = "multi_thread")]
async fn cartella_con_un_a_capo_finale() {
    let tmp = tempfile::tempdir().unwrap();
    let tmp = tmp.path().canonicalize().unwrap();
    for (n, kind) in kinds(&tmp).into_iter().enumerate() {
        let home = tmp.join(format!("casa{n}"));
        for (d, f) in [("foo", "importante"), ("foo\n", "altro"), ("a\\nb", "barra")] {
            std::fs::create_dir_all(home.join(d)).unwrap();
            std::fs::write(home.join(d).join(f), f).unwrap();
        }
        std::os::unix::fs::symlink("foo\n", home.join("porta")).unwrap();
        std::os::unix::fs::symlink("foo\n/altro", home.join("foo\n/link\n")).unwrap();
        let c = conn(&home, kind).await;
        let base = home.to_str().unwrap();
        for (ask, dir, name) in [("foo\n", "foo\n", "altro"), ("porta", "foo\n", "altro"), ("foo", "foo", "importante"), ("a\\nb", "a\\nb", "barra")] {
            let l = files::list(&c, &files::join(base, ask)).await.unwrap();
            assert_eq!(l.path, files::join(base, dir), "{n} {ask:?}");
            assert!(l.entries.iter().any(|e| e.name == name && e.path == files::join(&l.path, name)), "{n} {ask:?}");
        }
        let sftp = c.sftp().await.unwrap();
        for f in ["foo\n/altro", "foo\n/nuovo\n"] {
            let f = files::join(base, f);
            assert_eq!(sftp.canonicalize(f.as_str()).await.unwrap().to_string_lossy(), f, "{n}");
        }
    }
}

/// Un dispositivo piccolo può non avere `cp`: l'editor salva lo stesso, nello stesso file.
#[tokio::test(flavor = "multi_thread")]
async fn salvare_senza_cp() {
    let tmp = tempfile::tempdir().unwrap();
    let tmp = tmp.path().canonicalize().unwrap();
    let bin = small(&tmp);
    for gone in ["", "ln", "wc"] {
        let home = tmp.join(format!("casa{gone}"));
        std::fs::create_dir(&home).unwrap();
        let _ = std::fs::remove_file(bin.join(gone)).is_ok();
        std::fs::write(home.join("nota"), "uno").unwrap();
        std::fs::set_permissions(home.join("nota"), PermissionsExt::from_mode(0o640)).unwrap();
        let before = std::fs::metadata(home.join("nota")).unwrap();
        let c = conn(&home, Kind { path: Some(bin.clone()), ..Default::default() }).await;
        assert!(c.has_shell().await);
        let f = home.join("nota").display().to_string();
        let r = files::write_text(&c, &f, "due", &shellhen_lib::put::mark(b"uno"), None, false).await;
        assert_eq!(r.unwrap().state, "saved", "senza {gone:?}");
        let now = std::fs::metadata(&f).unwrap();
        assert_eq!((std::fs::read_to_string(&f).unwrap().as_str(), now.mode(), left(&home)), ("due", before.mode(), 0));
        // Senza `wc` non si può controllare la copia di riserva: si passa allo scambio.
        assert_eq!(now.ino() == before.ino(), gone != "wc", "senza {gone:?}");
    }
}
