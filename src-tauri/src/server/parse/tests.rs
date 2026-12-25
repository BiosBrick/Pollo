//! Un esempio di output per ogni sistema: la provenienza è in `esempi/LEGGIMI.md`.
use super::*;

macro_rules! sample {
    ($n:literal) => {
        include_str!(concat!("../esempi/", $n, ".txt"))
    };
}

fn disk(s: &Snapshot) -> Vec<(&str, u32)> {
    s.disks.iter().map(|d| (d.mount.as_str(), d.percent)).collect()
}

fn states(text: &str) -> (String, Vec<(String, String)>) {
    let s = services(text).unwrap();
    (s.manager, s.items.into_iter().map(|x| (x.name, x.state)).collect())
}

fn list(text: &str) -> Vec<(u16, String, String)> {
    ports(text).into_iter().map(|p| (p.port, p.address, p.process)).collect()
}

fn port(n: u16, address: &str, process: &str) -> (u16, String, String) {
    (n, address.into(), process.into())
}

fn pair(a: &str, b: &str) -> (String, String) {
    (a.into(), b.into())
}

#[test]
fn linux() {
    let s = snapshot(sample!("linux-stato"));
    assert_eq!((s.system.as_str(), s.os.as_str(), s.cpus), ("Linux", "Ubuntu 24.04.1 LTS", Some(4)));
    assert_eq!((s.uptime, s.load), (Some(93784.51), Some([0.52, 0.58, 0.59])));
    let cpu = s.cpu.as_ref().unwrap();
    assert_eq!((cpu.idle, cpu.total, cpu.instant), (46845166.0, 60377929.0, false));
    assert_eq!(s.mem, Some(Pair { a: (8131640 - 5213404) * 1024, b: 8131640 * 1024 }));
    assert_eq!(s.net, Some(Pair { a: 1000000, b: 500000 }));
    assert_eq!(disk(&s), [("/", 52), ("/mnt/dati e copie", 99)]);
    assert_eq!(s.processes.len(), 3);
    assert_eq!(s.processes[2].name, "kworker/0:1H-kblockd");
    let (manager, items) = states(sample!("linux-servizi"));
    assert_eq!(manager, "systemd");
    assert_eq!(items, [pair("cron.service", "running"), pair("nginx.service", "failed"), pair("keyboard-setup.service", "exited")]);
    assert_eq!(list(sample!("linux-porte")), [
        port(53, "127.0.0.53", "systemd-resolve"), port(80, "0.0.0.0", "nginx"), port(631, "::1", ""),
        port(5432, "127.0.0.1", ""), port(9090, "*", ""),
    ]);
}

#[test]
fn alpine_e_altri_senza_systemd() {
    let s = snapshot(sample!("alpine-stato"));
    assert_eq!((s.os.as_str(), s.uptime), ("Alpine Linux v3.20", Some(3725.10)));
    assert_eq!(s.net, Some(Pair { a: 12345678, b: 234567 }));
    assert_eq!(disk(&s), [("/", 25), ("/boot", 28)]);
    let p: Vec<_> = s.processes.iter().map(|p| (p.pid, p.cpu, p.mem, p.name.as_str())).collect();
    assert_eq!(p, [
        (1182, Some(2.0), None, "/usr/bin/weston -c /run/weston.ini"), (40, Some(0.0), None, "[khugepaged]"),
        (788, Some(0.0), None, "/usr/bin/wireplumber"), (1366, Some(0.0), None, "top"),
    ]);
    // Le versioni senza il numero del processore hanno una colonna in meno.
    let old = "@top\nPID  PPID USER     STAT   VSZ %VSZ %CPU COMMAND\n1313  1302 root     S     113m   3%   7% python3 /usr/bin/simpletrace\n";
    assert_eq!((snapshot(old).processes[0].cpu, snapshot(old).processes[0].name.as_str()), (Some(7.0), "python3 /usr/bin/simpletrace"));
    let (manager, items) = states(sample!("alpine-servizi"));
    assert_eq!(manager, "openrc");
    assert_eq!(items, [pair("crond", "running"), pair("sshd", "running"), pair("nginx", "failed"), pair("networking", "running"), pair("swap", "dead")]);
    assert_eq!(states(sample!("sysv-servizi")).1, [pair("cron", "running"), pair("rsync", "dead"), pair("hwclock.sh", "unknown")]);
    assert_eq!(list(sample!("alpine-porte")), [port(22, "0.0.0.0", "sshd"), port(6379, "127.0.0.1", ""), port(9000, "::1", "php-fpm83")]);
}

#[test]
fn freebsd() {
    let s = snapshot(sample!("freebsd-stato"));
    assert_eq!((s.os.as_str(), s.uptime, s.load), ("FreeBSD 14.1-RELEASE", Some(7200.0), Some([0.18, 0.16, 0.11])));
    assert_eq!(s.cpu, Some(Cpu { idle: 1597781.0, total: 1640788.0, instant: false }));
    assert_eq!(s.mem, Some(Pair { a: 4253990912 - 355000 * 4096 - 1073741824, b: 4253990912 }));
    assert_eq!(s.net, Some(Pair { a: 2843160322, b: 401221534 }));
    assert_eq!(disk(&s), [("/", 17), ("/usr", 101)]);
    assert_eq!(s.disks[1].free, 0);
    assert_eq!(s.processes.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["sshd", "nginx"]);
    assert_eq!(states(sample!("freebsd-servizi")).1, [pair("sshd", "running"), pair("ntpd", "dead"), pair("newsyslog", "unknown")]);
    assert_eq!(list(sample!("freebsd-porte")), [port(22, "*", "sshd"), port(2049, "*", ""), port(5432, "::1", "postgres"), port(8080, "127.0.0.1", "nginx")]);
}

#[test]
fn macos() {
    let s = snapshot(sample!("macos-stato"));
    assert_eq!((s.os.as_str(), s.cpus, s.uptime), ("macOS 27.2.1", Some(15), Some(3600.0)));
    assert_eq!(s.cpu, Some(Cpu { idle: 48.59, total: 100.0, instant: true }));
    assert_eq!(s.mem, Some(Pair { a: (844045 - 29506 + 152747 + 47600) * 16384, b: 25769803776 }));
    assert_eq!(s.net, Some(Pair { a: 1000000000, b: 50000000 }));
    assert_eq!(disk(&s), [("/", 14), ("/System/Volumes/Data", 92)]);
    assert_eq!(s.processes.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["rustc", "syspolicyd", "Google Chrome"]);
    assert_eq!(states(sample!("macos-servizi")).1[..3], [pair("com.apple.SafariHistoryServiceAgent", "dead"), pair("com.apple.progressd", "running"), pair("com.example.guasto", "failed")]);
    assert_eq!(list(sample!("macos-porte")), [port(22, "*", ""), port(631, "::1", ""), port(5039, "127.0.0.1", "Code H"), port(7000, "*", "ControlCe")]);
}

#[test]
fn docker_e_podman() {
    let c = containers(sample!("container"));
    let rows: Vec<_> = c.items.iter().map(|c| (c.engine.as_str(), c.name.as_str(), c.state.as_str(), c.project.as_str(), c.cpu.as_str(), c.mem.as_str())).collect();
    assert_eq!(rows, [
        ("docker", "sito-web-1", "running", "sito", "0.12%", "7.5MiB"), ("docker", "sito-db-1", "exited", "sito", "", ""),
        ("docker", "prova", "running", "", "0.00%", "388KiB"),
        ("podman", "cache", "running", "altro", "", "3.092MB"), ("podman", "web", "exited", "", "", ""),
    ]);
    assert!(c.problems.is_empty());
    let c = containers(sample!("container-permessi"));
    assert_eq!((c.items.len(), c.items[0].state.as_str(), c.items[0].project.as_str()), (1, "running", "vecchio"));
    assert!(c.problems[0].starts_with("docker: permission denied") && c.problems[1].starts_with("podman: Error: stats"));
}

#[test]
fn sistema_sconosciuto() {
    // Quello che manca resta vuoto, così l'interfaccia può spiegarlo.
    let s = snapshot("@os\nsystem=SunOS\nkernel=5.11\ncpus=\n@boot\n1700000000 \n@load\n@cptime\n@vm\n@netstat\n@ps\n@df\n");
    assert_eq!(s.os, "SunOS 5.11");
    assert!(s.cpus.is_none() && s.uptime.is_none() && s.load.is_none() && s.cpu.is_none() && s.mem.is_none() && s.net.is_none());
}
