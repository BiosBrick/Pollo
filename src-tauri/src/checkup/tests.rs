#![cfg(unix)]
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

use super::*;

/// Programmi che leggono e basta, qualunque cosa si chieda loro.
const READERS: &[&str] = &["cut", "df", "find", "grep", "head", "id", "ls", "readlink", "sed", "sha256sum", "shasum", "sort", "uname"];
/// Programmi che saprebbero anche cambiare qualcosa: valgono solo queste richieste, scritte per intero o fino all'asterisco.
const ASKED: &[&str] = &[
    "systemctl list-units --type=service --all --no-legend --no-pager --plain", "systemctl list-unit-files --type=service --no-legend --no-pager",
    "systemctl list-unit-files --type=timer --state=enabled --no-legend --no-pager", "rc-status --all", "crontab -l", "sshd -T", "ss -ltnpH", "netstat -ltnp",
    "apt-get -s -o Debug::NoLocking=1 -o Dir::Cache::pkgcache= -o Dir::Cache::srcpkgcache= dist-upgrade", "dpkg-query -W -f *", "rpm -q --last kernel-core", "rpm -qa --qf *",
    "apk --no-network version -l <", "apk --no-network info -v", "pacman -Qu", "pacman -Q", "pkg query *", "launchctl list", "service -e", "service sshd status", "sockstat -46l -P tcp", "netstat -an -p tcp", "lsof -nP -iTCP -sTCP:LISTEN", "openssl x509 -noout -enddate -in *",
];

/// Un server finto: solo questi programmi, e ognuno annota come è stato chiamato.
struct Fake {
    dir: tempfile::TempDir,
}

impl Fake {
    fn new(own: &[(&str, &str)]) -> Fake {
        let f = Fake { dir: tempfile::tempdir().unwrap() };
        for d in ["bin", "casa"] {
            std::fs::create_dir(f.dir.path().join(d)).unwrap();
        }
        std::fs::write(f.dir.path().join("casa/nota"), "resta com'è").unwrap();
        for tool in READERS {
            if let Some(real) = ["/usr/bin", "/bin"].iter().map(|d| Path::new(d).join(tool)).find(|p| p.exists()) {
                f.tool(tool, &format!("exec {} \"$@\"", real.display()));
            }
        }
        for (name, body) in own {
            f.tool(name, body);
        }
        f
    }

    fn tool(&self, name: &str, body: &str) {
        let (p, log) = (self.dir.path().join("bin").join(name), self.dir.path().join("chiamate"));
        std::fs::write(&p, format!("#!/bin/sh\n[ -n \"$MUTO\" ] || printf '%s\\n' \"{name} $*\" >> '{}'\n{body}\n", log.display())).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn command(&self, program: &str, args: &[&str]) -> Command {
        let mut c = Command::new(program);
        c.args(args).current_dir(self.dir.path().join("casa")).env_clear().env("PATH", self.dir.path().join("bin")).env("HOME", self.dir.path().join("casa"));
        c
    }

    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.dir.path().join("chiamate")).unwrap_or_default().lines().map(String::from).collect()
    }
}

/// Senza le cartelle che si aggiungono di solito: dei programmi veri non se ne deve trovare nessuno.
fn closed(mark: &str) -> String {
    script(PROBES, mark).strip_prefix(PATH).unwrap().to_string()
}

fn debian() -> Fake {
    Fake::new(&[
        ("uname", "[ $1 = -s ] && echo Linux || echo 6.1.0-18-amd64"),
        ("ss", "echo 'LISTEN 0 511 0.0.0.0:6379 0.0.0.0:* users:((\"redis-server\",pid=7,fd=6))'"),
        ("systemctl", "echo 'nginx.service enabled enabled'"),
        ("apt-get", "echo 'Reading package lists...'; echo 'Inst openssl [3.0.11] (3.0.15 Debian-Security:12/stable-security [amd64])'"),
        ("dpkg-query", "echo 'ii  nginx 1.22.1-9'; echo 'hi  curl 8.5'; echo 'rc  vecchio 1.0'; echo 'hc  tolto 1.0'"),
        ("crontab", "echo '# commento'; echo '5 4 * * * /usr/local/bin/copia'"),
        ("openssl", "echo 'notAfter=Mar  1 12:00:00 2027 GMT'"),
        ("sshd", "echo 'port 22'; echo 'permitrootlogin yes'; echo 'passwordauthentication yes'"),
    ])
}

fn others() -> Vec<Fake> {
    let linux = ("uname", "[ $1 = -s ] && echo Linux || echo 5.14.0-1.el9.x86_64");
    vec![
        Fake::new(&[linux, ("rpm", "case $1 in -q) echo 'kernel-core-5.14.0-9.el9.x86_64  lun';; *) echo 'bash 5.1-1';; esac"), ("dnf", "echo no"), ("netstat", "exit 1"), ("sshd", "exit 1")]),
        Fake::new(&[linux, ("apk", "[ $2 = info ] && echo 'busybox-1.36.1-r5' || echo 'busybox-1.36.1-r5 < 1.36.1-r7'"), ("rc-status", "echo ' sshd   [  started  ]'"), ("netstat", "exit 0")]),
        Fake::new(&[linux, ("pacman", "echo 'bash 5.2 -> 5.3'")]),
        Fake::new(&[("uname", "echo Darwin"), ("launchctl", "echo '1 0 com.prova'"), ("netstat", "exit 0"), ("lsof", "exit 1")]),
        Fake::new(&[("uname", "echo FreeBSD"), ("service", "[ $1 = -e ] && echo /etc/rc.d/sshd || echo 'sshd is running as pid 1.'"), ("sockstat", "exit 0"), ("pkg", "echo 'bash 5'"), ("sha256", "exit 0")]),
        Fake::new(&[]),
    ]
}

/// Il criterio più importante: qualunque sistema trovi, il controllo guarda e basta.
#[test]
fn legge_soltanto() {
    // Una freccia può scrivere un file: qui vanno solo nel nulla.
    for p in PROBES {
        let quiet = p.command.replace("2>/dev/null", "").replace(">/dev/null", "").replace("2>&1", "").replace("' > '", "");
        assert!(!quiet.contains('>'), "{}: {quiet}", p.id);
        for word in ["sudo", "doas", "tee", "eval"] {
            assert!(!p.command.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == word && p.id != "files" && p.id != "users"), "{}: {word}", p.id);
        }
    }
    for f in [debian()].into_iter().chain(others()) {
        let out = f.command("/bin/sh", &["-c", &closed("m")]).output().unwrap();
        assert!(String::from_utf8_lossy(&out.stdout).contains("@m files"), "{out:?}");
        let calls = f.calls();
        assert!(!calls.is_empty());
        for c in calls {
            let tool = c.split(' ').next().unwrap();
            let fine = READERS.contains(&tool) || ASKED.iter().any(|a| a.strip_suffix('*').map_or(c == *a, |start| c.starts_with(start)));
            assert!(fine, "comando non previsto: {c}");
            // Anche chi legge sa scrivere, con l'opzione giusta.
            let bad = |o: &str| c.split(' ').any(|w| w.starts_with(o));
            assert!(!(tool == "sed" && (bad("-i") || bad("--in-place")) || tool == "find" && (bad("-delete") || bad("-exec") || bad("-ok") || bad("-fprint")) || tool == "sort" && bad("-o")), "{c}");
        }
        let left: Vec<_> = std::fs::read_dir(f.dir.path().join("casa")).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!((left.len(), std::fs::read_to_string(f.dir.path().join("casa/nota")).unwrap().as_str()), (1, "resta com'è"));
    }
}

/// Su macOS lo garantisce il sistema: con la scrittura vietata il risultato è lo stesso.
#[cfg(target_os = "macos")]
#[test]
fn funziona_con_la_scrittura_vietata() {
    let f = debian();
    let rules = "(version 1)(allow default)(deny file-write*)(allow file-write* (literal \"/dev/null\"))";
    let run = |c: &mut Command| String::from_utf8_lossy(&c.env("MUTO", "1").output().unwrap().stdout).into_owned();
    let refused = f.command("/usr/bin/sandbox-exec", &["-p", rules, "/bin/sh", "-c", "echo x > prova"]).output().unwrap();
    assert!(!refused.status.success() && !f.dir.path().join("casa/prova").exists());
    let free = answers(&run(&mut f.command("/bin/sh", &["-c", &closed("m")])), "m");
    let shut = answers(&run(&mut f.command("/usr/bin/sandbox-exec", &["-p", rules, "/bin/sh", "-c", &closed("m")])), "m");
    let states = |a: &[Answer]| a.iter().map(|a| (a.id, a.state)).collect::<Vec<_>>();
    assert_eq!(states(&free), states(&shut));
}

#[test]
fn che_cosa_arriva() {
    let f = debian();
    let out = f.command("/bin/sh", &["-c", &closed("m")]).output().unwrap();
    let all = answers(&String::from_utf8_lossy(&out.stdout), "m");
    let get = |id: &str| all.iter().find(|a| a.id == id).unwrap();
    assert_eq!(get("packages").data, serde_json::json!(["nginx 1.22.1-9", "curl 8.5"]));
    assert_eq!(get("updates").data.as_array().unwrap().last().unwrap(), "Inst openssl [3.0.11] (3.0.15 Debian-Security:12/stable-security [amd64])");
    assert_eq!(get("sshd").data, serde_json::json!(["@live", "permitrootlogin yes", "passwordauthentication yes"]));
    assert_eq!(get("ports").data[0]["port"], 6379);
    assert_eq!(get("restart").data[0], "running 6.1.0-18-amd64");
    let jobs = get("jobs").data.as_array().unwrap();
    assert!(jobs.iter().any(|j| { let j = j.as_str().unwrap(); j.starts_with("crontab ") && j.ends_with("\t5 4 * * * /usr/local/bin/copia") }), "{jobs:?}");
    assert_eq!(get("disks").state, "ok");
    // Il gestore che non sa solo guardare non viene interrogato.
    let red = &others()[0];
    let out = red.command("/bin/sh", &["-c", &closed("m")]).output().unwrap();
    let all = answers(&String::from_utf8_lossy(&out.stdout), "m");
    assert_eq!(all.iter().find(|a| a.id == "updates").unwrap().state, "manual");
    assert!(red.calls().iter().all(|c| !c.starts_with("dnf")));
    assert_eq!(all.iter().find(|a| a.id == "restart").unwrap().data[0], "running 5.14.0-1.el9.x86_64");
}

#[test]
fn risposte_a_meta_o_strane() {
    let out = "benvenuto\n@x disks\ntesto senza dischi\n@x 0\n\n@x services\n@x 1\n@x ports\n@x 3\n@x updates\n@x 5\n@x sshd\n@x 4\n@x users\nanna:1000:/bin/sh";
    let all = answers(out, "x");
    let state = |id: &str| all.iter().find(|a| a.id == id).unwrap().state;
    assert_eq!(["disks", "services", "ports", "updates", "sshd", "users", "files"].map(state), ["failed", "failed", "missing", "manual", "denied", "failed", "failed"]);
    assert_eq!(all.len(), PROBES.len());
}

fn key() -> Res<Key> {
    Ok([7; 32])
}

#[test]
fn ritratti() {
    let d = tempfile::tempdir().unwrap();
    let p = |n: u64| serde_json::json!({ "parts": { "users": { "anna": n.to_string() } } });
    let save = |id: &str, at: u64, n: u64| super::save(d.path(), id, at, &p(n), key);
    assert!(list(d.path()).unwrap().is_empty());
    save("a-1", 10, 1).unwrap();
    // Uguale all'ultimo: non se ne aggiunge un altro.
    save("a-1", 20, 1).unwrap();
    save("a-1", 30, 2).unwrap();
    save("b", 40, 1).unwrap();
    assert_eq!(list(d.path()).unwrap()["a-1"], [30, 10]);
    assert_eq!(load(d.path(), "a-1", 10, key).unwrap(), p(1));
    for n in 0..70 {
        save("b", 100 + n, n).unwrap();
    }
    assert_eq!((list(d.path()).unwrap()["b"].len(), list(d.path()).unwrap()["b"][0]), (KEPT, 169));
    for bad in ["", "../b", "a/b", "."] {
        assert!(save(bad, 1, 1).is_err() && load(d.path(), bad, 1, key).is_err() && forget(d.path(), bad).is_err());
    }
    forget(d.path(), "b").unwrap();
    forget(d.path(), "b").unwrap();
    std::fs::write(d.path().join("ritratti/.DS_Store"), "").unwrap();
    assert_eq!(list(d.path()).unwrap().len(), 1);
    // Una cartella che non si apre non vuol dire "nessun ritratto".
    std::fs::remove_dir_all(d.path().join("ritratti")).unwrap();
    std::fs::write(d.path().join("ritratti"), "").unwrap();
    assert!(list(d.path()).is_err() && save("a-1", 50, 1).is_err());
}

#[test]
fn ritratti_cifrati_e_privati() {
    let d = tempfile::tempdir().unwrap();
    let picture = serde_json::json!({ "address": "anna@web1", "parts": { "ports": { "0.0.0.0:6379": "redis" } } });
    save(d.path(), "a-1", 10, &picture, key).unwrap();
    let home = d.path().join("ritratti/a-1");
    let raw = std::fs::read(home.join("10")).unwrap();
    for word in ["anna", "web1", "redis", "6379", "parts"] {
        assert!(!String::from_utf8_lossy(&raw).contains(word), "{word}");
    }
    let mode = |p: &Path| p.metadata().unwrap().permissions().mode() & 0o777;
    assert_eq!((mode(&home.join("10")), mode(&home), mode(home.parent().unwrap())), (0o600, 0o700, 0o700));
    // Con un'altra chiave, o in un altro posto, non si apre.
    assert!(load(d.path(), "a-1", 10, || Ok([8; 32])).unwrap_err().contains("chiave"));
    std::fs::rename(home.join("10"), home.join("11")).unwrap();
    assert!(load(d.path(), "a-1", 11, key).is_err());
    // Senza chiave non si conserva nulla, nemmeno in chiaro.
    assert!(save(d.path(), "b", 20, &picture, || Err("chiuso".into())).is_err() && !d.path().join("ritratti/b").exists());
}

#[test]
fn i_ritratti_in_chiaro_si_cifrano() {
    let d = tempfile::tempdir().unwrap();
    // Se non ce ne sono la chiave non si chiede.
    seal_old(d.path(), || panic!("chiave non necessaria")).unwrap();
    let home = d.path().join("ritratti/a-1");
    std::fs::create_dir_all(&home).unwrap();
    let picture = serde_json::json!({ "address": "anna@web1" });
    let old = || {
        std::fs::write(home.join("10.json"), picture.to_string()).unwrap();
        std::fs::write(home.join("20.json"), "{\"address\": \"anna@we").unwrap();
    };
    old();
    // Con il portachiavi chiuso si riprova un'altra volta: non si perde nulla.
    assert!(seal_old(d.path(), || Err("chiuso".into())).is_err() && home.join("10.json").exists());
    seal_old(d.path(), key).unwrap();
    assert_eq!((list(d.path()).unwrap()["a-1"].clone(), load(d.path(), "a-1", 10, key).unwrap()), (vec![10], picture.clone()));
    old();
    save(d.path(), "a-1", 30, &serde_json::json!({}), key).unwrap();
    assert_eq!(list(d.path()).unwrap()["a-1"], [30, 10]);
    for f in std::fs::read_dir(&home).unwrap().map(|f| f.unwrap().path()) {
        assert!(f.extension().is_none() && !String::from_utf8_lossy(&std::fs::read(&f).unwrap()).contains("anna"), "{f:?}");
    }
}
