//! Interpreta l'output dei comandi del cruscotto. Ogni sistema ha il suo
//! formato: qui diventano dati uguali per tutti, e ciò che manca resta `None`.

use std::collections::HashMap;

use serde::Serialize;

/// Contatori dall'avvio, oppure una misura già istantanea (macOS).
#[derive(Debug, PartialEq, Serialize)]
pub struct Cpu {
    pub idle: f64,
    pub total: f64,
    pub instant: bool,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Pair {
    pub a: u64,
    pub b: u64,
}

#[derive(Debug, Serialize)]
pub struct Disk {
    pub device: String,
    pub mount: String,
    pub percent: u32,
    pub free: u64,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Process {
    pub pid: u32,
    pub user: String,
    pub cpu: Option<f32>,
    pub mem: Option<f32>,
    pub name: String,
}

#[derive(Debug, Default, Serialize)]
pub struct Snapshot {
    pub system: String,
    pub os: String,
    pub kernel: String,
    pub cpus: Option<u32>,
    pub uptime: Option<f64>,
    pub load: Option<[f64; 3]>,
    pub cpu: Option<Cpu>,
    /// Memoria usata e totale, in byte.
    pub mem: Option<Pair>,
    /// Byte ricevuti e inviati dall'avvio.
    pub net: Option<Pair>,
    pub disks: Vec<Disk>,
    pub processes: Vec<Process>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Service {
    pub name: String,
    pub state: String,
    pub on: bool,
    pub description: String,
}

#[derive(Debug, Serialize)]
pub struct Services {
    pub manager: String,
    pub items: Vec<Service>,
}

#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Container {
    pub engine: String,
    pub name: String,
    pub state: String,
    pub status: String,
    pub image: String,
    pub project: String,
    pub cpu: String,
    pub mem: String,
}

#[derive(Debug, Serialize)]
pub struct Containers {
    pub items: Vec<Container>,
    /// Risposte dei motori che non hanno dato l'elenco o i consumi.
    pub problems: Vec<String>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Port {
    pub port: u16,
    pub address: String,
    pub process: String,
}

/// Divide l'output nelle sezioni aperte da righe "@nome", nell'ordine in cui arrivano.
fn sections(text: &str) -> Vec<(&str, Vec<&str>)> {
    let mut out: Vec<(&str, Vec<&str>)> = vec![];
    for line in text.lines() {
        match line.strip_prefix('@') {
            Some(n) if !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric()) => out.push((n, vec![])),
            _ if !line.trim().is_empty() => {
                if let Some((_, lines)) = out.last_mut() {
                    lines.push(line);
                }
            }
            _ => {}
        }
    }
    out
}

/// Numeri separati da spazi; le graffe di `vm.loadavg` si ignorano.
fn numbers(line: &str) -> Vec<f64> {
    line.split_whitespace().filter_map(|x| x.parse().ok()).collect()
}

pub fn snapshot(text: &str) -> Snapshot {
    let all: HashMap<&str, Vec<&str>> = sections(text).into_iter().collect();
    let get = |n: &str| all.get(n).map(Vec::as_slice).unwrap_or_default();
    let first = |n: &str| get(n).first().copied().unwrap_or_default();
    let info = |k: &str| get("os").iter().find_map(|l| l.strip_prefix(k)).unwrap_or_default().trim().to_string();
    let system = info("system=");
    let kernel = info("kernel=");
    let os = Some(info("name=")).filter(|n| !n.is_empty()).unwrap_or_else(|| format!("{system} {kernel}").trim().to_string());
    let load = numbers(first("load"));
    let mut processes = processes(get("ps"));
    if processes.is_empty() {
        processes = top(get("top"));
    }
    // Su FreeBSD il tempo libero compare come un programma che usa la CPU.
    processes.retain(|p| !(system == "FreeBSD" && p.name == "idle"));
    Snapshot {
        cpus: info("cpus=").parse().ok().filter(|n| *n > 0),
        uptime: numbers(first("up")).first().copied().or_else(|| boot(first("boot"))),
        load: (load.len() >= 3).then(|| [load[0], load[1], load[2]]),
        cpu: linux_cpu(first("cpu")).or_else(|| bsd_cpu(first("cptime"))).or_else(|| mac_cpu(get("cputop"))),
        mem: linux_mem(get("mem")).or_else(|| bsd_mem(get("vm"))).or_else(|| mac_mem(get("vmstat"))),
        net: linux_net(get("net")).or_else(|| bsd_net(get("netstat"))),
        disks: disks(get("df")),
        processes,
        system,
        os,
        kernel,
    }
}

/// "1700000000 { sec = 1690000000, usec = 0 } …": adesso e l'ora di avvio.
fn boot(line: &str) -> Option<f64> {
    let now: f64 = line.split_whitespace().next()?.parse().ok()?;
    let sec = line.split("sec = ").nth(1)?.split(',').next()?.trim().parse::<f64>().ok()?;
    (now >= sec).then_some(now - sec)
}

fn linux_cpu(line: &str) -> Option<Cpu> {
    // user nice system idle iowait irq softirq steal
    let n: Vec<f64> = numbers(line.strip_prefix("cpu ")?).into_iter().take(8).collect();
    let idle = n.get(3)? + n.get(4).unwrap_or(&0.0);
    Some(Cpu { idle, total: n.iter().sum(), instant: false })
}

fn bsd_cpu(line: &str) -> Option<Cpu> {
    // user nice sys intr idle
    let n = numbers(line);
    (n.len() == 5).then(|| Cpu { idle: n[4], total: n.iter().sum(), instant: false })
}

fn mac_cpu(lines: &[&str]) -> Option<Cpu> {
    // La prima misura di `top` parte dall'accensione: vale l'ultima.
    let line = lines.iter().rev().find(|l| l.starts_with("CPU usage:"))?;
    let idle = line.split(',').find(|x| x.trim_end().ends_with("idle"))?.split('%').next()?.trim().parse().ok()?;
    Some(Cpu { idle, total: 100.0, instant: true })
}

/// Righe "nome: numero", con eventuale unità o punto finale.
fn pairs(lines: &[&str]) -> HashMap<String, u64> {
    lines.iter()
        .filter_map(|l| {
            let (k, v) = l.rsplit_once(':')?;
            let v = v.split_whitespace().next()?.trim_end_matches('.').parse().ok()?;
            Some((k.trim().to_string(), v))
        })
        .collect()
}

fn linux_mem(lines: &[&str]) -> Option<Pair> {
    let m = pairs(lines);
    let total = *m.get("MemTotal")?;
    let free = *m.get("MemAvailable").or_else(|| m.get("MemFree"))?;
    Some(Pair { a: total.saturating_sub(free) * 1024, b: total * 1024 })
}

fn bsd_mem(lines: &[&str]) -> Option<Pair> {
    let m = pairs(lines);
    let total = *m.get("hw.physmem")?;
    let page = *m.get("hw.pagesize")?;
    let pages = |n: &str| m.get(&format!("vm.stats.vm.{n}")).copied().unwrap_or(0);
    m.get("vm.stats.vm.v_free_count")?;
    // La cache di ZFS si svuota quando serve memoria: non è occupata davvero.
    let arc = m.get("kstat.zfs.misc.arcstats.size").copied().unwrap_or(0);
    let free = (pages("v_free_count") + pages("v_inactive_count") + pages("v_laundry_count") + pages("v_cache_count")) * page + arc;
    Some(Pair { a: total.saturating_sub(free), b: total })
}

fn mac_mem(lines: &[&str]) -> Option<Pair> {
    let m = pairs(lines);
    let total = *m.get("hw.memsize")?;
    let page: u64 = lines.iter().find_map(|l| l.split("page size of ").nth(1))?.split(' ').next()?.parse().ok()?;
    let pages = |n: &str| m.get(n).copied();
    // Come "Memoria utilizzata" di Monitoraggio Attività: app, riservata e compressa.
    let app = pages("Anonymous pages")?.saturating_sub(pages("Pages purgeable").unwrap_or(0));
    let used = (app + pages("Pages wired down")? + pages("Pages occupied by compressor").unwrap_or(0)) * page;
    Some(Pair { a: used.min(total), b: total })
}

/// Le interfacce virtuali conterebbero due volte lo stesso traffico.
fn is_virtual(name: &str) -> bool {
    ["lo", "docker", "podman", "br-", "bridge", "veth", "virbr", "tun", "tap", "wg", "utun", "awdl", "llw", "gif", "stf", "anpi", "epair", "vnet", "pflog"]
        .iter()
        .any(|p| name.starts_with(p))
}

fn linux_net(lines: &[&str]) -> Option<Pair> {
    let mut sum = None;
    for (name, rest) in lines.iter().filter_map(|l| l.split_once(':')) {
        let n = numbers(rest);
        if n.len() >= 9 {
            let s = sum.get_or_insert(Pair { a: 0, b: 0 });
            if !is_virtual(name.trim()) {
                s.a += n[0] as u64;
                s.b += n[8] as u64;
            }
        }
    }
    sum
}

fn bsd_net(lines: &[&str]) -> Option<Pair> {
    let (head, rows) = lines.split_first()?;
    let head: Vec<_> = head.split_whitespace().collect();
    // L'indirizzo può mancare: le colonne si contano da destra.
    let from_end = |n: &str| head.iter().position(|h| *h == n).map(|i| head.len() - i);
    let (rx, tx) = (from_end("Ibytes")?, from_end("Obytes")?);
    let mut s = Pair { a: 0, b: 0 };
    for f in rows.iter().map(|l| l.split_whitespace().collect::<Vec<_>>()) {
        if f.len() < rx + 3 || !f[2].starts_with("<Link#") || is_virtual(f[0]) {
            continue;
        }
        s.a += f[f.len() - rx].parse::<u64>().unwrap_or(0);
        s.b += f[f.len() - tx].parse::<u64>().unwrap_or(0);
    }
    Some(s)
}

fn disks(lines: &[&str]) -> Vec<Disk> {
    lines.iter().skip(1).filter_map(|l| {
        let f: Vec<_> = l.split_whitespace().collect();
        // Il nome può contenere spazi: si cercano tre numeri seguiti dalla percentuale.
        let i = (1..f.len().saturating_sub(4)).find(|&i| f[i + 3].ends_with('%') && f[i..i + 3].iter().all(|x| x.parse::<i64>().is_ok()))?;
        let (device, mount) = (f[..i].join(" "), f[i + 4..].join(" "));
        let size: i64 = f[i].parse().ok()?;
        let fake = ["tmpfs", "devtmpfs", "shm", "udev", "efivarfs", "/dev/loop", "devfs", "fdescfs", "procfs", "linprocfs", "linsysfs", "map "]
            .iter()
            .any(|p| device.starts_with(p));
        // In un container la radice è "overlay": è l'unico disco che si vede.
        let layer = device == "overlay" && mount != "/";
        let hidden = mount.starts_with("/System/Volumes/") && mount != "/System/Volumes/Data";
        if size <= 0 || fake || layer || hidden {
            return None;
        }
        let free = f[i + 2].parse::<i64>().ok()?.max(0) as u64 * 1024;
        Some(Disk { percent: f[i + 3].trim_end_matches('%').parse().ok()?, free, device, mount })
    }).collect()
}

/// macOS e BSD danno il percorso intero del programma.
fn short(name: String) -> String {
    if name.starts_with('/') { name.rsplit('/').next().unwrap_or(&name).to_string() } else { name }
}

fn processes(lines: &[&str]) -> Vec<Process> {
    lines.iter().filter_map(|l| {
        let f: Vec<_> = l.split_whitespace().collect();
        Some(Process {
            pid: f.first()?.parse().ok()?,
            user: f.get(1)?.to_string(),
            cpu: Some(f.get(2)?.parse().ok()?),
            mem: Some(f.get(3)?.parse().ok()?),
            name: short(f.get(4..).filter(|x| !x.is_empty())?.join(" ")),
        })
    }).collect()
}

/// `top` di BusyBox, dove `ps` non dice né CPU né memoria.
fn top(lines: &[&str]) -> Vec<Process> {
    let Some(at) = lines.iter().position(|l| l.trim_start().starts_with("PID ") && l.contains("%VSZ")) else { return vec![] };
    // La colonna "CPU" (il numero del processore) c'è solo in alcune versioni.
    let skip = if lines[at].split_whitespace().any(|h| h == "CPU") { 3 } else { 2 };
    lines[at + 1..].iter().filter_map(|l| {
        let f: Vec<_> = l.split_whitespace().collect();
        // Lo stato può contenere uno spazio, come "S <": si riparte dal primo numero.
        let vsz = (4..f.len()).find(|&i| f[i].starts_with(|c: char| c.is_ascii_digit()))?;
        Some(Process {
            pid: f[0].parse().ok()?,
            user: f[2].to_string(),
            cpu: Some(f.get(vsz + skip)?.trim_end_matches('%').parse().ok()?),
            mem: None,
            name: f.get(vsz + skip + 1..).filter(|x| !x.is_empty())?.join(" "),
        })
    }).collect()
}

pub fn services(text: &str) -> Option<Services> {
    let (manager, lines) = sections(text).into_iter().next()?;
    let make = |name: &str, state: &str, on: bool, description: String| Service { name: name.into(), state: state.into(), on, description };
    let mut items: Vec<Service> = vec![];
    for l in lines {
        let f: Vec<_> = l.split_whitespace().collect();
        let item = match manager {
            "systemd" if f.len() >= 4 && f[1] != "not-found" => make(f[0], f[3], f[2] == "active", f[4..].join(" ")),
            // " sshd      [  started 01:02:03 (0)  ]"
            "openrc" => {
                let Some((name, state)) = l.split_once('[') else { continue };
                let state = match state.split_whitespace().next().unwrap_or("").trim_end_matches(']') {
                    "started" => "running",
                    "stopped" => "dead",
                    "crashed" => "failed",
                    x => x,
                };
                make(name.trim(), state, matches!(state, "running" | "starting" | "inactive"), String::new())
            }
            "bsd" if f.len() == 2 => make(f[0], f[1], f[1] == "running", String::new()),
            // " [ + ]  ssh"
            "sysv" if f.len() == 4 && f[0] == "[" => {
                let state = match f[1] { "+" => "running", "-" => "dead", _ => "unknown" };
                make(f[3], state, state == "running", String::new())
            }
            // PID, ultimo codice di uscita, nome.
            "launchd" if f.len() == 3 && f[0] != "PID" => {
                let state = match (f[0], f[1]) { ("-", "0") => "dead", ("-", _) => "failed", _ => "running" };
                make(f[2], state, f[0] != "-", String::new())
            }
            _ => continue,
        };
        // OpenRC ripete un servizio in ogni gruppo di cui fa parte.
        if !items.iter().any(|x| x.name == item.name) {
            items.push(item);
        }
    }
    Some(Services { manager: manager.into(), items })
}

/// Il valore di un'etichetta nell'elenco "a=1,b=2", oppure "map[a:1 b:2]".
fn compose(labels: &str) -> String {
    ["com.docker.compose.project", "io.podman.compose.project"].iter().find_map(|key| {
        labels.match_indices(key).find_map(|(i, _)| {
            labels[i + key.len()..].strip_prefix(['=', ':'])?.split([',', ' ', ']']).next()
        })
    }).unwrap_or("").to_string()
}

pub fn containers(text: &str) -> Containers {
    let mut out = Containers { items: vec![], problems: vec![] };
    let mut engine = "";
    for (name, lines) in sections(text) {
        let rows = lines.iter().map(|l| l.split('\t').collect::<Vec<_>>());
        match name {
            "stats" => {
                let mut any = false;
                for f in rows.filter(|f| f.len() == 3) {
                    any = true;
                    if let Some(c) = out.items.iter_mut().find(|c| c.engine == engine && c.name == f[0]) {
                        // "--" significa che il motore non lo sa.
                        c.cpu = f[1].trim_matches('-').into();
                        c.mem = f[2].split(" / ").next().unwrap_or("").trim_matches('-').into();
                    }
                }
                if !any && !lines.is_empty() {
                    out.problems.push(format!("{engine}: {}", lines.join(" ")));
                }
            }
            "problem" => out.problems.push(format!("{engine}: {}", lines.join(" "))),
            _ => {
                engine = name;
                out.items.extend(rows.filter(|f| f.len() >= 5).map(|f| Container {
                    engine: name.into(),
                    name: f[0].into(),
                    // Le prime versioni di Podman scrivono qui "Up 2 hours".
                    state: if f[1].starts_with("Up") { "running".into() } else { f[1].to_lowercase() },
                    status: f[2].into(),
                    image: f[3].into(),
                    project: compose(f[4]),
                    ..Default::default()
                }));
            }
        }
    }
    out
}

fn is_loopback(a: &str) -> bool {
    a.starts_with("127.") || a == "::1"
}

pub fn ports(text: &str) -> Vec<Port> {
    let mut found: Vec<Port> = vec![];
    for (kind, lines) in sections(text) {
        for l in lines {
            let f: Vec<_> = l.split_whitespace().collect();
            let (local, process) = match kind {
                "ss" => (f.get(3), l.split("((\"").nth(1).and_then(|x| x.split('"').next())),
                // Linux: "… LISTEN  812/sshd: /usr/sbin"
                "netstat" if f.len() >= 6 && f[5] == "LISTEN" => (f.get(3), f.get(6).and_then(|x| x.split_once('/')).map(|x| x.1.trim_end_matches(':'))),
                "sockstat" => (f.iter().position(|x| x.starts_with("tcp")).and_then(|i| f.get(i + 1)), f.get(1).copied()),
                // macOS: solo i programmi del proprio utente, "(LISTEN)" in fondo.
                "lsof" if f.last() == Some(&"(LISTEN)") => (f.get(f.len() - 2), f.first().copied()),
                _ => continue,
            };
            let Some(local) = local else { continue };
            // macOS e BSD separano la porta con un punto: "127.0.0.1.80".
            let split = if kind == "netstat" && !local.contains(':') || (kind == "netstat" && local.rsplit(':').next().is_some_and(|x| x.contains('.'))) { '.' } else { ':' };
            let Some((address, port)) = local.rsplit_once(split) else { continue };
            let Ok(port) = port.parse::<u16>() else { continue };
            let address = address.trim_matches(['[', ']']).split('%').next().unwrap_or("").trim_end_matches(']').to_string();
            let process = process.filter(|p| *p != "?" && *p != "-").unwrap_or("").replace("\\x20", " ");
            match found.iter_mut().find(|p| p.port == port) {
                None => found.push(Port { port, address, process }),
                Some(old) => {
                    if is_loopback(&old.address) && !is_loopback(&address) {
                        old.address = address;
                    }
                    if old.process.is_empty() {
                        old.process = process;
                    }
                }
            }
        }
    }
    found.sort_by_key(|p| p.port);
    found
}

#[cfg(test)]
mod tests;
