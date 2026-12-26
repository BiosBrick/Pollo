//! Terminali: controllo di flusso comune e shell locali.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use serde::{Deserialize, Serialize};
use tokio::sync::{mpsc, oneshot, Notify};

use crate::ssh::{err, Res};

pub enum TermCmd {
    Data(Vec<u8>),
    Resize(u32, u32),
    /// Solo per le porte seriali; le altre linee lasciano cadere la risposta.
    Serial(crate::serial::Action, oneshot::Sender<Res<()>>),
    Close,
}

pub enum TermOut {
    Data(Vec<u8>),
    /// Avviso da mostrare: il terminale continua.
    Note(String),
    Exit(String),
}

/// Byte inviati all'interfaccia e non ancora disegnati: oltre la soglia si
/// smette di leggere, così un `cat` enorme non blocca l'app.
#[derive(Default)]
pub struct Flow {
    pending: AtomicUsize,
    closed: AtomicBool,
    notify: Notify,
}

const HIGH_WATER: usize = 1 << 20;

impl Flow {
    pub async fn ready(&self) {
        while self.pending.load(Ordering::SeqCst) > HIGH_WATER && !self.is_closed() {
            self.notify.notified().await;
        }
    }
    pub fn sent(&self, n: usize) {
        self.pending.fetch_add(n, Ordering::SeqCst);
    }
    pub fn ack(&self, n: usize) {
        let _ = self
            .pending
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |p| Some(p.saturating_sub(n)));
        self.notify.notify_one();
    }
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }
    fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        self.notify.notify_one();
    }
}

pub struct Term {
    pub tx: mpsc::UnboundedSender<TermCmd>,
    pub flow: Arc<Flow>,
}

impl Term {
    pub fn close(&self) {
        let _ = self.tx.send(TermCmd::Close);
        self.flow.close();
    }
}

fn size(cols: u32, rows: u32) -> PtySize {
    PtySize { rows: rows as u16, cols: cols as u16, pixel_width: 0, pixel_height: 0 }
}

/// Una shell di questo computer; tutto vuoto = quella predefinita del sistema.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Shell {
    pub name: String,
    pub program: String,
    pub args: Vec<String>,
    /// Distribuzione WSL da avviare.
    pub distro: String,
    /// Cartella iniziale; vuota = quella dell'utente.
    pub dir: String,
}

/// Shell installate su questo computer.
pub async fn shells() -> Vec<Shell> {
    if !cfg!(windows) {
        return unix_shells(&std::fs::read_to_string("/etc/shells").unwrap_or_default());
    }
    let there = |p: &Path| p.symlink_metadata().is_ok(); // Gli alias dello Store non si lasciano aprire.
    let mut all = windows_shells(|k| std::env::var_os(k), there);
    all.extend(distros().await);
    all
}

fn unix_shells(list: &str) -> Vec<Shell> {
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<Shell> = vec![];
    for line in list.lines().map(str::trim).filter(|l| l.starts_with('/')) {
        let path = Path::new(line);
        let (Some(dir), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str())) else { continue };
        // In /etc/shells ci sono anche divieti di accesso e programmi che non sono shell.
        if matches!(name, "nologin" | "false" | "true" | "git-shell" | "tmux" | "screen") || !path.is_file() {
            continue;
        }
        // Spesso /bin e /usr/bin sono la stessa cartella.
        if !seen.insert((dir.canonicalize().unwrap_or(dir.into()), name.to_string())) {
            continue;
        }
        // Di accesso, come quella predefinita: altrimenti mancherebbe il PATH dell'utente.
        let login = matches!(name, "sh" | "bash" | "zsh" | "dash" | "ksh" | "csh" | "tcsh" | "fish" | "pwsh" | "nu");
        let twin = out.iter().any(|s| s.name == name);
        out.push(Shell {
            name: if twin { format!("{name} ({})", dir.display()) } else { name.into() },
            program: line.into(),
            args: if login { vec!["-l".into()] } else { vec![] },
            ..Default::default()
        });
    }
    out
}

fn windows_shells(var: impl Fn(&str) -> Option<OsString>, there: impl Fn(&Path) -> bool) -> Vec<Shell> {
    let at = |k: &str, rest: &[&str]| var(k).map(|d| rest.iter().fold(PathBuf::from(d), |p, r| p.join(r)));
    let on_path = |exe: &str| -> Vec<PathBuf> {
        var("PATH").map(|p| std::env::split_paths(&p).map(|d| d.join(exe)).collect()).unwrap_or_default()
    };
    let mut pwsh = vec![at("ProgramFiles", &["PowerShell", "7", "pwsh.exe"])];
    pwsh.extend(on_path("pwsh.exe").into_iter().map(Some));
    let mut git: Vec<_> = [("ProgramFiles", "Git"), ("ProgramFiles(x86)", "Git"), ("LOCALAPPDATA", "Programs/Git")]
        .iter()
        .map(|(k, d)| at(k, &[d, "bin", "bash.exe"]))
        .collect();
    // Installato altrove: git.exe sta in Git/cmd.
    git.extend(on_path("git.exe").iter().map(|p| Some(p.parent()?.parent()?.join("bin").join("bash.exe"))));
    let found: [(&str, Vec<Option<PathBuf>>, &[&str]); 4] = [
        ("PowerShell 7", pwsh, &["-NoLogo"]),
        ("Windows PowerShell", vec![at("SystemRoot", &["System32", "WindowsPowerShell", "v1.0", "powershell.exe"])], &["-NoLogo"]),
        ("Prompt dei comandi", vec![at("ComSpec", &[])], &[]),
        ("Git Bash", git, &["--login", "-i"]),
    ];
    found
        .into_iter()
        .filter_map(|(name, paths, args)| {
            let program = paths.into_iter().flatten().find(|p| there(p))?.display().to_string();
            Some(Shell { name: name.into(), program, args: args.iter().map(|a| a.to_string()).collect(), ..Default::default() })
        })
        .collect()
}

/// Distribuzioni WSL installate; vuoto se WSL non c'è o non risponde.
async fn distros() -> Vec<Shell> {
    let mut c = tokio::process::Command::new("wsl.exe");
    // Senza questo su Windows lampeggia una finestra nera.
    #[cfg(windows)]
    c.creation_flags(0x0800_0000);
    c.args(["--list", "--quiet"]).stdin(std::process::Stdio::null()).kill_on_drop(true);
    match tokio::time::timeout(std::time::Duration::from_secs(5), c.output()).await {
        // Senza distribuzioni l'esito è un errore, con le istruzioni al posto dell'elenco.
        Ok(Ok(o)) if o.status.success() => parse_distros(&o.stdout),
        _ => vec![],
    }
}

/// `wsl.exe` risponde in UTF-16, o in UTF-8 se l'utente ha impostato WSL_UTF8.
fn parse_distros(bytes: &[u8]) -> Vec<Shell> {
    let text = if bytes.contains(&0) {
        let units: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    };
    text.trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        // Quelle di Docker sono al servizio del programma: non hanno una shell.
        .filter(|n| !n.is_empty() && !n.starts_with("docker-desktop"))
        .map(|n| Shell { name: n.into(), program: "wsl.exe".into(), distro: n.into(), ..Default::default() })
        .collect()
}

/// Comando da avviare, con la cartella iniziale già controllata.
fn command(shell: &Shell) -> Res<CommandBuilder> {
    let mut cmd = match shell.program.as_str() {
        "" if cfg!(windows) => {
            let mut c = CommandBuilder::new("powershell.exe");
            c.arg("-NoLogo");
            c
        }
        "" => CommandBuilder::new_default_prog(),
        p => {
            let mut c = CommandBuilder::new(p);
            if !shell.distro.is_empty() {
                // La cartella è quella di Linux: quella di Windows sarebbe /mnt/c/Users/...
                let dir = if shell.dir.is_empty() { "~" } else { &shell.dir };
                c.args(["--distribution", &shell.distro, "--cd", dir]);
            }
            c.args(&shell.args);
            c
        }
    };
    let home = dirs::home_dir();
    if shell.dir.is_empty() || !shell.distro.is_empty() {
        if let Some(home) = home {
            cmd.cwd(home);
        }
        return Ok(cmd);
    }
    let dir = match (shell.dir.strip_prefix('~'), home) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with(['/', '\\']) => home.join(rest.trim_start_matches(['/', '\\'])),
        _ => PathBuf::from(&shell.dir),
    };
    if !dir.is_dir() {
        return Err(format!("La cartella iniziale non esiste: {}", shell.dir));
    }
    cmd.cwd(dir);
    Ok(cmd)
}

/// Shell locale. Va chiamata dentro un runtime tokio.
pub fn local(shell: &Shell, cols: u32, rows: u32, out: impl Fn(TermOut) + Send + 'static) -> Res<Term> {
    let mut cmd = command(shell)?;
    let pair = native_pty_system().openpty(size(cols, rows)).map_err(err)?;
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    if !shell.distro.is_empty() {
        // Le variabili di Windows entrano in Linux solo se elencate qui.
        let list = std::env::var("WSLENV").unwrap_or_default();
        cmd.env("WSLENV", if list.is_empty() { "COLORTERM".into() } else { format!("{list}:COLORTERM") });
    }
    if cfg!(target_os = "macos") && std::env::var_os("LANG").is_none() {
        // Le app avviate dal Finder non ereditano la lingua.
        cmd.env("LANG", "en_US.UTF-8");
    }
    let mut child = pair.slave.spawn_command(cmd).map_err(|e| match shell.name.as_str() {
        "" => err(e),
        name => format!("{name} non si avvia: {e}"),
    })?;
    drop(pair.slave);
    let mut killer = child.clone_killer();
    let mut reader = pair.master.try_clone_reader().map_err(err)?;
    let mut writer = pair.master.take_writer().map_err(err)?;
    let master = pair.master;

    let (tx, mut rx) = mpsc::unbounded_channel();
    let flow = Arc::new(Flow::default());

    std::thread::spawn(move || {
        while let Some(cmd) = rx.blocking_recv() {
            match cmd {
                TermCmd::Data(d) => {
                    if writer.write_all(&d).and_then(|_| writer.flush()).is_err() {
                        break;
                    }
                }
                TermCmd::Resize(c, r) => {
                    let _ = master.resize(size(c, r));
                }
                TermCmd::Serial(..) => {}
                TermCmd::Close => break,
            }
        }
        let _ = killer.kill();
    });

    let out = Arc::new(std::sync::Mutex::new(out));
    let (f, o) = (flow.clone(), out.clone());
    let rt = tokio::runtime::Handle::current();
    let reading = std::thread::spawn(move || {
        let mut buf = vec![0u8; 32 * 1024];
        loop {
            rt.block_on(f.ready());
            match reader.read(&mut buf) {
                Ok(n) if n > 0 => {
                    f.sent(n);
                    (o.lock().unwrap())(TermOut::Data(buf[..n].to_vec()));
                }
                _ => break,
            }
        }
    });
    // Su Windows (ConPTY) la lettura non finisce quando la shell esce, quindi
    // l'uscita si rileva dal processo. Altrove si svuota prima l'output.
    std::thread::spawn(move || {
        let _ = child.wait();
        if cfg!(windows) {
            std::thread::sleep(std::time::Duration::from_millis(200));
        } else {
            let _ = reading.join();
        }
        (out.lock().unwrap())(TermOut::Exit("Shell terminata".into()));
    });
    Ok(Term { tx, flow })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distribuzioni_wsl() {
        let wide = |s: &str| s.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<u8>>();
        let names = |b: &[u8]| parse_distros(b).into_iter().map(|s| s.distro).collect::<Vec<_>>();
        assert_eq!(names(&wide("Ubuntu-24.04\r\ndocker-desktop\r\nDebian è mia\r\n\r\n")), ["Ubuntu-24.04", "Debian è mia"]);
        assert_eq!(names(&wide("\u{feff}Alpine\r\n")), ["Alpine"]);
        assert_eq!(names(b"Ubuntu\r\nkali-linux\r\n"), ["Ubuntu", "kali-linux"]);
        assert!(names(b"").is_empty());
    }

    #[test]
    fn shell_di_windows() {
        let var = |k: &str| {
            Some(OsString::from(match k {
                "SystemRoot" => "/win",
                "ComSpec" => "/win/cmd.exe",
                "ProgramFiles" => "/prog",
                "PATH" => return std::env::join_paths(["/altro", "/git/cmd"]).ok(),
                _ => return None,
            }))
        };
        let names = |there: &[&str]| {
            let list: Vec<PathBuf> = there.iter().map(PathBuf::from).collect();
            windows_shells(var, |p| list.iter().any(|x| x == p)).into_iter().map(|s| s.name).collect::<Vec<_>>()
        };
        assert_eq!(names(&["/win/cmd.exe", "/win/System32/WindowsPowerShell/v1.0/powershell.exe"]), ["Windows PowerShell", "Prompt dei comandi"]);
        // PowerShell 7 dallo Store e Git in una cartella insolita: li trova il PATH.
        assert_eq!(names(&["/altro/pwsh.exe", "/git/bin/bash.exe"]), ["PowerShell 7", "Git Bash"]);
        assert_eq!(names(&["/prog/PowerShell/7/pwsh.exe", "/prog/Git/bin/bash.exe"]), ["PowerShell 7", "Git Bash"]);
    }

    #[test]
    fn comando_wsl_e_cartella() {
        let args = |s: &Shell| command(s).unwrap().get_argv().iter().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>();
        let mut s = Shell { program: "wsl.exe".into(), distro: "Ubuntu".into(), ..Default::default() };
        assert_eq!(args(&s), ["wsl.exe", "--distribution", "Ubuntu", "--cd", "~"]);
        (s.dir, s.args) = ("/srv".into(), vec!["--user".into(), "root".into()]);
        assert_eq!(args(&s), ["wsl.exe", "--distribution", "Ubuntu", "--cd", "/srv", "--user", "root"]);
        assert!(command(&Shell { dir: "/non/esiste".into(), ..Default::default() }).unwrap_err().contains("non esiste"));
        assert_eq!(command(&Shell { dir: "~".into(), ..Default::default() }).unwrap().get_cwd().map(PathBuf::from), dirs::home_dir().map(|h| h.join("")));
    }

    /// Ogni shell del computer: misura, colori, accenti e cartella.
    #[cfg(unix)]
    #[tokio::test]
    async fn ogni_shell_installata() {
        let dir = tempfile::tempdir().unwrap();
        let place = dir.path().canonicalize().unwrap();
        // Cronologia e configurazione di chi esegue le prove restano fuori: ksh le apre appena parte.
        let house = tempfile::tempdir().unwrap();
        let home = house.path().canonicalize().unwrap().display().to_string();
        // Senza, zsh fa domande a chi entra la prima volta.
        std::fs::write(house.path().join(".zshrc"), "").unwrap();
        // PowerShell e altre hanno comandi diversi da quelli della prova.
        let family = ["sh", "bash", "zsh", "dash", "ksh", "csh", "tcsh", "fish"];
        let all: Vec<_> = shells().await.into_iter().filter(|s| family.iter().any(|f| s.program.ends_with(&format!("/{f}")))).collect();
        assert!(!all.is_empty());
        for mut s in all {
            s.dir = place.display().to_string();
            let mut args = vec![format!("HOME={home}"), format!("ZDOTDIR={home}"), format!("XDG_CONFIG_HOME={home}"), format!("XDG_DATA_HOME={home}"), "HISTFILE=/dev/null".into(), s.program];
            args.append(&mut s.args);
            (s.program, s.args) = ("/usr/bin/env".into(), args);
            let buf = Arc::new(std::sync::Mutex::new(vec![]));
            let b = buf.clone();
            let t = local(&s, 97, 31, move |o| {
                if let TermOut::Data(d) = o {
                    b.lock().unwrap().extend(d);
                }
            })
            .unwrap();
            // Comandi validi per ogni famiglia di shell; "''" distingue l'esito dall'eco.
            let ask = "stty size; echo $TERM $COLORTERM; pwd; echo ca''sa=$HOME; printf '\\033[31mro''sso\\033[0m perch''é\\n'; exit\n";
            t.tx.send(TermCmd::Data(ask.into())).ok().unwrap();
            let want = ["31 97", "xterm-256color truecolor", &s.dir, &format!("casa={home}"), "\x1b[31mrosso\x1b[0m perché"];
            let mut text = String::new();
            for _ in 0..200 {
                text = String::from_utf8_lossy(&buf.lock().unwrap()).into_owned();
                if want.iter().all(|w| text.contains(w)) {
                    break;
                }
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            for w in want {
                assert!(text.contains(w), "{}: manca {w:?} in {text:?}", s.name);
            }
            t.close();
        }
    }
}
