//! Quanto costa la distanza: gli stessi file con 40 ms di andata e ritorno.
//! Il server è in memoria e il ritardo è simulato, così chiunque può ripetere la misura:
//!
//!   cargo test --test velocita -- --nocapture

mod finto;

use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use finto::*;
use shellhen_lib::files;

const RTT: Duration = Duration::from_millis(40);

fn took(what: &str, start: Instant) -> Duration {
    let t = start.elapsed();
    println!("{what}: {:.2} s", t.as_secs_f32());
    t
}

#[tokio::test(flavor = "multi_thread")]
async fn tanti_file_piccoli() {
    let d = Arc::new(Mutex::new(Disk::new()));
    let c = connected_far(&d, RTT).await;
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("sito");
    std::fs::create_dir(&src).unwrap();
    for i in 0..200 {
        std::fs::write(src.join(format!("{i}.html")), format!("{i:01024}")).unwrap();
    }
    let go = AtomicBool::new(false);
    // Il tempo di aprire SFTP non fa parte della copia.
    files::list(&c, "/").await.unwrap();
    let mut slow = vec![];
    for what in ["Caricare 200 file da 1 KB", "Sostituirli"] {
        let start = Instant::now();
        files::upload(&c, std::slice::from_ref(&src), "/dati", &Default::default(), &go, &|_| {}).await.unwrap();
        slow.push(took(what, start));
    }
    let dest = tmp.path().join("qui");
    std::fs::create_dir(&dest).unwrap();
    let start = Instant::now();
    files::download(&c, &["/dati/sito".into()], &dest, &go, &|_| {}).await.unwrap();
    slow.push(took("Scaricarli", start));
    for i in 0..200 {
        assert_eq!(std::fs::read_to_string(dest.join(format!("sito/{i}.html"))).unwrap(), format!("{i:01024}"));
    }
    // Uno alla volta servirebbero più di 24 secondi. Sui computer condivisi di GitHub i tempi oscillano.
    let limit = Duration::from_secs(if std::env::var_os("CI").is_some() { 12 } else { 4 });
    assert!(slow.iter().all(|t| *t < limit), "{slow:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn cartella_piena_di_link() {
    let mut d = Disk::new();
    d.dir("/dati/cartella");
    d.file("/dati/vero", b"x");
    d.dir("/link");
    for i in 0..200 {
        d.link(&format!("/link/{i}"), ["/dati/vero", "/dati/cartella", "/dati/niente"][i % 3]);
    }
    let c = connected_far(&Arc::new(Mutex::new(d)), RTT).await;
    files::list(&c, "/").await.unwrap();
    let start = Instant::now();
    let l = files::list(&c, "/link").await.unwrap();
    let t = took("Elencare 200 link", start);
    assert_eq!(l.entries.len(), 200);
    for e in &l.entries {
        let i: usize = e.name.parse().unwrap();
        assert!(e.is_link, "{}", e.name);
        assert_eq!(e.is_dir, i % 3 == 1, "{}", e.name);
    }
    assert!(t < Duration::from_secs(if std::env::var_os("CI").is_some() { 4 } else { 1 }), "{t:?}");
}

/// Un file grande non deve essere più lento di prima: 60 MB, da confrontare a mano.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn un_file_grande() {
    let c = connected_far(&Arc::new(Mutex::new(Disk::new())), RTT).await;
    let tmp = tempfile::tempdir().unwrap();
    let data: Vec<u8> = (0..60_000_000u32).map(|i| (i * 7 % 251) as u8).collect();
    std::fs::write(tmp.path().join("grande"), &data).unwrap();
    let go = AtomicBool::new(false);
    files::list(&c, "/").await.unwrap();
    let start = Instant::now();
    files::upload(&c, &[tmp.path().join("grande")], "/dati", &Default::default(), &go, &|_| {}).await.unwrap();
    took("Caricare 60 MB", start);
    let start = Instant::now();
    let r = files::download(&c, &["/dati/grande".into()], tmp.path(), &go, &|_| {}).await.unwrap();
    took("Scaricarli", start);
    assert!(std::fs::read(&r.saved[0]).unwrap() == data);
}
