//! Lettura dello stato di un server e azioni su processi, servizi e container.
//! I comandi sono fissi: dall'interfaccia arrivano solo nomi verificati.

use crate::admin;
use crate::ssh::{Conn, Res};

mod grep;
pub(crate) mod parse;
mod scripts;
pub use grep::{grep, Found};
use scripts::*;
pub(crate) use scripts::{PATH, PORTS, RUNTIME, SERVICES};

/// Risposta di [`read`], già interpretata.
#[derive(Debug, serde::Serialize)]
#[serde(untagged)]
pub enum Data {
    Snapshot(parse::Snapshot),
    Services(parse::Services),
    Containers(parse::Containers),
    Ports(Vec<parse::Port>),
}

/// `admin`: mostra anche ciò che l'utente non può vedere.
pub async fn read(conn: &Conn, what: &str, admin: bool) -> Res<Data> {
    let (command, missing) = match what {
        "snapshot" => (SNAPSHOT.to_string(), "Statistiche non disponibili"),
        "services" => (SERVICES.to_string(), "Nessun gestore di servizi riconosciuto su questo server"),
        "containers" => (format!("{RUNTIME}{CONTAINERS}"), "Docker e Podman non sono installati, o il tuo utente non li trova"),
        "ports" => (PORTS.to_string(), "Elenco delle porte non disponibile"),
        _ => return Err("Richiesta sconosciuta".into()),
    };
    let command = format!("{PATH}{command}");
    let (out, code) = if admin { admin::script(conn, &command, 30).await? } else { conn.script(&command, 30).await? };
    let failed = || format!("{missing}. {}", out.trim());
    // Nell'istantanea una sezione mancante è normale: decide chi la legge.
    if what != "snapshot" && code != Some(0) {
        return Err(failed());
    }
    Ok(match what {
        "snapshot" => Data::Snapshot(parse::snapshot(&out)),
        "services" => Data::Services(parse::services(&out).ok_or_else(failed)?),
        "containers" => Data::Containers(parse::containers(&out)),
        _ => Data::Ports(parse::ports(&out)),
    })
}

/// Tra apici per ogni shell. Gli apici e le barre rovesciate restano fuori: in fish `\'` è un
/// apice anche lì dentro, e una parte del testo diventerebbe un comando.
pub fn quote(s: &str) -> String {
    let (mut out, mut inside) = (String::from("'"), true);
    for c in s.chars() {
        let odd = matches!(c, '\'' | '\\');
        if odd == inside {
            out.push('\'');
            inside = !inside;
        }
        if odd {
            out.push('\\');
        }
        out.push(c);
    }
    if inside {
        out.push('\'');
    }
    out
}

/// Spazio occupato, in KB, da `path` e da ogni cartella al suo interno.
pub async fn usage(conn: &Conn, path: &str) -> Res<String> {
    if !path.starts_with('/') {
        return Err("Serve un percorso completo".into());
    }
    // `du` esce con errore se anche una sola cartella è vietata: conta l'output.
    let command = format!("LC_ALL=C du -xk -d 1 -- {} 2>/dev/null | sort -rn | head -n 60", quote(path));
    let (out, _) = conn.script(&command, 300).await?;
    if out.trim().is_empty() {
        return Err("Cartella non leggibile".into());
    }
    Ok(out)
}

/// Cerca per nome dentro `path`, senza distinguere maiuscole e minuscole.
pub async fn find(conn: &Conn, path: &str, text: &str) -> Res<Vec<String>> {
    if !path.starts_with('/') || text.trim().is_empty() {
        return Err("Scrivi cosa cercare".into());
    }
    let mut glob = String::new();
    for c in text.trim().chars() {
        if "*?[]\\".contains(c) {
            glob.push('\\');
        }
        glob.push(c);
    }
    let command = format!("find {} -iname {} 2>/dev/null | head -n 500", quote(path), quote(&format!("*{glob}*")));
    let (out, _) = conn.script(&command, 300).await?;
    Ok(out.lines().filter(|l| l.starts_with('/')).map(String::from).collect())
}

fn valid(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "@._:\\-".contains(c))
}

fn command(kind: &str, target: &str, action: &str) -> Res<String> {
    if !valid(target) {
        return Err(format!("Nome non valido: {target}"));
    }
    match (kind, action) {
        ("process", "stop" | "kill") => {
            let pid: u32 = target.parse().map_err(|_| "Processo non valido")?;
            if pid < 2 {
                return Err("Questo processo non si può terminare".into());
            }
            Ok(format!("kill -{} {pid}", if action == "kill" { "KILL" } else { "TERM" }))
        }
        // Solo il comando: a passarlo a sudo pensa admin.rs.
        ("service", "start" | "stop" | "restart") => Ok(format!("a={action} t={}\n{SERVICE}", quote(target))),
        ("docker" | "podman", "start" | "stop" | "restart") => Ok(format!("{PATH}{RUNTIME}{kind} {action} {}", quote(target))),
        _ => Err("Azione sconosciuta".into()),
    }
}

/// I servizi li gestisce solo l'amministratore: se serve, la password si chiede comunque.
pub async fn act(conn: &Conn, kind: &str, target: &str, action: &str, admin: bool) -> Res<()> {
    let command = command(kind, target, action)?;
    let (out, code) = if kind == "service" {
        admin::direct(conn, &command, 120).await?
    } else if admin {
        admin::script(conn, &command, 120).await?
    } else {
        conn.script(&command, 120).await?
    };
    if code == Some(0) { Ok(()) } else { Err(format!("Non riuscito: {}", out.trim())) }
}

/// Le ultime righe del log, lette come amministratore.
pub async fn log(conn: &Conn, kind: &str, target: &str) -> Res<String> {
    if !valid(target) {
        return Err(format!("Nome non valido: {target}"));
    }
    let command = match kind {
        "service" => format!("journalctl --no-pager -n 500 -u {}", quote(target)),
        "docker" | "podman" => format!("{RUNTIME}{kind} logs --tail 500 {}", quote(target)),
        _ => return Err("Azione sconosciuta".into()),
    };
    let (out, code) = admin::script(conn, &command, 60).await?;
    if code == Some(0) { Ok(out) } else { Err(format!("Non riuscito: {}", out.trim())) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virgolette() {
        assert_eq!(quote("a'b; c"), "'a'\\''b; c'");
    }

    /// Le parole di un comando come le legge fish, dove la barra rovesciata conta anche tra apici.
    /// Fuori dagli apici ammette solo lettere e caratteri preceduti da una barra.
    fn fish(line: &str) -> Vec<String> {
        let (mut words, mut inside, mut chars) = (vec![String::new()], false, line.chars().peekable());
        while let Some(c) = chars.next() {
            let word = words.last_mut().unwrap();
            match c {
                '\'' => inside = !inside,
                '\\' if !inside => word.extend(chars.next()),
                '\\' if chars.peek().is_some_and(|n| ['\'', '\\'].contains(n)) => word.extend(chars.next()),
                ' ' if !inside => words.push(String::new()),
                c => {
                    assert!(inside || c.is_ascii_alphanumeric() || c == '-', "{c:?} fuori dagli apici: {line}");
                    word.push(c);
                }
            }
        }
        assert!(!inside, "apici aperti: {line}");
        words
    }

    /// Un nome qualunque resta un nome in ogni shell, anche dopo tre passaggi come in admin.rs.
    #[test]
    fn virgolette_in_ogni_shell() {
        for name in ["", "x'(touch pwned)'", "/tmp/(touch pwned)", "\\", "'", "\\'", "'\\", "\\\\''\\", "a\\'(id)\\'b", "$(id) `id` $HOME !! \"x\" ;|&*?~", "a\nb\\n", "è {a,b} 'c' %s"] {
            let mut line = name.to_string();
            for _ in 0..3 {
                line = format!("printf %s {}", quote(&line)).replace("%s", "x");
                let words = fish(&line);
                assert_eq!(words.len(), 3, "{line}");
            }
            let (mut sent, mut want) = (quote(name), name.to_string());
            for level in 0..3 {
                assert_eq!(fish(&sent), [want.as_str()], "{level}");
                for sh in ["/bin/sh", "/bin/dash", "/bin/bash", "/bin/zsh", "/bin/ksh", "/usr/bin/fish"].iter().filter(|s| std::path::Path::new(s).exists()) {
                    let out = std::process::Command::new(sh).args(["-c", &format!("printf '%s.' {sent}")]).output().unwrap();
                    assert_eq!(String::from_utf8(out.stdout).unwrap(), format!("{want}."), "{sh} {level}");
                }
                (want, sent) = (sent.clone(), quote(&sent));
            }
        }
    }

    #[test]
    fn nomi_e_azioni() {
        assert_eq!(command("process", "42", "stop").unwrap(), "kill -TERM 42");
        assert!(command("service", "ssh; reboot", "stop").is_err());
        assert!(command("service", "--now", "stop").is_err());
        assert!(command("process", "1", "kill").is_err());
        assert!(command("docker", "web", "rm").is_err());
        assert!(command("podman", "web", "stop").unwrap().ends_with("podman stop 'web'"));
        assert!(command("service", r"a\x2db.service", "stop").unwrap().contains(r"t='a'\\'x2db.service'"));
    }

    /// Esegue uno script con programmi finti al posto di quelli del server.
    #[cfg(unix)]
    fn with(fakes: &[(&str, &str)], script: &str) -> (String, Option<i32>) {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        for (name, body) in fakes {
            let f = dir.path().join(name);
            std::fs::write(&f, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path = format!("{}:/usr/bin:/bin", dir.path().display());
        let out = std::process::Command::new("sh").arg("-c").arg(script).env("PATH", path).output().unwrap();
        (String::from_utf8(out.stdout).unwrap() + &String::from_utf8(out.stderr).unwrap(), out.status.code())
    }

    #[cfg(unix)]
    #[test]
    fn script_dei_container() {
        // Docker vietato, Podman funzionante: si vede il secondo e si spiega il primo.
        let docker = "[ $1 = ps ] && { echo 'permission denied' >&2; exit 1; }; echo 'Docker version 27'";
        let podman = "case $1 in ps) printf 'web\\trunning\\tUp\\tnginx\\t\\n';; stats) printf 'web\\t1.5%%\\t3MB / 9GB\\n';; esac";
        let (out, code) = with(&[("docker", docker), ("podman", podman)], &format!("{PATH}{RUNTIME}{CONTAINERS}"));
        let c = parse::containers(&out);
        assert_eq!((code, c.items.len(), c.items[0].cpu.as_str(), c.items[0].mem.as_str()), (Some(0), 1, "1.5%", "3MB"), "{out}");
        assert_eq!(c.problems, ["docker: permission denied"]);
        // `docker` è solo un altro nome di Podman.
        let (out, _) = with(&[("docker", "echo 'podman version 5'"), ("podman", podman)], &format!("{PATH}{RUNTIME}{CONTAINERS}"));
        assert!(!out.contains("@docker") && out.contains("@podman"));
    }

    #[cfg(unix)]
    #[test]
    fn script_dei_servizi() {
        if std::path::Path::new("/run/systemd/system").exists() {
            return;
        }
        let rc = ("rc-status", "echo 'Runlevel: default'; echo ' sshd   [  started  ]'");
        let (out, _) = with(&[rc], &format!("{PATH}{SERVICES}"));
        assert_eq!(parse::services(&out).unwrap().manager, "openrc", "{out}");
        let service = "[ $1 = -e ] && { echo /etc/rc.d/sshd; echo /etc/rc.d/ntpd; exit; }\n[ $1 = sshd ] && echo 'sshd is running as pid 1.' || { echo 'ntpd is not running.'; exit 1; }";
        let (out, _) = with(&[("uname", "echo FreeBSD"), ("service", service)], &format!("{PATH}{SERVICES}"));
        assert_eq!(out, "@bsd\nsshd running\nntpd dead\n");
        let stop = format!("{PATH}{}\necho \"$@\"", command("service", "sshd", "stop").unwrap());
        assert_eq!(with(&[("rc-service", "")], &stop).0, "rc-service sshd stop\n");
        assert_eq!(with(&[], &stop).0, "service sshd stop\n");
    }
}
