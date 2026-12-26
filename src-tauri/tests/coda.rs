//! La coda dei trasferimenti: riprendere dopo una caduta, riprovare, scegliere, andare piano.

mod finto;

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use finto::*;
use shellhen_lib::files;
use shellhen_lib::past;
use shellhen_lib::queue::{Answer, Control, Exists, State, Transfer};

/// Nome e contenuto di ogni file di prova.
fn tree() -> Vec<(&'static str, Vec<u8>)> {
    vec![("grande", big(0)), ("uno", b"1".to_vec()), ("due", vec![2; 70_000]), ("sotto/tre", b"333".to_vec()), ("sotto/vuoto", vec![])]
}

fn here(dir: &Path) {
    for (n, data) in tree() {
        std::fs::create_dir_all(dir.join(n).parent().unwrap()).unwrap();
        std::fs::write(dir.join(n), data).unwrap();
    }
}

/// Sul server ogni nome vero ha il contenuto intero, di prima o di dopo.
fn whole(d: &Disk, old: &[(&str, &[u8])]) {
    for (n, data) in tree() {
        if let Some(x) = d.nodes.get(&format!("/dati/su/{n}")) {
            assert!(x.data == data || old.iter().any(|o| o.0 == n && o.1 == x.data), "{n} a metà: {} byte", x.data.len());
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn caricamento_ripreso_da_ogni_punto() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("su");
    here(&src);
    let mut resumed = 0;
    for (shell, rename) in [(true, true), (true, false), (false, true)] {
        let mut n = 1;
        loop {
            let mut start = Disk::new();
            (start.shell, start.posix_rename) = (shell, rename);
            // Uno c'è già e va sostituito.
            start.dir("/dati/su");
            start.file("/dati/su/due", b"vecchio");
            start.cut = Some((n, n % 2 == 0));
            let d = shared(start);
            let mut t = Transfer::upload(vec![src.clone()], "/dati".into(), true, Some(Exists::Replace));
            let r = go(&mut t, &*connected(&d).await, Answer::default()).await;
            whole(&d.lock().unwrap(), &[("due", b"vecchio")]);
            let r = if r.lost {
                {
                    let mut d = d.lock().unwrap();
                    d.cut = None;
                    d.log.clear();
                }
                go(&mut t, &*connected(&d).await, Answer::default()).await
            } else {
                r
            };
            let d = d.lock().unwrap();
            assert!(!r.lost && r.failed.is_empty() && r.missed.is_empty() && r.ask.is_empty(), "{n} {r:?}");
            assert_eq!((r.copied, r.done), (5, 3_070_004), "{n}");
            for (name, data) in tree() {
                assert!(d.data(&format!("/dati/su/{name}")) == data, "{shell} {rename} {n}: {name}");
            }
            // Ciò che resta di una caduta si toglie alla ripresa, tranne una copia mai saputa nostra.
            let drafts = d.nodes.keys().filter(|k| k.contains(".shellhen-")).count();
            assert!(drafts == 0 || d.cut.is_none(), "avanzi: {drafts}");
            resumed += usize::from(d.cut.is_none() && d.log.iter().filter(|l| *l == "write").count() < 80);
            if d.cut.is_some() {
                break;
            }
            n += 7;
        }
    }
    assert!(resumed > 10, "quasi mai ripreso: {resumed}");
}

#[tokio::test(flavor = "multi_thread")]
async fn scaricamento_ripreso_da_ogni_punto() {
    for shell in [true, false] {
        let mut n = 1;
        let mut resumed = 0;
        loop {
            let mut start = Disk::new();
            start.shell = shell;
            start.dir("/dati/sotto");
            for (name, data) in tree() {
                start.file(&format!("/dati/{name}"), &data);
            }
            start.cut = Some((n, n % 2 == 0));
            let d = shared(start);
            let tmp = tempfile::tempdir().unwrap();
            let mut t = Transfer::download(vec!["/dati".into()], tmp.path().into(), true);
            let mut r = go(&mut t, &*connected(&d).await, Answer::default()).await;
            let lost = r.lost;
            for (name, data) in tree() {
                let p = tmp.path().join("dati").join(name);
                assert!(std::fs::read(&p).is_err() || std::fs::read(&p).unwrap() == data, "{name} a metà");
            }
            if lost {
                {
                    let mut d = d.lock().unwrap();
                    d.cut = None;
                    d.log.clear();
                }
                r = go(&mut t, &*connected(&d).await, Answer::default()).await;
                resumed += usize::from(d.lock().unwrap().log.iter().any(|l| l.starts_with("impronta")));
            }
            assert!(!r.lost && r.failed.is_empty() && r.renamed.is_empty(), "{n} {r:?}");
            assert_eq!((r.copied, r.done), (5, 3_070_004), "{n}");
            for (name, data) in tree() {
                assert!(std::fs::read(tmp.path().join("dati").join(name)).unwrap() == data, "{n}: {name}");
            }
            assert_eq!(std::fs::read_dir(tmp.path().join("dati")).unwrap().count(), 4, "avanzi");
            if !lost {
                break;
            }
            n += 3;
        }
        assert_eq!(resumed > 0, shell);
    }
}

/// Ciò che si trova a metà non è più uguale all'originale: si ricomincia, e il risultato è giusto.
#[tokio::test(flavor = "multi_thread")]
async fn riprendere_controlla_cio_che_c_e() {
    for up in [true, false] {
        for spoil in ["nulla", "copia", "originale"] {
            let tmp = tempfile::tempdir().unwrap();
            let mut start = Disk::new();
            let file = tmp.path().join("grande");
            if up { std::fs::write(&file, big(0)).unwrap() } else { start.file("/dati/grande", &big(0)) }
            start.cut = Some((if up { 75 } else { 10 }, true));
            // La copia fatta fin qui: quella sul server oppure quella di questo computer.
            let dir = tmp.path().to_path_buf();
            let mine = move || std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).find(|p| p.to_str().unwrap().contains(".shellhen-"));
            if !up {
                // Le prime 7 letture sono servite: la linea cade quando sono anche arrivate.
                let mine = mine.clone();
                start.cut_when = Some(Box::new(move || mine().is_some_and(|p| std::fs::metadata(p).unwrap().len() > 1_800_000)));
            }
            let d = shared(start);
            let mut t = if up { Transfer::upload(vec![file.clone()], "/dati".into(), true, None) } else { Transfer::download(vec!["/dati/grande".into()], tmp.path().into(), true) };
            assert!(go(&mut t, &*connected(&d).await, Answer::default()).await.lost);
            let mut want = big(0);
            let done = {
                let mut d = d.lock().unwrap();
                d.cut = None;
                d.moved = 0;
                let part = d.nodes.keys().find(|k| k.contains(".shellhen-")).cloned();
                let mine = mine();
                let done = part.as_ref().map_or_else(|| std::fs::read(mine.as_ref().unwrap()).unwrap().len(), |p| d.data(p).len());
                assert_eq!((part.is_some(), mine.is_some()), (up, !up));
                match (spoil, up) {
                    ("copia", true) => d.nodes.get_mut(&part.unwrap()).unwrap().data[1000] ^= 1,
                    ("copia", false) => {
                        let mut data = std::fs::read(mine.as_ref().unwrap()).unwrap();
                        data[1000] ^= 1;
                        std::fs::write(mine.unwrap(), data).unwrap();
                    }
                    ("originale", true) => {
                        want = big(9);
                        std::fs::write(&file, &want).unwrap();
                    }
                    ("originale", false) => {
                        want = big(9);
                        d.nodes.get_mut("/dati/grande").unwrap().data = want.clone();
                    }
                    _ => {}
                }
                done
            };
            let r = go(&mut t, &*connected(&d).await, Answer::default()).await;
            assert!(!r.lost && r.copied == 1, "{up} {spoil} {r:?}");
            let d = d.lock().unwrap();
            let got = if up { d.data("/dati/grande").to_vec() } else { std::fs::read(&file).unwrap() };
            assert!(got == want, "{up} {spoil}");
            // Ripreso da dove era, o rifatto da capo. Le richieste non si contano: le letture
            // partono in anticipo anche oltre la fine, e quante arrivano dipende dal momento.
            assert_eq!(d.moved, if spoil == "nulla" { want.len() - done } else { want.len() }, "{up} {spoil}: {done}");
            assert_eq!(d.names("/dati").len(), 1);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn server_con_pochi_file_aperti() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("tanti");
    std::fs::create_dir(&src).unwrap();
    for i in 0..100 {
        std::fs::write(src.join(i.to_string()), i.to_string()).unwrap();
    }
    for max in [1, 5] {
        let mut start = Disk::new();
        start.max_open = Some(max);
        let d = shared(start);
        // Con il ritardo i file restano davvero aperti insieme.
        let c = connected_far(&d, Duration::from_millis(4)).await;
        let go = AtomicBool::new(false);
        let r = files::upload(&c, std::slice::from_ref(&src), "/dati", &Default::default(), &go, &|_| {}).await.unwrap();
        assert!(r.failed.is_empty() && r.copied == 100, "{:?}", r.failed);
        let dest = tmp.path().join(format!("qui{max}"));
        std::fs::create_dir(&dest).unwrap();
        let r = files::download(&c, &["/dati/tanti".into()], &dest, &go, &|_| {}).await.unwrap();
        assert!(r.failed.is_empty() && r.copied == 100, "{:?}", r.failed);
        for i in 0..100 {
            assert_eq!(std::fs::read_to_string(dest.join(format!("tanti/{i}"))).unwrap(), i.to_string());
        }
        assert_eq!(d.lock().unwrap().most_open, max);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn un_errore_non_ferma_gli_altri() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("su");
    here(&src);
    let mut start = Disk::new();
    start.dir("/dati/su");
    // In sola lettura: non si sostituisce.
    start.owned("/dati/su/uno", b"chiuso", 0o444, ME);
    let d = shared(start);
    let c = connected(&d).await;
    let mut t = Transfer::upload(vec![src], "/dati".into(), true, Some(Exists::Replace));
    let ctl = Control::default();
    let r = t.run(&c, &AtomicBool::new(false), &ctl, &|_| {}, &Answer::default()).await.unwrap();
    assert_eq!((r.copied, r.failed.len(), r.failed[0].path.as_str()), (4, 1, "/dati/su/uno"));
    let states = ctl.files(10);
    assert_eq!((states.len(), states[0].state, states[0].path.as_str()), (5, State::Failed, "/dati/su/uno"));
    assert!(states[0].reason.contains("sola lettura") && states[1].state == State::Done);
    // Tolto l'ostacolo, si riprova solo quello.
    {
        let mut d = d.lock().unwrap();
        d.nodes.get_mut("/dati/su/uno").unwrap().mode |= 0o200;
        d.log.clear();
    }
    let r = t.run(&c, &AtomicBool::new(false), &ctl, &|_| {}, &Answer { retry: true, ..Default::default() }).await.unwrap();
    assert!(r.failed.is_empty() && r.copied == 5);
    let d = d.lock().unwrap();
    assert_eq!((d.data("/dati/su/uno"), d.log.iter().filter(|l| l.starts_with("create")).count()), (&b"1"[..], 1));

    // Scaricando: un file illeggibile.
    let mut start = Disk::new();
    start.file("/dati/a", b"a");
    start.link("/dati/rotto", "/niente");
    let c = connected(&shared(start)).await;
    let mut t = Transfer::download(vec!["/dati/a".into(), "/dati/rotto".into(), "/dati/manca".into()], tmp.path().into(), true);
    let r = go(&mut t, &c, Answer::default()).await;
    assert_eq!((r.copied, r.failed.len()), (1, 2), "{r:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn cosa_fare_di_chi_c_e_gia() {
    let tmp = tempfile::tempdir().unwrap();
    let paths: Vec<_> = ["a.txt", "b.txt", "c.txt", "d.txt", "nuovo"].iter().map(|n| {
        std::fs::write(tmp.path().join(n), "mio").unwrap();
        tmp.path().join(n)
    }).collect();
    let mut start = Disk::new();
    for n in ["a.txt", "a (1).txt", "b.txt", "c.txt", "d.txt"] {
        start.file(&format!("/dati/{n}"), b"suo");
    }
    // Più recente di quello da copiare.
    start.nodes.get_mut("/dati/d.txt").unwrap().mtime = u32::MAX;
    let d = shared(start);
    let c = connected(&d).await;
    let mut t = Transfer::upload(paths, "/dati".into(), true, None);
    let r = go(&mut t, &c, Answer::default()).await;
    assert_eq!((r.clash.len(), r.copied, r.late), (4, 0, false));
    assert_eq!((r.clash[0].size, r.clash[0].old_size, r.clash[0].old_mtime), (3, 3, Some(1_700_000_000)));
    assert_eq!(d.lock().unwrap().names("/dati").len(), 5, "toccato prima della risposta");
    // Una risposta per due file, e una per tutti gli altri.
    let each = HashMap::from([("/dati/a.txt".into(), Exists::Both), ("/dati/b.txt".into(), Exists::Skip)]);
    let r = go(&mut t, &c, Answer { each, rest: Some(Exists::Newer), ..Default::default() }).await;
    assert_eq!((r.copied, r.kept, r.failed.len(), r.late), (3, 2, 0, true), "{r:?}");
    let d = d.lock().unwrap();
    for (n, want) in [("a.txt", "suo"), ("a (1).txt", "suo"), ("a (2).txt", "mio"), ("b.txt", "suo"), ("c.txt", "mio"), ("d.txt", "suo"), ("nuovo", "mio")] {
        assert_eq!(d.data(&format!("/dati/{n}")), want.as_bytes(), "{n}");
    }
    assert_eq!(d.names("/dati").len(), 7);
}

#[tokio::test(flavor = "multi_thread")]
async fn pausa_e_velocita() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("grande"), big(0)).unwrap();
    let d = shared(Disk::new());
    let c = connected(&d).await;
    let ctl = Control::default();
    ctl.speed.set(3_000_000);
    ctl.hold.store(true, Ordering::Relaxed);
    let mut t = Transfer::upload(vec![tmp.path().join("grande")], "/dati".into(), true, None);
    let start = Instant::now();
    let (never, quiet, none) = (AtomicBool::new(false), |_| {}, Answer::default());
    let (r, _) = tokio::join!(t.run(&c, &never, &ctl, &quiet, &none), async {
        tokio::time::sleep(Duration::from_millis(700)).await;
        assert!(d.lock().unwrap().log.iter().all(|l| l != "write"), "in pausa non si scrive");
        ctl.hold.store(false, Ordering::Relaxed);
    });
    assert_eq!(r.unwrap().copied, 1);
    let took = start.elapsed().as_secs_f32() - 0.7;
    assert!((0.7..3.0).contains(&took), "3 MB a 3 MB/s in {took} s");
    assert!(d.lock().unwrap().data("/dati/grande") == big(0));
}

/// Le versioni di prima si scaricano insieme alle copie, non una dopo l'altra, e nessuna va persa
/// se il server apre pochi file alla volta.
#[tokio::test(flavor = "multi_thread")]
async fn versioni_precedenti_in_parallelo() {
    let (tmp, data) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let src = tmp.path().join("tanti");
    std::fs::create_dir(&src).unwrap();
    for i in 0..100 {
        std::fs::write(src.join(i.to_string()), format!("nuovo {i}")).unwrap();
    }
    for (max, rtt) in [(None, 40), (Some(5), 4), (Some(1), 4)] {
        let mut start = Disk::new();
        start.max_open = max;
        start.dir("/dati/tanti");
        for i in 0..100 {
            start.file(&format!("/dati/tanti/{i}"), format!("vecchio {i}").as_bytes());
        }
        let d = shared(start);
        let c = connected_far(&d, Duration::from_millis(rtt)).await;
        let dir = data.path().join(format!("{max:?}"));
        std::fs::create_dir(&dir).unwrap();
        remember(&c, &dir, Ok([1; 32]));
        files::list(&c, "/").await.unwrap();
        let start = Instant::now();
        let r = files::upload(&c, std::slice::from_ref(&src), "/dati", &Default::default(), &AtomicBool::new(false), &|_| {}).await.unwrap();
        let t = start.elapsed();
        assert!(r.failed.is_empty() && r.copied == 100, "{max:?} {:?}", r.failed);
        // In fila servirebbero almeno cinque viaggi per ognuno: 20 secondi.
        assert!(max.is_some() || t < Duration::from_secs(6), "{t:?}");
        assert!(d.lock().unwrap().notices.is_empty(), "{max:?} {:?}", d.lock().unwrap().notices);
        assert_eq!(past::usage(&dir).unwrap().0, 100, "{max:?}");
        for i in [0, 42, 99] {
            let t = past::timeline(&c, &format!("/dati/tanti/{i}"), false).await.unwrap();
            assert_eq!((t.versions.len(), t.versions[0].why.as_str(), t.touched), (1, "upload", false));
            assert_eq!(past::text(&c, &t.path, t.versions[0].at).await.unwrap(), Some(format!("vecchio {i}")));
        }
    }
}

/// Se le versioni non si possono conservare lo si dice una volta sola, e solo a chi sostituisce qualcosa.
#[tokio::test(flavor = "multi_thread")]
async fn versioni_non_conservate_dette_una_volta() {
    let (tmp, data) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let src = tmp.path().join("su");
    here(&src);
    let d = shared(Disk::new());
    let c = connected(&d).await;
    remember(&c, data.path(), Err("Portachiavi: chiuso".into()));
    let stop = AtomicBool::new(false);
    for n in 0..2 {
        let r = files::upload(&c, std::slice::from_ref(&src), "/dati", &Default::default(), &stop, &|_| {}).await.unwrap();
        assert!(r.failed.is_empty() && r.copied == 5, "{:?}", r.failed);
        assert_eq!(d.lock().unwrap().notices.len(), n, "{:?}", d.lock().unwrap().notices);
    }
    files::download(&c, &["/dati/su".into()], tmp.path(), &stop, &|_| {}).await.unwrap();
    assert_eq!(d.lock().unwrap().notices.len(), 1);
}

/// Se la linea cade mentre si sostituisce, alla fine la versione di prima c'è comunque, senza falsi avvisi.
#[tokio::test(flavor = "multi_thread")]
async fn versioni_e_linea_caduta() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("x"), "nuovo").unwrap();
    let yes = || Answer { direct: vec!["/dati/x".into()], ..Default::default() };
    for (shell, rename, after) in [(true, true), (true, false), (false, true), (false, false)].into_iter().flat_map(|(s, r)| [(s, r, false), (s, r, true)]) {
        for n in 1.. {
            let data = tempfile::tempdir().unwrap();
            let mut start = Disk::new();
            (start.shell, start.posix_rename) = (shell, rename);
            start.file("/dati/x", b"vecchio");
            start.cut = Some((n, after));
            let d = shared(start);
            let mut t = Transfer::upload(vec![tmp.path().join("x")], "/dati".into(), true, Some(Exists::Replace));
            let c = connected(&d).await;
            remember(&c, data.path(), Ok([1; 32]));
            let r = go(&mut t, &c, yes()).await;
            let lost = r.lost;
            d.lock().unwrap().cut = None;
            let c = connected(&d).await;
            remember(&c, data.path(), Ok([1; 32]));
            if lost {
                let r = go(&mut t, &c, yes()).await;
                assert!(r.failed.is_empty() && r.copied == 1, "{n} {r:?}");
            }
            assert_eq!(d.lock().unwrap().data("/dati/x"), b"nuovo");
            let t = past::timeline(&c, "/dati/x", false).await.unwrap();
            assert!(!t.versions.is_empty(), "{shell} {rename} {n} {after}: versione persa");
            for v in &t.versions {
                assert_eq!(past::text(&c, &t.path, v.at).await.unwrap().as_deref(), Some("vecchio"), "{shell} {rename} {n} {after}");
            }
            assert!(d.lock().unwrap().notices.is_empty(), "{n} {:?}", d.lock().unwrap().notices);
            if !lost {
                break;
            }
        }
    }
}

/// Una copia cominciata scrivendo nel file stesso, poi ripresa, non è un cambiamento di altri.
#[tokio::test(flavor = "multi_thread")]
async fn sincronizzazione_ripresa_dopo_il_confronto() {
    use shellhen_lib::sync;
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("x"), vec![b'n'; 100_000]).unwrap();
    for (shell, rename) in [(true, false), (false, true), (false, false)] {
        for n in 1.. {
            let mut lost = false;
            for after in [false, true] {
                let mut start = Disk::new();
                (start.shell, start.posix_rename) = (shell, rename);
                start.file("/dati/x", b"vecchio");
                let d = shared(start);
                let c = connected(&d).await;
                let p = sync::plan(&c, tmp.path().to_str().unwrap(), "/dati", true, vec![], &AtomicBool::new(false)).await.unwrap();
                let picks = vec![sync::Pick { path: "x".into(), new: false, was: p.changes[0].was }];
                let mut t = Transfer::sync(tmp.path().into(), "/dati".into(), true, picks, true);
                {
                    let mut d = d.lock().unwrap();
                    d.log.clear();
                    d.cut = Some((n, after));
                }
                let yes = || Answer { direct: vec!["x".into()], ..Default::default() };
                let mut r = go(&mut t, &c, yes()).await;
                if r.lost {
                    lost = true;
                    d.lock().unwrap().cut = None;
                    r = go(&mut t, &*connected(&d).await, yes()).await;
                }
                let d = d.lock().unwrap();
                assert!(r.missed.is_empty() && r.failed.is_empty() && !r.lost, "{shell} {rename} {n} {after} {r:?}");
                assert!(d.data("/dati/x").len() == 100_000, "{shell} {rename} {n} {after}");
            }
            if !lost {
                break;
            }
        }
    }
}

/// Una prova di copia tra due server: con `cut` cade la linea di partenza (`true`) o di arrivo.
async fn cross(a: &finto::Shared, b: &finto::Shared, t: &mut Transfer, answer: Answer) -> files::Report {
    let (from, to) = (connected(a).await, connected(b).await);
    t.run_from(&to, &from, &AtomicBool::new(false), &Control::default(), &|_| {}, &answer).await.unwrap()
}

fn site() -> Disk {
    let mut d = Disk::new();
    d.dir("/dati/sito");
    d.dir("/dati/sito/sotto");
    d.dir("/dati/sito/vuota");
    for (n, data) in tree() {
        d.file(&format!("/dati/sito/{n}"), &data);
    }
    d.nodes.get_mut("/dati/sito/uno").unwrap().mode = 0o100750;
    d.nodes.get_mut("/dati/sito/uno").unwrap().mtime = 1_600_000_000;
    d
}

#[tokio::test(flavor = "multi_thread")]
async fn cartella_da_un_server_a_un_altro() {
    let (a, b) = (shared(site()), shared(Disk::new()));
    let mut t = Transfer::between(vec!["/dati/sito".into()], "/".into(), true, None);
    let r = cross(&a, &b, &mut t, Answer::default()).await;
    assert!(r.copied == 5 && r.failed.is_empty() && r.done == 3_070_004, "{r:?}");
    {
        let (a, b) = (a.lock().unwrap(), b.lock().unwrap());
        for (n, data) in tree() {
            assert!(b.data(&format!("/sito/{n}")) == data, "{n}");
        }
        let of = |d: &Disk, p: &str| (d.nodes[p].mode, d.nodes[p].mtime);
        assert_eq!(of(&b, "/sito/uno"), of(&a, "/dati/sito/uno"));
        assert!(b.nodes.contains_key("/sito/vuota") && b.names("/sito").len() == 5);
        // Sul server di partenza si legge e basta.
        assert!(a.log.iter().all(|l| ["open", "read", "close", "stat", "lstat", "fstat", "realpath", "opendir", "readdir"].contains(&l.split(' ').next().unwrap())), "{:?}", a.log);
    }

    // Di nuovo: si chiede, con i nomi di arrivo, e "solo se più recente" guarda le date dei server.
    a.lock().unwrap().nodes.get_mut("/dati/sito/due").unwrap().mtime = u32::MAX;
    let mut t = Transfer::between(vec!["/dati/sito".into()], "/".into(), false, None);
    let r = cross(&a, &b, &mut t, Answer::default()).await;
    assert!(r.clash.len() == 5 && r.clash.iter().all(|c| c.path.starts_with("/sito/")) && !r.late, "{r:?}");
    let r = cross(&a, &b, &mut t, Answer { rest: Some(Exists::Newer), ..Default::default() }).await;
    assert_eq!((r.copied, r.kept, r.failed.len()), (1, 4, 0), "{r:?}");
}

/// La linea cade in ogni punto, da una parte o dall'altra: si riprende, e il risultato è giusto.
#[tokio::test(flavor = "multi_thread")]
async fn copia_tra_server_ripresa_da_ogni_punto() {
    for source in [true, false] {
        for shell in [true, false] {
            let (mut n, mut resumed) = (1, 0);
            loop {
                let (mut a, mut b) = (site(), Disk::new());
                (a.shell, b.shell) = (shell, shell);
                b.dir("/sito");
                b.file("/sito/due", b"vecchio");
                if source { a.cut = Some((n, n % 2 == 0)) } else { b.cut = Some((n, n % 2 == 0)) }
                let (a, b) = (shared(a), shared(b));
                let mut t = Transfer::between(vec!["/dati/sito".into()], "/".into(), true, Some(Exists::Replace));
                let mut r = cross(&a, &b, &mut t, Answer::default()).await;
                let lost = r.lost;
                for (name, data) in tree() {
                    if let Some(x) = b.lock().unwrap().nodes.get(&format!("/sito/{name}")) {
                        assert!(x.data == data || x.data == b"vecchio", "{name} a metà");
                    }
                }
                if lost {
                    assert_eq!(r.lost_from, source, "{n}");
                    for d in [&a, &b] {
                        let mut d = d.lock().unwrap();
                        d.cut = None;
                        d.log.clear();
                    }
                    r = cross(&a, &b, &mut t, Answer::default()).await;
                    resumed += usize::from(b.lock().unwrap().log.iter().filter(|l| *l == "write").count() < 80);
                }
                assert!(!r.lost && r.failed.is_empty() && r.missed.is_empty() && r.ask.is_empty(), "{source} {n} {r:?}");
                assert_eq!((r.copied, r.done), (5, 3_070_004), "{source} {n}");
                for (name, data) in tree() {
                    assert!(b.lock().unwrap().data(&format!("/sito/{name}")) == data, "{source} {n}: {name}");
                }
                if !lost {
                    break;
                }
                n += if source { 3 } else { 11 };
            }
            assert!(resumed > 0, "{source} {shell}: mai ripreso");
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn copia_sullo_stesso_server() {
    let d = shared(site());
    let c = connected(&d).await;
    // Sopra sé stesso si perderebbe il contenuto.
    let mut t = Transfer::between(vec!["/dati/sito/uno".into(), "/dati/sito/manca".into()], "/dati/sito".into(), true, Some(Exists::Replace));
    let r = go(&mut t, &c, Answer { direct: vec!["/dati/sito/uno".into()], ..Default::default() }).await;
    assert_eq!((r.copied, r.failed.len()), (0, 2), "{r:?}");
    assert_eq!(d.lock().unwrap().data("/dati/sito/uno"), b"1");
    let mut t = Transfer::between(vec!["/dati/sito".into()], "/".into(), true, None);
    let r = go(&mut t, &c, Answer::default()).await;
    assert_eq!(r.copied, 5, "{r:?}");
    // Dentro una propria sottocartella: finisce, con i soli file che c'erano all'inizio.
    let mut t = Transfer::between(vec!["/dati/sito".into()], "/dati/sito/vuota".into(), true, None);
    let r = go(&mut t, &c, Answer::default()).await;
    assert!(r.copied == 5 && r.failed.is_empty(), "{r:?}");
}

/// Pausa, limite di velocità, versione precedente e un file che non si legge.
#[tokio::test(flavor = "multi_thread")]
async fn copia_tra_server_nella_stessa_coda() {
    let mut start = site();
    start.owned("/dati/sito/chiuso", b"x", 0o200, ME);
    let (a, b) = (shared(start), shared(Disk::new()));
    b.lock().unwrap().dir("/sito");
    b.lock().unwrap().file("/sito/uno", b"prima");
    let (from, to) = (connected(&a).await, connected(&b).await);
    let data = tempfile::tempdir().unwrap();
    remember(&to, data.path(), Ok([1; 32]));
    let ctl = Control::default();
    ctl.speed.set(3_000_000);
    ctl.hold.store(true, Ordering::Relaxed);
    let mut t = Transfer::between(vec!["/dati/sito".into()], "/".into(), true, Some(Exists::Replace));
    let start = Instant::now();
    let (never, quiet, none) = (AtomicBool::new(false), |_| {}, Answer::default());
    let (r, _) = tokio::join!(t.run_from(&to, &from, &never, &ctl, &quiet, &none), async {
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(b.lock().unwrap().log.iter().all(|l| l != "write"), "in pausa non si scrive");
        ctl.hold.store(false, Ordering::Relaxed);
    });
    let r = r.unwrap();
    assert!(start.elapsed() > Duration::from_millis(1200), "{:?}", start.elapsed());
    assert_eq!((r.copied, r.failed.len(), r.failed[0].path.as_str()), (5, 1, "/sito/chiuso"), "{r:?}");
    assert!(r.failed[0].reason.starts_with("Server di partenza"), "{r:?}");
    assert_eq!(past::usage(data.path()).unwrap().0, 1);
    a.lock().unwrap().nodes.get_mut("/dati/sito/chiuso").unwrap().mode |= 0o400;
    let r = t.run_from(&to, &from, &never, &ctl, &quiet, &Answer { retry: true, ..Default::default() }).await.unwrap();
    assert!(r.copied == 6 && r.failed.is_empty(), "{r:?}");
}

/// Un server che permette solo di scrivere sopra, senza protezione.
fn plain() -> Disk {
    let mut d = site();
    (d.shell, d.posix_rename) = (false, false);
    d.dir("/dati/altra");
    d.link("/dati/altra/uno", "/dati/sito/uno");
    d.link("/dati/porta", "/dati/sito");
    d
}

/// Chi si copia può essere proprio il file di destinazione, dietro un link o con un altro indirizzo.
#[tokio::test(flavor = "multi_thread")]
async fn lo_stesso_file_da_un_altra_strada() {
    let yes = |p: &str| Answer { direct: vec![p.into()], ..Default::default() };
    for (from, to) in [("/dati/altra/uno", "/dati/sito"), ("/dati/sito/uno", "/dati/porta")] {
        let d = shared(plain());
        let c = connected(&d).await;
        let mut t = Transfer::between(vec![from.into()], to.into(), true, Some(Exists::Replace));
        let r = go(&mut t, &c, yes(&format!("{to}/uno"))).await;
        assert_eq!((r.copied, r.failed.len(), r.ask.len()), (0, 1, 0), "{from} {r:?}");
        assert!(r.failed[0].reason.contains("stesso file"), "{r:?}");
        assert_eq!(d.lock().unwrap().data("/dati/sito/uno"), b"1");
    }
    // Con due indirizzi non si riconosce: il contenuto uguale però non si riscrive.
    let d = shared(plain());
    let mut t = Transfer::between(vec!["/dati/altra/uno".into()], "/dati/sito".into(), true, Some(Exists::Replace));
    let r = cross(&d, &d, &mut t, yes("/dati/sito/uno")).await;
    assert!(r.failed.is_empty() && r.copied == 1 && r.done == 1, "{r:?}");
    let d = d.lock().unwrap();
    assert!(d.data("/dati/sito/uno") == b"1" && !d.log.iter().any(|l| l.starts_with("write-open") && l != "write-open /dati/sito/uno" || l == "write"), "{:?}", d.log);
}

/// Il file di partenza cambia mentre lo si legge: anche scrivendo sopra va detto.
#[tokio::test(flavor = "multi_thread")]
async fn sorgente_che_cambia_scrivendo_sopra() {
    let (mut a, mut b) = (Disk::new(), plain());
    a.file("/dati/uno", &big(0));
    a.meanwhile = Some((20, Box::new(|d| d.file_in_place("/dati/uno", &big(1)[..600_000]))));
    b.file("/dati/sito/uno", b"vecchio");
    let (a, b) = (shared(a), shared(b));
    let answer = Answer { direct: vec!["/dati/sito/uno".into()], ..Default::default() };
    let mut t = Transfer::between(vec!["/dati/uno".into()], "/dati/sito".into(), true, Some(Exists::Replace));
    let r = cross(&a, &b, &mut t, answer).await;
    assert!(a.lock().unwrap().meanwhile.is_none());
    assert_eq!((r.copied, r.failed.len()), (0, 1), "{r:?}");
    assert!(r.failed[0].reason.contains("cambiato durante la copia") && r.failed[0].reason.contains("incompleto"), "{r:?}");
    // Riprovando arriva la versione nuova, intera.
    let r = cross(&a, &b, &mut t, Answer { retry: true, ..Default::default() }).await;
    assert!(r.copied == 1 && r.failed.is_empty(), "{r:?}");
    assert!(b.lock().unwrap().data("/dati/sito/uno") == &big(1)[..600_000]);
}
