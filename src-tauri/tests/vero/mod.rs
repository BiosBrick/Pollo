//! Un `sshd` vero su loopback: si sa che è partito perché lo dice lui, e non resta acceso.
#![allow(dead_code)]

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, Command, Stdio};

/// Un programma che finisce con la prova, comunque finisca: se il processo delle prove muore
/// senza passare da `drop` (interrotto, scaduto, abortito) il suo capo del tubo si chiude, e a
/// fermare il programma ci pensa un custode.
pub struct Kept {
    pub child: Child,
    leash: Option<ChildStdin>,
}

impl Kept {
    pub fn start(program: &str, args: &[&str], stderr: Stdio) -> Kept {
        // Il programma prende il posto della shell: è lui il figlio, con i segnali come li avrebbe da solo.
        // Il custode invece resta quando Ctrl+C arriva a tutti, e tace: il suo errore terrebbe aperto quello letto qui.
        const KEEPER: &str = r#"p=$$; exec 3<&0
(trap '' INT HUP TERM; read -r _ <&3 || kill -KILL "$p") >/dev/null 2>&1 &
exec "$@" 3<&- </dev/null"#;
        let mut child = Command::new("/bin/sh").args(["-c", KEEPER, "custode", program]).args(args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(stderr).spawn().unwrap();
        let leash = child.stdin.take();
        Kept { child, leash }
    }
}

impl Drop for Kept {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        // Il numero del processo ora può essere di un altro: il custode se ne va senza toccarlo.
        let _ = self.leash.take().map(|mut l| l.write_all(b"\n"));
    }
}

/// Le sessioni che tmux, o screen al suo posto, lasciano accese anche senza nessuno collegato:
/// si chiudono con la prova, comunque finisca. `dir` è la cartella dei loro socket, e se ne va con loro.
pub struct Sessions {
    keeper: Child,
    leash: Option<ChildStdin>,
}

impl Sessions {
    pub fn new(dir: &Path) -> Sessions {
        const KEEPER: &str = r#"trap '' INT HUP TERM; read -r _
for f in "$1"/s/*; do
p=${f##*/}; p=${p%%.*}
case $p in ''|*[!0-9]*) continue;; esac
case $(ps -o command= -p "$p") in *SCREEN*) kill -KILL "$p";; esac
done
TMUX_TMPDIR=$1 tmux -L shellhen kill-server
rm -rf "$1""#;
        let mut keeper = Command::new("/bin/sh").args(["-c", KEEPER, "custode"]).arg(dir).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let leash = keeper.stdin.take();
        Sessions { keeper, leash }
    }
}

impl Drop for Sessions {
    fn drop(&mut self) {
        let _ = self.leash.take().map(|mut l| l.write_all(b"\n"));
        let _ = self.keeper.wait();
    }
}

/// Avvia `sshd` con il file `config`, che non deve dire la porta. Restituisce quella scelta.
pub async fn sshd(config: &Path) -> (Kept, u16) {
    let config = config.to_str().unwrap().to_string();
    tokio::task::spawn_blocking(move || {
        let mut said = String::new();
        // Tra quando la porta si lascia e quando sshd la prende può arrivare un altro programma.
        // Collegarsi per vedere se risponde non basta: potrebbe rispondere proprio quello.
        for _ in 0..20 {
            let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
            match on(&config, port) {
                Ok(k) => return (k, port),
                Err(e) if e.contains("Address already in use") => said = e,
                Err(e) => panic!("sshd non parte: {e}"),
            }
        }
        panic!("sshd non trova una porta: {said}");
    })
    .await
    .unwrap()
}

/// `Err`: ciò che ha scritto prima di uscire.
fn on(config: &str, port: u16) -> Result<Kept, String> {
    let mut k = Kept::start("/usr/sbin/sshd", &["-D", "-e", "-f", config, "-p", &port.to_string()], Stdio::piped());
    let (ready, mut said) = (format!("Server listening on 127.0.0.1 port {port}."), String::new());
    let mut lines = BufReader::new(k.child.stderr.take().unwrap()).split(b'\n');
    while let Some(Ok(l)) = lines.next() {
        let l = String::from_utf8_lossy(&l).into_owned();
        if l.trim() == ready {
            // Continua a leggere, altrimenti con il tubo pieno il server si fermerebbe.
            std::thread::spawn(move || lines.for_each(drop));
            return Ok(k);
        }
        said += &l;
        said.push('\n');
    }
    Err(said)
}
