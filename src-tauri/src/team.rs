//! Il catalogo della squadra: una sorgente che si legge e basta. Ciò che contiene lo scrivono
//! altri, quindi si prende poco, si mostra prima e nulla parte da solo. Vedi docs/dati-condivisi.md.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;
use tokio::sync::watch;

use crate::backup::{self, clean};
use crate::identity::{Shared, FOLDER, NONE};
use crate::import::{self, Found, Problem};
use crate::put::mark as digest;
use crate::ssh::{err, expand_home, Res};
use crate::store::Session;
use crate::{ansible, disk};

const MAX: u64 = 20 << 20;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Source {
    pub id: String,
    pub name: String,
    /// "file", "git", "https" oppure "command"
    pub kind: String,
    /// Percorso, repository, indirizzo oppure comando.
    pub at: String,
    /// Nel repository: il file da leggere e il ramo (vuoto = quello predefinito).
    pub path: String,
    pub branch: String,
    /// La cartella del catalogo che contiene le sue connessioni.
    pub folder: String,
    /// Si controlla da sola all'avvio. Un comando mai.
    pub auto: bool,
    /// Ultimo aggiornamento accettato; zero = mai.
    pub updated: u64,
    /// Impronta di ciò che è stato accettato allora.
    pub(crate) mark: String,
    /// Le connessioni com'erano nella sorgente, per riconoscere ciò che la persona ha cambiato.
    pub(crate) items: BTreeMap<String, Known>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Known {
    /// Id nel catalogo di questo computer.
    id: String,
    last: Session,
}

impl PartialEq for Known {
    fn eq(&self, o: &Known) -> bool {
        self.id == o.id && serde_json::to_value(&self.last).ok() == serde_json::to_value(&o.last).ok()
    }
}

pub fn load(dir: &Path) -> Res<Vec<Source>> {
    let path = dir.join("team.json");
    match std::fs::read(&path) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("{} è danneggiato: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(err(e)),
    }
}

pub fn save(dir: &Path, all: &[Source]) -> Res<()> {
    disk::write(&dir.join("team.json"), &serde_json::to_vec_pretty(all).map_err(err)?)
}

impl Source {
    /// Controlla ciò che ha scritto la persona, e lo rimette in ordine.
    pub fn check(mut self) -> Res<Source> {
        for t in [&mut self.name, &mut self.at, &mut self.path, &mut self.branch] {
            *t = t.trim().into();
            // Ciò che si conferma dev'essere proprio ciò che parte.
            if clean(t) != *t || t.contains('\n') {
                return Err("Contiene caratteri non ammessi".into());
            }
        }
        self.folder = self.folder.split('/').map(str::trim).filter(|p| !p.is_empty()).collect::<Vec<_>>().join("/");
        if self.name.is_empty() || self.at.is_empty() {
            return Err("Servono un nome e un posto da cui leggere".into());
        }
        if self.folder.is_empty() {
            self.folder = self.name.replace('/', "-");
        }
        match self.kind.as_str() {
            "file" => {}
            "https" => web(&self.at)?,
            "git" => {
                repository(&self.at)?;
                let steps = Path::new(&self.path).components();
                if self.path.is_empty() || self.path.contains('\\') || !steps.into_iter().all(|c| matches!(c, std::path::Component::Normal(_))) {
                    return Err("Scrivi il percorso del file dentro il repository, per esempio server/elenco.csv".into());
                }
                if self.branch.starts_with('-') || self.branch.contains([':', ' ', '+', '*']) {
                    return Err("Nome del ramo non valido".into());
                }
            }
            "command" => self.auto = false,
            k => return Err(format!("Sorgente sconosciuta: {k}")),
        }
        Ok(self)
    }
}

/// Solo https, e senza password nell'indirizzo: finirebbe in un file leggibile.
fn web(url: &str) -> Res<()> {
    let u = tauri::Url::parse(url).map_err(|_| "Indirizzo non valido: deve cominciare con https://")?;
    if u.scheme() != "https" || u.host_str().is_none_or(str::is_empty) {
        return Err("Indirizzo non valido: deve cominciare con https://".into());
    }
    if !u.username().is_empty() || u.password().is_some() {
        return Err("Togli utente e password dall'indirizzo: resterebbero scritti in un file".into());
    }
    Ok(())
}

/// `https://`, `ssh://`, `utente@host:percorso` oppure una cartella di qui. Altre forme di git avviano programmi.
fn repository(url: &str) -> Res<()> {
    let bad = || Err("Indirizzo del repository non valido: usa https://, ssh:// oppure utente@server:percorso".to_string());
    if url.starts_with("https://") {
        return web(url);
    }
    if url.starts_with('-') || url.contains("::") {
        return bad();
    }
    if let Some(rest) = url.strip_prefix("ssh://") {
        let u = tauri::Url::parse(url).ok().filter(|u| u.password().is_none() && !rest.starts_with('-'));
        return if u.is_some_and(|u| u.host_str().is_some_and(|h| !h.starts_with('-'))) { Ok(()) } else { bad() };
    }
    if url.contains("://") {
        return bad();
    }
    let place = Path::new(url).is_absolute() || url.starts_with("~/");
    let scp = url.split_once(':').is_some_and(|(host, path)| !host.contains('/') && !path.is_empty() && host.rsplit('@').next().is_some_and(|h| !h.is_empty() && !h.starts_with('-')));
    if place || scp { Ok(()) } else { bad() }
}

// ---- lettura ----

/// Aperta dal desktop l'app non conosce le cartelle aggiunte dalla shell.
fn with_path(c: &mut Command) {
    #[cfg(unix)]
    c.env("PATH", format!("{}:/opt/homebrew/bin:/usr/local/bin", std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into()))).process_group(0);
    #[cfg(windows)]
    c.creation_flags(0x0800_0000); // senza finestra
}

/// Ferma il programma e quelli che ha avviato.
async fn kill(child: &mut tokio::process::Child) {
    if let Some(id) = child.id() {
        #[cfg(unix)]
        let _ = Command::new("/bin/kill").args(["-KILL", "--", &format!("-{id}")]).stderr(Stdio::null()).status().await;
        #[cfg(windows)]
        let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &id.to_string()]).stdout(Stdio::null()).stderr(Stdio::null()).status().await;
    }
    let _ = child.kill().await;
}

/// Ciò che scrive un programma, se finisce bene ed entro `seconds`. Si ferma con `stop`.
async fn output(mut c: Command, what: &str, seconds: u64, stop: &mut watch::Receiver<bool>) -> Res<Vec<u8>> {
    with_path(&mut c);
    let mut child = c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true).spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => format!("{what} non è installato su questo computer"),
        _ => format!("{what} non parte: {e}"),
    })?;
    async fn all(r: impl AsyncRead + Unpin, max: u64) -> Vec<u8> {
        let mut out = vec![];
        let _ = r.take(max).read_to_end(&mut out).await;
        out
    }
    let (o, e) = (child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let work = async {
        // Gli errori si leggono fino in fondo: con il canale pieno il programma si fermerebbe.
        let said = async {
            let mut e = e;
            let head = all(&mut e, 2000).await;
            let _ = tokio::io::copy(&mut e, &mut tokio::io::sink()).await;
            head
        };
        let (data, said) = tokio::join!(all(o, MAX + 1), said);
        (data, said, child.wait().await)
    };
    let done = tokio::select! {
        r = tokio::time::timeout(Duration::from_secs(seconds), work) => r.map_err(|_| format!("{what} non ha finito entro {seconds} secondi")),
        _ = crate::flow::stopped(stop) => Err("Interrotto".into()),
    };
    match done {
        Err(e) => {
            kill(&mut child).await;
            Err(e)
        }
        Ok((data, _, _)) if data.len() as u64 > MAX => {
            kill(&mut child).await;
            Err("File troppo grande (massimo 20 MB)".into())
        }
        Ok((data, said, status)) => {
            let status = status.map_err(err)?;
            if status.success() {
                return Ok(data);
            }
            let said = clean(String::from_utf8_lossy(&said).trim());
            Err(if said.is_empty() { format!("{what} non è riuscito (codice {})", status.code().unwrap_or(-1)) } else { format!("{what} non è riuscito: {said}") })
        }
    }
}

/// Il file di un repository, senza copiarne altri sul disco: niente moduli, hook, filtri o link.
async fn git(s: &Source, stop: &mut watch::Receiver<bool>) -> Res<Vec<u8>> {
    let dir = std::env::temp_dir().join(format!("shellhen-git-{}", uuid::Uuid::new_v4().simple()));
    struct Gone(PathBuf);
    impl Drop for Gone {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let mut b = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(&dir).map_err(err)?;
    let dir = Gone(dir);
    let run = |args: &[&str]| {
        let mut c = Command::new("git");
        for k in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY", "GIT_CONFIG_PARAMETERS"] {
            c.env_remove(k);
        }
        // Le domande non avrebbero dove comparire: chi non ha già un accesso riceve un errore.
        c.env("GIT_TERMINAL_PROMPT", "0").env("GIT_ALLOW_PROTOCOL", "https:ssh:file").env("SSH_ASKPASS_REQUIRE", "never");
        c.arg("--git-dir").arg(&dir.0).args(["-c", "core.hooksPath=/dev/null", "-c", "gc.auto=0"]).args(args);
        c
    };
    let at = if s.at.starts_with("~/") { expand_home(&s.at).display().to_string() } else { s.at.clone() };
    output(run(&["init", "--quiet", "--bare", "--template="]), "git", 30, stop).await?;
    let branch = if s.branch.is_empty() { "HEAD".to_string() } else { format!("refs/heads/{}", s.branch) };
    output(run(&["fetch", "--quiet", "--depth=1", "--no-tags", "--no-recurse-submodules", "--", &at, &branch]), "git", 120, stop).await?;
    output(run(&["cat-file", "blob", &format!("FETCH_HEAD:{}", s.path)]), "git", 30, stop).await
}

async fn https(url: &str, proto: &str, stop: &mut watch::Receiver<bool>) -> Res<Vec<u8>> {
    let mut c = Command::new("curl");
    // Per primo -q: le opzioni di ~/.curlrc potrebbero togliere i controlli.
    c.args(["-q", "-g", "-sSfL", "--proto", proto, "--proto-redir", proto, "--max-redirs", "5", "--connect-timeout", "20", "--max-filesize", &MAX.to_string(), "-A", "Shellhen", "--", url]);
    output(c, "curl", 60, stop).await
}

async fn command(line: &str, stop: &mut watch::Receiver<bool>) -> Res<Vec<u8>> {
    #[cfg(unix)]
    let mut c = Command::new("/bin/sh");
    #[cfg(unix)]
    c.arg("-c").arg(line);
    #[cfg(windows)]
    let mut c = Command::new("cmd");
    #[cfg(windows)]
    c.raw_arg(format!("/D /S /C \"{line}\""));
    output(c, "Il comando", 120, stop).await
}

pub async fn fetch(s: &Source, stop: &mut watch::Receiver<bool>) -> Res<Vec<u8>> {
    match s.kind.as_str() {
        "file" => {
            let path = expand_home(&s.at);
            let read = async {
                let m = tokio::fs::metadata(&path).await.map_err(|e| format!("{}: {e}", path.display()))?;
                // Un canale o un dispositivo non finirebbe mai.
                if !m.is_file() {
                    return Err(format!("{} non è un file", path.display()));
                }
                if m.len() > MAX { Err("File troppo grande (massimo 20 MB)".into()) } else { tokio::fs::read(&path).await.map_err(err) }
            };
            // Una cartella di rete può non rispondere.
            tokio::select! {
                r = tokio::time::timeout(Duration::from_secs(30), read) => r.map_err(|_| "Tempo scaduto: il file non si legge".to_string())?,
                _ = crate::flow::stopped(stop) => Err("Interrotto".into()),
            }
        }
        "git" => git(s, stop).await,
        "https" => https(&s.at, "=https", stop).await,
        _ => command(&s.at, stop).await,
    }
}

// ---- che cosa si prende ----

/// Di una connessione scritta da altri resta solo ciò che dice dov'è il server. Restituisce anche
/// ciò che è stato lasciato fuori.
fn plain(s: Session) -> (Session, Vec<&'static str>) {
    let mut left = vec![];
    let mut skip = |on: bool, what| {
        if on {
            left.push(what);
        }
    };
    skip(!s.start_command.trim().is_empty(), "command");
    skip(!s.env_vars.is_empty(), "vars");
    skip(s.agent_forward, "agent");
    skip(s.x11, "x11");
    skip(!s.tunnels.is_empty(), "tunnels");
    skip(!s.key_path.is_empty() || !s.certificate.is_empty() || !s.agent.is_empty() || !s.agent_key.is_empty(), "key");
    skip(s.proxy.kind == "command", "proxy");
    let mut proxy = s.proxy;
    if !matches!(proxy.kind.as_str(), "socks5" | "http") {
        proxy = Default::default();
    }
    proxy.command.clear();
    let one = |t: &str| clean(t).split_whitespace().collect::<Vec<_>>().join(" ");
    let mut tags: Vec<String> = vec![];
    for t in s.tags.iter().map(|t| one(t)).filter(|t| !t.is_empty()) {
        if !tags.contains(&t) {
            tags.push(t);
        }
    }
    let kept = Session {
        protocol: s.protocol, id: s.id, name: one(&s.name), folder: one(&s.folder), host: s.host, port: s.port, user: s.user, jump: s.jump, proxy, tags,
        tls: if s.tls == "implicit" { s.tls } else { String::new() }, base: clean(&s.base), region: clean(&s.region),
        env: if matches!(s.env.as_str(), "none" | "dev" | "test" | "prod") { s.env } else { String::new() },
        notes: clean(&s.notes), open_with: if s.open_with == "files" { s.open_with } else { String::new() },
        ..import::blank("")
    };
    (kept, left)
}

#[derive(Debug, Default)]
pub struct Read {
    /// Per chiave, che resta la stessa da un aggiornamento all'altro.
    items: BTreeMap<String, Session>,
    /// Ciò che non si è preso, con i nomi delle connessioni.
    left: BTreeMap<&'static str, Vec<String>>,
    problems: Vec<Problem>,
    /// Qualcosa non si è letto: ciò che manca può essere lì.
    partial: bool,
    passwords: usize,
}

/// Interpreta la sorgente: i formati dell'importazione e gli inventari Ansible.
pub fn read(s: &Source, data: &[u8]) -> Read {
    let file = match s.kind.as_str() {
        "command" => String::new(),
        "git" => s.path.rsplit('/').next().unwrap_or_default().into(),
        _ => s.at.split(['?', '#']).next().unwrap_or_default().rsplit(['/', '\\']).next().unwrap_or_default().to_string(),
    };
    let found: Found = ansible::read(&file, data).unwrap_or_else(|| import::text(&file, data));
    let mut out = Read { partial: !found.problems.is_empty(), problems: found.problems, passwords: found.passwords, ..Default::default() };
    // Nei file di Shellhen l'id c'è; negli altri è inventato a ogni lettura.
    let own: HashSet<String> = serde_json::from_slice::<Value>(data).ok().map(|v| {
        let list = v.as_array().or_else(|| v["sessions"].as_array()).cloned().unwrap_or_default();
        list.iter().filter_map(|x| x["id"].as_str()).filter(|id| !id.is_empty()).map(String::from).collect()
    }).unwrap_or_default();
    let mut keys: HashMap<String, String> = HashMap::new();
    let mut all = vec![];
    for i in found.items {
        if i.session.protocol == "serial" {
            out.problems.push(Problem { file: file.clone(), line: 0, name: i.session.name, reason: "Una porta seriale è di un computer solo".into() });
            continue;
        }
        if !i.note.is_empty() {
            out.problems.push(Problem { file: file.clone(), line: 0, name: i.session.name.clone(), reason: i.note });
        }
        let (x, left) = plain(i.session);
        let label = if x.name.is_empty() { x.host.clone() } else { x.name.clone() };
        for l in left {
            out.left.entry(l).or_default().push(label.clone());
        }
        let first = if own.contains(&x.id) { format!("id {}", x.id) } else if x.name.is_empty() { format!("host {} {}:{} {}", x.protocol, x.host.to_lowercase(), x.port, x.user) } else { format!("name {}/{}", x.folder, x.name) };
        let taken = |k: &str| all.iter().any(|(o, _): &(String, Session)| o == k);
        let key = (1..).map(|n| if n == 1 { first.clone() } else { format!("{first} #{n}") }).find(|k| !taken(k)).unwrap_or_default();
        keys.insert(x.id.clone(), key.clone());
        all.push((key, x));
    }
    for (key, mut x) in all {
        // Un jump host di fuori resta scritto e non porta a nessuno: la connessione si ferma, non diventa diretta.
        if !x.jump.is_empty() && x.jump != NONE {
            x.jump = keys.get(&x.jump).cloned().unwrap_or_else(|| {
                out.problems.push(Problem { file: file.clone(), line: 0, name: x.name.clone(), reason: "Passa da un server che nella sorgente non c'è: finché manca non si collega".into() });
                format!("missing:{}", x.jump)
            });
        }
        x.id.clear();
        out.items.insert(key, x);
    }
    out
}

// ---- confronto ----

#[derive(Debug, PartialEq, Serialize)]
pub struct Change {
    pub name: String,
    /// Campo, com'è qui e come diventa.
    pub fields: Vec<(&'static str, Value, Value)>,
    /// Va a un altro server: password e identità di qui non lo seguono.
    pub moved: bool,
}

#[derive(Debug, Default, Serialize)]
pub struct Plan {
    /// Nome e indirizzo.
    pub added: Vec<(String, String)>,
    pub changed: Vec<Change>,
    /// Non sono più nella sorgente.
    pub removed: Vec<String>,
    /// Non ci sono più, ma hai aggiunto qualcosa di tuo o un'altra ci passa: restano, e diventano tue.
    pub kept: Vec<String>,
    /// Nuove che entreranno con un'identità di qui, quella scelta dalla persona per la cartella.
    pub identities: BTreeMap<String, Vec<String>>,
    pub left: BTreeMap<&'static str, Vec<String>>,
    pub problems: Vec<Problem>,
    pub passwords: usize,
    /// Quante ne ha la sorgente.
    pub count: usize,
    pub stamp: String,
    /// La sorgente è diversa da quella accettata l'ultima volta.
    pub news: bool,
}

/// Il catalogo dopo l'aggiornamento.
pub struct Next {
    pub plan: Plan,
    pub sessions: Vec<Session>,
    pub source: Source,
    /// Connessioni che cambiano server, e quelle che spariscono.
    pub moved: Vec<String>,
    pub gone: Vec<String>,
}

/// `mine` se la persona l'ha cambiato rispetto all'ultima versione della sorgente.
fn theirs<T: PartialEq + Clone>(mine: &T, last: &T, new: &T) -> T {
    if mine == last { new.clone() } else { mine.clone() }
}

const SHOWN: [&str; 14] = ["name", "folder", "protocol", "host", "port", "tls", "base", "region", "user", "jump", "proxy", "env", "tags", "notes"];

/// Ciò che decide dove porta una connessione.
fn route(s: &mut Session, new: &Session) {
    (s.protocol, s.folder, s.host, s.port, s.jump, s.proxy) = (new.protocol.clone(), new.folder.clone(), new.host.clone(), new.port, new.jump.clone(), new.proxy.clone());
}

pub fn plan(source: &Source, data: &[u8], all: &[Session], shared: &Shared) -> Res<Next> {
    let read = read(source, data);
    if read.items.is_empty() {
        let why = read.problems.first().map(|p| format!(": {}", p.reason)).unwrap_or_default();
        return Err(format!("La sorgente non contiene connessioni{why}. Restano quelle di prima"));
    }
    let mut out = Plan { left: read.left, problems: read.problems, passwords: read.passwords, count: read.items.len(), ..Default::default() };
    let here = |id: &str| all.iter().find(|s| s.id == id && s.team == source.id);
    // Spostata di cartella nella sorgente ha un'altra chiave, ma è ancora lei.
    let mut lost: Vec<&Known> = source.items.iter().filter(|(k, i)| !read.items.contains_key(*k) && here(&i.id).is_some()).map(|(_, i)| i).collect();
    let mut ids: BTreeMap<&String, String> = BTreeMap::new();
    let mut was: HashMap<String, Session> = HashMap::new();
    for (k, s) in &read.items {
        let known = source.items.get(k).filter(|i| here(&i.id).is_some()).or_else(|| {
            let n = lost.iter().position(|i| i.last.name == s.name && i.last.same_place(s))?;
            Some(lost.remove(n))
        });
        let id = known.map_or_else(|| uuid::Uuid::new_v4().to_string(), |i| i.id.clone());
        was.extend(known.map(|i| (id.clone(), i.last.clone())));
        ids.insert(k, id);
    }
    let (mut items, mut sessions, mut moved, mut gone) = (BTreeMap::new(), all.to_vec(), vec![], vec![]);
    let label = |s: &Session| if s.name.is_empty() { s.host.clone() } else { s.name.clone() };
    let used = |s: &Session| shared.identity(s).ok().flatten().map(|i| i.name.clone()).unwrap_or_default();
    let news: Vec<(&String, Session)> = read.items.iter().map(|(key, raw)| {
        let mut new = Session { id: ids[key].clone(), team: source.id.clone(), ..raw.clone() };
        new.folder = format!("{}/{}", source.folder, raw.folder).trim_end_matches('/').into();
        if let Some(id) = ids.get(&raw.jump) {
            new.jump = id.clone();
        }
        (key, new)
    }).collect();
    // Dove porterà ognuna: conta anche la strada, quindi prima servono tutte.
    let mut then = all.to_vec();
    for (_, new) in &news {
        match then.iter_mut().find(|s| s.id == new.id && s.team == source.id) {
            Some(s) => route(s, new),
            None => then.push(new.clone()),
        }
    }
    let turned = shared.moved(all, shared, &then);
    for (key, mut new) in news {
        // Come si apre non si aggiorna: qui resta il valore che è arrivato la prima volta.
        let open = was.get(&new.id).map_or_else(|| new.open_with.clone(), |l| l.open_with.clone());
        items.insert(key.clone(), Known { id: new.id.clone(), last: Session { open_with: open, ..new.clone() } });
        let Some(old) = here(&new.id) else {
            // Come le connessioni aggiunte a mano: ognuno sceglie la sua identità una volta, per la cartella.
            new.identity = if new.is_ssh() { FOLDER.into() } else { String::new() };
            let i = used(&new);
            if !i.is_empty() {
                out.identities.entry(i).or_default().push(label(&new));
            } else if new.user.is_empty() {
                new.identity.clear();
            }
            out.added.push((label(&new), format!("{}{}:{}", if new.user.is_empty() { String::new() } else { format!("{}@", new.user) }, new.host, new.port)));
            sessions.push(new);
            continue;
        };
        let last = was.get(&new.id).cloned().unwrap_or_default();
        let mut s = old.clone();
        route(&mut s, &new);
        (s.name, s.base, s.region) = (new.name.clone(), new.base.clone(), new.region.clone());
        // In chiaro l'ha scelta la persona, per quel server.
        s.tls = theirs(&old.tls, &last.tls, &new.tls);
        s.user = theirs(&old.user, &last.user, &new.user);
        s.env = theirs(&old.env, &last.env, &new.env);
        s.notes = theirs(&old.notes, &last.notes, &new.notes);
        // Le etichette aggiunte qui restano; quelle tolte qui non tornano.
        s.tags = new.tags.iter().filter(|t| old.tags.contains(t) || !last.tags.contains(t)).cloned().collect();
        s.tags.extend(old.tags.iter().filter(|t| !last.tags.contains(t) && !new.tags.contains(t)).cloned());
        let to = turned.contains_key(&s.id);
        if to {
            // Erano per il server di prima, o per quella strada.
            if s.identity != FOLDER || !used(&s).is_empty() {
                s.identity.clear();
            }
            (s.auth, s.key_path, s.certificate, s.agent, s.agent_key) = ("auto".into(), String::new(), String::new(), String::new(), String::new());
            (s.user, s.tls) = (new.user.clone(), new.tls.clone());
            (s.legacy, s.agent_forward, s.x11, s.share_clipboard) = (false, false, false, false);
            moved.push(s.id.clone());
        } else {
            // Una cartella diversa può avere un'altra identità: non la prende da sola.
            if used(&s) != used(old) {
                s.identity = shared.identity(old).ok().flatten().map(|i| i.id.clone()).unwrap_or_default();
            }
        }
        let v = |s: &Session| serde_json::to_value(s).map_err(err);
        let (a, b) = (v(old)?, v(&s)?);
        let name_of = |id: &Value| all.iter().chain(&then).find(|x| *id == x.id).map(label).map_or(id.clone(), Value::from);
        let mut fields: Vec<_> = SHOWN.into_iter().filter(|f| a[f] != b[f]).map(|f| if f == "jump" { (f, name_of(&a[f]), name_of(&b[f])) } else { (f, a[f].clone(), b[f].clone()) }).collect();
        // La protezione della produzione può venire anche dalla cartella.
        let (was, now) = (shared.env(old), shared.env(&s));
        if was != now && !fields.iter().any(|f| f.0 == "env") {
            fields.push(("env", was.into(), now.into()));
        }
        if a != b || to {
            out.changed.push(Change { name: label(&s), fields, moved: to });
        }
        if let Some(x) = sessions.iter_mut().find(|x| x.id == s.id) {
            *x = s;
        }
    }
    let mut lone = vec![];
    for (key, known) in source.items.iter().filter(|(k, i)| !read.items.contains_key(*k) && !ids.values().any(|id| *id == i.id)) {
        let Some(old) = here(&known.id) else { continue };
        // Una riga che non si legge non è una connessione tolta.
        if read.partial {
            items.insert(key.clone(), known.clone());
            continue;
        }
        // Tutto ciò che è diverso dall'ultima versione della sorgente l'ha messo la persona.
        let own = |s: &Session| serde_json::to_value(Session { identity: if s.identity == FOLDER { String::new() } else { s.identity.clone() }, ..s.clone() }).map_err(err);
        let mine = own(old)? != own(&known.last)?;
        if !mine && !shared.leads(&old.id)? {
            gone.push(old.id.clone());
        }
        lone.push(old);
    }
    // Un jump host serve solo a chi resta: chi resta fa restare il suo, e così via.
    while let Some(n) = gone.iter().position(|id| sessions.iter().any(|x| x.jump == *id && !gone.contains(&x.id))) {
        gone.remove(n);
    }
    for old in lone {
        if gone.contains(&old.id) {
            out.removed.push(label(old));
        } else {
            out.kept.push(label(old));
            sessions.iter_mut().filter(|x| x.id == old.id).for_each(|x| x.team.clear());
        }
    }
    sessions.retain(|s| !gone.contains(&s.id));
    // Anche una connessione che non è della sorgente può passare da un suo jump host, che ora è un altro.
    let seen: HashSet<String> = moved.iter().cloned().collect();
    for s in sessions.iter_mut().filter(|s| turned.contains_key(&s.id) && !seen.contains(&s.id)) {
        if !s.identity.is_empty() {
            let _ = shared.fill(s);
            s.identity.clear();
        }
        moved.push(s.id.clone());
        out.changed.push(Change { name: label(s), fields: vec![], moved: true });
    }
    let mark = digest(data);
    out.news = mark != source.mark;
    // Vale per ciò che la persona ha davanti: dati della sorgente e connessioni di qui.
    let mine: Vec<&Session> = all.iter().filter(|s| s.team == source.id || turned.contains_key(&s.id)).collect();
    let shown = serde_json::to_string(&(&out.added, &out.changed, &out.removed, &out.kept, &out.identities)).map_err(err)?;
    out.stamp = digest(format!("{mark}\n{}\n{}\n{shown}", source.folder, serde_json::to_string(&mine).map_err(err)?).as_bytes());
    let source = Source { items, mark, updated: backup::now(), ..source.clone() };
    Ok(Next { plan: out, sessions, source, moved, gone })
}

// ---- comandi ----

use std::sync::{LazyLock, Mutex};

use tauri::{AppHandle, State};

use crate::{save_sessions, sweep, secrets, store, unlock, App};

/// Ciò che si è letto controllando: il sì vale per questi dati, senza rileggere né rieseguire.
static SEEN: LazyLock<Mutex<HashMap<String, Vec<u8>>>> = LazyLock::new(Default::default);

#[tauri::command(async)]
pub(crate) fn team_list() -> Res<Vec<Source>> {
    // Le connessioni conservate servono solo al confronto.
    Ok(load(&store::dir()?)?.into_iter().map(|s| Source { items: BTreeMap::new(), ..s }).collect())
}

/// Aggiunge o cambia una sorgente. Non legge ancora nulla.
#[tauri::command(async)]
pub(crate) fn team_save(app: State<App>, source: Source) -> Res<Source> {
    let mut source = source.check()?;
    let _guard = app.lock()?;
    let dir = store::dir()?;
    let mut all = load(&dir)?;
    if all.iter().any(|s| s.id != source.id && s.folder == source.folder) {
        return Err("Un altro catalogo usa già questa cartella: scegline un'altra".into());
    }
    match all.iter_mut().find(|s| s.id == source.id && !s.id.is_empty()) {
        Some(old) => {
            (source.items, source.updated, source.mark) = (std::mem::take(&mut old.items), old.updated, old.mark.clone());
            *old = source.clone();
        }
        None => {
            source = Source { id: uuid::Uuid::new_v4().to_string(), items: BTreeMap::new(), updated: 0, ..source };
            all.push(source.clone());
        }
    }
    SEEN.lock().unwrap().remove(&source.id);
    save(&dir, &all)?;
    Ok(Source { items: BTreeMap::new(), ..source })
}

/// Toglie la sorgente. Le sue connessioni restano, e da ora sono della persona.
#[tauri::command(async)]
pub(crate) fn team_remove(app: State<App>, id: String) -> Res<()> {
    let _guard = app.lock()?;
    let dir = store::dir()?;
    let left: Vec<_> = load(&dir)?.into_iter().filter(|s| s.id != id).collect();
    let mut all = store::load(&store::file()?)?;
    all.iter_mut().filter(|s| s.team == id).for_each(|s| s.team.clear());
    save_sessions(&app, &all)?;
    save(&dir, &left)
}

fn find(id: &str) -> Res<Source> {
    load(&store::dir()?)?.into_iter().find(|s| s.id == id).ok_or_else(|| "Questo catalogo non c'è più".into())
}

fn next(s: &Source, data: &[u8]) -> Res<Next> {
    plan(s, data, &store::load(&store::file()?)?, &Shared::load(&store::dir()?))
}

/// Legge la sorgente e dice che cosa cambierebbe. Si ferma con `fleet_cancel`.
#[tauri::command]
pub(crate) async fn team_check(app: State<'_, App>, id: String, run_id: String) -> Res<Plan> {
    let source = find(&id)?;
    let mut run = app.jobs.start("team", &run_id);
    let _busy = run.busy.take();
    let data = fetch(&source, &mut run.stop).await?;
    let plan = tokio::task::block_in_place(|| next(&source, &data))?.plan;
    SEEN.lock().unwrap().insert(id, data);
    Ok(plan)
}

/// Il sì della persona a ciò che ha visto.
#[tauri::command(async)]
pub(crate) fn team_apply(handle: AppHandle, app: State<App>, id: String, stamp: String) -> Res<()> {
    let source = find(&id)?;
    let changed = || "Nel frattempo è cambiato qualcosa: controlla di nuovo".to_string();
    let data = SEEN.lock().unwrap().get(&id).cloned().ok_or_else(changed)?;
    // A chi cambia server o sparisce si toglie la password. Prima del blocco: la domanda può durare.
    let new = next(&source, &data)?;
    if !new.moved.is_empty() || !new.gone.is_empty() {
        unlock::ready(&handle)?;
    }
    let guard = app.lock()?;
    // Nel frattempo può essere cambiato tutto: vale ciò che c'è ora, se è ancora ciò che si è visto.
    let source = find(&id)?;
    let new = next(&source, &data)?;
    if new.plan.stamp != stamp {
        return Err(changed());
    }
    // Prima di scrivere: se non si riesce a toglierla, la password vecchia non va al server nuovo.
    let safe = secrets::all()?;
    new.moved.iter().try_for_each(|id| safe.delete(id))?;
    let dir = store::dir()?;
    // Prima il catalogo: interrotto qui, al prossimo controllo si propone ciò che manca.
    if !new.gone.is_empty() {
        store::removing(&dir, &new.gone)?;
    }
    save_sessions(&app, &new.sessions)?;
    save(&dir, &load(&dir)?.into_iter().map(|s| if s.id == id { new.source.clone() } else { s }).collect::<Vec<_>>())?;
    drop(guard);
    SEEN.lock().unwrap().remove(&id);
    let done = new.gone.iter().map(|id| safe.delete(id)).collect();
    sweep(&handle);
    done
}

#[cfg(test)]
mod tests;
