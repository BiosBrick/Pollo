//! Prove con dati casuali dei lettori che ricevono dati da fuori.
//!
//! Con `cargo test` ogni prova dura un attimo; la CI le ripete a lungo ogni
//! settimana. `FUZZ_SECONDI` è la durata di ciascuna, `FUZZ_SEME` ripete un errore.

use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::time::{Duration, Instant};

use rand::rngs::StdRng;
use rand::{RngExt, SeedableRng};

use crate::{import, net, record, store, x11};

/// Modifica a caso gli esempi, mescolandoli con pezzi significativi del formato.
fn mutate(rng: &mut StdRng, seeds: &[&[u8]], words: &[&[u8]]) -> Vec<u8> {
    let mut v = seeds[rng.random_range(0..seeds.len())].to_vec();
    for _ in 0..rng.random_range(1..12) {
        let at = rng.random_range(0..=v.len());
        let end = rng.random_range(at..=v.len().min(at + 16));
        match rng.random_range(0..6) {
            0 => drop(v.drain(at..end)),
            1 => v.insert(at, rng.random()),
            2 if at < v.len() => v[at] ^= 1 << rng.random_range(0..8),
            3 => {
                let part = v[at..end].to_vec();
                for _ in 0..rng.random_range(1..40) {
                    v.splice(at..at, part.iter().copied());
                }
            }
            4 => {
                let other = seeds[rng.random_range(0..seeds.len())];
                v.splice(at..end, other.iter().copied());
            }
            _ => {
                let word = words[rng.random_range(0..words.len())];
                v.splice(at..end, word.iter().copied());
            }
        }
    }
    v.truncate(8192);
    v
}

fn fuzz(name: &str, seeds: &[&[u8]], words: &[&[u8]], check: impl Fn(&[u8], &mut StdRng)) {
    let var = |k: &str| std::env::var(k).ok().and_then(|v| v.parse::<u64>().ok());
    let time = Duration::from_millis(var("FUZZ_SECONDI").map_or(200, |s| s * 1000));
    let first = var("FUZZ_SEME");
    let base: u64 = first.unwrap_or_else(rand::random);
    // Un ciclo infinito non farebbe fallire nulla: lo ferma chi guarda l'orologio.
    let (tx, rx) = channel::<u64>();
    let label = name.to_string();
    let watch = std::thread::spawn(move || {
        let mut seed = base;
        loop {
            match rx.recv_timeout(Duration::from_secs(20)) {
                Ok(s) => seed = s,
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {
                    eprintln!("{label}: FUZZ_SEME={seed} blocked");
                    std::process::abort();
                }
            }
        }
    });
    let start = Instant::now();
    let mut n = 0u64;
    while start.elapsed() < time {
        // Ogni caso ha il proprio seme: per ripeterlo basta quello.
        let seed = base.wrapping_add(n);
        let _ = tx.send(seed);
        let mut rng = StdRng::seed_from_u64(seed);
        let data = mutate(&mut rng, seeds, words);
        if let Err(e) = catch_unwind(AssertUnwindSafe(|| check(&data, &mut rng))) {
            eprintln!("{name}: FUZZ_SEME={seed} {:?}", String::from_utf8_lossy(&data));
            resume_unwind(e);
        }
        n += 1;
        if first.is_some() {
            break;
        }
    }
    drop(tx);
    let _ = watch.join();
    println!("{name}: {n}");
}

/// Divide i dati in pezzi, come fa la rete.
fn pieces<'a>(data: &'a [u8], rng: &mut StdRng) -> Vec<&'a [u8]> {
    let (mut out, mut rest) = (vec![], data);
    while !rest.is_empty() {
        let (a, b) = rest.split_at(rng.random_range(1..=rest.len().min(64)));
        out.push(a);
        rest = b;
    }
    out
}

#[test]
fn telnet() {
    fuzz(
        "telnet",
        &[b"login: \r\0", &[255, 253, 31, 255, 251, 1, 255, 250, 24, 1, 255, 240], &[255, 255, b'a', 255, 254, 31]],
        &[&[255], &[255, 250], &[255, 240], &[255, 253, 24], &[255, 250, 24, 1, 255, 240], b"\r\0"],
        |data, rng| {
            let (text, reply) = net::Telnet::new("xterm-256color", 255, 24).feed(data);
            // Un server ostile non deve ottenere molto più di quello che manda.
            assert!(text.len() <= data.len() && reply.len() <= data.len() * 8);
            let mut t = net::Telnet::new("xterm-256color", 255, 24);
            let mut split = (vec![], vec![]);
            for p in pieces(data, rng) {
                let (a, b) = t.feed(p);
                split.0.extend(a);
                split.1.extend(b);
            }
            assert_eq!(split, (text, reply));
        },
    );
}

#[test]
fn x11() {
    let head = |order: u8, len: [u8; 4]| [&[order, 0, 11, 0, 0, 0][..], &len, &[0, 0], b"MIT-MAGIC-COOKIE-1\0\0", &[7; 16]].concat();
    let (little, big) = (head(b'l', [18, 0, 16, 0]), head(b'B', [0, 18, 0, 16]));
    let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    fuzz("x11", &[&little, &big], &[b"l", b"B", &[255, 255], &[0, 0], x11::PROTOCOL.as_bytes()], |data, _| {
        rt.block_on(async {
            let (mut remote, ours) = tokio::io::duplex(16384);
            tokio::io::AsyncWriteExt::write_all(&mut remote, data).await.unwrap();
            drop(remote);
            // Nessun cookie può essere questo: non si deve mai arrivare allo schermo.
            assert!(x11::serve(ours, "no".into()).await.is_err());
        });
    });
}

#[test]
fn sftp_names() {
    let dir = std::path::Path::new("base");
    fuzz("sftp_names", &[b"file.txt", b"..", b"../../etc/passwd", b"C:\\x", "è".as_bytes()], &[b"/", b"\\", b"..", b".", b"\0", b":", b" "], |data, _| {
        let name = String::from_utf8_lossy(data);
        if crate::files::safe_name(&name) {
            // Sul disco si scrive sempre così: su Windows anche "\\" e ":" porterebbero altrove.
            let name = crate::disk::local_name(&name);
            let path = dir.join(&name);
            assert_eq!(path.parent(), Some(dir));
            assert_eq!(path.file_name(), Some(std::ffi::OsStr::new(&name)));
        }
    });
}

/// I file di altri programmi: con qualunque contenuto nessun blocco, e ciò che entra è valido.
#[test]
fn importazione() {
    let dir = tempfile::tempdir().unwrap();
    for (name, seed) in [
        ("a.reg", &include_bytes!("../tests/importa/putty.reg.txt")[..]),
        ("a.ini", include_bytes!("../tests/importa/winscp.ini")),
        ("a.xml", include_bytes!("../tests/importa/filezilla.xml")),
        ("a.remmina", include_bytes!("../tests/importa/ssh.remmina")),
        ("a.csv", include_bytes!("../tests/importa/elenco.csv")),
        ("a.config", b"Host web db\n ProxyJump bast\n LocalForward 1 x:2\nHost bast\n ProxyCommand nc %h %p\nHost *\n User x\n"),
        ("a.json", br#"[{"id":"a","host":"h","port":22,"jump":"b"},{"id":"b","host":"k","port":1,"jump":"a","tunnels":[]},{"id":"x","host":"h","port":22,"jump":"x"}]"#),
    ] {
        let path = dir.path().join(name);
        fuzz(
            name,
            &[seed],
            &[b"\"", b"[", b"]", b"=", b"\\", b"%", b"%FF", b"<", b">", b"<Server>", b"</Folder>", b"<Folder>", b"&#x", b";", b"\n", b"\xff\xfe", br#""jump":"a""#, b"99999", "è".as_bytes()],
            |data, _| {
                std::fs::write(&path, data).unwrap();
                let found = import::compare(import::files(&[path.clone()]), &[]);
                assert!(found.items.iter().all(|i| !i.session.host.is_empty() && !i.session.host.contains(char::is_control)));
                let picks = found.items.into_iter().map(|i| import::Pick { session: i.session, into: None }).collect();
                let mut all = vec![];
                import::apply(&mut all, picks, &crate::identity::Shared::of(&Default::default(), &Default::default())).unwrap();
                for s in &all {
                    let _ = store::chain(s.clone(), &all);
                }
            },
        );
    }
}

#[test]
fn ssh_config() {
    fuzz(
        "ssh_config",
        &[b"Host web db\n HostName=%h.example.com\n Port 2222\n ProxyJump bast\nHost bast\n User root\n", b"Host z\n ProxyJump joe@j.it:99\n IdentityFile \"~/k 1\"\n"],
        &[b"Host ", b"ProxyJump ", b"Match ", b"\n", b"\"", b"=", b"%h", b"*", b"@", b":", b",", b"none", "è".as_bytes()],
        |data, _| {
            let all = crate::config::sessions(&crate::config::Config::text(&String::from_utf8_lossy(data)), "me").sessions;
            for s in &all {
                assert!(s.jump.is_empty() || all.iter().any(|x| x.id == s.jump));
                let _ = store::chain(s.clone(), &all);
            }
        },
    );
}

#[test]
fn server_stats() {
    fuzz(
        "server_stats",
        &[b"0.50 0.1 0.2 1/2 3\nMemTotal:  1000 kB\nMemAvailable: 400 kB\nCPUS 4\n/dev/sda1 9 4 5 45% /\n"],
        &[b"MemTotal:", b"MemAvailable:", b"99999999999999999999", b"18446744073709551615 kB", b"CPUS ", b"-1", b"\n", b" "],
        |data, _| drop(crate::parse_stats(&String::from_utf8_lossy(data))),
    );
}

/// L'output del server finisce nelle registrazioni: il file deve restare leggibile.
#[test]
fn terminal_output() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("t.cast");
    fuzz(
        "terminal_output",
        &[b"\x1b[31mrosso\x1b[0m\r\n", "è 🐔 日本".as_bytes()],
        &[b"\x1b]0;", b"\x07", b"\x1b[", b"\"", b"\\", b"\n", &[0xf0, 0x9f], &[0xff], "🐔".as_bytes()],
        |data, rng| {
            let mut r = record::Recorder::new(&file, 80, 24).unwrap();
            for p in pieces(data, rng) {
                r.output(p).unwrap();
            }
            r.finish().unwrap();
            let text = std::fs::read_to_string(&file).unwrap();
            let said: String = text.lines().skip(1).map(|l| serde_json::from_str::<(f64, String, String)>(l).unwrap().2).collect();
            if let Ok(whole) = std::str::from_utf8(data) {
                assert_eq!(said, whole);
            }
        },
    );
}

/// La sorgente della squadra la scrivono altri: qualunque cosa contenga, si prende solo dov'è il server.
#[test]
fn squadra() {
    let shared = crate::identity::Shared::of(&serde_json::json!([]), &serde_json::json!({}));
    let base = crate::team::Source { id: "s".into(), folder: "F".into(), at: "x/hosts".into(), kind: "file".into(), ..Default::default() };
    fuzz(
        "squadra",
        &[
            b"[web]\nw[01:03] ansible_user=x ansible_host='h'\n[a:children]\nweb\n[a:vars]\nansible_port=22\n",
            br#"{"_meta":{"hostvars":{"a":{"ansible_host":"h","ansible_port":22}}},"web":{"hosts":["a"],"children":["web"]}}"#,
            br#"[{"id":"a","host":"h","jump":"b","startCommand":"id","agentForward":true},{"id":"b","host":"k","proxy":{"kind":"command","command":"id"},"jump":"a"}]"#,
        ],
        &[b"[", b"]", b":", b"[1:99999999]", b"[a:z]", b"ansible_port=", b"\"", b"'", b"\n", b"#", b"=", b"{", b"}", b"children", "è".as_bytes()],
        |data, _| {
            for at in ["x/hosts", "x/a.json"] {
                let s = crate::team::Source { at: at.into(), ..base.clone() };
                let Ok(n) = crate::team::plan(&s, data, &[], &shared) else { continue };
                for x in &n.sessions {
                    assert!(x.start_command.is_empty() && x.proxy.command.is_empty() && !x.agent_forward && x.tunnels.is_empty() && matches!(x.identity.as_str(), "" | "folder"));
                    assert!(x.folder == "F" || x.folder.starts_with("F/"));
                    let _ = store::chain(x.clone(), &n.sessions);
                }
                let again = crate::team::plan(&n.source, data, &n.sessions, &shared).unwrap();
                assert!(!again.plan.news && again.plan.added.is_empty() && again.plan.changed.is_empty() && again.plan.removed.is_empty());
            }
        },
    );
}

/// Il file comune, dopo la cifratura: chi conosce la passphrase può scriverci qualunque cosa.
#[test]
fn file_comune() {
    fuzz(
        "file_comune",
        &[br#"{"shellhen":1,"sessions":[{"id":"a","host":"h","port":22}],"identities":[],"recipes":[{"id":"r","name":"n","command":"c","run":true}],"settings":{"folders":{"F":{"env":"prod"}}},"sync":{"version":1,"seen":{"x":3},"marks":{"sessions":{"a":{"":"x:1","place":"x:2"}},"recipes":{"r":{"":"x:1","name":"x:1","command":"x:3","group":"x:1","note":"x:1"}},"folders":{"F":{"":"x:1","env":"x:1"}}}}}"#],
        &[b"\"", b"{", b"}", b"x:9", b"null", b"[]", b"0", b"99999999999999999999", b"\"a\"", b"sessions", b"folders"],
        |data, _| {
            if let Ok(v) = serde_json::from_slice(data) {
                crate::devices::again(&v);
            }
        },
    );
}
