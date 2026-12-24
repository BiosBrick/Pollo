//! Lettura dello stato di un server e azioni su processi, servizi e container.
//! I comandi sono fissi: dall'interfaccia arrivano solo nomi verificati.

use crate::ssh::{Conn, Res};

const SNAPSHOT: &str = r#"export LC_ALL=C
echo @os; (. /etc/os-release 2>/dev/null && echo "$PRETTY_NAME"); hostname; uname -r; nproc
echo @up; cat /proc/uptime
echo @load; cat /proc/loadavg
echo @cpu; head -n 1 /proc/stat
echo @mem; cat /proc/meminfo
echo @net; cat /proc/net/dev
echo @df; $(command -v timeout >/dev/null && echo timeout 5) df -Pk 2>/dev/null
echo @ps; ps -eo pid=,user=,pcpu=,pmem=,comm= --sort=-pcpu 2>/dev/null | head -n 20"#;

const SERVICES: &str = "export LC_ALL=C; systemctl list-units --type=service --all --no-legend --no-pager --plain";
const CONTAINERS: &str = "docker ps -a --format '{{.Names}}\t{{.State}}\t{{.Status}}\t{{.Image}}'";
const PORTS: &str = "ss -ltnpH 2>/dev/null || netstat -ltnp 2>/dev/null | tail -n +3";

pub async fn read(conn: &Conn, what: &str) -> Res<String> {
    let (command, missing) = match what {
        "snapshot" => (SNAPSHOT, "Statistiche non disponibili"),
        "services" => (SERVICES, "Questo server non usa systemd"),
        "containers" => (CONTAINERS, "Docker non disponibile per questo utente"),
        "ports" => (PORTS, "Elenco delle porte non disponibile"),
        _ => return Err("Richiesta sconosciuta".into()),
    };
    let (out, code) = conn.script(command, 20).await?;
    // Nell'istantanea una sezione mancante è normale: decide chi la legge.
    if what != "snapshot" && code != Some(0) {
        return Err(format!("{missing}. {}", out.trim()));
    }
    Ok(out)
}

pub fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Spazio occupato, in KB, da `path` e da ogni cartella al suo interno.
pub async fn usage(conn: &Conn, path: &str) -> Res<String> {
    if !path.starts_with('/') {
        return Err("Serve un percorso completo".into());
    }
    // `du` esce con errore se anche una sola cartella è vietata: conta l'output.
    let command = format!("export LC_ALL=C; du -xk -d 1 -- {} 2>/dev/null | sort -rn | head -n 60", quote(path));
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
    let target = target.replace('\\', "\\\\");
    match (kind, action) {
        ("process", "stop" | "kill") => {
            let pid: u32 = target.parse().map_err(|_| "Processo non valido")?;
            if pid < 2 {
                return Err("Questo processo non si può terminare".into());
            }
            Ok(format!("kill -{} {pid}", if action == "kill" { "KILL" } else { "TERM" }))
        }
        // -n: se serve la password fallisce subito invece di restare in attesa.
        ("service", "start" | "stop" | "restart") => Ok(format!(
            "if [ \"$(id -u)\" = 0 ]; then systemctl {action} {target}; else sudo -n systemctl {action} {target}; fi"
        )),
        ("container", "start" | "stop" | "restart") => Ok(format!("docker {action} {target}")),
        _ => Err("Azione sconosciuta".into()),
    }
}

pub async fn act(conn: &Conn, kind: &str, target: &str, action: &str) -> Res<()> {
    let (out, code) = conn.script(&command(kind, target, action)?, 120).await?;
    if code == Some(0) {
        return Ok(());
    }
    if out.contains("sudo:") {
        return Err(format!(
            "Serve la password di amministratore: nel terminale usa  sudo systemctl {action} {target}"
        ));
    }
    Err(format!("Non riuscito: {}", out.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virgolette() {
        assert_eq!(quote("a'b; c"), "'a'\\''b; c'");
    }

    #[test]
    fn nomi_e_azioni() {
        assert_eq!(command("process", "42", "stop").unwrap(), "kill -TERM 42");
        assert!(command("service", "ssh; reboot", "stop").is_err());
        assert!(command("service", "--now", "stop").is_err());
        assert!(command("process", "1", "kill").is_err());
        assert!(command("container", "web", "rm").is_err());
    }
}
