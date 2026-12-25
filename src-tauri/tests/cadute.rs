//! La linea che cade e gli errori che poi si riprovano: nulla deve risultare copiato senza esserlo.
//! In un file a parte: sono prove pesanti, e rallenterebbero quelle a tempo di `coda.rs`.

mod finto;

use std::sync::atomic::AtomicBool;
use std::time::Duration;

use finto::*;
use shellhen_lib::files::Report;
use shellhen_lib::past;
use shellhen_lib::queue::{Answer, Control, Exists, State, Transfer};

/// I tipi di server: con una shell o solo SFTP, che scambia, che sa solo rinominare, che non sa fare nemmeno quello.
const SERVERS: [(bool, bool, Option<&str>); 6] =
    [(true, true, None), (true, false, None), (true, true, Some("posix-rename")), (false, true, None), (false, false, None), (false, false, Some("rename"))];

fn server((shell, rename, refuse): (bool, bool, Option<&'static str>)) -> Disk {
    let mut d = Disk::new();
    (d.shell, d.posix_rename) = (shell, rename);
    d.refuse.extend(refuse);
    d
}

/// La linea cade alla prossima richiesta numero `n`, oppure non cade più.
fn cut(d: &Shared, n: Option<(usize, bool)>) {
    let mut d = d.lock().unwrap();
    d.log.clear();
    d.cut = n;
}

/// Continua finché serve, con la linea che cade a ognuno dei punti di `cuts`. Dice se è caduta ogni volta.
async fn stubborn(t: &mut Transfer, d: &Shared, cuts: &[(usize, bool)], yes: impl Fn() -> Answer) -> (Report, bool) {
    for c in cuts {
        cut(d, Some(*c));
        let r = go(t, &*connected(d).await, yes()).await;
        if !r.lost {
            return (r, false);
        }
    }
    // Lascia finire al vecchio server ciò che stava facendo.
    tokio::time::sleep(Duration::from_millis(5)).await;
    cut(d, None);
    (go(t, &*connected(d).await, yes()).await, true)
}

#[tokio::test(flavor = "multi_thread")]
async fn cento_file_ripresi() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("tanti");
    std::fs::create_dir(&src).unwrap();
    for i in 0..100 {
        std::fs::write(src.join(i.to_string()), i.to_string()).unwrap();
    }
    for kind in SERVERS {
        for n in (1..).step_by(37) {
            let d = shared(server(kind));
            let mut t = Transfer::upload(vec![src.clone()], "/dati".into(), true, None);
            let (r, lost) = stubborn(&mut t, &d, &[(n, n % 2 == 0)], Answer::default).await;
            assert_eq!((r.lost, r.copied, r.failed.len(), r.missed.len()), (false, 100, 0, 0), "{kind:?} {n} {r:?}");
            let d = d.lock().unwrap();
            for i in 0..100 {
                assert_eq!(d.data(&format!("/dati/tanti/{i}")), i.to_string().as_bytes(), "{kind:?} {n}");
            }
            if !lost {
                break;
            }
        }
    }
    for shell in [true, false] {
        for n in (1..).step_by(23) {
            let mut start = server((shell, true, None));
            start.dir("/dati/tanti");
            for i in 0..100 {
                start.file(&format!("/dati/tanti/{i}"), i.to_string().as_bytes());
            }
            let d = shared(start);
            let dest = tempfile::tempdir().unwrap();
            let mut t = Transfer::download(vec!["/dati/tanti".into()], dest.path().into(), true);
            let (r, lost) = stubborn(&mut t, &d, &[(n, n % 2 == 0)], Answer::default).await;
            assert_eq!((r.lost, r.copied, r.failed.len()), (false, 100, 0), "{n} {r:?}");
            for i in 0..100 {
                assert_eq!(std::fs::read_to_string(dest.path().join(format!("tanti/{i}"))).unwrap(), i.to_string(), "{n}");
            }
            if !lost {
                break;
            }
        }
    }
}

/// Due cadute di fila, in ogni punto e con ogni tipo di server: tutto arriva intero, e nulla risulta copiato senza esserlo.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn nulla_risulta_copiato_senza_esserlo() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    // Lunghi quanto quelli di prima: la sola dimensione non dice chi dei due c'è.
    let files = [("nuovo", vec![b'n'; 90_000], 0o644), ("uguale", b"porta=81".to_vec(), 0o644), ("chiuso", big(3)[..1_200_000].to_vec(), 0o444)];
    let paths: Vec<_> = files.iter().map(|(n, data, mode)| {
        let p = tmp.path().join(n);
        std::fs::write(&p, data).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(*mode)).unwrap();
        p
    }).collect();
    for kind in SERVERS {
        // Un punto ogni cinque, diversi per ogni server: tutti insieme durano un minuto.
        for n in (1 + SERVERS.iter().position(|k| *k == kind).unwrap()..).step_by(5) {
            let mut start = server(kind);
            start.file("/dati/uguale", b"porta=80");
            let d = shared(start);
            let mut t = Transfer::upload(paths.clone(), "/dati".into(), true, Some(Exists::Replace));
            let yes = || Answer { direct: vec!["/dati/uguale".into()], ..Default::default() };
            let (r, lost) = stubborn(&mut t, &d, &[(n, n % 2 == 0), (3 + n * 7 % 40, n % 3 == 0)], yes).await;
            let mut d = d.lock().unwrap();
            assert_eq!((r.lost, r.copied, r.failed.len(), r.missed.len(), r.ask.len()), (false, 3, 0, 0, 0), "{kind:?} {n} {r:?}");
            for (name, data, mode) in &files {
                let x = &d.nodes[&format!("/dati/{name}")];
                assert!(x.data == *data, "{kind:?} {n}: {name}, {} byte", x.data.len());
                assert_eq!(x.mode & 0o777, *mode, "{kind:?} {n}: {name}");
            }
            d.nodes.retain(|k, _| !k.contains(".shellhen-"));
            assert_eq!(d.names("/dati").len(), 3, "{kind:?} {n}: {:?}", d.names("/dati"));
            if !lost && d.cut.is_some_and(|c| c.0 == n) {
                break;
            }
        }
    }
}

/// Rifiutato lo scambio, la copia si toglie: che non ci sia più non vuol dire che ha preso il posto del vecchio.
#[tokio::test(flavor = "multi_thread")]
async fn copia_tolta_non_e_copia_arrivata() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("x"), "porta=81").unwrap();
    let yes = || Answer { direct: vec!["/dati/x".into()], ..Default::default() };
    for kind in SERVERS.into_iter().chain([(false, true, Some("posix-rename"))]) {
        for n in 1.. {
            let mut all = true;
            for after in [false, true] {
                // La seconda volta cade anche mentre riprende.
                for more in [None, Some((6, true))] {
                    let mut start = server(kind);
                    start.file("/dati/x", b"porta=80");
                    let d = shared(start);
                    let mut t = Transfer::upload(vec![tmp.path().join("x")], "/dati".into(), true, Some(Exists::Replace));
                    let cuts: Vec<_> = [(n, after)].into_iter().chain(more).collect();
                    let (r, lost) = stubborn(&mut t, &d, &cuts, yes).await;
                    let d = d.lock().unwrap();
                    assert_eq!((r.copied, r.failed.len(), d.data("/dati/x")), (1, 0, &b"porta=81"[..]), "{kind:?} {n} {after} {more:?} {r:?}");
                    all &= lost || more.is_some();
                }
            }
            if !all {
                break;
            }
        }
    }
}

/// Senza rename il file nasce con il suo nome: dopo una caduta è il nostro, a metà, non quello di un altro.
#[tokio::test(flavor = "multi_thread")]
async fn a_meta_con_il_nome_vero() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("x"), &big(0)[..600_000]).unwrap();
    for both in [false, true] {
        for n in 1.. {
            let mut all = true;
            for after in [false, true] {
                let mut start = server((false, false, Some("rename")));
                if both {
                    start.file("/dati/x", b"suo");
                }
                let d = shared(start);
                let mut t = Transfer::upload(vec![tmp.path().join("x")], "/dati".into(), true, Some(Exists::Both));
                let (r, lost) = stubborn(&mut t, &d, &[(n, after)], Answer::default).await;
                assert_eq!((r.copied, r.missed.len(), r.failed.len(), r.ask.len()), (1, 0, 0, 0), "{both} {n} {after} {r:?}");
                let d = d.lock().unwrap();
                assert!(d.data(if both { "/dati/x (1)" } else { "/dati/x" }) == &big(0)[..600_000], "{both} {n} {after}");
                assert_eq!(d.names("/dati").iter().filter(|n| !n.starts_with(".shellhen-")).count(), 1 + usize::from(both), "{both} {n} {after}");
                all &= lost;
            }
            if !all {
                break;
            }
        }
    }
    // Se mentre la linea era giù un altro ci ha messo il suo, più lungo, non si tocca.
    let d = shared(server((false, false, Some("rename"))));
    let mut t = Transfer::upload(vec![tmp.path().join("x")], "/dati".into(), true, None);
    cut(&d, Some((40, true)));
    assert!(go(&mut t, &*connected(&d).await, Answer::default()).await.lost);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(d.lock().unwrap().nodes.contains_key("/dati/x"));
    d.lock().unwrap().file("/dati/x", &big(5));
    cut(&d, None);
    let r = go(&mut t, &*connected(&d).await, Answer::default()).await;
    assert_eq!((r.copied, r.missed.len()), (0, 1), "{r:?}");
    assert!(d.lock().unwrap().data("/dati/x") == big(5));
}

/// Un file che non si può conservare non toglie le versioni agli altri.
#[tokio::test(flavor = "multi_thread")]
async fn versioni_degli_altri_file() {
    let (tmp, data) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let src = tmp.path().join("tanti");
    std::fs::create_dir(&src).unwrap();
    let mut start = Disk::new();
    start.dir("/dati/tanti");
    for i in 0..60 {
        std::fs::write(src.join(i.to_string()), format!("nuovo {i}")).unwrap();
        start.file(&format!("/dati/tanti/{i}"), format!("vecchio {i}").as_bytes());
    }
    let d = shared(start);
    let c = connected(&d).await;
    remember(&c, data.path(), Ok([1; 32]));
    let mut t = Transfer::upload(vec![src.clone()], "/dati".into(), true, None);
    assert_eq!(go(&mut t, &c, Answer::default()).await.clash.len(), 60);
    std::fs::remove_file(src.join("7")).unwrap();
    let r = go(&mut t, &c, Answer { rest: Some(Exists::Replace), ..Default::default() }).await;
    assert_eq!((r.copied, r.failed.len()), (59, 1), "{r:?}");
    assert_eq!(past::usage(data.path()).unwrap().0, 59);
    let d = d.lock().unwrap();
    // Per lui non è cambiato nulla: niente avvisi, e il server non è stato toccato.
    assert!(d.notices.is_empty(), "{:?}", d.notices);
    assert_eq!(d.data("/dati/tanti/7"), b"vecchio 7");
}

/// Sul server due file non si leggono: si sostituiscono, lo si dice una volta, e gli altri hanno la loro versione.
#[tokio::test(flavor = "multi_thread")]
async fn versione_di_un_file_illeggibile() {
    let (tmp, data) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut start = Disk::new();
    let paths: Vec<_> = (0..20).map(|i| {
        start.owned(&format!("/dati/{i}"), b"vecchio", if i < 2 { 0o200 } else { 0o644 }, ME);
        let p = tmp.path().join(i.to_string());
        std::fs::write(&p, "nuovo").unwrap();
        p
    }).collect();
    let d = shared(start);
    let c = connected(&d).await;
    remember(&c, data.path(), Ok([1; 32]));
    let r = go(&mut Transfer::upload(paths, "/dati".into(), true, Some(Exists::Replace)), &c, Answer::default()).await;
    assert_eq!((r.copied, r.failed.len(), past::usage(data.path()).unwrap().0), (20, 0, 18), "{r:?}");
    let d = d.lock().unwrap();
    assert!(d.notices.len() == 1 && d.notices[0].contains("/dati/"), "{:?}", d.notices);
}

/// Riprovando si rilegge anche ciò che non si era potuto leggere.
#[tokio::test(flavor = "multi_thread")]
async fn riprova_anche_le_cartelle() {
    let retry = || Answer { retry: true, ..Default::default() };
    for name in ["opendir", "lstat", "stat"] {
        let tmp = tempfile::tempdir().unwrap();
        let mut start = Disk::new();
        start.dir("/dati/t");
        start.dir("/dati/t/sotto");
        start.file("/dati/t/a", b"a");
        start.file("/dati/t/sotto/b", b"bb");
        start.file("/dati/sciolto", b"ccc");
        start.refuse.insert(name);
        let d = shared(start);
        let c = connected(&d).await;
        let ctl = Control::default();
        let mut t = Transfer::download(vec!["/dati/t".into(), "/dati/sciolto".into()], tmp.path().into(), true);
        let never = AtomicBool::new(false);
        let r = t.run(&c, &never, &ctl, &|_| {}, &Answer::default()).await.unwrap();
        assert_eq!(r.failed.is_empty(), name == "lstat", "{name} {r:?}");
        // La linea cade mentre si rilegge: resta tutto da riprovare.
        if !r.failed.is_empty() {
            cut(&d, Some((3, true)));
            let c = connected(&d).await;
            let r2 = t.run(&c, &never, &ctl, &|_| {}, &retry()).await.unwrap();
            assert!(r2.lost && r2.failed.len() == r.failed.len(), "{name} {r2:?}");
        }
        cut(&d, None);
        d.lock().unwrap().refuse.clear();
        let c = connected(&d).await;
        let r = t.run(&c, &never, &ctl, &|_| {}, &retry()).await.unwrap();
        assert!(r.failed.is_empty() && r.copied == 3 && r.done == 6 && r.renamed.is_empty(), "{name} {r:?}");
        assert_eq!(std::fs::read(tmp.path().join("t/a")).unwrap(), b"a");
        assert_eq!(std::fs::read(tmp.path().join("t/sotto/b")).unwrap(), b"bb");
        assert_eq!(std::fs::read_dir(tmp.path()).unwrap().count(), 2, "{name}");
        let states = ctl.files(10);
        assert!(states.len() == 3 && states.iter().all(|s| s.state == State::Done), "{name} {states:?}");
    }
}

/// Lo stesso caricando: una cartella di questo computer che prima non si apriva.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn riprova_le_cartelle_di_qui() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("su/chiusa");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(tmp.path().join("su/a"), "a").unwrap();
    std::fs::write(dir.join("b"), "b").unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0)).unwrap();
    // root apre tutto: per lui il caso non esiste.
    let closed = std::fs::read_dir(&dir).is_err();
    let d = shared(Disk::new());
    let c = connected(&d).await;
    let mut t = Transfer::upload(vec![tmp.path().join("su")], "/dati".into(), true, None);
    let r = go(&mut t, &c, Answer::default()).await;
    assert_eq!(r.failed.len(), usize::from(closed), "{r:?}");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    let r = go(&mut t, &c, Answer { retry: true, ..Default::default() }).await;
    assert!(r.failed.is_empty() && r.copied == 2, "{r:?}");
    assert_eq!(d.lock().unwrap().data("/dati/su/chiusa/b"), b"b");
}

/// Un file in sola lettura già pronto, con la linea caduta prima che prendesse il suo nome.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn sola_lettura_ripreso_e_ripulito() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("x");
    std::fs::write(&file, &big(0)[..1_500_000]).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o444)).unwrap();
    for n in 50.. {
        let d = shared(Disk::new());
        let mut t = Transfer::upload(vec![file.clone()], "/dati".into(), true, None);
        let (r, lost) = stubborn(&mut t, &d, &[(n, true)], Answer::default).await;
        assert!(r.failed.is_empty() && r.copied == 1, "{n} {r:?}");
        let d = d.lock().unwrap();
        assert_eq!((d.nodes["/dati/x"].mode & 0o777, d.names("/dati").len()), (0o444, 1), "{n}");
        if !lost {
            break;
        }
    }
    // Quello non riuscito non lascia la sua copia sul server quando si rinuncia.
    let d = shared(Disk::new());
    let mut t = Transfer::upload(vec![file.clone()], "/dati".into(), true, None);
    cut(&d, Some((50, true)));
    assert!(go(&mut t, &*connected(&d).await, Answer::default()).await.lost);
    tokio::time::sleep(Duration::from_millis(50)).await;
    cut(&d, None);
    std::fs::remove_file(&file).unwrap();
    let c = connected(&d).await;
    let r = go(&mut t, &c, Answer::default()).await;
    assert_eq!((r.failed.len(), d.lock().unwrap().names("/dati").len()), (1, 1), "{r:?}");
    t.clean(&c).await;
    assert!(d.lock().unwrap().names("/dati").is_empty());
}

/// Una cartella in sola lettura si chiude alla fine, e per riprovare si riapre.
#[cfg(unix)]
#[tokio::test(flavor = "multi_thread")]
async fn riprova_in_una_cartella_di_sola_lettura() {
    use std::os::unix::fs::PermissionsExt;
    let retry = || Answer { retry: true, ..Default::default() };
    let tmp = tempfile::tempdir().unwrap();
    let mut start = Disk::new();
    start.dir("/dati/t");
    start.file("/dati/t/a", b"a");
    start.file("/dati/t/b", b"b");
    start.nodes.get_mut("/dati/t").unwrap().mode = 0o040555;
    start.refuse.insert("open");
    let d = shared(start);
    let c = connected(&d).await;
    let mut t = Transfer::download(vec!["/dati/t".into()], tmp.path().into(), true);
    let here = tmp.path().join("t");
    let mode = || std::fs::metadata(&here).unwrap().permissions().mode() & 0o777;
    assert_eq!((go(&mut t, &c, Answer::default()).await.failed.len(), mode()), (2, 0o555));
    d.lock().unwrap().refuse.clear();
    let r = go(&mut t, &c, retry()).await;
    let now = mode();
    std::fs::set_permissions(&here, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(r.failed.is_empty() && r.copied == 2 && now == 0o555, "{now:o} {r:?}");

    // Caricando, anche se la linea cade mentre si riprova.
    std::fs::set_permissions(&here, std::fs::Permissions::from_mode(0o555)).unwrap();
    for n in (1..60).step_by(3) {
        let d = shared(Disk::new());
        d.lock().unwrap().refuse.insert("create");
        let mut t = Transfer::upload(vec![here.clone()], "/dati".into(), true, None);
        let r = go(&mut t, &*connected(&d).await, Answer::default()).await;
        assert_eq!((r.failed.len(), d.lock().unwrap().nodes["/dati/t"].mode & 0o777), (2, 0o555), "{r:?}");
        d.lock().unwrap().refuse.clear();
        cut(&d, Some((n, true)));
        let mut r = go(&mut t, &*connected(&d).await, retry()).await;
        cut(&d, None);
        if r.lost {
            r = go(&mut t, &*connected(&d).await, Answer::default()).await;
        }
        if !r.failed.is_empty() {
            r = go(&mut t, &*connected(&d).await, retry()).await;
        }
        assert!(!r.lost && r.failed.is_empty() && r.copied == 2, "{n} {r:?}");
        assert_eq!(d.lock().unwrap().nodes["/dati/t"].mode & 0o777, 0o555, "{n}");
    }
    std::fs::set_permissions(&here, std::fs::Permissions::from_mode(0o755)).unwrap();
}

/// Due file scelti con lo stesso nome: uno solo può prendere quel posto, e l'altro va detto.
#[tokio::test(flavor = "multi_thread")]
async fn due_scelti_con_lo_stesso_nome() {
    let tmp = tempfile::tempdir().unwrap();
    let paths: Vec<_> = ["a", "b"].iter().map(|n| {
        std::fs::create_dir(tmp.path().join(n)).unwrap();
        std::fs::write(tmp.path().join(n).join("conf"), n).unwrap();
        tmp.path().join(n).join("conf")
    }).collect();
    for there in [true, false] {
        let mut start = Disk::new();
        if there {
            start.file("/dati/conf", b"vecchio");
        }
        let d = shared(start);
        let c = connected(&d).await;
        let mut t = Transfer::upload(paths.clone(), "/dati".into(), true, Some(Exists::Replace));
        for retry in [false, true] {
            let r = go(&mut t, &c, Answer { retry, ..Default::default() }).await;
            assert_eq!((r.copied, r.failed.len(), r.missed.len()), (1, 1, 0), "{r:?}");
            assert!(r.failed[0].path == paths[1].display().to_string() && r.failed[0].reason.contains("stesso nome"), "{r:?}");
            assert_eq!(d.lock().unwrap().data("/dati/conf"), b"a");
        }
    }
}
