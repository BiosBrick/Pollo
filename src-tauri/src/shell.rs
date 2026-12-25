//! I file di un server che non offre SFTP, con i comandi della sua shell.
//!
//! Servono solo comandi che hanno anche i dispositivi piccoli (busybox). Ogni script dice
//! com'è andata con una riga che comincia con un segno, perché la shell può stampare altro
//! all'avvio; quello che segue sono i dati, così come sono.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use russh::client::Msg;
use russh::{ChannelMsg, ChannelReadHalf, ChannelWriteHalf};
use russh_sftp::protocol::{File, FileAttributes, StatusCode};
use tokio::sync::Semaphore;

use crate::place::{no, Fail, Got, Place, Reader, Start, Writer};
use crate::server::quote;
use crate::ssh::{Link, REFUSED};

/// Quanti byte si saltano alla volta per leggere da metà.
const BLOCK: u64 = 64 * 1024;

/// Come il server racconta un file: dipende da quale `stat` ha, se ne ha uno.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Tool {
    Gnu,
    Bsd,
    /// Solo `ls`, e `date` per l'ora esatta.
    Ls,
}

pub struct Shell {
    handle: Arc<Link>,
    mark: String,
    tool: Tool,
    /// Comandi brevi insieme: si aggiungono ai file aperti.
    turns: Semaphore,
}

/// `f` è il file di cui si parla. `why` dice perché un comando su `f` non è riuscito.
const START: &str = r#"export LC_ALL=C; L=
say() { echo "$m$1"; exit; }
there() { [ -e "$1" ] || { [ -z "$L" ] && [ -L "$1" ]; }; }
dir() { case $1 in */*) d=${1%/*}/;; *) d=.;; esac; }
why() { there "$f" && say fail; dir "$f"; [ -d "$d" ] && [ ! -x "$d" ] && say denied; say gone; }
"#;

const LS: &str = r#"st() { for x; do t=$(date -r "$x" +%s 2>/dev/null); ls -ldn$L "$x" 2>/dev/null | { read -r l && echo "${t:--} $l" || echo x; }; done; }
"#;

/// Gruppi di nomi e, per ognuno, una riga di dati: un nome può contenere di tutto tranne lo zero.
const LIST: &str = r#"there "$f" || why; [ -d "$f" ] || say fail; [ -x "$f" ] && [ -r "$f" ] && cd "$f" || say denied
say_all() { [ $# = 0 ] && return; printf '%s\0' "$@"; printf '\0'; o=$(st "$@" 2>/dev/null)
[ "$(printf '%s\n' "$o" | wc -l)" -eq $# ] || o=$(for x; do st "$x" 2>/dev/null || echo x; done); printf '%s\0' "$o"; }
echo "${m}ok"; set --
for x in * .*; do case $x in .|..) continue;; esac; [ -e "./$x" ] || [ -L "./$x" ] || continue
set -- "$@" "./$x"; [ $# -lt 100 ] || { say_all "$@"; set --; }; done; say_all "$@""#;

/// `$(...)` toglie gli a capo finali, che possono far parte del nome: il punto li conserva.
const REAL: &str = r#"nl='
'
if [ -d "$f" ]; then p=$(cd "$f" && pwd -P && echo .); p=${p%"$nl".}
elif p=$(readlink -f "$f" 2>/dev/null && echo .) && p=${p%"$nl".} && [ -n "$p" ]; then :
else dir "$f"; p=$(cd "$d" && pwd -P && echo .) || why; p=${p%"$nl".}; p=${p%/}/${f##*/}; fi
[ -n "$p" ] || case $f in /*) p=$f;; *) why;; esac; echo "${m}ok"; printf '%s\n' "$p""#;

/// Il secondo nome di un file, che non può prendere il posto di un altro, e poi via il primo.
/// Cartelle, link e dischi senza doppi nomi si spostano, dopo aver guardato.
const MOVE: &str = r#"there "$f" || why; there "$t" && say taken
if [ ! -d "$f" ] && [ ! -L "$f" ] && ln "$f" "$t" 2>/dev/null; then rm -f "$f" && say ok; rm -f "$t"; say fail; fi
there "$t" && say taken; mv "$f" "$t" </dev/null || say fail; say ok"#;

const OVER: &str = r#"there "$f" || why; [ -d "$t" ] && say fail; mv -f "$f" "$t" </dev/null || say fail; say ok"#;

/// Dentro una sottoshell: in `sh` un file che non si apre chiude tutto lo script.
const NEW: &str = r#"u=$(umask); umask 077; ( set -C; : >"$f" ) || { there "$f" && say taken; dir "$f"; [ -d "$d" ] || say gone; say fail; }
chmod "$(printf %o $((0$p & ~0$u)))" "$f"; echo "${m}ok"; cat >"$f""#;

fn safe(path: &str) -> String {
    match path {
        "" => ".".into(),
        p if p.starts_with('-') => format!("./{p}"),
        p => p.into(),
    }
}

/// Un comando in corso sul server.
pub struct Run {
    read: ChannelReadHalf,
    write: ChannelWriteHalf<Msg>,
    /// Arrivato e non ancora letto.
    kept: Vec<u8>,
    said: Vec<u8>,
    code: Option<u32>,
    refused: bool,
    handle: Arc<Link>,
}

impl Run {
    /// `false` quando il comando è finito.
    fn note(&mut self, m: Option<ChannelMsg>) -> bool {
        match m {
            Some(ChannelMsg::Data { data }) => self.kept.extend_from_slice(&data),
            Some(ChannelMsg::ExtendedData { data, .. }) if self.said.len() < 4096 => self.said.extend_from_slice(&data),
            Some(ChannelMsg::ExitStatus { exit_status }) => self.code = Some(exit_status),
            // Con un segnale non c'è un codice, e senza codice non è andata bene.
            Some(ChannelMsg::ExitSignal { .. }) => self.code = Some(255),
            Some(ChannelMsg::Failure) => {
                self.refused = true;
                return false;
            }
            Some(ChannelMsg::Close) | None => return false,
            _ => {}
        }
        true
    }

    async fn step(&mut self) -> bool {
        let m = self.read.wait().await;
        self.note(m)
    }

    /// Perché è finito male: il server lo ha detto, oppure la linea non c'è più.
    async fn failed(&self) -> Fail {
        if self.refused {
            return Fail::Said(StatusCode::Failure, REFUSED.into());
        }
        if self.code.is_none() && lost(&self.handle).await {
            return Fail::Lost;
        }
        let text = String::from_utf8_lossy(&self.said);
        let low = text.to_lowercase();
        let code = if ["permission denied", "not permitted", "read-only"].iter().any(|w| low.contains(w)) {
            StatusCode::PermissionDenied
        } else if ["no such file", "nonexistent"].iter().any(|w| low.contains(w)) {
            StatusCode::NoSuchFile
        } else {
            StatusCode::Failure
        };
        // "sh: 3: cannot create /x: Permission denied": conta la fine.
        let last = text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
        Fail::Said(code, last.rsplit(": ").next().unwrap_or("").chars().take(200).collect())
    }

    async fn drain(&mut self) {
        while self.step().await {}
    }
}

/// Il canale si è chiuso: è la linea? Se ne accorge poco dopo.
async fn lost(handle: &Link) -> bool {
    for _ in 0..20 {
        if handle.is_closed() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

impl Shell {
    /// `None` se il server non esegue comandi, o non quelli che servono.
    pub async fn new(handle: Arc<Link>) -> Option<Self> {
        let mark = format!("@{}:", uuid::Uuid::new_v4().simple());
        let mut s = Shell { handle, mark, tool: Tool::Gnu, turns: Semaphore::new(2) };
        let probe = "for c in cat ls mv rm dd chmod mkdir rmdir; do command -v $c >/dev/null 2>&1 || say no; done
stat -c %f / >/dev/null 2>&1 && say 1; stat -f %p / >/dev/null 2>&1 && say 2; ls -ldn / >/dev/null 2>&1 && say 3; say no";
        s.tool = match s.start(".", probe, 10).await.ok()?.1.as_str() {
            "1" => Tool::Gnu,
            "2" => Tool::Bsd,
            "3" => Tool::Ls,
            _ => return None,
        };
        Some(s)
    }

    /// Fa partire uno script e aspetta la sua prima riga.
    async fn start(&self, path: &str, script: &str, tries: u32) -> Got<(Run, String)> {
        let st = match self.tool {
            Tool::Gnu => "st() { stat ${L:+-L} -c '%f %u %g %s %Y' \"$@\"; }\n",
            Tool::Bsd => "st() { stat ${L:+-L} -f '%p %u %g %z %m' \"$@\"; }\n",
            Tool::Ls => LS,
        };
        let script = format!("m={} f={}\n{START}{st}{script}", quote(&self.mark), quote(&safe(path)));
        let mut left = tries;
        // Un server può non concedere un'altra sessione finché non se ne chiude una.
        let ch = loop {
            match self.handle.channel_open_session().await {
                Ok(ch) => break ch,
                Err(_) if self.handle.is_closed() => return Err(Fail::Lost),
                Err(_) if left > 0 => {
                    left -= 1;
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
                Err(e) => return no(e.to_string()),
            }
        };
        if ch.exec(true, format!("exec sh -c {}", quote(&script))).await.is_err() {
            return Err(Fail::Lost);
        }
        let (read, write) = ch.split();
        let mut run = Run { read, write, kept: vec![], said: vec![], code: None, refused: false, handle: self.handle.clone() };
        let first = async {
            let mark = self.mark.as_bytes();
            loop {
                let at = run.kept.windows(mark.len()).position(|w| w == mark);
                if let Some((at, end)) = at.and_then(|at| Some((at, run.kept[at..].iter().position(|b| *b == b'\n')? + at))) {
                    let word = String::from_utf8_lossy(&run.kept[at + mark.len()..end]).into_owned();
                    run.kept.drain(..=end);
                    return Some(word);
                }
                if !run.step().await || run.kept.len() > 1 << 20 {
                    return None;
                }
            }
        };
        match tokio::time::timeout(Duration::from_secs(60), first).await {
            Ok(Some(word)) => Ok((run, word)),
            Ok(None) => Err(run.failed().await),
            Err(_) if self.handle.is_closed() => Err(Fail::Lost),
            Err(_) => no("Nessuna risposta dal server entro 60 secondi"),
        }
    }

    /// Uno script che comincia bene, oppure il motivo per cui non può.
    async fn open(&self, path: &str, script: &str, tries: u32) -> Got<Run> {
        let (mut run, word) = self.start(path, script, tries).await?;
        match word.as_str() {
            "ok" => return Ok(run),
            "gone" => return Err(Fail::Said(StatusCode::NoSuchFile, String::new())),
            "denied" => return Err(Fail::Said(StatusCode::PermissionDenied, String::new())),
            "taken" => return no("Il nome è già usato"),
            _ => {}
        }
        // Il motivo può arrivare dopo la riga.
        let _ = tokio::time::timeout(Duration::from_secs(5), run.drain()).await;
        Err(run.failed().await)
    }

    /// Uno script breve, fino in fondo.
    async fn run(&self, path: &str, script: &str) -> Got<Vec<u8>> {
        let _turn = self.turns.acquire().await;
        let mut run = self.open(path, script, 50).await?;
        // Una cartella enorme su un dispositivo lento può volerci molto: conta che arrivi qualcosa.
        while tokio::time::timeout(Duration::from_secs(60), run.step()).await.unwrap_or(false) {}
        if run.code == Some(0) { Ok(run.kept) } else { Err(run.failed().await) }
    }
}

/// Le lettere di `ls -l`, come il numero di `stat`.
fn letters(s: &str) -> Option<u32> {
    let s = s.as_bytes();
    let kind = match s.first()? {
        b'-' => 0o100000,
        b'd' => 0o040000,
        b'l' => 0o120000,
        b'c' => 0o020000,
        b'b' => 0o060000,
        b'p' => 0o010000,
        b's' => 0o140000,
        _ => return None,
    };
    let mut mode = 0;
    for (i, c) in s.get(1..10)?.iter().enumerate() {
        let bit = 0o400 >> i;
        let special = [0o4000, 0o2000, 0o1000][i / 3];
        mode |= match c {
            b'-' => 0,
            b's' | b't' => bit | special,
            b'S' | b'T' => special,
            _ => bit,
        };
    }
    Some(kind | mode)
}

impl Tool {
    /// Una riga su un file. `None` se il server non è riuscito a leggerlo.
    fn read(self, line: &str) -> Option<FileAttributes> {
        let w: Vec<_> = line.split_whitespace().collect();
        let time = |t: &str| t.parse::<i64>().ok().map(|t| t.clamp(0, u32::MAX.into()) as u32);
        let (mode, uid, gid, size, mtime) = match self {
            Tool::Gnu => (u32::from_str_radix(w.first()?, 16).ok()?, w.get(1)?, w.get(2)?, w.get(3)?, time(w.get(4)?)),
            Tool::Bsd => (u32::from_str_radix(w.first()?, 8).ok()?, w.get(1)?, w.get(2)?, w.get(3)?, time(w.get(4)?)),
            // "1700000000 -rw-r--r-- 1 0 0 12 Jan 1 10:00 nome"; un dispositivo al posto della dimensione ha due numeri.
            Tool::Ls => (letters(w.get(1)?)?, w.get(3)?, w.get(4)?, w.get(5)?, time(w.first()?)),
        };
        let device = matches!(mode & 0o170000, 0o020000 | 0o060000);
        let size = if device { 0 } else { size.parse().ok()? };
        Some(FileAttributes { size: Some(size), uid: uid.parse().ok(), gid: gid.parse().ok(), permissions: Some(mode), atime: mtime, mtime, ..Default::default() })
    }

    fn list(self, out: &[u8]) -> Vec<File> {
        let mut files = vec![];
        let mut parts = out.split(|b| *b == 0);
        loop {
            let names: Vec<_> = parts.by_ref().take_while(|n| !n.is_empty()).collect();
            let Some(lines) = parts.next().filter(|_| !names.is_empty()) else { return files };
            let lines = String::from_utf8_lossy(lines);
            for (n, l) in names.iter().zip(lines.lines()) {
                if let Some(a) = self.read(l) {
                    files.push(File::new(n.strip_prefix(b"./").unwrap_or(n), a));
                }
            }
        }
    }
}

impl Place for Shell {
    type Reader = Run;
    type Writer = Run;

    async fn real(&self, path: &str) -> Got<Vec<u8>> {
        let mut p = self.run(path, REAL).await?;
        p.pop_if(|b| *b == b'\n');
        Ok(p)
    }

    async fn stat(&self, path: &str, follow: bool) -> Got<FileAttributes> {
        let l = if follow { "L=L; " } else { "" };
        let out = self.run(path, &format!("{l}o=$(st \"$f\") && [ -n \"$o\" ] && [ \"$o\" != x ] || why; echo \"${{m}}ok\"; echo \"$o\"")).await?;
        let line = String::from_utf8_lossy(&out);
        self.tool.read(&line).ok_or_else(|| Fail::Said(StatusCode::Failure, line.trim().into()))
    }

    async fn list(&self, path: &str) -> Got<Vec<File>> {
        Ok(self.tool.list(&self.run(path, LIST).await?))
    }

    async fn change(&self, path: &str, to: FileAttributes) -> Got<()> {
        if to.size.is_some() {
            return Err(Fail::Said(StatusCode::OpUnsupported, String::new()));
        }
        let mut script = String::from("L=L; there \"$f\" || why; b=\n");
        // Prima il proprietario: cambiarlo toglie setuid e setgid.
        if let (Some(u), Some(g)) = (to.uid, to.gid) {
            script += &format!("chown {u}:{g} \"$f\" || b=1\n");
        }
        if let Some(p) = to.permissions {
            script += &format!("chmod {:o} \"$f\" || b=1\n", p & 0o7777);
        }
        if let Some(t) = to.mtime {
            // "2024-01-02 03:04:05Z" per busybox; la forma di `-t` la conoscono tutti gli altri.
            let day = crate::diary::stamp(t.into());
            let d: String = day.chars().filter(char::is_ascii_digit).collect();
            script += &format!("export TZ=UTC0; touch -c -t {}.{} \"$f\" 2>/dev/null || touch -c -d '{}' \"$f\" || b=1\n", &d[..12], &d[12..], day.trim_end_matches('Z'));
        }
        self.run(path, &(script + "[ -z \"$b\" ] || say fail; say ok")).await.map(drop)
    }

    async fn mkdir(&self, path: &str) -> Got<()> {
        self.run(path, "mkdir \"$f\" || say fail; say ok").await.map(drop)
    }

    async fn rmdir(&self, path: &str) -> Got<()> {
        self.run(path, "there \"$f\" || why; rmdir \"$f\" || say fail; say ok").await.map(drop)
    }

    async fn remove(&self, path: &str) -> Got<()> {
        self.run(path, "there \"$f\" || why; [ -d \"$f\" ] && [ ! -L \"$f\" ] && say fail; rm -f \"$f\" || say fail; say ok").await.map(drop)
    }

    async fn rename(&self, from: &str, to: &str, over: bool) -> Got<()> {
        self.run(from, &format!("t={}\n{}", quote(&safe(to)), if over { OVER } else { MOVE })).await.map(drop)
    }

    async fn read(&self, path: &str, from: u64) -> Got<Run> {
        let get = match from {
            0 => "cat \"$f\"".into(),
            n => format!("dd if=\"$f\" bs={BLOCK} skip={} 2>/dev/null", n / BLOCK),
        };
        let mut run = self.open(path, &format!("L=L; [ -d \"$f\" ] && say fail; ( : <\"$f\" ) || why; echo \"${{m}}ok\"; {get}"), 5).await?;
        let mut skip = (from % BLOCK) as usize;
        while skip > 0 {
            let n = skip.min(run.kept.len());
            run.kept.drain(..n);
            skip -= n;
            if skip > 0 && !run.step().await {
                break;
            }
        }
        Ok(run)
    }

    async fn write(&self, path: &str, how: Start, _: Option<u64>) -> Got<Run> {
        let script = match how {
            // Senza permessi detti, quelli che il server dà a ogni file nuovo.
            Start::New(mode) => format!("p={:o}\n{NEW}", mode.unwrap_or(0o666)),
            Start::Over => "L=L; [ -f \"$f\" ] || why; ( : >\"$f\" ) || say fail; echo \"${m}ok\"; cat >\"$f\"".into(),
            Start::After => "L=L; [ -f \"$f\" ] || why; ( : >>\"$f\" ) || say fail; echo \"${m}ok\"; cat >>\"$f\"".into(),
        };
        self.open(path, &script, 5).await
    }
}

impl Reader for Run {
    async fn more(&mut self) -> Got<Option<Bytes>> {
        while self.kept.is_empty() {
            if !self.step().await {
                // Senza il codice d'uscita il file potrebbe essere tagliato.
                return if self.code == Some(0) { Ok(None) } else { Err(self.failed().await) };
            }
        }
        Ok(Some(std::mem::take(&mut self.kept).into()))
    }

    async fn stop(self) {
        let _ = self.write.close().await;
    }
}

impl Writer for Run {
    async fn put(&mut self, data: Vec<u8>) -> Got<()> {
        // Con il disco pieno il comando finisce, e nessuno leggerebbe più.
        let mut news = vec![];
        let over = {
            let Run { read, write, .. } = &mut *self;
            let send = write.data_bytes(data);
            tokio::pin!(send);
            loop {
                tokio::select! {
                    r = &mut send => break r.is_err(),
                    m = read.wait() => {
                        let end = matches!(m, Some(ChannelMsg::Close) | None);
                        news.push(m);
                        if end { break true; }
                    }
                }
            }
        };
        for m in news {
            self.note(m);
        }
        if over || self.code.is_some() { Err(self.failed().await) } else { Ok(()) }
    }

    async fn end(mut self) -> Got<()> {
        let _ = self.write.eof().await;
        self.drain().await;
        if self.code == Some(0) { Ok(()) } else { Err(self.failed().await) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn righe_di_ogni_sistema() {
        let a = Tool::Gnu.read("81a4 0 5 12 1700000000").unwrap();
        assert_eq!((a.permissions, a.uid, a.gid, a.size, a.mtime), (Some(0o100644), Some(0), Some(5), Some(12), Some(1_700_000_000)));
        let a = Tool::Bsd.read("40755 501 20 64 1700000000").unwrap();
        assert!(a.is_dir() && a.size == Some(64));
        let a = Tool::Ls.read("1700000000 -rwsr-x--T    1 0        10             12 Jan  1 10:00 un nome").unwrap();
        assert_eq!((a.permissions, a.gid, a.size, a.mtime), (Some(0o105750), Some(10), Some(12), Some(1_700_000_000)));
        let a = Tool::Ls.read("- crw-rw-rw- 1 0 0 1, 3 Jan 1 1970 null").unwrap();
        assert_eq!((a.size, a.mtime), (Some(0), None));
        for bad in ["x", "", "- total 0", "zz 0 0 1 1"] {
            assert!(Tool::Ls.read(bad).is_none() && Tool::Gnu.read(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn elenchi_a_gruppi() {
        let out = b"./a\nb\0./.c\0\0" as &[u8];
        let all = [out, b"81a4 0 0 1 5\nx\0", b"./d\0\0", b"41ed 0 0 0 5\0"].concat();
        let files = Tool::Gnu.list(&all);
        assert_eq!(files.iter().map(|f| f.filename.as_bytes()).collect::<Vec<_>>(), [&b"a\nb"[..], b"d"]);
        assert!(files[1].attrs.is_dir() && Tool::Gnu.list(b"").is_empty());
    }
}
