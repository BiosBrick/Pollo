//! File che non si devono perdere: linea che cade, annullamenti, colleghi, dischi pieni.
//! Il server è in memoria, così le prove girano anche su Windows.

mod finto;

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use finto::*;
use shellhen_lib::files::{self, Agreed};
use shellhen_lib::keep;
use shellhen_lib::past;
use shellhen_lib::ssh::Conn;
use shellhen_lib::sync;

const NEW: &[u8] = &[b'n'; 100_000];

fn shared(d: Disk) -> Shared {
    Arc::new(Mutex::new(d))
}

fn local(dir: &Path, name: &str, data: &[u8]) -> std::path::PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, data).unwrap();
    p
}

/// I tre modi di sostituire `/dati/x`: caricamento, sincronizzazione, editor.
async fn replace(c: &Conn, how: usize, tmp: &Path, go: &AtomicBool) -> Result<bool, String> {
    let l = local(tmp, "x", NEW);
    match how {
        0 => files::upload(c, &[l], "/dati", &Agreed::default(), go, &|_| {}).await.map(|r| r.ask.is_empty() && r.missed.is_empty()),
        1 => sync::run(c, tmp.to_str().unwrap(), "/dati", true, &[sync::Pick { path: "x".into(), new: false, was: None }], &[], go, &|_| {}).await.map(|r| r.ask.is_empty() && r.missed.is_empty()),
        _ => files::write_text(c, "/dati/x", std::str::from_utf8(NEW).unwrap(), &shellhen_lib::put::mark(b"vecchio"), None, false).await.map(|s| s.state == "saved"),
    }
}

fn disk(shell: bool, rename: bool) -> Disk {
    let mut d = Disk::new();
    d.shell = shell;
    d.posix_rename = rename;
    d.owned("/dati/x", b"vecchio", 0o640, ME);
    d
}

#[tokio::test(flavor = "multi_thread")]
async fn linea_tagliata_in_ogni_momento() {
    for (shell, rename) in [(true, true), (true, false), (false, true)] {
        for how in 0..3 {
            let mut whole = 0;
            for n in 1.. {
                for after in [false, true] {
                    let tmp = tempfile::tempdir().unwrap();
                    let d = shared(disk(shell, rename));
                    let c = connected(&d).await;
                    d.lock().unwrap().cut = Some((n, after));
                    let r = replace(&c, how, tmp.path(), &AtomicBool::new(false)).await;
                    let d = d.lock().unwrap();
                    let now = d.data("/dati/x");
                    assert!(now == b"vecchio" || now == NEW, "{shell} {rename} {how} {n}: {} byte", now.len());
                    if r == Ok(true) {
                        assert!(now == NEW, "salvato, ma il server non ha il file nuovo");
                    }
                    if d.log.len() < n {
                        assert_eq!(r, Ok(true));
                        whole += 1;
                    }
                }
                if whole > 0 {
                    break;
                }
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn annullare_non_lascia_nulla() {
    for shell in [true, false] {
        for how in 0..2 {
            for n in 1..15 {
                let tmp = tempfile::tempdir().unwrap();
                let d = shared(disk(shell, true));
                let c = connected(&d).await;
                let go = Arc::new(AtomicBool::new(false));
                let g = go.clone();
                d.lock().unwrap().meanwhile = Some((n, Box::new(move |_| g.store(true, Ordering::Relaxed))));
                let r = replace(&c, how, tmp.path(), &go).await;
                let d = d.lock().unwrap();
                assert_eq!(d.names("/dati"), ["x"], "avanzi");
                assert_eq!(d.data("/dati/x") == NEW, r.is_ok(), "{n} {r:?}");
                assert!(r.is_ok() || d.data("/dati/x") == b"vecchio");
                assert_eq!(d.nodes["/dati/x"].mode & 0o7777, 0o640);
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn disco_pieno_e_file_di_altri() {
    let go = AtomicBool::new(false);
    for how in 0..3 {
        let tmp = tempfile::tempdir().unwrap();
        let mut full = disk(true, true);
        full.free = Some(50_000);
        let d = shared(full);
        let c = connected(&d).await;
        assert!(replace(&c, how, tmp.path(), &go).await.is_err());
        {
            let d = d.lock().unwrap();
            assert_eq!((d.names("/dati").len(), d.data("/dati/x")), (1, &b"vecchio"[..]));
        }

        // Di un altro utente, scrivibile da tutti: resta suo. Senza shell serve il consenso.
        for shell in [true, false] {
            let mut other = disk(shell, true);
            other.owned("/dati/x", b"vecchio", 0o666, 33);
            let d = shared(other);
            let c = connected(&d).await;
            assert_eq!(replace(&c, how, tmp.path(), &go).await, Ok(shell));
            let d = d.lock().unwrap();
            assert_eq!((d.nodes["/dati/x"].uid, d.data("/dati/x") == NEW, d.names("/dati").len()), (33, shell, 1));
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn server_che_rifiuta_qualcosa() {
    let go = AtomicBool::new(false);
    for no in ["create", "write", "fstat", "fsetstat", "setstat", "posix-rename", "remove"] {
        for shell in [true, false] {
            for how in 0..3 {
                let tmp = tempfile::tempdir().unwrap();
                let mut d = disk(shell, true);
                d.refuse.insert(no);
                let d = shared(d);
                let c = connected(&d).await;
                let r = replace(&c, how, tmp.path(), &go).await;
                let d = d.lock().unwrap();
                assert_eq!(d.data("/dati/x"), if r == Ok(true) { NEW } else { b"vecchio" }, "{no} {shell} {how} {r:?}");
            }
        }
    }
}

/// Un file nuovo sostituito da un collega mentre lo si caricava non si tocca annullando.
#[tokio::test(flavor = "multi_thread")]
async fn annullare_non_cancella_il_file_di_un_altro() {
    let tmp = tempfile::tempdir().unwrap();
    let d = shared(Disk::new());
    let c = connected(&d).await;
    let go = Arc::new(AtomicBool::new(false));
    let g = go.clone();
    d.lock().unwrap().meanwhile = Some((4, Box::new(move |d| {
        g.store(true, Ordering::Relaxed);
        d.file("/dati/y", b"del collega");
    })));
    let l = local(tmp.path(), "y", &vec![b'n'; 3_000_000]);
    assert!(files::upload(&c, &[l], "/dati", &Agreed::default(), &go, &|_| {}).await.is_err());
    assert_eq!(d.lock().unwrap().data("/dati/y"), b"del collega");
}

#[tokio::test(flavor = "multi_thread")]
async fn conflitto_nell_editor() {
    for shell in [true, false] {
        let d = shared(disk(shell, true));
        let c = connected(&d).await;
        let t = files::read_text(&c, "/dati/x").await.unwrap();
        // Stessa dimensione e stessa data.
        d.lock().unwrap().nodes.get_mut("/dati/x").unwrap().data = b"VECCHIO".to_vec();
        let s = files::write_text(&c, "/dati/x", "mio", &t.mark, None, false).await.unwrap();
        assert_eq!((s.state, s.text.as_deref()), ("changed", Some("VECCHIO")));
        assert_eq!(d.lock().unwrap().data("/dati/x"), b"VECCHIO");
        // "Salva comunque" vale per la versione vista.
        assert_eq!(files::write_text(&c, "/dati/x", "mio", &s.mark, None, false).await.unwrap().state, "saved");
        assert_eq!(files::write_text(&c, "/dati/x", "altro", &s.mark, None, false).await.unwrap().state, "changed");
        assert_eq!(files::write_text(&c, "/dati/x", "mio", &s.mark, None, false).await.unwrap().state, "saved", "già uguale");
        assert_eq!(d.lock().unwrap().names("/dati"), ["x"]);
        // Il collega salva a ogni possibile momento: o vince lui prima, o si salva prima noi.
        d.lock().unwrap().nodes.remove("/dati/x");
        assert_eq!(files::write_text(&c, "/dati/x", "mio", &s.mark, None, false).await.unwrap().state, "gone");
        assert!(!d.lock().unwrap().nodes.contains_key("/dati/x"));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn nuovo_file_non_svuota_mai() {
    let d = shared(Disk::new());
    let c = connected(&d).await;
    // Appare un istante prima della creazione, dopo che si è guardato.
    d.lock().unwrap().meanwhile = Some((2, Box::new(|d| d.file("/dati/n", b"del collega"))));
    assert_eq!(files::write_text(&c, "/dati/n", "", "", None, false).await.unwrap().state, "exists");
    assert_eq!(files::write_text(&c, "/dati/n", "", "", None, false).await.unwrap().state, "exists");
    assert_eq!(d.lock().unwrap().data("/dati/n"), b"del collega");
    assert_eq!(files::write_text(&c, "/dati/segreto", "x", "", Some(0o600), false).await.unwrap().state, "saved");
    assert_eq!(d.lock().unwrap().nodes["/dati/segreto"].mode & 0o777, 0o600);
}

fn walk(dir: &Path, out: &mut Vec<String>) {
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() { walk(&p, out) } else { out.push(std::fs::read_to_string(&p).unwrap()) }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn scaricare_nomi_che_si_scontrano() {
    let mut d = Disk::new();
    let names = ["README", "readme", "caff\u{e8}", "caffe\u{300}", "Foo/a", "foo/a", "NUL", "con.log", "a:b", "fine."];
    d.dir("/dati/Foo");
    d.dir("/dati/foo");
    for n in names {
        d.file(&format!("/dati/{n}"), n.as_bytes());
    }
    let c = connected(&shared(d)).await;
    let tmp = tempfile::tempdir().unwrap();
    local(tmp.path(), "README.part", b"vicino");
    let go = AtomicBool::new(false);
    let r = files::download(&c, &["/dati".into(), "/dati/README".into(), "/dati/readme".into()], tmp.path(), &go, &|_| {}).await.unwrap();
    assert_eq!((r.skipped, r.saved.len()), (0, 3));
    let mut got = vec![];
    walk(&tmp.path().join("dati"), &mut got);
    got.sort();
    let mut want = names.map(String::from);
    want.sort();
    assert_eq!(got, want);
    assert_eq!([&r.saved[1], &r.saved[2]].map(|p| std::fs::read_to_string(p).unwrap()), ["README", "readme"]);
    assert_eq!(std::fs::read(tmp.path().join("README.part")).unwrap(), b"vicino");
    assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 4);
    if cfg!(windows) {
        for n in ["NUL", "con.log", "a:b", "fine."] {
            assert!(r.renamed.iter().any(|(a, _)| a.ends_with(n)), "{n} {:?}", r.renamed);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn sincronizzare_nomi_che_si_scontrano() {
    let mut d = Disk::new();
    d.file("/dati/README", b"uno");
    d.file("/dati/readme", b"due");
    let c = connected(&shared(d)).await;
    let tmp = tempfile::tempdir().unwrap();
    let (l, go) = (tmp.path().to_str().unwrap(), AtomicBool::new(false));
    let p = sync::plan(&c, l, "/dati", false, vec![], &go).await.unwrap();
    let picks: Vec<_> = p.changes.iter().map(|x| sync::Pick { path: x.path.clone(), new: x.kind == "new", was: x.was }).collect();
    let r = sync::run(&c, l, "/dati", false, &picks, &[], &go, &|_| {}).await.unwrap();
    let kept = std::fs::read_dir(tmp.path()).unwrap().count();
    assert_eq!(kept + r.missed.len(), 2);
    // Dove i due nomi sono lo stesso file resta il primo arrivato, intero.
    let got = std::fs::read(tmp.path().join("README")).unwrap();
    assert!(got == b"uno" || kept == 1 && got == b"due");
    let p = sync::plan(&c, l, "/dati", false, vec![], &go).await.unwrap();
    assert!(p.changes.iter().all(|x| x.kind == "clash") && p.changes.len() == r.missed.len());
}

/// Quante richieste in fila costa un file piccolo: su una linea lenta sono il tempo.
#[tokio::test(flavor = "multi_thread")]
async fn costo_dei_file_piccoli() {
    let mut d = Disk::new();
    for i in 0..20 {
        d.file(&format!("/dati/{i}"), b"vecchio");
    }
    let d = shared(d);
    let c = connected(&d).await;
    let tmp = tempfile::tempdir().unwrap();
    let paths: Vec<_> = (0..20).map(|i| local(tmp.path(), &i.to_string(), b"nuovo")).collect();
    let go = AtomicBool::new(false);
    files::upload(&c, &paths, "/dati", &Agreed::default(), &go, &|_| {}).await.unwrap();
    let log = d.lock().unwrap().log.clone();
    for r in ["create", "write", "fstat", "close", "setstat", "posix-rename"] {
        let n = log.iter().filter(|l| l.split(' ').next() == Some(r)).count();
        assert!(n <= 21, "{r}: {n}");
    }
    assert!(log.iter().all(|l| !l.starts_with("remove")));
}

fn remember(c: &Conn, dir: &Path) {
    let p = past::Past { dir: dir.into(), id: "1".into(), address: "io@finto:22".into(), key: Arc::new(|| Ok([1; 32])) };
    assert!(c.past.set(p).is_ok());
}

/// Un file rovinato torna com'era, con proprietario, permessi e collegamenti, da qualunque strada sia passato.
#[tokio::test(flavor = "multi_thread")]
async fn versione_precedente_ripristinata() {
    for (shell, rename) in [(true, true), (true, false), (false, true)] {
        for (how, why) in ["upload", "sync", "editor"].into_iter().enumerate() {
            let (tmp, data) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
            let d = shared(disk(shell, rename));
            let c = connected(&d).await;
            remember(&c, data.path());
            assert!(past::timeline(&c, "/dati/x", false).await.unwrap().versions.is_empty());
            replace(&c, how, tmp.path(), &AtomicBool::new(false)).await.unwrap();
            let before = d.lock().unwrap().nodes["/dati/x"].clone();
            assert_eq!(before.data, NEW);
            let t = past::timeline(&c, "/dati/x", false).await.unwrap();
            assert_eq!((t.versions.len(), t.versions[0].why.as_str(), t.versions[0].size, t.touched), (1, why, 7, false));
            assert_eq!(past::text(&c, &t.path, t.versions[0].at).await.unwrap().as_deref(), Some("vecchio"));
            assert_eq!(past::restore(&c, &t.path, t.versions[0].at, &t.now, false, false).await.unwrap().state, "saved");
            let after = d.lock().unwrap().nodes["/dati/x"].clone();
            assert_eq!((after.data.as_slice(), after.mode, after.uid, after.gid), (&b"vecchio"[..], before.mode, before.uid, before.gid));
            assert!(!shell || after.ino == before.ino, "con una shell il file resta lo stesso");
            // Anche il ripristino si può annullare.
            let t = past::timeline(&c, "/dati/x", false).await.unwrap();
            assert_eq!((t.versions.len(), t.versions[0].why.as_str(), t.touched), (2, "restore", false));
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn ripristino_e_modifiche_degli_altri() {
    let data = tempfile::tempdir().unwrap();
    let d = shared(disk(true, true));
    d.lock().unwrap().link("/dati/l", "/dati/x");
    let c = connected(&d).await;
    remember(&c, data.path());
    let t = files::read_text(&c, "/dati/l").await.unwrap();
    assert_eq!(files::write_text(&c, "/dati/l", "sbagliato", &t.mark, None, false).await.unwrap().state, "saved");
    // Una scrittura rifiutata non lascia versioni.
    assert_eq!(files::write_text(&c, "/dati/x", "altro", &t.mark, None, false).await.unwrap().state, "changed");
    let t = past::timeline(&c, "/dati/x", false).await.unwrap();
    assert_eq!((t.path.as_str(), t.versions.len(), t.touched), ("/dati/x", 1, false));
    let at = t.versions[0].at;
    // Un collega lo cambia dopo che l'elenco è stato aperto.
    d.lock().unwrap().nodes.get_mut("/dati/x").unwrap().data = b"collega".to_vec();
    assert_eq!(past::restore(&c, "/dati/x", at, &t.now, false, false).await.unwrap().state, "changed");
    assert_eq!(d.lock().unwrap().data("/dati/x"), b"collega");
    let t = past::timeline(&c, "/dati/x", false).await.unwrap();
    assert!(t.touched && t.text.as_deref() == Some("collega"));
    // Eliminato: torna con i suoi permessi, ma solo se il nome è ancora libero.
    d.lock().unwrap().nodes.remove("/dati/x");
    assert_eq!(past::restore(&c, "/dati/x", at, &t.now, false, false).await.unwrap().state, "gone");
    let t = past::timeline(&c, "/dati/x", false).await.unwrap();
    assert!(t.now.is_empty() && t.versions.len() == 1);
    assert_eq!(past::restore(&c, "/dati/x", at, "", false, false).await.unwrap().state, "saved");
    let back = d.lock().unwrap().nodes["/dati/x"].clone();
    assert_eq!((back.data.as_slice(), back.mode & 0o777), (&b"vecchio"[..], 0o640));
    assert_eq!(past::restore(&c, "/dati/x", at, "", false, false).await.unwrap().state, "exists");
}

/// Un file enorme si sostituisce senza conservarlo; se è lui quello sbagliato si torna indietro lo stesso.
#[tokio::test(flavor = "multi_thread")]
async fn versioni_e_file_enormi() {
    let (tmp, data) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let d = shared(disk(true, true));
    let c = connected(&d).await;
    remember(&c, data.path());
    let l = local(tmp.path(), "x", &vec![b'z'; past::MAX as usize + 9]);
    let go = AtomicBool::new(false);
    files::upload(&c, &[l], "/dati", &Agreed::default(), &go, &|_| {}).await.unwrap();
    let t = past::timeline(&c, "/dati/x", false).await.unwrap();
    assert!(t.big && !t.touched && t.versions.len() == 1);
    d.lock().unwrap().nodes.get_mut("/dati/x").unwrap().mtime += 1;
    assert_eq!(past::restore(&c, "/dati/x", t.versions[0].at, &t.now, false, false).await.unwrap().state, "changed");
    let t = past::timeline(&c, "/dati/x", false).await.unwrap();
    assert_eq!(past::restore(&c, "/dati/x", t.versions[0].at, &t.now, false, false).await.unwrap().state, "saved");
    assert_eq!(past::timeline(&c, "/dati/x", false).await.unwrap().versions.len(), 1);
}

/// Se il portachiavi non risponde il file si salva lo stesso.
#[tokio::test(flavor = "multi_thread")]
async fn versioni_senza_portachiavi() {
    let data = tempfile::tempdir().unwrap();
    let d = shared(disk(true, true));
    let c = connected(&d).await;
    let _ = c.past.set(past::Past { dir: data.path().into(), id: "1".into(), address: String::new(), key: Arc::new(|| Err("Portachiavi: chiuso".into())) });
    assert!(replace(&c, 2, data.path(), &AtomicBool::new(false)).await.unwrap());
    assert_eq!(d.lock().unwrap().data("/dati/x"), NEW);
    assert!(!data.path().join("versions").exists());
}

/// Il file di questo computer non si legge: quello sul server non va svuotato.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn sorgente_che_non_si_legge() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let l = local(tmp.path(), "x", NEW);
    std::fs::set_permissions(&l, std::fs::Permissions::from_mode(0)).unwrap();
    // root legge tutto: per lui il caso non esiste.
    if std::fs::read(&l).is_ok() {
        return;
    }
    let d = shared(disk(false, false));
    let c = connected(&d).await;
    let r = files::upload(&c, &[l], "/dati", &Agreed { direct: vec!["/dati/x".into()] }, &AtomicBool::new(false), &|_| {}).await;
    assert!(!r.is_ok_and(|r| r.failed.is_empty()));
    assert_eq!(d.lock().unwrap().data("/dati/x"), b"vecchio");
}

/// Un server che ripete il comando nell'errore non ha per questo una shell.
#[tokio::test(flavor = "multi_thread")]
async fn comandi_ripetuti_nell_errore() {
    let mut x = disk(true, true);
    x.repeats = true;
    let d = shared(x);
    let c = connected(&d).await;
    assert!(!c.has_shell().await);
    // Nemmeno tmux, né un lavoro già aperto.
    assert_eq!(keep::there(&c, "sprova-1").await, Ok(None));
    assert_eq!(keep::list(&c).await, Ok(None));
    let tmp = tempfile::tempdir().unwrap();
    for how in 0..3 {
        d.lock().unwrap().owned("/dati/x", b"vecchio", 0o640, ME);
        assert_eq!(replace(&c, how, tmp.path(), &AtomicBool::new(false)).await, Ok(true), "{how}");
    }
}

/// Chi rifiuta i comandi non ha tmux: si apre una shell normale.
#[tokio::test(flavor = "multi_thread")]
async fn comandi_rifiutati() {
    let c = connected(&shared(disk(false, true))).await;
    assert_eq!(keep::there(&c, "sprova-1").await, Ok(None));
    assert_eq!(keep::list(&c).await, Ok(None));
}

/// Ciò che cambia a destinazione dopo il confronto non si sovrascrive.
#[tokio::test(flavor = "multi_thread")]
async fn sincronizzare_dopo_un_cambiamento() {
    let go = AtomicBool::new(false);
    for (shell, rename) in [(true, true), (true, false), (false, true), (false, false)] {
        for up in [true, false] {
            // Cambia prima della copia oppure, sul server, all'ultimo momento.
            for late in [false, true] {
                let tmp = tempfile::tempdir().unwrap();
                let l = local(tmp.path(), "x", b"locale");
                let d = shared(disk(shell, rename));
                let c = connected(&d).await;
                let root = tmp.path().to_str().unwrap();
                let p = sync::plan(&c, root, "/dati", up, vec![], &go).await.unwrap();
                let picks = [sync::Pick { path: "x".into(), new: false, was: p.changes[0].was }];
                let other = |d: &mut Disk| {
                    d.file("/dati/x", b"collega");
                    d.nodes.get_mut("/dati/x").unwrap().mtime += 9;
                };
                if !up {
                    std::fs::write(&l, "appena salvato").unwrap();
                } else if late {
                    let mut d = d.lock().unwrap();
                    d.log.clear();
                    // La prima richiesta guarda la destinazione.
                    d.meanwhile = Some((3, Box::new(other)));
                } else {
                    other(&mut d.lock().unwrap());
                }
                let r = sync::run(&c, root, "/dati", up, &picks, &["x".into()], &go, &|_| {}).await.unwrap();
                assert_eq!(r.missed, ["x"], "{shell} {rename} {up} {late}");
                assert_eq!(d.lock().unwrap().names("/dati"), ["x"]);
                if up {
                    assert_eq!(d.lock().unwrap().data("/dati/x"), b"collega");
                } else {
                    assert_eq!(std::fs::read(&l).unwrap(), b"appena salvato");
                }
            }
        }
    }
}

/// L'editor esterno non sovrascrive il lavoro di un altro, nemmeno se dimensione e data sono le stesse.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn conflitto_nell_editor_esterno() {
    // Le copie di lavoro stanno nella cartella della persona: qui se ne usa una finta, in un altro processo.
    if std::env::var_os("SHELLHEN_PROVA_EDITOR").is_none() {
        let home = tempfile::tempdir().unwrap();
        let ok = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "conflitto_nell_editor_esterno"])
            .envs([("HOME", home.path()), ("XDG_CACHE_HOME", home.path()), ("SHELLHEN_PROVA_EDITOR", home.path())])
            .status()
            .unwrap();
        return assert!(ok.success());
    }
    let copies = dirs::cache_dir().unwrap().join("shellhen/modifiche");
    assert!(copies.starts_with(std::env::var_os("SHELLHEN_PROVA_EDITOR").unwrap()));
    // Il collega salva prima di noi con la stessa data, oppure mentre il nostro file sta arrivando.
    for late in [false, true] {
        let d = shared(disk(true, true));
        let c = connected(&d).await;
        let (stop, force) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let x = sync::External { path: "/dati/x".into(), editor: "/usr/bin/true".into(), stop: stop.clone(), force: force.clone() };
        let run = tokio::spawn(async move { sync::external(&c, x, || true, |e| tx.send(e.state).unwrap()).await });
        let mut next = async || tokio::time::timeout(std::time::Duration::from_secs(20), rx.recv()).await.unwrap().unwrap();
        assert_eq!(next().await, "open");
        let copy = std::fs::read_dir(&copies).unwrap().next().unwrap().unwrap().path().join("x");
        let other = |d: &mut Disk| d.nodes.get_mut("/dati/x").unwrap().data = b"COLLEGA".to_vec();
        {
            let mut d = d.lock().unwrap();
            if late {
                d.log.clear();
                d.meanwhile = Some((4, Box::new(other)));
            } else {
                other(&mut d);
            }
        }
        std::fs::write(&copy, "nostro").unwrap();
        assert_eq!(next().await, "conflict", "{late}");
        assert_eq!(d.lock().unwrap().data("/dati/x"), b"COLLEGA");
        // Cambia ancora: il consenso valeva per la versione segnalata.
        d.lock().unwrap().nodes.get_mut("/dati/x").unwrap().data = b"ALTRO!!".to_vec();
        force.store(true, Ordering::Relaxed);
        assert_eq!(next().await, "conflict");
        force.store(true, Ordering::Relaxed);
        assert_eq!(next().await, "saved");
        assert_eq!(d.lock().unwrap().data("/dati/x"), b"nostro");
        // Il salvataggio dopo parte da ciò che si è appena scritto.
        std::fs::write(&copy, "nostro due").unwrap();
        assert_eq!(next().await, "saved");
        // Eliminato da un altro: si ricrea solo se lo si chiede.
        d.lock().unwrap().nodes.remove("/dati/x");
        std::fs::write(&copy, "nostro tre!").unwrap();
        assert_eq!(next().await, "gone");
        force.store(true, Ordering::Relaxed);
        assert_eq!(next().await, "saved");
        assert_eq!(d.lock().unwrap().data("/dati/x"), b"nostro tre!");
        stop.store(true, Ordering::Relaxed);
        run.await.unwrap().unwrap();
        std::fs::remove_dir_all(&copies).unwrap();
    }
}
