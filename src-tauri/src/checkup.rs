//! Controllo di un server: i dati con cui la pagina dice che cosa non va e che cosa è cambiato.
//!
//! Si legge soltanto: i comandi sono questi, uguali per tutti, e la pagina li mostra.
//! Le regole stanno in `src/rules.ts`. Ogni comando finisce con uno di questi esiti:
//! 0 = ecco i dati, 3 = qui non c'è, 4 = serve l'amministratore, 5 = solo a mano.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::Serialize;
use serde_json::Value;
use tokio::sync::watch;

use crate::admin;
use crate::backup;
use crate::disk;
use crate::fleet::{self, STOPPED};
use crate::flow::stopped;
use crate::past::{private_dir, seal, unseal, Key};
use crate::server::{parse, quote, PATH, PORTS, SERVICES};
use crate::ssh::{err, Conn, Res, FULL};

/// Un ritratto al giorno per due mesi, circa.
const KEPT: usize = 60;
const SECONDS: u64 = 150;
/// Oltre questa misura la risposta di un comando non è quella che ci si aspetta.
const MAX: usize = 1 << 20;

pub struct Probe {
    pub id: &'static str,
    pub command: &'static str,
    /// Dal testo ai dati; `None` se la risposta non si capisce.
    read: fn(&str) -> Option<Value>,
}

/// La maggior parte delle regole legge le righe così come sono.
fn lines(text: &str) -> Option<Value> {
    Some(text.lines().map(str::trim_end).filter(|l| !l.is_empty()).collect())
}

fn json(v: impl Serialize) -> Option<Value> {
    serde_json::to_value(v).ok()
}

pub const PROBES: &[Probe] = &[
    Probe { id: "disks", command: "$t df -Pk", read: |t| json(parse::snapshot(&format!("@df\n{t}")).disks).filter(|v| v != &Value::Array(vec![])) },
    Probe { id: "services", command: SERVICES, read: |t| json(parse::services(t)?) },
    Probe { id: "ports", command: PORTS, read: |t| json(parse::ports(t)) },
    Probe { id: "updates", command: UPDATES, read: lines },
    Probe { id: "restart", command: RESTART, read: lines },
    Probe { id: "certs", command: CERTS, read: lines },
    Probe { id: "sshd", command: SSHD, read: lines },
    Probe { id: "units", command: UNITS, read: lines },
    Probe { id: "packages", command: PACKAGES, read: lines },
    Probe { id: "users", command: USERS, read: lines },
    Probe { id: "jobs", command: JOBS, read: lines },
    Probe { id: "files", command: FILES, read: lines },
];

/// `-s` simula e basta. Senza le altre opzioni, da amministratore scriverebbe la sua cache e un blocco.
/// Gli altri gestori annotano in un registro anche le sole domande: quelle le fa la persona.
const UPDATES: &str = r#"if command -v apt-get >/dev/null; then echo @apt
[ -z "$(find /var/lib/apt/lists -maxdepth 0 -mtime +14)" ] || echo @old
l=$($t apt-get -s -o Debug::NoLocking=1 -o Dir::Cache::pkgcache= -o Dir::Cache::srcpkgcache= dist-upgrade) || exit 1
printf '%s\n' "$l" | grep '^Inst '; exit 0
elif command -v apk >/dev/null; then echo @apk; $t apk --no-network version -l '<'
elif command -v pacman >/dev/null; then echo @pacman; $t pacman -Qu; exit 0
elif command -v dnf >/dev/null || command -v yum >/dev/null || command -v zypper >/dev/null; then exit 5
else exit 3; fi"#;

const RESTART: &str = r#"[ "$(uname -s)" = Linux ] || exit 3
r=$(uname -r); echo "running $r"
[ ! -e /var/run/reboot-required ] || echo required
if [ -n "$(ls /lib/modules)" ]; then if [ -d "/lib/modules/$r" ]; then echo modules; else echo gone; fi; fi
if command -v rpm >/dev/null; then k=$(rpm -q --last kernel-core | head -n 1); k=${k%% *}; case $k in kernel-core-*) k=${k#kernel-core-};; *) k=;; esac
else k=$(readlink /boot/vmlinuz || readlink /vmlinuz); k=${k##*/}; k=${k#vmlinuz-}; fi
[ -z "$k" ] || echo "installed $k""#;

/// Solo i certificati in uso: quelli di Let's Encrypt e quelli scritti nella configurazione dei server web.
const CERTS: &str = r#"command -v openssl >/dev/null || exit 3
d=/etc/letsencrypt/live
[ ! -d $d ] || [ -r $d ] || printf 'unread\t%s\n' $d
l=$({ ls -d $d/*/cert.pem
grep -RhsE '^[[:space:]]*(ssl_certificate|SSLCertificateFile)[[:space:]]' /etc/nginx/nginx.conf /etc/nginx/conf.d /etc/nginx/http.d /etc/nginx/sites-enabled /etc/apache2/sites-enabled /etc/apache2/conf-enabled /etc/apache2/conf.d /etc/httpd/conf /etc/httpd/conf.d | sed 's/^[[:space:]]*[A-Za-z_]*[[:space:]]*//; s/"//g; s/[[:space:]]*;.*//'
} | sort -u | head -n 200)
printf '%s\n' "$l" | while IFS= read -r f; do case $f in /*) if [ -r "$f" ]; then
c=$(openssl x509 -noout -enddate -in "$f") && printf 'cert\t%s\t%s\n' "$f" "${c#notAfter=}" || printf 'unread\t%s\n' "$f"
else printf 'unread\t%s\n' "$f"; fi;; esac; done"#;

/// Da amministratore risponde sshd stesso; altrimenti si leggono i suoi file.
const SSHD: &str = r#"w='permitrootlogin|passwordauthentication|kbdinteractiveauthentication|challengeresponseauthentication'
if l=$(sshd -T); then echo @live; printf '%s\n' "$l" | grep -iE "^($w) "; exit 0; fi
[ -e /etc/ssh/sshd_config ] || exit 3
echo @file
for f in /etc/ssh/sshd_config /etc/ssh/sshd_config.d/*.conf; do [ -e "$f" ] || continue
[ -r "$f" ] || exit 4
echo "@$f"; grep -iE "^[[:space:]]*($w|include|match)[[:space:]=]" "$f"; done; exit 0"#;

const UNITS: &str = r#"[ -d /run/systemd/system ] || exit 3
systemctl list-unit-files --type=service --no-legend --no-pager"#;

/// Di dpkg conta la seconda lettera, lo stato: la prima è ciò che si è chiesto, come `h` per un pacchetto bloccato.
const PACKAGES: &str = r#"if command -v dpkg-query >/dev/null; then dpkg-query -W -f '${db:Status-Abbrev} ${Package} ${Version}\n' | sed -n 's/^[a-z]i[R ] *//p'
elif command -v rpm >/dev/null; then rpm -qa --qf '%{NAME} %{VERSION}-%{RELEASE}\n'
elif command -v pacman >/dev/null; then pacman -Q
elif command -v apk >/dev/null; then apk --no-network info -v | sed 's/-\([0-9][^-]*-r[0-9]*\)$/ \1/'
elif command -v pkg >/dev/null; then pkg query '%n %v'
else exit 3; fi"#;

/// Nome, numero e shell, poi chi può diventare amministratore. Le password non sono in questi file.
const USERS: &str = r#"[ -r /etc/passwd ] || exit 3
cut -d: -f1,3,7 /etc/passwd | grep -v '^#'
grep -E '^(sudo|wheel|admin|docker):' /etc/group | sed 's/^/@/'; exit 0"#;

const JOBS: &str = r#"u=$(id -un); printf 'me\t%s\n' "$u"
show() { grep -vE '^[[:space:]]*(#|$)' | while IFS= read -r l; do printf '%s\t%s\n' "$1" "$l"; done; }
! command -v crontab >/dev/null || crontab -l | show "crontab $u"
for f in /etc/crontab /etc/cron.d/* /var/spool/cron/* /var/spool/cron/crontabs/*; do [ -f "$f" ] || continue
if [ -r "$f" ]; then show "$f" < "$f"; else printf 'unread\t%s\n' "$f"; fi; done
for d in /var/spool/cron /var/spool/cron/crontabs; do [ ! -d $d ] || [ -r $d ] || printf 'unread\t%s\n' $d; done
for d in hourly daily weekly monthly; do [ ! -d /etc/cron.$d ] || ls /etc/cron.$d | show /etc/cron.$d; done
[ ! -d /run/systemd/system ] || systemctl list-unit-files --type=timer --state=enabled --no-legend --no-pager | while read -r n _; do printf 'timer\t%s\n' "$n"; done
exit 0"#;

const FILES: &str = r#"if command -v sha256sum >/dev/null; then s=sha256sum; elif command -v shasum >/dev/null; then s='shasum -a 256'; elif command -v sha256 >/dev/null; then s='sha256 -r'; else exit 3; fi
for f in /etc/ssh/sshd_config /etc/ssh/sshd_config.d/* /etc/sudoers /etc/sudoers.d/* /etc/fstab /etc/hosts /etc/hostname /etc/environment /etc/profile /etc/sysctl.conf /etc/sysctl.d/* \
/etc/netplan/* /etc/network/interfaces /etc/nftables.conf /etc/iptables/* /etc/ufw/user.rules /etc/pf.conf /etc/rc.conf /etc/systemd/system/*.service /etc/docker/daemon.json \
/etc/nginx/nginx.conf /etc/nginx/conf.d/* /etc/nginx/sites-enabled/* /etc/apache2/apache2.conf /etc/apache2/sites-enabled/* /etc/httpd/conf/httpd.conf /etc/httpd/conf.d/* \
/etc/my.cnf /etc/mysql/my.cnf /etc/mysql/*/*.cnf /etc/postgresql/*/*/*.conf /etc/redis/redis.conf /etc/redis.conf /etc/php/*/*/php.ini; do [ -f "$f" ] || continue
if [ -r "$f" ]; then h=$($s "$f"); printf '%s\t%s\n' "$f" "${h%% *}"; else printf 'unread\t%s\n' "$f"; fi; done"#;

#[derive(Debug, PartialEq, Serialize)]
pub struct Answer {
    pub id: &'static str,
    /// "ok", "missing", "denied", "manual" oppure "failed"
    pub state: &'static str,
    pub data: Value,
}

/// Ogni comando per conto suo, tra due segni che il server non può indovinare.
fn script(probes: &[Probe], mark: &str) -> String {
    let each = |p: &Probe| format!("printf '\\n@{mark} {}\\n'\n(\n{}\n) 2>/dev/null </dev/null\nprintf '\\n@{mark} %s\\n' $?\n", p.id, p.command);
    let all: String = probes.iter().map(each).collect();
    format!("{PATH}{PRELUDE}\n{all}exit 0\n")
}

/// Un programma che non risponde non deve fermare gli altri.
const PRELUDE: &str = "t=$(command -v timeout >/dev/null && echo timeout 25)";

fn answers(out: &str, mark: &str) -> Vec<Answer> {
    let mark = format!("@{mark} ");
    let part = |p: &Probe| {
        let mut rows = out.lines().skip_while(|l| l.strip_prefix(&mark) != Some(p.id)).skip(1);
        let mut text = String::new();
        let code = loop {
            // Senza la riga finale la risposta è rimasta a metà.
            let l = rows.next()?;
            match l.strip_prefix(&mark) {
                Some(c) => break c,
                None => text.extend([l, "\n"]),
            }
        };
        Some((text, code))
    };
    let answer = |p: &Probe| {
        let (state, data) = match part(p) {
            Some((text, "0")) => (p.read)(&text).map_or(("failed", Value::Null), |d| ("ok", d)),
            Some((_, "3")) => ("missing", Value::Null),
            Some((_, "4")) => ("denied", Value::Null),
            Some((_, "5")) => ("manual", Value::Null),
            _ => ("failed", Value::Null),
        };
        Answer { id: p.id, state, data }
    };
    PROBES.iter().map(answer).collect()
}

/// `raised`: come amministratore, per vedere anche ciò che il proprio utente non può leggere.
/// Chi interrompe ferma anche il comando sul server, non solo l'attesa.
pub async fn look(conn: &Conn, raised: bool, stop: &mut watch::Receiver<bool>) -> Res<Vec<Answer>> {
    let mark = uuid::Uuid::new_v4().simple().to_string();
    let out = if raised {
        // Tutto insieme: la password si chiede una volta sola.
        let all = script(PROBES, &mark);
        tokio::select! { r = admin::script(conn, &all, SECONDS) => r?.0, _ = stopped(stop) => return Err(STOPPED.into()) }
    } else {
        // Se la connessione non esegue comandi lo si sa subito.
        conn.script("exit 0", 30).await?;
        let mut all = String::new();
        // Uno alla volta: quello che non risponde non porta via gli altri, e i dispositivi piccoli non accettano comandi lunghi.
        for p in PROBES.chunks(1) {
            let out = Mutex::new(vec![]);
            let keep = |d: &[u8]| {
                let mut o = out.lock().unwrap();
                if o.len() < MAX { o.extend_from_slice(d) }
            };
            let done = match conn.channel().await {
                Ok(ch) => fleet::command(ch, &format!("exec sh -c {}", quote(&script(p, &mark))), 40, stop, keep).await.map(drop),
                Err(e) => Err(e),
            };
            match done {
                Err(e) if e == STOPPED || e.starts_with(FULL) => return Err(e),
                Err(_) => {}
                Ok(()) => all.extend([&*String::from_utf8_lossy(&out.into_inner().unwrap()), "\n"]),
            }
        }
        all
    };
    if !out.contains(&mark) {
        return Err(format!("Il server non ha eseguito il controllo. {}", out.trim().chars().take(300).collect::<String>()));
    }
    Ok(answers(&out, &mark))
}

/// I comandi, da mostrare a chi li vuole leggere prima.
pub fn commands() -> Vec<(&'static str, &'static str)> {
    PROBES.iter().map(|p| (p.id, p.command)).collect()
}

// ---- ritratti ----
// Un file per ritratto, solo su questo computer: `ritratti/<connessione>/<millisecondi>`.
// Dicono utenti, porte e lavori di un server: sono cifrati come la cronologia (vedi `past.rs`),
// con la stessa chiave nel portachiavi.

fn folder(dir: &Path, id: &str) -> Res<PathBuf> {
    if id.is_empty() || id.len() > 64 || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return Err("Connessione non valida".into());
    }
    Ok(dir.join("ritratti").join(id))
}

/// Ogni ritratto è legato al suo posto: spostato altrove non si apre.
fn place(id: &str, at: u64) -> String {
    format!("ritratti/{id}/{at}")
}

/// Date dei ritratti di una connessione, dal più recente.
fn dates(folder: &Path) -> Res<Vec<u64>> {
    let mut all: Vec<u64> = names(folder)?.iter().filter_map(|n| n.parse().ok()).collect();
    all.sort_unstable_by(|a, b| b.cmp(a));
    Ok(all)
}

/// Vuoto solo se la cartella non c'è: se non si apre, il prossimo ritratto sembrerebbe il primo.
fn names(folder: &Path) -> Res<Vec<String>> {
    let all = match std::fs::read_dir(folder) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        r => r.and_then(Iterator::collect::<std::io::Result<Vec<_>>>).map_err(|e| format!("I ritratti dei server non si possono leggere: {e}"))?,
    };
    Ok(all.into_iter().filter_map(|e| e.file_name().into_string().ok()).collect())
}

fn write(dir: &Path, id: &str, at: u64, key: &Key, picture: &Value) -> Res<()> {
    let folder = folder(dir, id)?;
    private_dir(&folder)?;
    disk::write(&folder.join(at.to_string()), &seal(key, &place(id, at), &serde_json::to_vec(picture).map_err(err)?)?)
}

/// I primi ritratti erano file `.json` leggibili: si cifrano e gli originali si eliminano.
/// Senza file così non serve nemmeno chiedere la chiave.
pub fn seal_old(dir: &Path, key: impl Fn() -> Res<Key>) -> Res<()> {
    let inside = |p: &Path| std::fs::read_dir(p).into_iter().flatten().flatten().map(|e| e.path()).collect::<Vec<_>>();
    let clear = || inside(&dir.join("ritratti")).iter().flat_map(|f| inside(f)).filter(|p| p.extension().is_some_and(|e| e == "json")).collect::<Vec<_>>();
    if clear().is_empty() {
        return Ok(());
    }
    let key = key()?;
    let _guard = backup::lock(dir)?;
    for old in clear() {
        let name = |p: Option<&std::ffi::OsStr>| p.and_then(|n| n.to_str()).unwrap_or_default().to_string();
        let (id, at) = (name(old.parent().and_then(Path::file_name)), name(old.file_stem()));
        let picture = serde_json::from_slice(&std::fs::read(&old).map_err(err)?);
        // Uno rovinato non servirebbe a nessuno, ma si leggerebbe ancora: se ne va anche lui.
        if let (Ok(at), Ok(picture)) = (at.parse(), picture) {
            write(dir, &id, at, &key, &picture)?;
        }
        std::fs::remove_file(&old).map_err(err)?;
    }
    Ok(())
}

/// Conserva un ritratto, se è diverso dall'ultimo.
pub fn save(dir: &Path, id: &str, at: u64, picture: &Value, key: impl Fn() -> Res<Key>) -> Res<()> {
    let folder = folder(dir, id)?;
    let key = key()?;
    seal_old(dir, || Ok(key))?;
    let _guard = backup::lock(dir)?;
    if dates(&folder)?.first().is_some_and(|l| load(dir, id, *l, || Ok(key)).is_ok_and(|p| p == *picture)) {
        return Ok(());
    }
    write(dir, id, at, &key, picture)?;
    for old in dates(&folder)?.into_iter().skip(KEPT) {
        let _ = std::fs::remove_file(folder.join(old.to_string()));
    }
    Ok(())
}

pub fn load(dir: &Path, id: &str, at: u64, key: impl Fn() -> Res<Key>) -> Res<Value> {
    let data = std::fs::read(folder(dir, id)?.join(at.to_string())).map_err(|_| "Questo ritratto non c'è più")?;
    let data = unseal(&key()?, &place(id, at), &data).map_err(|_| "Questo ritratto non si può leggere: è danneggiato, oppure la chiave nel portachiavi è cambiata")?;
    serde_json::from_slice(&data).map_err(err)
}

/// Connessioni con i loro ritratti.
pub fn list(dir: &Path) -> Res<std::collections::BTreeMap<String, Vec<u64>>> {
    let root = dir.join("ritratti");
    // Un file lasciato lì da altri, come `.DS_Store`, non è una connessione.
    let all = names(&root)?.into_iter().filter(|n| folder(dir, n).is_ok_and(|f| f.is_dir()));
    let all = all.map(|n| Ok((n.clone(), dates(&root.join(n))?))).collect::<Res<Vec<_>>>()?;
    Ok(all.into_iter().filter(|(_, d)| !d.is_empty()).collect())
}

/// Elimina i ritratti di una connessione.
pub fn forget(dir: &Path, id: &str) -> Res<()> {
    let folder = folder(dir, id)?;
    // Non mentre un'altra copia dell'app ne sta scrivendo uno.
    let _guard = backup::lock(dir)?;
    match std::fs::remove_dir_all(folder) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(err(e)),
        _ => Ok(()),
    }
}

#[cfg(test)]
mod tests;
