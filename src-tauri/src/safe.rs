//! Modifica sicura: SSH, firewall, rete, sudo e nginx, con un ritorno programmato sul server.
//! Se nessuno conferma da una connessione nuova, systemd rimette tutto com'era, anche se
//! nel frattempo l'app si è chiusa. Il progetto è in docs/modifica-sicura.md.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::ipc::Channel;
use tauri::{AppHandle, State};
use tokio::time::{sleep, timeout, timeout_at, Instant};

use crate::admin::{self, lines, Op};
use crate::put::{Done, ROOM};
use crate::server::{quote, PATH};
use crate::ssh::{Conn, Res};
use crate::store::Session;
use crate::{many, App};

const COMMON: &str = include_str!("safe/comune.sh");
const FILE: &str = include_str!("safe/file.sh");
const FIREWALL: &str = include_str!("safe/firewall.sh");
const NETWORK: &str = include_str!("safe/network.sh");
const ARM: &str = include_str!("safe/prepara.sh");
const APPLY: &str = include_str!("safe/applica.sh");
const GO: &str = include_str!("safe/avvia.sh");
const WAIT: &str = include_str!("safe/aspetta.sh");
const KEEP: &str = include_str!("safe/tieni.sh");
const BACK: &str = include_str!("safe/ritorno.sh");
const SEEN: &str = include_str!("safe/guarda.sh");
/// Solo i sistemi su cui il ritorno è stato pensato, e solo con systemd acceso.
const SYSTEM: &str = r#"id=$(. "$R/etc/os-release"; echo " $ID $ID_LIKE ") 2>/dev/null
name=$(. "$R/etc/os-release"; echo "$PRETTY_NAME") 2>/dev/null
case $id in *" debian "*|*" ubuntu "*|*" rhel "*|*" fedora "*|*" centos "*) ;; *) say @altrove "${name:-$(uname -s)}";; esac
[ -d "$R/run/systemd/system" ] && has systemd-run && has systemctl || say @senza
"#;
const NOW: &str = r#"[ -e "$P" ] || say @tornato
systemd-run --quiet --collect --unit=shellhen-subito /bin/sh "$D/ritorno" && say @avviato"#;
/// L'app ha letto com'è finita: i segni non servono più.
const READ: &str = r#"rm -f "$D-tenuto.$id" "$D-tornato.$id""#;

#[derive(Deserialize, Clone)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Change {
    /// `what`: "ssh", "sudo" oppure "nginx"; `base` è l'impronta del testo da cui si è partiti.
    File { what: String, path: String, text: String, encoding: String, base: String },
    /// `what`: "firewall" oppure "network"; `text` sono i comandi, eseguiti così come sono.
    Commands { what: String, text: String },
}

/// Che cosa sta succedendo: "arm", "apply", "prove", "keep", "back".
#[derive(Clone, Serialize, Debug)]
pub struct Step {
    pub what: &'static str,
    /// Secondi che mancano al ritorno, se è programmato.
    pub left: Option<u64>,
}

/// Com'è finita. Un errore di [`run`] vuol dire invece che nulla è stato toccato.
#[derive(Serialize, Debug, Default, PartialEq)]
pub struct End {
    /// "kept", "back", "broken" (il ripristino non è riuscito) oppure "unknown".
    pub state: &'static str,
    pub why: String,
    /// Risposta dei comandi.
    pub out: String,
}

fn clean(script: &str) -> String {
    script.lines().filter(|l| !l.starts_with('#')).map(|l| format!("{l}\n")).collect()
}

/// Ciò che sta davanti a ogni script.
fn head(root: &str, id: &str) -> String {
    format!("R={} id={id}\n{}", quote(root), clean(COMMON))
}

/// Il percorso finisce in un comando con tutti i permessi: solo i file del programma scelto.
fn allowed(what: &str, path: &str) -> bool {
    let one = |dir: &str, end: &str| path.strip_prefix(dir).is_some_and(|n| !n.is_empty() && !n.contains('/') && n.ends_with(end));
    let clean = !path.contains(['\n', '\r', '\0', '\u{fffd}']) && !path.split('/').any(|p| p == "." || p == "..");
    clean && match what {
        "ssh" => path == "/etc/ssh/sshd_config" || one("/etc/ssh/sshd_config.d/", ".conf"),
        "sudo" => path == "/etc/sudoers" || one("/etc/sudoers.d/", ""),
        "nginx" => path.starts_with("/etc/nginx/"),
        _ => false,
    }
}

/// La prima riga è l'esito, il resto un messaggio del server.
fn said(out: &str) -> (&str, &str) {
    let (a, b) = out.trim_start().split_once('\n').unwrap_or((out.trim(), ""));
    (a.trim(), b.trim())
}

fn other(name: &str) -> String {
    format!("Qui non posso proteggerti: funziona solo su Debian, Ubuntu e famiglia Red Hat, e questo server è {name}")
}
const NO_SYSTEMD: &str = "Qui non posso proteggerti: su questo server manca systemd, che esegue il ritorno";
const LATE: &str = "Il tempo è scaduto prima della conferma";
const CHANGED: &str = "Nel frattempo qualcun altro ha cambiato il file";
const BUSY: &str = "Su questo server c'è già una modifica protetta in corso: aspetta che finisca";

/// Si può proteggere questo server? Si chiede prima ancora di scrivere la modifica.
pub async fn check(conn: &Conn, root: &str) -> Res<()> {
    let script = format!("{PATH}{}{SYSTEM}[ ! -e \"$D\" ] || say @occupato\nsay @si", head(root, "0"));
    let (out, _) = conn.script(&script, 20).await?;
    match said(&out) {
        ("@si", _) => Ok(()),
        ("@altrove", name) => Err(other(name)),
        ("@occupato", _) => Err(BUSY.into()),
        _ => Err(NO_SYSTEMD.into()),
    }
}

/// I file che si possono modificare così, come amministratore.
pub async fn files(conn: &Conn, what: &str, root: &str) -> Res<Vec<String>> {
    let globs = match what {
        "ssh" => "/etc/ssh/sshd_config /etc/ssh/sshd_config.d/*.conf",
        "sudo" => "/etc/sudoers /etc/sudoers.d/*",
        "nginx" => "/etc/nginx/nginx.conf /etc/nginx/conf.d/* /etc/nginx/sites-available/* /etc/nginx/snippets/*",
        _ => return Err("Richiesta sconosciuta".into()),
    };
    let list = globs.split(' ').map(|g| format!("\"$R\"{g}")).collect::<Vec<_>>().join(" ");
    let (out, _) = admin::script(conn, &format!("R={}\nfor f in {list}; do [ ! -f \"$f\" ] || printf '%s\\n' \"${{f#\"$R\"}}\"; done", quote(root)), 30).await?;
    Ok(out.lines().filter(|p| allowed(what, p)).map(Into::into).collect())
}

/// `dial` apre ogni volta una connessione nuova, dal primo salto in poi. `root` è la radice
/// del sistema: vuota, tranne nelle prove.
pub async fn run<F: Future<Output = Res<Arc<Conn>>>>(conn: &Conn, dial: impl Fn() -> F, change: Change, seconds: u64, root: &str, tell: impl Fn(Step)) -> Res<End> {
    let seconds = if root.is_empty() { seconds.clamp(60, 1800) } else { seconds };
    let (kind, vars, data) = match &change {
        Change::File { what, path, text, encoding, base } => {
            if !allowed(what, path) {
                return Err("Questo file non si può cambiare in modo protetto".into());
            }
            (FILE, format!("what={what} f={} h={}\n{ROOM}", quote(&format!("{root}{path}")), quote(base)), crate::files::encode(text, encoding)?)
        }
        Change::Commands { what, text } => {
            if text.trim().is_empty() {
                return Err("Scrivi almeno un comando".into());
            }
            let kind = match what.as_str() { "firewall" => FIREWALL, "network" => NETWORK, _ => return Err("Richiesta sconosciuta".into()) };
            (kind, String::new(), format!("{}\n", text.trim_end()).into_bytes())
        }
    };
    let id = uuid::Uuid::new_v4().simple().to_string();
    let head = head(root, &id);
    let full = format!("{head}{vars}\n{}", clean(kind));
    tell(Step { what: "arm", left: None });
    let mut op = Op::new(conn);
    // La password si chiede qui: dopo, il tempo per scriverla si toglierebbe da quello per confermare.
    op.text("echo", b"", 60).await?;
    let started = Instant::now();
    let arm = format!(
        "{full}{SYSTEM}secs={seconds} b={} back={} go={}\n{}",
        data.len(), quote(&format!("{PATH}{full}{}", clean(BACK))), quote(&format!("{PATH}{full}{}", clean(APPLY))), clean(ARM),
    );
    let out = op.text(&arm, &lines(&data), 60).await;
    match out.as_deref().map(said) {
        Ok(("@pronto", _)) => {}
        Ok(("@altrove", name)) => return Err(other(name)),
        Ok(("@senza", _)) => return Err(NO_SYSTEMD.into()),
        Ok(("@occupato", _)) => return Err(BUSY.into()),
        Ok(("@prova", m)) => return Err(format!("La prova ha trovato un errore, e non ho cambiato nulla: {m}")),
        Ok(("@provvisorie", _)) => return Err("firewalld ha regole provvisorie, che il ritorno perderebbe. Rendile stabili con firewall-cmd --runtime-to-permanent, poi riprova".into()),
        Ok(("@programma", m)) => return Err(format!("Non riesco a programmare il ritorno, e non ho cambiato nulla: {m}")),
        Ok(("@cambiato", _)) => return Err(CHANGED.into()),
        Ok(("@link", path)) => return Err(format!("{path} è un collegamento a un file che il ritorno non rimetterebbe com'era. Non ho cambiato nulla: togli il collegamento, poi riprova")),
        Ok(("@spento", _)) => return Err("Non trovo un servizio SSH acceso da ricaricare: qui non posso proteggerti, e non ho cambiato nulla".into()),
        Ok(("@copia", _)) => return Err("Non riesco a copiare lo stato di adesso, e non ho cambiato nulla".into()),
        Ok(_) => return Err("Il server non ha risposto come previsto: non ho cambiato nulla".into()),
        // Il ritorno può essere già programmato, ma troverà tutto com'era.
        Err(e) => return Err(e.clone()),
    }
    // Il conto parte da prima della risposta: meglio credere di avere meno tempo.
    let end = started + Duration::from_secs(seconds);
    let left = || Some(end.saturating_duration_since(Instant::now()).as_secs());
    let mut said_out = String::new();
    let enter = || async {
        let began = Instant::now();
        loop {
            match dial().await {
                Ok(c) => return Ok(c),
                // Un servizio che riparte può rifiutare per un momento; una password sbagliata no.
                Err(e) if started.elapsed().as_secs() > (seconds / 2).min(45) && began.elapsed().as_secs() >= (seconds / 8).min(10) || e.contains("Accesso negato") => return Err(format!("Non riesco più a entrare: {e}")),
                Err(_) => sleep(Duration::from_secs(1)).await,
            }
        }
    };
    let work = async {
        tell(Step { what: "apply", left: left() });
        if let Change::File { path, base, .. } = &change {
            match admin::write_with(&mut op, &format!("{root}{path}"), &data, base, None, None, "sicura").await? {
                Done::Saved => {}
                Done::Changed(_) => return Err(CHANGED.to_string()),
                Done::Exists | Done::Direct => return Err("Il file non c'è più".into()),
            }
        }
        // Entrare dimostra qualcosa solo a modifica finita. Se la linea cade, da una connessione
        // nuova si aspetta la fine, e per la prova se ne apre un'altra ancora.
        let max = (seconds / 3).clamp(1, 120);
        let wait = format!("{head}max={max}\n{}", clean(WAIT));
        let mut script = format!("{head}max={max}\n{}{}", clean(GO), clean(WAIT));
        let mut line = None::<Arc<Conn>>;
        loop {
            let out = match &line {
                Some(c) => op.elsewhere(c).text(&script, b"", max + 5).await,
                None => op.text(&script, b"", max + 5).await,
            };
            match out.as_deref().map(said) {
                Ok(("@esito", rest)) => {
                    let (code, text) = rest.split_once('\n').unwrap_or((rest, ""));
                    said_out = text.trim().into();
                    if code != "0" {
                        return Err(format!("La modifica è finita con il codice {code}"));
                    }
                    break;
                }
                Ok(("@avvio", m)) => return Err(format!("La modifica non è partita: {m}")),
                Ok(("@tornato", _)) => return Err(LATE.into()),
                Ok(("@attesa", _)) => {}
                _ => line = Some(enter().await?),
            }
            script.clone_from(&wait);
        }
        if let Some(c) = line {
            c.disconnect().await;
        }
        tell(Step { what: "prove", left: left() });
        let new = enter().await?;
        tell(Step { what: "keep", left: left() });
        let out = op.elsewhere(&new).text(&format!("{head}{}", clean(KEEP)), b"", 40).await;
        let why = match out.as_deref().map(said) {
            Ok(("@fatto", _)) => return Ok(new),
            Ok(("@esito", _)) => "La modifica non è riuscita".into(),
            Ok(("@tornato", _)) => LATE.into(),
            Ok(_) => "Il server non ha confermato".into(),
            Err(e) => format!("La connessione nuova entra, ma non può confermare: {e}"),
        };
        new.disconnect().await;
        Err(why)
    };
    let read = format!("{head}{READ}");
    let result = timeout_at(end, work).await.unwrap_or_else(|_| Err(LATE.into()));
    let why = match result {
        Ok(new) => {
            let _ = op.elsewhere(&new).text(&read, b"", 10).await;
            new.disconnect().await;
            return Ok(End { state: "kept", why: String::new(), out: said_out });
        }
        Err(why) => why,
    };
    tell(Step { what: "back", left: left() });
    // Subito, se si può ancora; altrimenti ci pensa il server allo scadere.
    let _ = timeout(Duration::from_secs(20), Op::text(&mut op, &format!("{head}{NOW}"), b"", 15)).await;
    let look = format!("{PATH}{head}{}", clean(SEEN));
    let mut spare = None;
    let limit = end.max(Instant::now()) + Duration::from_secs(90);
    let state = loop {
        let line = spare.as_deref().unwrap_or(conn);
        match line.script(&look, 10).await.as_ref().map(|(out, _)| said(out).0) {
            Ok("@tornato") => break "back",
            // La risposta si era persa, ma la conferma c'è stata.
            Ok("@tenuto") => break "kept",
            Ok("@nulla") => break "lost",
            Ok("@guasto") => break "broken",
            Ok("@attesa") => {}
            // La connessione di prima non risponde: finito il tempo se ne prova un'altra.
            _ if Instant::now() > end => {
                if let Ok(Ok(c)) = timeout_at(limit, dial()).await {
                    spare = Some(c);
                }
            }
            _ => {}
        }
        if Instant::now() > limit {
            break "unknown";
        }
        tell(Step { what: "back", left: left() });
        sleep(Duration::from_secs(1)).await;
    };
    if matches!(state, "back" | "kept") {
        let mut op = spare.as_deref().map_or_else(|| op.elsewhere(conn), |c| op.elsewhere(c));
        let _ = timeout(Duration::from_secs(10), op.text(&read, b"", 10)).await;
    }
    if let Some(c) = spare {
        c.disconnect().await;
    }
    let (state, why) = match state {
        "kept" => (state, String::new()),
        "broken" => (state, format!("{why}. La copia di prima è in {root}/run/shellhen-ritorno-guasto.{id}")),
        "lost" => ("unknown", format!("{why}. Sul server non c'è traccia né della conferma né del ritorno")),
        _ => (state, why),
    };
    Ok(End { state, why, out: said_out })
}

#[tauri::command]
pub(crate) async fn safe_check(app: State<'_, App>, conn_id: String) -> Res<()> {
    check(&*app.conn(&conn_id)?, "").await
}

#[tauri::command]
pub(crate) async fn safe_files(app: State<'_, App>, conn_id: String, what: String) -> Res<Vec<String>> {
    files(&*app.conn(&conn_id)?, &what, "").await
}

/// `run_id`: a chi vanno le domande della connessione nuova. `session` può avere un'altra porta.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub(crate) async fn safe_run(handle: AppHandle, app: State<'_, App>, conn_id: String, run_id: String, session: Session, change: Change, seconds: u64, on_step: Channel<Step>) -> Res<End> {
    let conn = app.conn(&conn_id)?;
    run(&conn, || many::fresh(handle.clone(), run_id.clone(), session.clone()), change, seconds, "", |s| drop(on_step.send(s))).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solo_i_file_del_programma_scelto() {
        for (what, path) in [("ssh", "/etc/ssh/sshd_config"), ("ssh", "/etc/ssh/sshd_config.d/10-porta.conf"), ("sudo", "/etc/sudoers.d/web"), ("nginx", "/etc/nginx/conf.d/a.conf")] {
            assert!(allowed(what, path), "{path}");
        }
        for (what, path) in [
            ("ssh", "/etc/ssh/ssh_host_ed25519_key"), ("ssh", "/etc/ssh/sshd_config.d/../../shadow.conf"), ("ssh", "/etc/ssh/sshd_config.d/a/b.conf"), ("ssh", "/etc/sudoers"),
            ("sudo", "/etc/sudoers.d/"), ("sudo", "/etc/shadow"), ("nginx", "/etc/nginx/../shadow"), ("nginx", "/etc/nginx/a\nb"), ("altro", "/etc/ssh/sshd_config"),
        ] {
            assert!(!allowed(what, path), "{path}");
        }
    }

    /// Senza spazio la copia si ferma a metà: resta il file di prima, senza pezzi accanto.
    #[cfg(unix)]
    #[test]
    fn copia_interrotta_senza_avanzi() {
        let tmp = tempfile::tempdir().unwrap();
        let (bin, root) = (tmp.path().join("bin"), tmp.path().join("radice"));
        for d in [bin.clone(), root.join("etc/rete"), root.join("run/shellhen-ritorno/file/etc/rete")] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(root.join("etc/rete/a"), "nuovo").unwrap();
        std::fs::write(root.join("run/shellhen-ritorno/file/etc/rete/a"), "vecchio").unwrap();
        std::fs::write(bin.join("cp"), "#!/bin/sh\nmkdir \"$3\"; echo mezzo >\"$3/a\"; exit 1\n").unwrap();
        std::fs::set_permissions(bin.join("cp"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let run = |path: String| std::process::Command::new("sh").args(["-c", &format!("R=$1 FILES=etc/rete\n{COMMON}\npaste"), "x"]).arg(&root).env("PATH", path).status().unwrap().success();
        let now = || (std::fs::read_to_string(root.join("etc/rete/a")).unwrap(), std::fs::read_dir(root.join("etc")).unwrap().count());
        assert!(!run(format!("{}:/usr/bin:/bin", bin.display())));
        assert_eq!(now(), ("nuovo".into(), 1));
        assert!(run("/usr/bin:/bin".into()));
        assert_eq!(now(), ("vecchio".into(), 1));
    }

    /// Ogni script composto si legge senza errori con le shell che ci sono qui.
    #[cfg(unix)]
    #[test]
    fn script_validi() {
        for sh in ["/bin/sh", "/bin/dash", "/bin/bash"].iter().filter(|s| std::path::Path::new(s).exists()) {
            for kind in [FILE, FIREWALL, NETWORK] {
                for tail in [ARM, APPLY, GO, WAIT, KEEP, BACK, SYSTEM, NOW, SEEN, READ] {
                    let text = format!("{}{ROOM}{}{}", head("/l'ora", "1"), clean(kind), clean(tail));
                    let out = std::process::Command::new(sh).args(["-n", "-c", &text]).output().unwrap();
                    assert!(out.status.success(), "{sh}: {}", String::from_utf8_lossy(&out.stderr));
                }
            }
        }
    }
}
