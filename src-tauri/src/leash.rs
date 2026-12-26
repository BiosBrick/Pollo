//! Programmi che finiscono da soli se l'app sparisce, anche chiusa di colpo.

use std::path::Path;
use std::process::Stdio;

use tokio::process::{Child, Command};

use crate::ssh::{err, Res};

/// Finché esiste il programma vive; quando sparisce, con l'app o prima, il programma si ferma.
pub struct Leash(#[allow(dead_code)] Line);

/// Un filo collegato all'app, che si spezza con lei.
#[cfg(unix)]
type Line = tokio::process::ChildStdin;
/// Un gruppo di processi: Windows lo chiude quando se ne va l'ultimo che lo tiene, cioè l'app.
#[cfg(windows)]
type Line = std::os::windows::io::OwnedHandle;

/// Prima con garbo, poi senza: mentre carica il modello il motore non dà retta alla prima richiesta.
#[cfg(unix)]
const GUARD: &str = r#"exec 3<&0; "$0" "$@" 3<&- </dev/null & p=$!; (cat <&3 >/dev/null; kill $p; sleep 3; kill -9 $p) 2>/dev/null & w=$!; wait $p; c=$?; kill $w 2>/dev/null; exit $c"#;

/// Configurazioni lasciate da altri usi degli stessi programmi: cambierebbero ciò che fanno qui.
const FOREIGN: [&str; 3] = ["LLAMA_", "GGML_", "AIP_"];

pub fn launch(program: &Path, args: &[&str]) -> Res<(Child, Leash)> {
    #[cfg(unix)]
    let mut c = {
        let mut c = Command::new("/bin/sh");
        c.arg("-c").arg(GUARD).arg(program).stdin(Stdio::piped());
        c
    };
    #[cfg(windows)]
    let mut c = {
        let mut c = Command::new(program);
        // Senza questa opzione si aprirebbe una finestra nera.
        c.stdin(Stdio::null()).creation_flags(0x0800_0000);
        c
    };
    for (k, _) in std::env::vars_os() {
        if FOREIGN.iter().any(|f| k.to_string_lossy().starts_with(f)) {
            c.env_remove(k);
        }
    }
    let mut child = c.args(args).stdout(Stdio::null()).stderr(Stdio::null()).kill_on_drop(false).spawn().map_err(err)?;
    match tie(&mut child) {
        Ok(line) => Ok((child, Leash(line))),
        Err(e) => {
            let _ = child.start_kill();
            Err(err(e))
        }
    }
}

#[cfg(unix)]
fn tie(child: &mut Child) -> std::io::Result<Line> {
    child.stdin.take().ok_or_else(|| std::io::ErrorKind::BrokenPipe.into())
}

#[cfg(windows)]
fn tie(child: &mut Child) -> std::io::Result<Line> {
    use std::os::windows::io::{AsRawHandle, FromRawHandle};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation, SetInformationJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    let last = std::io::Error::last_os_error;
    let process = child.raw_handle().ok_or(std::io::ErrorKind::BrokenPipe)?;
    // SAFETY: i puntatori valgono per tutta la chiamata; il gruppo, senza nome e non ereditabile, è solo nostro.
    unsafe {
        let raw = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if raw.is_null() {
            return Err(last());
        }
        let job = Line::from_raw_handle(raw);
        let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let size = std::mem::size_of_val(&limits) as u32;
        if SetInformationJobObject(job.as_raw_handle(), JobObjectExtendedLimitInformation, (&raw const limits).cast(), size) == 0
            || AssignProcessToJobObject(job.as_raw_handle(), process) == 0
        {
            return Err(last());
        }
        Ok(job)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Un programma che dura un minuto.
    fn long() -> (Child, Leash) {
        if cfg!(windows) {
            let root = std::env::var("SystemRoot").unwrap();
            launch(&Path::new(&root).join("System32").join("ping.exe"), &["-n", "60", "127.0.0.1"]).unwrap()
        } else {
            launch(Path::new("/bin/sleep"), &["60"]).unwrap()
        }
    }

    #[tokio::test]
    async fn senza_filo_il_programma_finisce() {
        let (mut child, leash) = long();
        assert!(tokio::time::timeout(Duration::from_millis(600), child.wait()).await.is_err(), "finito da solo");
        drop(leash);
        tokio::time::timeout(Duration::from_secs(5), child.wait()).await.expect("ancora acceso").unwrap();
    }

    /// Non è una prova: fa la parte dell'app in quella qui sotto.
    #[tokio::test]
    #[ignore]
    async fn app_finta() {
        let Some(out) = std::env::var_os("SHELLHEN_APP_FINTA") else { return };
        let (child, _leash) = long();
        std::fs::write(Path::new(&out).with_extension("tmp"), child.id().unwrap().to_string()).unwrap();
        std::fs::rename(Path::new(&out).with_extension("tmp"), out).unwrap();
        tokio::time::sleep(Duration::from_secs(60)).await;
    }

    fn alive(pid: &str) -> bool {
        let run = |c: &str, a: &[&str]| std::process::Command::new(c).args(a).output().unwrap();
        if cfg!(windows) {
            String::from_utf8_lossy(&run("tasklist", &["/FI", &format!("PID eq {pid}"), "/NH"]).stdout).contains(pid)
        } else {
            run("kill", &["-0", pid]).status.success()
        }
    }

    #[test]
    fn l_app_uccisa_di_colpo_non_lascia_programmi_accesi() {
        let dir = tempfile::tempdir().unwrap();
        let note = dir.path().join("pid");
        let mut app = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--ignored", "--exact", "leash::tests::app_finta"])
            .env("SHELLHEN_APP_FINTA", &note)
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let wait = |done: &dyn Fn() -> bool| (0..100).any(|_| done() || { std::thread::sleep(Duration::from_millis(100)); false });
        let started = wait(&|| note.exists());
        let pid = std::fs::read_to_string(&note).unwrap_or_default();
        let on = started && alive(&pid);
        // Come quando il sistema la chiude: nessuna pulizia.
        app.kill().unwrap();
        app.wait().unwrap();
        assert!(on, "il programma non è partito");
        assert!(wait(&|| !alive(&pid)), "il programma è rimasto acceso");
    }
}
