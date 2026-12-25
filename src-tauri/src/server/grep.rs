//! Ricerca di un testo dentro i file del server. Legge soltanto: usa `find` e
//! `grep` nelle opzioni comuni a GNU, BSD e BusyBox.

use std::future::Future;
use std::time::Duration;

use russh::ChannelMsg;
use serde::Serialize;

use super::quote;
use crate::ssh::{err, Conn, Res};

const HITS: usize = 500;
const SECONDS: u64 = 60;
const BYTES: usize = 32 << 20;

#[derive(Debug, PartialEq, Serialize)]
pub struct Hit {
    pub path: String,
    pub line: u32,
    pub text: String,
}

#[derive(Debug, Serialize)]
pub struct Found {
    pub hits: Vec<Hit>,
    /// Perché è finita: "done", "limit", "time" oppure "stopped".
    pub end: &'static str,
}

/// Ogni risultato è "./percorso", un byte zero e "riga:testo": così i nomi
/// possono contenere qualsiasi carattere. Il testo cercato non diventa mai
/// un'opzione né un'espressione. Alla chiusura dell'input tutto si ferma.
fn script(path: &str, text: &str) -> String {
    // Nella radice ci sono anche file finti, alcuni senza fine.
    let system = if path == "/" { " -o -path ./proc -o -path ./sys -o -path ./dev" } else { "" };
    format!(
        r#"export LC_ALL=C; unset GREP_OPTIONS
cd {path} 2>/dev/null || exit 3
export SHELLHEN_T={text}
exec 3<&0
if printf 'a\n' | grep -I --null a >/dev/null 2>&1 && ! printf 'a\000\n' | grep -I --null a >/dev/null 2>&1; then
set -- -exec grep -nHiFIs --null -e "$SHELLHEN_T" -- {{}} +
else
# BusyBox non riconosce i file binari e non separa il nome con lo zero.
set -- -exec sh -c 'grep -qiFs -e "$SHELLHEN_T" -- "$@" || exit 0
for f do
grep -qiFs -e "$SHELLHEN_T" -- "$f" || continue
[ "$(head -c 32768 "$f" | tr -dc "\000" | wc -c)" -eq 0 ] || continue
grep -niFs -e "$SHELLHEN_T" -- "$f" | while IFS= read -r l; do printf "%s\000%s\n" "$f" "$l"; done
done' sh {{}} +
fi
find . -type d \( -name .git -o -name .svn -o -name .hg -o -name node_modules{system} \) -prune -o -type f "$@" 2>/dev/null 3<&- &
p=$!
{{ read -r _; kill -STOP $p; pkill -STOP -P $p
for k in $(pgrep -P $p); do pkill -KILL -P $k; done; pkill -KILL -P $p; kill -KILL $p; }} <&3 >/dev/null 2>&1 &
c=$!
wait $p
kill $c
exit 0"#,
        path = quote(path),
        text = quote(text),
    )
}

/// Il pezzo di riga attorno al testo trovato: alcune righe sono lunghissime.
fn excerpt(line: &str, text: &str) -> String {
    let at = line.to_ascii_lowercase().find(&text.to_ascii_lowercase()).unwrap_or(0);
    let from = line[..at].char_indices().rev().nth(59).map_or(0, |(i, _)| i);
    let mut cut: String = line[from..].chars().take(240).collect();
    if from + cut.len() < line.len() {
        cut.push('…');
    }
    if from > 0 { format!("…{cut}") } else { cut }
}

/// Toglie da `buf` i risultati completi.
fn take(buf: &mut Vec<u8>, base: &str, text: &str, hits: &mut Vec<Hit>) {
    let mut start = 0;
    while hits.len() < HITS {
        let rest = &buf[start..];
        let Some(zero) = rest.iter().position(|b| *b == 0) else { break };
        let Some(end) = rest[zero..].iter().position(|b| *b == b'\n').map(|i| zero + i) else { break };
        let name = String::from_utf8_lossy(&rest[..zero]);
        let line = String::from_utf8_lossy(&rest[zero + 1..end]);
        if let Some((Ok(n), found)) = line.split_once(':').map(|(n, t)| (n.parse(), t)) {
            hits.push(Hit {
                path: format!("{}/{}", base.trim_end_matches('/'), name.strip_prefix("./").unwrap_or(&name)),
                line: n,
                text: excerpt(found.trim_end_matches('\r'), text),
            });
        }
        start += end + 1;
    }
    buf.drain(..start);
}

/// Cerca `text` nei file dentro `path`, senza distinguere maiuscole e minuscole.
pub async fn grep(conn: &Conn, path: &str, text: &str, stop: impl Future<Output = ()>) -> Res<Found> {
    if !path.starts_with('/') {
        return Err("Serve un percorso completo".into());
    }
    if text.is_empty() || text.contains(['\n', '\r', '\0']) {
        return Err("Scrivi cosa cercare".into());
    }
    let mut ch = conn.handle.channel_open_session().await.map_err(err)?;
    ch.exec(true, format!("exec sh -c {}", quote(&script(path, text)))).await.map_err(err)?;
    let time = tokio::time::sleep(Duration::from_secs(SECONDS));
    tokio::pin!(stop, time);
    let (mut buf, mut hits, mut size, mut code) = (vec![], vec![], 0, None);
    let end = loop {
        let msg = tokio::select! {
            _ = &mut stop => break "stopped",
            _ = &mut time => break "time",
            m = ch.wait() => m,
        };
        match msg {
            Some(ChannelMsg::Data { data }) => {
                size += data.len();
                buf.extend_from_slice(&data);
                // Una riga enorme arriva a pezzi: si guarda solo quando finisce.
                if data.contains(&b'\n') {
                    take(&mut buf, path, text, &mut hits);
                }
                if hits.len() >= HITS || size > BYTES {
                    break "limit";
                }
            }
            Some(ChannelMsg::ExitStatus { exit_status }) => code = Some(exit_status),
            Some(ChannelMsg::Failure) => return Err("Il server ha rifiutato il comando".into()),
            Some(_) => {}
            None => break "done",
        }
    };
    // La chiusura dell'input ferma la ricerca anche sul server.
    let _ = ch.eof().await;
    let _ = ch.close().await;
    match (end, code) {
        ("done", Some(3)) => Err("Cartella non leggibile".into()),
        ("done", None) => Err("Connessione chiusa".into()),
        _ => Ok(Found { hits, end }),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::io::Read;
    use std::process::{Command, Stdio};

    /// Esegue lo script come farebbe il server; `bin` precede i programmi del sistema.
    fn run(bin: Option<&std::path::Path>, dir: &str, text: &str) -> Vec<Hit> {
        let path = std::env::var("PATH").unwrap();
        let path = bin.map_or(path.clone(), |b| format!("{}:{path}", b.display()));
        let mut c = Command::new("sh").arg("-c").arg(script(dir, text)).env("PATH", path)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
        let mut out = vec![];
        c.stdout.take().unwrap().read_to_end(&mut out).unwrap();
        assert!(c.wait().unwrap().success());
        let mut hits = vec![];
        take(&mut out, dir, text, &mut hits);
        assert!(out.is_empty());
        hits.sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
        hits
    }

    fn list(dir: &std::path::Path) -> Vec<(std::path::PathBuf, std::time::SystemTime)> {
        let mut out = vec![];
        for e in std::fs::read_dir(dir).unwrap().map(|e| e.unwrap()) {
            let m = e.metadata().unwrap();
            out.push((e.path(), m.modified().unwrap()));
            if m.is_dir() {
                out.extend(list(&e.path()));
            }
        }
        out.sort();
        out
    }

    fn check(bin: Option<&std::path::Path>) {
        let tmp = tempfile::tempdir().unwrap();
        // Anche la cartella di partenza può chiamarsi come una da saltare.
        let base = tmp.path().join("l'ora $HOME/node_modules");
        for d in ["sotto dir", ".git", "a/node_modules"] {
            std::fs::create_dir_all(base.join(d)).unwrap();
        }
        let odd = ["it's \"$HOME\" `id`", "-e --help", "a.*[b]\\n\\", "%s; rm -rf *", "  due spazi ", "città €", "--", "*", "\\"];
        let body: String = odd.iter().map(|t| format!("prima {t} dopo\n")).collect();
        let odd_name = "sotto dir/-n:3:'a\"\nb.txt";
        std::fs::write(base.join(odd_name), format!("vuota\n{body}10.0.0.1\r\n")).unwrap();
        for f in [".git/config", "a/node_modules/x.js"] {
            std::fs::write(base.join(f), &body).unwrap();
        }
        std::fs::write(base.join("binario"), format!("\0\u{1}\n{body}10.0.0.1\n")).unwrap();
        std::fs::write(base.join("lunga.js"), format!("{}AGO{}\n", "x".repeat(300_000), "y".repeat(300_000))).unwrap();
        let dir = base.display().to_string();
        let before = list(tmp.path());
        for (i, t) in odd.iter().enumerate() {
            let hits = run(bin, &dir, t);
            let hit = hits.iter().find(|h| h.line == i as u32 + 2).unwrap_or_else(|| panic!("{t}: {hits:?}"));
            assert_eq!((hit.path.as_str(), hit.text.as_str()), (format!("{dir}/{odd_name}").as_str(), format!("prima {t} dopo").as_str()));
            assert!(hits.iter().all(|h| h.path == hit.path && h.text.contains(t)), "{t}: {hits:?}");
        }
        let hits = run(bin, &dir, "10.0.0.1");
        assert_eq!(hits.iter().map(|h| h.text.as_str()).collect::<Vec<_>>(), ["10.0.0.1"]);
        // Il punto non vale "qualsiasi carattere".
        assert!(run(bin, &dir, "10.0.0?1").is_empty());
        let hits = run(bin, &dir, "ago");
        assert!(hits[0].text.contains("xAGOy") && hits[0].text.chars().count() < 250);
        assert_eq!(list(tmp.path()), before);
    }

    #[test]
    fn grep_del_sistema() {
        check(None);
    }

    fn executable(path: &std::path::Path, body: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, body).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Un `grep` con le sole opzioni di BusyBox: niente `--null`, `-I` senza effetto.
    #[test]
    fn grep_essenziale() {
        let bin = tempfile::tempdir().unwrap();
        let real = ["/usr/bin/grep", "/bin/grep"].into_iter().find(|p| std::path::Path::new(p).exists()).unwrap();
        executable(&bin.path().join("grep"), &format!("#!/bin/sh\nfor a do case $a in --) break;; --null) exit 1;; esac; done\nexec {real} -a \"$@\"\n"));
        check(Some(bin.path()));
    }

    /// Con il vero BusyBox, dove è installato.
    #[test]
    fn grep_busybox() {
        let Ok(out) = Command::new("busybox").arg("--list").output() else { return };
        let has = String::from_utf8_lossy(&out.stdout).into_owned();
        let tools = ["sh", "find", "grep", "head", "tr", "wc", "printf"];
        if !tools.iter().all(|t| has.lines().any(|l| l == *t)) {
            return;
        }
        let bin = tempfile::tempdir().unwrap();
        for t in tools {
            executable(&bin.path().join(t), &format!("#!/bin/sh\nexec busybox {t} \"$@\"\n"));
        }
        check(Some(bin.path()));
    }

    /// Alla chiusura dell'input si ferma, anche se `grep` è a metà di un file.
    #[test]
    fn si_ferma() {
        // Nei due modi: con il `grep` completo e con quello essenziale.
        for probe in ["PATH=/usr/bin:/bin; exec grep \"$@\"", "exit 1"] {
            let (bin, dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
            executable(&bin.path().join("grep"), &format!("#!/bin/sh\nfor a do case $a in -nHiFIs|-qiFs) exec sleep 30;; esac; done\n{probe}\n"));
            std::fs::write(dir.path().join("f"), "x").unwrap();
            let path = format!("{}:{}", bin.path().display(), std::env::var("PATH").unwrap());
            let start = std::time::Instant::now();
            let mut c = Command::new("sh").arg("-c").arg(script(&dir.path().display().to_string(), "x")).env("PATH", path)
                .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
            std::thread::sleep(Duration::from_millis(700));
            assert!(c.try_wait().unwrap().is_none(), "finita troppo presto");
            drop(c.stdin.take());
            // L'output si chiude solo quando nessun processo è rimasto.
            c.stdout.take().unwrap().read_to_end(&mut vec![]).unwrap();
            c.wait().unwrap();
            assert!(start.elapsed() < Duration::from_secs(10));
        }
    }
}
