//! Il programma vero, con una cartella dei dati di prova. Solo comandi senza finestra.
#![cfg(unix)]

use std::process::{Command, Output};

fn run(home: &std::path::Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_shellhen"))
        .args(args)
        .env("HOME", home)
        .env("XDG_CONFIG_HOME", home.join("config"))
        .env("LC_ALL", "C")
        .output()
        .unwrap()
}

#[test]
fn riga_di_comando() {
    let home = tempfile::tempdir().unwrap();
    let dir = home.path().join(if cfg!(target_os = "macos") { "Library/Application Support/Shellhen" } else { "config/Shellhen" });
    let out = run(home.path(), &["list", "--json"]);
    assert_eq!((out.status.code(), out.stdout.as_slice()), (Some(0), b"[]\n".as_slice()));

    std::fs::create_dir_all(&dir).unwrap();
    let saved = r#"[{"id":"1","name":"web-1","folder":"A","host":"web","port":22,"user":"anna","notes":"SEGRETO","startCommand":"SEGRETO"}]"#;
    std::fs::write(dir.join("sessions.json"), saved).unwrap();
    let out = run(home.path(), &["list", "--json"]);
    let text = String::from_utf8(out.stdout).unwrap();
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!((v[0]["name"].as_str(), v[0]["port"].as_u64()), (Some("web-1"), Some(22)));
    assert!(!text.contains("SEGRETO"));
    assert_eq!(run(home.path(), &["list"]).stdout, b"A/web-1\tssh\tanna@web:22\n");

    // Errori prima di aprire qualunque finestra.
    assert_eq!(run(home.path(), &["open", "altro"]).status.code(), Some(1));
    assert_eq!(run(home.path(), &["-i", "chiave", "a@b"]).status.code(), Some(2));
    assert!(run(home.path(), &["--help"]).stdout.starts_with(b"Usage"));
}
