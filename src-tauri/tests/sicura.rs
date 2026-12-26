//! Modifica sicura e guide ripetute, con un vero `sshd` su loopback. Tutto ciò che cambierebbe
//! il computer (systemd, firewall, rete, sudo, la prova di sshd) è finto e lavora in una cartella.
#![cfg(unix)]

mod vero;

use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use shellhen_lib::replay::{self, Slot, RESTARTED};
use shellhen_lib::safe::{self, Change, End};
use shellhen_lib::ssh::{connect, Answer, Ask, Conn, Env, Hop, Res};
use shellhen_lib::store::Session;
use shellhen_lib::{admin, fleet::{OpenFn, Outcome}};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::time::sleep;

const SYSTEMD_RUN: &str = r#"d=${0%/*}; t=0
while :; do case $1 in --unit=*) u=${1#*=};; --on-active=*) t=${1#*=};; --*) ;; *) break;; esac; shift; done
[ ! -e "$d/rotto" ] || { echo "Failed to start transient unit" >&2; exit 1; }
if [ "$t" != 0 ]; then : >"$d/unita/$u.timer"; fi
( trap '' HUP
if [ "$t" != 0 ]; then sleep "$t"; [ -e "$d/unita/$u.timer" ] || exit; rm -f "$d/unita/$u.timer"; fi
"$@" ) </dev/null >/dev/null 2>&1 &"#;
const SYSTEMCTL: &str = r#"d=${0%/*}; v=$1; shift; q=
[ "$1" != --quiet ] || { q=1; shift; }
u=$1; case $u in *.*) ;; *) u=$u.service;; esac
echo "$v $u" >>"$d/fatto"
case $v in
is-active) if [ -e "$d/unita/$u" ]; then r=active; c=0; else r=inactive; c=3; fi; [ -n "$q" ] || echo $r; exit $c;;
is-enabled) if [ -e "$d/unita/$u.on" ]; then echo enabled; else echo disabled; fi;;
start) : >"$d/unita/$u";; stop) rm -f "$d/unita/$u"; case $u in *.timer) [ ! -e "$d/lento" ] || sleep 9;; esac;;
enable) : >"$d/unita/$u.on";; disable) rm -f "$d/unita/$u.on";;
esac"#;
/// Una regola per riga; il server di prova si chiude davvero se ce n'è una con DROP.
const IPTABLES: &str = r#"d=${0%/*}; [ "$1" != -A ] || { shift; echo "-A $*" >>"$d/regole"; }"#;
const IPTABLES_SAVE: &str = r#"d=${0%/*}; [ -s "$d/regole" ] || exit 0; echo '# Generated'; echo '*filter'; echo ":INPUT ACCEPT [$$:1]"; echo ':DOCKER - [0:0]'; cat "$d/regole"; echo COMMIT"#;
const IPTABLES_RESTORE: &str = r#"d=${0%/*}; echo restore >>"$d/fatto"; grep '^-A' >"$d/regole.x"; mv "$d/regole.x" "$d/regole""#;
/// Ogni tabella è un file.
const NFT: &str = r#"d=${0%/*}
case "$1 $2" in
"list tables") for t in "$d"/nft.d/*; do [ ! -e "$t" ] || echo "table $(cat "$t" | head -n 1 | cut -d' ' -f2,3)"; done;;
"list table") cat "$d/nft.d/$3-$4";;
-f*) echo "nft -f" >>"$d/fatto"; while read -r a b c e; do case $a in delete) rm -f "$d/nft.d/$c-$e";; table) o=$d/nft.d/$b-$c; echo "table $b $c {" >"$o";; *) echo "$a${b:+ $b}${c:+ $c}${e:+ $e}" >>"$o";; esac; done <"$2";;
esac"#;
const IP: &str = r#"d=${0%/*}; v=4; case $1 in -4) shift;; -6) v=6; shift;; esac
echo "ip $*" >>"$d/fatto"; [ "$1" != -o ] || shift
case "$1 $2" in
"link show") cat "$d/ip.link"; exit;;
"addr show") i=1; while read -r a _ n; do echo "$i: $n    inet $a brd 10.0.0.255 scope global $n\\       valid_lft forever"; done <"$d/ip.addr$v"; exit;;
"route show") echo "10.0.0.0/24 dev eth0 proto kernel scope link"; cat "$d/ip.route$v"; exit;;
esac
f=$d/ip.$1$v; w=$2; shift 2
case $w in replace) grep -Fxq "$*" "$f" || echo "$*" >>"$f";; del) grep -Fxv "$*" "$f" >"$f.x"; mv "$f.x" "$f";; esac"#;
const SSHD: &str = r#"d=${0%/*}; case $0 in /*) ;; *) exit 9;; esac
f=$d/radice/etc/ssh/sshd_config; [ "$2" != -f ] || f=$3
! grep -q SBAGLIATO "$f" "$d"/radice/etc/ssh/sshd_config.d/*.conf || { echo "$f: Bad configuration option: SBAGLIATO" >&2; exit 255; }"#;
/// Chiede la password al terminale, come quello vero, e solo se nella cartella c'è "giusta".
const SUDO: &str = r#"d=${0%/*}; q=
while :; do case $1 in -n) q=1;; -S) i=1;; *) break;; esac; shift; done
[ ! -e "$d/vietato" ] || { echo 'Sorry, user prova is not allowed to execute that.' >&2; exit 1; }
if [ -e "$d/giusta" ] && [ ! -e "$d/dentro" ]; then
[ -z "$q" ] || { echo 'sudo: a password is required' >&2; exit 1; }
n=0
while :; do
if [ -n "$i" ]; then printf '[sudo] password for prova: ' >&2; IFS= read -r p
else
# Come quello vero, `%%` diventa `%`.
printf "${SUDO_PROMPT:-[sudo] password for prova: }" >/dev/tty; IFS= read -r p </dev/tty; echo >/dev/tty; fi
[ "$p" != "$(cat "$d/giusta")" ] || break
n=$((n+1)); [ $n -lt 3 ] || { echo 'sudo: 3 incorrect password attempts' >&2; exit 1; }
echo 'Sorry, try again.' >&2
done
[ ! -e "$d/ricorda" ] || : >"$d/dentro"
fi
exec "$@""#;

struct Server {
    _server: vero::Kept,
    dir: tempfile::TempDir,
    /// Porta davanti a sshd, che ascolta il firewall finto.
    port: u16,
    asked: Arc<AtomicUsize>,
    answers: Arc<Mutex<Vec<&'static str>>>,
    /// La persona sceglie di ricordare la password.
    remember: Arc<AtomicBool>,
}

impl Server {
    /// `None` se qui un programma finto non verrebbe prima di quello vero.
    async fn start() -> Option<Server> {
        let dir = tempfile::tempdir().unwrap();
        let d = std::fs::canonicalize(dir.path()).unwrap();
        for k in ["host", "user"] {
            assert!(Command::new("ssh-keygen").args(["-q", "-t", "ed25519", "-N", "", "-f"]).arg(d.join(k)).status().unwrap().success());
        }
        for t in ["cat", "chmod", "cksum", "cp", "cut", "echo", "env", "find", "grep", "head", "id", "ln", "ls", "mkdir", "mv", "pwd", "readlink", "rmdir", "sed", "sh", "sha256sum", "shasum", "sleep", "sort", "stat", "stty", "uname", "wc"] {
            if let Some(p) = ["/usr/bin", "/bin", "/usr/sbin", "/sbin"].iter().map(|x| Path::new(x).join(t)).find(|p| p.exists()) {
                symlink(p, d.join(t)).unwrap();
            }
        }
        for p in ["unita", "nft.d", "casa", "radice/run/systemd/system", "radice/etc/ssh/sshd_config.d", "radice/etc/sudoers.d", "radice/etc/ufw", "radice/etc/netplan"] {
            std::fs::create_dir_all(d.join(p)).unwrap();
        }
        std::fs::write(d.join("config"), format!(
            "ListenAddress 127.0.0.1\nHostKey {0}/host\nAuthorizedKeysFile {0}/user.pub\nPidFile none\nStrictModes no\nUsePAM no\n\
             PasswordAuthentication no\nKbdInteractiveAuthentication no\nSetEnv PATH={0} HOME={0}/casa\n\
             ForceCommand /bin/sh -c 'cd \"$HOME\" && exec \"$SHELL\" -c \"$SSH_ORIGINAL_COMMAND\"'\n", d.display())).unwrap();
        let (server, port) = vero::sshd(&d.join("config")).await;
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let front = l.local_addr().unwrap().port();
        let rules = d.join("regole");
        tokio::spawn(async move {
            while let Ok((mut a, _)) = l.accept().await {
                // Come un firewall vero: chi è già dentro resta, chi arriva no.
                if std::fs::read_to_string(&rules).unwrap_or_default().contains("DROP") { continue }
                tokio::spawn(async move {
                    let mut b = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
                    let _ = tokio::io::copy_bidirectional(&mut a, &mut b).await;
                });
            }
        });
        let s = Server { _server: server, dir, port: front, asked: Default::default(), answers: Default::default(), remember: Default::default() };
        std::fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/finto/rm.sh"), s.path("rm")).unwrap();
        std::fs::set_permissions(s.path("rm"), std::fs::Permissions::from_mode(0o755)).unwrap();
        for (n, body) in [("systemd-run", SYSTEMD_RUN), ("systemctl", SYSTEMCTL), ("sshd", SSHD), ("sudo", SUDO)] {
            s.fake(n, body);
        }
        s.write("radice/etc/os-release", "ID=ubuntu\nID_LIKE=debian\nPRETTY_NAME=\"Ubuntu 24.04\"\n");
        s.write("radice/etc/ssh/sshd_config", "Port 22\n");
        s.write("unita/ssh.service", "");
        let c = s.conn().await.unwrap();
        let found = c.exec("sh -c 'PATH=\"$PATH:/usr/sbin:/sbin:/usr/local/sbin:/usr/local/bin:/opt/homebrew/bin:/opt/podman/bin\"; id -u; for t in rm sudo sshd systemctl systemd-run; do command -v $t; done; command -v bash; echo $HOME; pwd -P'").await.unwrap();
        let want: Vec<_> = ["rm", "sudo", "sshd", "systemctl", "systemd-run", "casa", "casa"].iter().map(|t| s.path(t).display().to_string()).collect();
        let safe = found.lines().skip(1).eq(want.iter().map(String::as_str)) && !found.starts_with("0\n");
        if !safe {
            eprintln!("saltata, i programmi finti non verrebbero prima di quelli veri: {found}");
        }
        safe.then_some(s)
    }

    fn path(&self, n: &str) -> PathBuf {
        std::fs::canonicalize(self.dir.path()).unwrap().join(n)
    }
    fn write(&self, n: &str, text: &str) {
        std::fs::write(self.path(n), text).unwrap();
    }
    fn read(&self, n: &str) -> String {
        std::fs::read_to_string(self.path(n)).unwrap_or_default()
    }
    fn fake(&self, n: &str, body: &str) {
        self.write(n, &format!("#!/bin/sh\n{body}\n"));
        std::fs::set_permissions(self.path(n), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    fn root(&self) -> String {
        self.path("radice").display().to_string()
    }
    /// Il firewall di prova.
    fn firewall(&self) {
        // Anche quelli che qui non servono: su Linux si troverebbero i veri, e senza amministratore non rispondono.
        for n in ["ip6tables", "ip6tables-save", "ip6tables-restore"] {
            self.fake(n, "exit 0");
        }
        for (n, body) in [("iptables", IPTABLES), ("iptables-save", IPTABLES_SAVE), ("iptables-restore", IPTABLES_RESTORE), ("nft", NFT)] {
            self.fake(n, body);
        }
    }

    async fn conn(&self) -> Res<Arc<Conn>> {
        let (asked, answers, remember) = (self.asked.clone(), self.answers.clone(), self.remember.clone());
        let ask = Arc::new(move |a: Ask| {
            let reply = if a.kind == "hostkey" { Some(Answer::default()) } else {
                asked.fetch_add(1, Ordering::SeqCst);
                answers.lock().unwrap().pop().map(|v| Answer { values: vec![v.into()], remember: remember.load(Ordering::SeqCst) })
            };
            Box::pin(async move { reply }) as _
        });
        let env = Env { ask, known_hosts: self.path("known"), use_agent: false, notice: Arc::new(|_| {}), mode: Default::default() };
        let session = Session { id: "t".into(), host: "127.0.0.1".into(), port: self.port, user: std::env::var("USER").unwrap(), auth: "key".into(), key_path: self.path("user").display().to_string(), ..Default::default() };
        connect(vec![Hop { session, secret: None }], env).await
    }

    async fn run(&self, c: &Conn, change: Change, seconds: u64) -> Res<End> {
        safe::run(c, || self.conn(), change, seconds, &self.root(), |_| {}).await
    }

    async fn file(&self, what: &str, path: &str, text: &str) -> Change {
        let base = shellhen_lib::put::mark(self.read(&format!("radice{path}")).as_bytes());
        Change::File { what: what.into(), path: path.into(), text: text.into(), encoding: "utf-8".into(), base }
    }

    /// Il segno lasciato da un ritorno che nessuna app ha potuto leggere.
    fn trace(&self, what: &str) {
        let all: Vec<_> = std::fs::read_dir(self.path("radice/run")).unwrap().map(|e| e.unwrap().path()).filter(|p| p.display().to_string().contains(&format!("-{what}."))).collect();
        assert_eq!(all.len(), 1, "{all:?}");
        std::fs::remove_file(&all[0]).unwrap();
    }

    /// Niente resta sul server: né la cartella, né il ritorno programmato.
    fn tidy(&self) {
        let left: Vec<_> = std::fs::read_dir(self.path("radice/run")).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, ["systemd"]);
        for d in ["radice/etc", "radice/etc/ssh", "radice/etc/ssh/sshd_config.d"] {
            let odd: Vec<_> = std::fs::read_dir(self.path(d)).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).filter(|n| n.contains("shellhen")).collect();
            assert!(odd.is_empty(), "{odd:?}");
        }
        assert!(!self.path("unita/shellhen-ritorno.timer").exists());
    }
}

/// Aspetta, ma non per sempre: se la modifica non parte la prova deve fallire, non fermarsi.
async fn until(ready: impl Fn() -> bool) {
    let from = Instant::now();
    while !ready() {
        assert!(from.elapsed() < Duration::from_secs(60), "non è mai cominciata");
        sleep(Duration::from_millis(20)).await;
    }
}

fn commands(what: &str, text: &str) -> Change {
    Change::Commands { what: what.into(), text: text.into() }
}

#[tokio::test(flavor = "multi_thread")]
async fn un_file_di_ssh() {
    let Some(s) = Server::start().await else { return };
    let c = s.conn().await.unwrap();
    safe::check(&c, &s.root()).await.unwrap();
    s.write("radice/etc/ssh/sshd_config.d/a.conf", "X no\n");
    assert_eq!(safe::files(&c, "ssh", &s.root()).await.unwrap(), ["/etc/ssh/sshd_config", "/etc/ssh/sshd_config.d/a.conf"]);
    // Con la password: una volta sola, anche se conferma un'altra connessione.
    s.write("giusta", "pw'd");
    s.answers.lock().unwrap().push("pw'd");
    let new = "Port 22\nPermitRootLogin no # l'ora $HOME\n";
    let r = s.run(&c, s.file("ssh", "/etc/ssh/sshd_config", new).await, 20).await.unwrap();
    assert_eq!((r.state, r.why.as_str()), ("kept", ""));
    assert_eq!((s.read("radice/etc/ssh/sshd_config").as_str(), s.asked.load(Ordering::SeqCst)), (new, 1));
    assert!(s.read("fatto").contains("reload-or-restart ssh.service"));
    s.tidy();
    std::fs::remove_file(s.path("giusta")).unwrap();
    let c = s.conn().await.unwrap();

    // La prova trova l'errore prima di toccare qualcosa.
    let e = s.run(&c, s.file("ssh", "/etc/ssh/sshd_config", "SBAGLIATO\n").await, 20).await.unwrap_err();
    assert!(e.contains("Bad configuration option"), "{e}");
    assert_eq!(s.read("radice/etc/ssh/sshd_config"), new);
    s.tidy();
    // Un pezzo si prova solo al suo posto: si scrive, si prova, torna subito com'era.
    let r = s.run(&c, s.file("ssh", "/etc/ssh/sshd_config.d/a.conf", "SBAGLIATO\n").await, 20).await.unwrap();
    assert!(r.state == "back" && r.out.contains("SBAGLIATO"), "{r:?}");
    assert_eq!(s.read("radice/etc/ssh/sshd_config.d/a.conf"), "X no\n");
    s.tidy();
    // Qualcun altro lo ha cambiato intanto.
    let old = s.file("ssh", "/etc/ssh/sshd_config", "Port 23\n").await;
    s.write("radice/etc/ssh/sshd_config", "Port 24\n");
    assert!(s.run(&c, old, 20).await.unwrap_err().contains("qualcun altro"));
    assert_eq!(s.read("radice/etc/ssh/sshd_config"), "Port 24\n");
    s.tidy();
}

/// Chi possiede la cartella di nginx sostituisce il file mentre si prova la modifica: il ritorno,
/// che lavora da amministratore, non scrive altrove.
#[tokio::test(flavor = "multi_thread")]
async fn il_ritorno_non_segue_i_link() {
    let Some(s) = Server::start().await else { return };
    let c = s.conn().await.unwrap();
    std::fs::create_dir_all(s.path("radice/etc/nginx/conf.d")).unwrap();
    let f = s.path("radice/etc/nginx/conf.d/a.conf");
    let (there, new) = (s.path("di-root"), s.path("nuovo-di-root"));
    for (to, swap) in [(Some(&there), "ln -s"), (Some(&new), "ln -s"), (None, "")] {
        let _ = std::fs::remove_file(&f);
        s.write("radice/etc/nginx/conf.d/a.conf", "scelto da chi attacca\n");
        s.write("di-root", "di root");
        let swap = to.map(|t| format!("{swap} '{}' '{}'", t.display(), f.display())).unwrap_or_default();
        s.fake("nginx", &format!("rm -f '{}'\n{swap}\nexit 1", f.display()));
        let r = s.run(&c, s.file("nginx", "/etc/nginx/conf.d/a.conf", "nuovo\n").await, 10).await.unwrap();
        assert!(s.read("di-root") == "di root" && !new.exists(), "{r:?}");
        // Se il file è solo sparito, torna; altrimenti si dice dov'è la copia.
        assert_eq!(r.state, if to.is_some() { "broken" } else { "back" }, "{r:?}");
        if to.is_none() {
            assert_eq!(s.read("radice/etc/nginx/conf.d/a.conf"), "scelto da chi attacca\n");
        }
        let left: Vec<_> = std::fs::read_dir(f.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name()).collect();
        assert_eq!(left, ["a.conf"], "niente avanzi");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn una_regola_che_chiude_fuori_sparisce_da_sola() {
    let Some(s) = Server::start().await else { return };
    s.firewall();
    s.write("regole", "-A INPUT -j prima\n");
    s.write("nft.d/inet-mia", "table inet mia {\nchain a {\n}\n}\n");
    s.write("radice/etc/ufw/user.rules", "vecchie\n");
    let c = s.conn().await.unwrap();
    let r = s.run(&c, commands("firewall", "echo fatto; iptables -A OUTPUT -j ACCEPT"), 20).await.unwrap();
    assert_eq!((r.state, r.out.as_str()), ("kept", "fatto"), "{r:?}");
    assert!(s.read("regole").contains("OUTPUT"));
    s.tidy();

    let rules = s.read("regole");
    let root = s.root();
    let harm = format!("iptables -A INPUT -p tcp --dport 22 -j DROP\necho nuove >{root}/etc/ufw/user.rules\nmkdir {root}/etc/iptables\nsystemctl enable nftables\nsystemctl start nftables\nprintf 'table inet altra {{\\n}}\\n' >{0}/nft.d/inet-altra\nrm -f {0}/nft.d/inet-mia", s.path("").display().to_string().trim_end_matches('/'));
    let began = Instant::now();
    let r = s.run(&c, commands("firewall", &harm), 8).await.unwrap();
    assert!(r.state == "back" && r.why.contains("Non riesco più a entrare"), "{r:?}");
    assert!(began.elapsed() < Duration::from_secs(20));
    let same = || {
        assert_eq!((s.read("regole"), s.read("radice/etc/ufw/user.rules")), (rules.clone(), "vecchie\n".into()));
        assert!(!s.path("radice/etc/iptables").exists() && !s.path("unita/nftables.service").exists() && !s.path("unita/nftables.service.on").exists());
        assert!(!s.path("nft.d/inet-altra").exists());
        assert_eq!(s.read("nft.d/inet-mia"), "table inet mia {\nchain a {\n}\n}\n");
        s.tidy();
    };
    same();
    s.conn().await.unwrap();

    // L'app si chiude a metà e la linea cade: ci pensa il server da solo, allo scadere.
    let job = s.run(&c, commands("firewall", &harm), 6);
    let gone = async {
        until(|| s.read("regole").contains("DROP")).await;
        c.cut();
    };
    tokio::select! { r = job => panic!("{r:?}"), _ = gone => {} }
    assert!(s.conn().await.is_err());
    sleep(Duration::from_secs(9)).await;
    s.trace("tornato");
    same();
    s.conn().await.unwrap();

    // Prima non c'era nessuna regola: la tabella nuova si svuota.
    std::fs::remove_file(s.path("regole")).unwrap();
    let c = s.conn().await.unwrap();
    let r = s.run(&c, commands("firewall", "iptables -A INPUT -j DROP"), 6).await.unwrap();
    assert_eq!((r.state, s.read("regole").as_str()), ("back", ""), "{r:?}");
    s.tidy();
    // Al primo errore ci si ferma, e torna tutto com'era.
    let r = s.run(&c, commands("firewall", "iptables -A X\nfalso-comando\niptables -A Y"), 20).await.unwrap();
    assert!(r.state == "back" && r.out.contains("falso-comando") && s.read("regole").is_empty(), "{r:?}");
    s.tidy();
}

#[tokio::test(flavor = "multi_thread")]
async fn la_rete_torna_com_era() {
    let Some(s) = Server::start().await else { return };
    s.fake("ip", IP);
    s.fake("netplan", "echo \"netplan $*\" >>\"${0%/*}/fatto\"");
    let was = [("ip.link", "1: lo: <UP>\n2: eth0@if3: <UP>\n"), ("ip.addr4", "10.0.0.5/24 dev eth0\n"), ("ip.addr6", ""), ("ip.route4", "default via 10.0.0.1 dev eth0\n10.9.0.0/16 via 10.0.0.2 dev eth0\n"), ("ip.route6", ""), ("radice/etc/netplan/a.yaml", "a: 1\n")];
    was.iter().for_each(|(n, t)| s.write(n, t));
    let c = s.conn().await.unwrap();
    // Nulla è cambiato: il ritorno non tocca la rete.
    let r = s.run(&c, commands("network", "false"), 20).await.unwrap();
    assert!(r.state == "back" && !s.read("fatto").contains("netplan") && !s.read("fatto").contains("replace"), "{r:?} {}", s.read("fatto"));
    s.tidy();
    let harm = format!("echo b >{}/etc/netplan/a.yaml\nip route del default via 10.0.0.1 dev eth0\nip route replace default via 10.0.0.99 dev eth0\nip addr del 10.0.0.5/24 dev eth0\nfalse", s.root());
    let r = s.run(&c, commands("network", &harm), 20).await.unwrap();
    assert_eq!(r.state, "back", "{r:?}");
    let sorted = |t: &str| { let mut v: Vec<_> = t.lines().map(String::from).collect(); v.sort(); v };
    for (n, t) in was {
        assert_eq!(sorted(&s.read(n)), sorted(t), "{n}");
    }
    assert!(s.read("fatto").contains("netplan apply") && s.read("fatto").contains("ip link set dev eth0 up"));
    s.tidy();
}

#[tokio::test(flavor = "multi_thread")]
async fn dove_non_si_puo_proteggere_non_si_tocca_nulla() {
    let Some(s) = Server::start().await else { return };
    s.firewall();
    let c = s.conn().await.unwrap();
    let go = || s.run(&c, commands("firewall", "iptables -A INPUT -j DROP"), 10);
    s.write("rotto", "");
    assert!(go().await.unwrap_err().contains("Non riesco a programmare il ritorno"));
    s.tidy();
    std::fs::remove_file(s.path("rotto")).unwrap();
    // Regole di firewalld che il ritorno perderebbe.
    s.write("unita/firewalld.service", "");
    s.fake("firewall-cmd", "echo 'public (active)'; echo '  interfaces: eth0'; [ \"$1\" = --permanent ] || echo '  ports: 22/tcp'");
    assert!(go().await.unwrap_err().contains("runtime-to-permanent"));
    s.tidy();
    std::fs::remove_file(s.path("unita/firewalld.service")).unwrap();
    std::fs::create_dir(s.path("radice/run/shellhen-ritorno")).unwrap();
    assert!(go().await.unwrap_err().contains("in corso") && safe::check(&c, &s.root()).await.unwrap_err().contains("in corso"));
    std::fs::remove_dir(s.path("radice/run/shellhen-ritorno")).unwrap();
    std::fs::remove_dir(s.path("radice/run/systemd/system")).unwrap();
    assert!(go().await.unwrap_err().contains("manca systemd") && safe::check(&c, &s.root()).await.is_err());
    std::fs::create_dir(s.path("radice/run/systemd/system")).unwrap();
    s.write("radice/etc/os-release", "ID=alpine\nPRETTY_NAME=\"Alpine Linux v3.21\"\n");
    assert!(go().await.unwrap_err().contains("Alpine Linux v3.21"));
    s.write("radice/etc/os-release", "ID=\"rocky\"\nID_LIKE=\"rhel centos fedora\"\n");
    safe::check(&c, &s.root()).await.unwrap();
    assert!(s.read("regole").is_empty());
    s.tidy();
}

/// Entrare non basta: chi non è più amministratore non può confermare, e tutto torna com'era.
#[tokio::test(flavor = "multi_thread")]
async fn sudo_rotto_non_si_conferma() {
    let Some(s) = Server::start().await else { return };
    s.fake("visudo", &format!("[ \"$2\" = -f ] || : >{}", s.path("vietato").display()));
    s.write("radice/etc/sudoers", "tutti\n");
    let c = s.conn().await.unwrap();
    let r = s.run(&c, s.file("sudo", "/etc/sudoers", "nessuno\n").await, 6).await.unwrap();
    assert!(r.state == "back" && r.why.contains("non può"), "{r:?}");
    assert_eq!(s.read("radice/etc/sudoers"), "tutti\n");
    s.trace("tornato");
    s.tidy();
    // Il ripristino che non riesce lascia la copia, e lo dice.
    std::fs::remove_file(s.path("vietato")).unwrap();
    s.fake("visudo", "[ \"$2\" = -f ] || { chmod 400 \"$F\"; exit 1; }".replace("$F", &s.path("radice/etc/sudoers").display().to_string()).as_str());
    let r = s.run(&c, s.file("sudo", "/etc/sudoers", "nessuno\n").await, 6).await.unwrap();
    assert_eq!(r.state, "broken", "{r:?}");
    let copy = r.why.rsplit(' ').next().unwrap();
    assert_eq!(std::fs::read_to_string(format!("{copy}/vecchio")).unwrap(), "tutti\n");
}

/// La connessione di prova vale solo se comincia a modifica finita, anche se i comandi sono
/// lenti o la linea cade intanto: chi entra prima non dimostra nulla.
#[tokio::test(flavor = "multi_thread")]
async fn la_prova_comincia_dopo_la_modifica() {
    for cut in [false, true] {
        let Some(s) = Server::start().await else { return };
        s.firewall();
        let c = s.conn().await.unwrap();
        let began = s.path("cominciata");
        let job = s.run(&c, commands("firewall", &format!(": >'{}'; sleep 6; iptables -A INPUT -j DROP", began.display())), 14);
        let (r, _) = tokio::join!(job, async {
            until(|| began.exists()).await;
            if cut { c.cut() }
        });
        assert_eq!((r.unwrap().state, s.read("regole").as_str()), ("back", ""), "{cut}");
        s.conn().await.unwrap();
        s.tidy();
        // Una modifica lenta che va bene resta, anche se la linea è caduta.
        let Some(s) = Server::start().await else { return };
        s.firewall();
        let (c, began) = (s.conn().await.unwrap(), s.path("cominciata"));
        let job = s.run(&c, commands("firewall", &format!(": >'{}'; sleep 6; iptables -A INPUT -j ACCEPT; echo fatto", began.display())), 20);
        let (r, _) = tokio::join!(job, async {
            until(|| began.exists()).await;
            if cut { c.cut() }
        });
        assert_eq!(r.unwrap(), End { state: "kept", why: String::new(), out: "fatto".into() }, "{cut}");
        s.tidy();
    }
}

/// "Confermato" e "tornato" si leggono da un segno sul server, non dal fatto che la cartella manca.
#[tokio::test(flavor = "multi_thread")]
async fn la_fine_si_legge_da_un_segno() {
    let Some(s) = Server::start().await else { return };
    s.firewall();
    s.write("lento", "");
    let c = s.conn().await.unwrap();
    let r = s.run(&c, commands("firewall", "iptables -A OUTPUT -j ACCEPT"), 8).await.unwrap();
    assert_eq!((r.state, s.read("regole").as_str()), ("kept", "-A OUTPUT -j ACCEPT\n"), "{r:?}");
    // Il server finisce comunque di mettere in ordine.
    for _ in 0..100 {
        if !s.path("radice/run/shellhen-ritorno").exists() { break }
        sleep(Duration::from_millis(100)).await;
    }
    s.tidy();
    std::fs::remove_file(s.path("lento")).unwrap();
    // Senza nessun segno, come dopo un riavvio, non si inventa.
    let r = s.run(&c, commands("firewall", &format!("rm -rf {}/run/shellhen-ritorno", s.root())), 8).await.unwrap();
    assert!(r.state == "unknown" && r.why.contains("traccia"), "{r:?}");
}

/// Un file che è un link verso altro non tornerebbe: ci si ferma prima. Gli altri link tornano com'erano.
#[tokio::test(flavor = "multi_thread")]
async fn i_link_tra_i_file_del_firewall() {
    let Some(s) = Server::start().await else { return };
    s.firewall();
    let c = s.conn().await.unwrap();
    std::fs::create_dir(s.path("radice/opt")).unwrap();
    let conf = s.path("radice/etc/nftables.conf");
    let harm = format!("echo dopo >{}; false", conf.display());
    for to in [PathBuf::from("../opt/nft.conf"), s.path("radice/opt/nft.conf")] {
        s.write("radice/opt/nft.conf", "prima\n");
        symlink(&to, &conf).unwrap();
        let e = s.run(&c, commands("firewall", &harm), 10).await.unwrap_err();
        assert!(e.contains("/etc/nftables.conf è un collegamento"), "{e}");
        assert_eq!((std::fs::read_link(&conf).unwrap(), s.read("radice/opt/nft.conf").as_str()), (to, "prima\n"));
        s.tidy();
        std::fs::remove_file(&conf).unwrap();
    }
    // Anche dentro una cartella.
    symlink(s.path("radice/opt/nft.conf"), s.path("radice/etc/ufw/fuori")).unwrap();
    assert!(s.run(&c, commands("firewall", &harm), 10).await.unwrap_err().contains("/etc/ufw/fuori"));
    std::fs::remove_file(s.path("radice/etc/ufw/fuori")).unwrap();
    s.write("radice/etc/ufw/vere", "prima\n");
    symlink("ufw/vere", &conf).unwrap();
    symlink("/dev/null", s.path("radice/etc/ufw/spento")).unwrap();
    let r = s.run(&c, commands("firewall", &format!("{}; true; rm -f {1}; echo x >{1}; false", harm.replace("; false", ""), s.path("radice/etc/ufw/spento").display())), 10).await.unwrap();
    assert_eq!((r.state, s.read("radice/etc/ufw/vere").as_str()), ("back", "prima\n"), "{r:?}");
    assert_eq!((std::fs::read_link(&conf).unwrap(), std::fs::read_link(s.path("radice/etc/ufw/spento")).unwrap()), ("ufw/vere".into(), "/dev/null".into()));
    s.tidy();
}

/// Un servizio spento resta spento, e senza un servizio SSH riconosciuto non si comincia.
#[tokio::test(flavor = "multi_thread")]
async fn un_servizio_spento_resta_spento() {
    let Some(s) = Server::start().await else { return };
    std::fs::create_dir_all(s.path("radice/etc/nginx/conf.d")).unwrap();
    s.write("radice/etc/nginx/conf.d/a.conf", "uno\n");
    let c = s.conn().await.unwrap();
    for (test, state) in [("exit 0", "kept"), ("exit 1", "back")] {
        s.fake("nginx", test);
        let r = s.run(&c, s.file("nginx", "/etc/nginx/conf.d/a.conf", "due\n").await, 15).await.unwrap();
        assert!(r.state == state && !s.read("fatto").contains("start nginx"), "{r:?} {}", s.read("fatto"));
        s.tidy();
    }
    s.fake("nginx", "exit 0");
    s.write("unita/nginx.service", "");
    let r = s.run(&c, s.file("nginx", "/etc/nginx/conf.d/a.conf", "tre\n").await, 15).await.unwrap();
    assert!(r.state == "kept" && s.read("fatto").contains("reload-or-restart nginx.service"), "{r:?}");
    s.tidy();
    std::fs::remove_file(s.path("unita/ssh.service")).unwrap();
    let e = s.run(&c, s.file("ssh", "/etc/ssh/sshd_config", "Port 23\n").await, 15).await.unwrap_err();
    assert!(e.contains("servizio SSH") && !s.read("fatto").contains("restart ssh"), "{e}");
    assert_eq!(s.read("radice/etc/ssh/sshd_config"), "Port 22\n");
    s.tidy();
}

// ---- guide ripetute ----

struct Play {
    open: OpenFn,
    slot: Slot,
    tx: watch::Sender<bool>,
    asking: Mutex<Vec<bool>>,
}

impl Play {
    fn new(c: &Arc<Conn>) -> Self {
        let c = c.clone();
        let open: OpenFn = Box::new(move |_| { let c = c.clone(); Box::pin(async move { Ok(c) }) });
        Play { open, slot: Slot::default(), tx: watch::channel(false).0, asking: Default::default() }
    }
    async fn step(&mut self, command: &str, seconds: u64) -> (Res<Outcome>, String) {
        let out = Mutex::new(vec![]);
        let mut stop = self.tx.subscribe();
        let r = replay::step(&mut self.slot, &self.open, command, seconds, &mut stop, || {}, |y| self.asking.lock().unwrap().push(y), |d| out.lock().unwrap().extend_from_slice(d)).await;
        (r, String::from_utf8(out.into_inner().unwrap()).unwrap().trim().replace("\r\n", "\n"))
    }
    async fn ok(&mut self, command: &str) -> String {
        let (r, out) = self.step(command, 20).await;
        assert_eq!(r.unwrap().code, Some(0), "{out}");
        out
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn i_passi_restano_nella_stessa_shell() {
    let Some(s) = Server::start().await else { return };
    let c = s.conn().await.unwrap();
    let mut p = Play::new(&c);
    p.ok("mkdir -p 'una cartella' && cd 'una cartella'; export X='a b'").await;
    assert_eq!(p.ok("echo \"${PWD##*/} $X\"").await, "una cartella a b");
    // Il testo arriva intero, qualunque cosa contenga; nessuna eco e nessun comando mangiato dall'input.
    assert_eq!(p.ok("cat <<'FINE'\n.\n\\0101 %s $X\nperché €\nFINE").await, ".\n\\0101 %s $X\nperché €");
    assert_eq!(p.ok("cat; read -r x; echo \"[$x]\"").await, "[]");
    let long = "x".repeat(20_000);
    assert_eq!(p.ok(&format!("printf %s {long}")).await, long);
    let (r, out) = p.step("echo prima; ls /non/esiste; (exit 7)", 20).await;
    assert!(r.unwrap().code == Some(7) && out.starts_with("prima\n"), "{out}");
    // Chi stampa qualcosa che somiglia al nostro segno non inganna nessuno.
    assert_eq!(p.ok("printf '\\n@passo-0 5\\n@pas'").await, "@passo-0 5\n@pas");

    // Fermato, si ferma il passo intero; quello dopo avvisa che la cartella è persa.
    for (n, end) in ["\n", "; "].iter().enumerate() {
        assert_eq!(p.step(&format!("sleep 30{end}echo x >\"$HOME/fermato{n}\""), 1).await.0.unwrap_err(), "Tempo scaduto dopo 1 secondi");
        assert_eq!(p.step("echo parto", 20).await.0.unwrap_err(), RESTARTED);
    }
    // Anche se un passo prima aveva cambiato la risposta a Ctrl+C.
    p.ok("trap : INT").await;
    assert!(p.step("sleep 30; echo x >\"$HOME/fermato2\"", 1).await.0.is_err() && p.step("echo parto", 20).await.0.is_err());
    s.write("giusta", "pw");
    assert!(p.step("sudo echo a\necho x >\"$HOME/fermato3\"", 20).await.0.unwrap_err().contains("Annullato"));
    assert!(p.step("echo parto", 20).await.0.is_err());
    sleep(Duration::from_millis(500)).await;
    assert!((0..4).all(|n| !s.path(&format!("casa/fermato{n}")).exists()));
    // Una domanda al terminale si nota.
    let (r, _) = p.step("sh -c \"printf 'Continuo? [s/n] '; read -r x </dev/tty\"", 6).await;
    assert!(r.is_err() && p.asking.lock().unwrap()[0]);

    // La shell si chiude: il passo dopo non parte da solo in un'altra cartella.
    assert_eq!(p.step("exit 3", 20).await.0.unwrap_err(), RESTARTED);
    let e = p.step("exit 3", 20).await.0.unwrap_err();
    assert!(e.contains("ha chiuso la shell, con il codice 3"), "{e}");
    let (r, out) = p.step("echo parto", 20).await;
    assert_eq!((r.unwrap_err().as_str(), out.as_str()), (RESTARTED, ""));
    assert_eq!(p.ok("echo parto").await, "parto");
    assert!(p.step("  \n", 5).await.0.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn sudo_in_una_guida() {
    let Some(s) = Server::start().await else { return };
    s.write("giusta", "pw $x");
    s.answers.lock().unwrap().extend(["pw $x", "sbagliata"]);
    let c = s.conn().await.unwrap();
    let mut p = Play::new(&c);
    s.write("ricorda", "");
    let out = p.ok("echo dati | sudo cat; sudo echo ancora").await;
    assert!(out.contains("dati") && out.ends_with("ancora") && !out.contains("@sudo") && !out.contains("pw"), "{out}");
    // Una sbagliata e una giusta; poi non si chiede più.
    assert_eq!(s.asked.load(Ordering::SeqCst), 2);
    // Anche quando sudo la vuole ogni volta.
    for f in ["ricorda", "dentro"] { std::fs::remove_file(s.path(f)).unwrap() }
    p.ok("sudo sh -c :; sudo sh -c :; sudo echo x").await;
    assert_eq!(s.asked.load(Ordering::SeqCst), 2);
    // Un altro server, o un'altra scheda, chiede da capo; annullare ferma il passo.
    let (r, _) = Play::new(&c).step("sudo echo x", 20).await;
    assert!(r.unwrap_err().contains("Annullato"));
    let _ = admin::list(&c, "/").await;
}

/// La password ricordata parte solo per un sudo di questo passo: non per un testo che gli somiglia.
#[tokio::test(flavor = "multi_thread")]
async fn una_domanda_finta_non_riceve_la_password() {
    let Some(s) = Server::start().await else { return };
    s.write("giusta", "Pw1");
    s.remember.store(true, Ordering::SeqCst);
    let c = s.conn().await.unwrap();
    let mut p = Play::new(&c);
    // Chi stampa le variabili non sta chiedendo nulla.
    p.ok("env; export -p; set; sleep 1").await;
    assert_eq!(s.asked.load(Ordering::SeqCst), 0);
    s.answers.lock().unwrap().push("Pw1");
    p.ok("sudo echo x").await;
    p.ok("sudo echo x").await;
    assert_eq!(s.asked.load(Ordering::SeqCst), 1);
    s.write("casa/log", "[sudo] password for x: ");
    // Si chiede alla persona. Se risponde, ciò che nessuno ha letto non diventa un comando.
    s.answers.lock().unwrap().push("Pw1");
    p.ok("cat log; sleep 1").await;
    assert_eq!(s.asked.load(Ordering::SeqCst), 2);
    assert_eq!(p.ok("echo secondo passo").await, "secondo passo");
    assert!(p.step("cat log; sleep 5", 20).await.0.unwrap_err().contains("Annullato"));
}

/// "Esci" vale anche per una guida: né la shell né il comando in corso ridanno la password.
#[tokio::test(flavor = "multi_thread")]
async fn uscire_vale_anche_per_una_guida() {
    let Some(s) = Server::start().await else { return };
    s.write("giusta", "pw");
    s.remember.store(true, Ordering::SeqCst);
    s.answers.lock().unwrap().push("pw");
    let c = s.conn().await.unwrap();
    let mut p = Play::new(&c);
    let began = s.path("partito");
    let command = format!("sudo sh -c ': >\"{}\"; sleep 1'", began.display());
    let (out, _) = tokio::join!(p.step(&command, 20), async {
        until(|| began.exists()).await;
        c.admin.forget();
    });
    assert_eq!(out.0.unwrap().code, Some(0));
    for mut p in [p, Play::new(&c)] {
        let (r, _) = p.step("sudo echo x", 20).await;
        assert!(r.unwrap_err().contains("Annullato"));
    }
    // Senza uscire, chi l'ha ricordata non la scrive di nuovo.
    s.answers.lock().unwrap().push("pw");
    Play::new(&c).ok("sudo echo x").await;
    Play::new(&c).ok("sudo echo x").await;
    assert_eq!(s.asked.load(Ordering::SeqCst), 4);
}
