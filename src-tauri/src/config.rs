//! Lettura di `ssh_config` con le regole di OpenSSH: vale il primo valore
//! trovato, con modelli, `Include` e i casi comuni di `Match`. Sola lettura:
//! Shellhen non scrive mai in quel file e non esegue ciò che contiene.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::identity::Shared;
use crate::proxy::Proxy;
use crate::ssh::{expand_home, Res};
use crate::store::{is_var, Session};
use crate::tunnel::TunnelSpec;

/// Cartella del catalogo per ciò che viene dal file.
pub const FOLDER: &str = "ssh_config";
/// Tunnel scritti nel file: si distinguono da quelli aggiunti dalla persona.
const TUNNEL: &str = "cfg-";

pub fn local_user() -> String {
    std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_default()
}

#[derive(Debug)]
struct Line {
    /// Come è scritta nel file, per nominarla all'utente.
    word: String,
    key: String,
    args: Vec<String>,
    /// Il resto della riga così com'è, per i comandi.
    raw: String,
    /// Contenuto dei file di un `Include`.
    files: Vec<Vec<Line>>,
}

#[derive(Default, Debug)]
pub struct Config {
    user: Vec<Line>,
    system: Vec<Line>,
}

/// Parole di una riga: virgolette, barre rovesciate e commento finale.
fn words(text: &str) -> Vec<String> {
    let (mut out, mut it) = (vec![], text.chars().peekable());
    loop {
        while it.next_if(|c| c.is_whitespace()).is_some() {}
        if it.peek().is_none_or(|c| *c == '#') {
            return out;
        }
        let (mut word, mut quote) = (String::new(), None);
        while let Some(c) = it.next_if(|c| quote.is_some() || !c.is_whitespace()) {
            match (c, quote) {
                ('\\', _) if it.peek().is_some_and(|n| matches!(n, '"' | '\'' | '\\') || (*n == ' ' && quote.is_none())) => word.extend(it.next()),
                ('"' | '\'', None) => quote = Some(c),
                (c, Some(q)) if c == q => quote = None,
                (c, _) => word.push(c),
            }
        }
        out.push(word);
    }
}

/// `*` e `?`, come nei modelli di OpenSSH.
fn like(pattern: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pattern.chars().collect(), text.chars().collect());
    // Ultimo asterisco visto e dove riprendere: così il tempo resta lineare per tratto.
    let (mut i, mut j, mut star) = (0, 0, None);
    while j < t.len() {
        if i < p.len() && p[i] == '*' {
            star = Some((i, j));
            i += 1;
        } else if i < p.len() && (p[i] == '?' || p[i] == t[j]) {
            i += 1;
            j += 1;
        } else if let Some((s, from)) = star {
            star = Some((s, from + 1));
            (i, j) = (s + 1, from + 1);
        } else {
            return false;
        }
    }
    p[i..].iter().all(|c| *c == '*')
}

/// Un modello negato che corrisponde esclude tutto l'elenco.
fn any_like<'a>(patterns: impl Iterator<Item = &'a str>, text: &str) -> bool {
    let mut yes = false;
    for p in patterns {
        match p.strip_prefix('!') {
            Some(p) if like(p, text) => return false,
            Some(_) => {}
            None => yes |= like(p, text),
        }
    }
    yes
}

/// File indicati da un `Include`, in ordine alfabetico come fa `glob`.
fn glob(pattern: &Path) -> Vec<PathBuf> {
    let mut found = vec![PathBuf::new()];
    for part in pattern.components() {
        let name = part.as_os_str().to_string_lossy();
        if !name.contains(['*', '?']) {
            found.iter_mut().for_each(|p| p.push(part));
            continue;
        }
        found = found
            .iter()
            .flat_map(|dir| {
                let mut v: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.file_name()).collect();
                v.sort();
                v.retain(|n| {
                    let n = n.to_string_lossy();
                    like(&name, &n) && (!n.starts_with('.') || name.starts_with('.'))
                });
                v.into_iter().map(|n| dir.join(n)).collect::<Vec<_>>()
            })
            .collect();
    }
    found.retain(|p| p.is_file());
    found
}

/// `base`: cartella da cui partono gli `Include` relativi; assente = si ignorano.
fn parse(text: &str, base: Option<&Path>, depth: usize) -> Vec<Line> {
    let mut out = vec![];
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let cut = line.find(|c: char| c.is_whitespace() || c == '=').unwrap_or(line.len());
        let rest = line[cut..].trim_start();
        let rest = rest.strip_prefix('=').unwrap_or(rest).trim_start();
        let mut l = Line { word: line[..cut].into(), key: line[..cut].to_lowercase(), args: words(rest), raw: rest.into(), files: vec![] };
        // Oltre 16 livelli si ferma anche OpenSSH: di solito è un file che include sé stesso.
        if let (true, Some(base), true) = (l.key == "include", base, depth < 16) {
            for a in &l.args {
                let read = glob(&base.join(expand_home(a))).into_iter().filter_map(|p| std::fs::read(p).ok());
                l.files.extend(read.map(|b| parse(&String::from_utf8_lossy(&b), Some(base), depth + 1)));
            }
        }
        out.push(l);
    }
    out
}

/// Opzioni che diventano parte della connessione.
const USED: [&str; 20] = [
    "hostname", "user", "port", "identityfile", "identitiesonly", "certificatefile", "identityagent", "proxyjump", "proxycommand",
    "forwardx11", "forwardagent", "serveraliveinterval", "setenv", "localforward", "remoteforward", "dynamicforward",
    "pubkeyauthentication", "host", "match", "include",
];
/// Quelle che si sommano invece di fermarsi al primo valore.
const MANY: [&str; 5] = ["identityfile", "certificatefile", "localforward", "remoteforward", "dynamicforward"];

/// Ciò che vale per un host.
#[derive(Default, Debug)]
pub struct Options {
    pub one: HashMap<String, String>,
    pub many: HashMap<String, Vec<String>>,
    /// Righe che riguardano questo host e che l'app non sa applicare.
    pub skipped: BTreeSet<String>,
}

impl Options {
    pub fn get(&self, key: &str) -> &str {
        self.one.get(key).map_or("", String::as_str)
    }
    pub fn list(&self, key: &str) -> &[String] {
        self.many.get(key).map_or(&[], Vec::as_slice)
    }
    fn yes(&self, key: &str) -> bool {
        matches!(self.get(key).to_lowercase().as_str(), "yes" | "true")
    }
}

struct Walk<'a> {
    /// Nome con cui confrontare `Host`: nel secondo giro è quello vero.
    host: String,
    original: &'a str,
    me: &'a str,
    last: bool,
    again: bool,
    out: Options,
}

impl Walk<'_> {
    fn run(&mut self, lines: &[Line], mut on: bool, never: bool, own: bool) {
        for l in lines {
            match l.key.as_str() {
                "host" => on = !never && any_like(l.args.iter().map(String::as_str), &self.host),
                "match" => on = !never && self.matches(l, own),
                "include" => l.files.iter().for_each(|f| self.run(f, on, never || !on, own)),
                _ if !on => {}
                k => self.set(k, l, own),
            }
        }
    }

    fn matches(&mut self, l: &Line, own: bool) -> bool {
        let mut args = l.args.iter().flat_map(|a| a.split_once('=').map_or(vec![a.as_str()], |(k, v)| vec![k, v]));
        let mut yes = !l.args.is_empty();
        while let Some(word) = args.next() {
            let (no, name) = word.strip_prefix('!').map_or((false, word), |w| (true, w));
            let name = name.to_lowercase();
            let hit = match name.as_str() {
                "all" => true,
                "final" => {
                    self.again = true;
                    self.last
                }
                "canonical" => self.last,
                _ => {
                    let Some(value) = args.next() else { return false };
                    let list = |t: &str| any_like(value.split(','), t);
                    match name.as_str() {
                        "host" => {
                            let real = self.out.get("hostname");
                            let host = if real.is_empty() { self.host.clone() } else { real.replace("%h", &self.host).replace("%%", "%") };
                            any_like(value.to_lowercase().split(','), &host.to_lowercase())
                        }
                        "originalhost" => list(self.original),
                        "user" => list(if self.out.get("user").is_empty() { self.me } else { self.out.get("user") }),
                        "localuser" => list(self.me),
                        // "exec" lancerebbe un programma solo per leggere il file.
                        _ => {
                            if own {
                                self.out.skipped.insert(format!("{} {name}", l.word));
                            }
                            yes = false;
                            continue;
                        }
                    }
                }
            };
            yes &= hit != no;
        }
        yes
    }

    fn set(&mut self, key: &str, l: &Line, own: bool) {
        if own && !USED.contains(&key) {
            self.out.skipped.insert(l.word.clone());
        }
        let value = if key.ends_with("command") { l.raw.clone() } else { l.args.join(" ") };
        if value.is_empty() {
            return;
        }
        if MANY.contains(&key) {
            let list = self.out.many.entry(key.into()).or_default();
            if !list.contains(&value) {
                list.push(value);
            }
            return;
        }
        // Le due strade si escludono: vale la prima scritta. "ProxyJump none"
        // esclude solo gli altri jump, come in OpenSSH.
        let taken = match key {
            "proxyjump" => !self.out.get("proxycommand").is_empty(),
            "proxycommand" => !matches!(self.out.get("proxyjump"), "" | "none"),
            _ => false,
        };
        if taken {
            return;
        }
        if key == "setenv" {
            // Una variabile per riga: il valore può contenere spazi.
            self.out.one.entry(key.into()).or_insert_with(|| l.args.join("\n"));
            return;
        }
        self.out.one.entry(key.into()).or_insert(value);
    }
}

impl Config {
    pub fn text(text: &str) -> Self {
        Config { user: parse(text, None, 0), system: vec![] }
    }

    pub fn read(user: &Path, system: Option<&Path>) -> Res<Self> {
        let text = std::fs::read(user).map_err(|e| format!("{}: {e}", user.display()))?;
        let load = |b: Vec<u8>, p: &Path| parse(&String::from_utf8_lossy(&b), p.parent(), 0);
        let system = system.and_then(|p| Some(load(std::fs::read(p).ok()?, p))).unwrap_or_default();
        Ok(Config { user: load(text, user), system })
    }

    /// Host nominati nel file, senza i modelli.
    fn names(&self) -> Vec<String> {
        fn walk(lines: &[Line], out: &mut Vec<String>) {
            for l in lines {
                l.files.iter().for_each(|f| walk(f, out));
                for n in l.args.iter().filter(|n| l.key == "host" && !n.is_empty() && !n.contains(['*', '?', '!'])) {
                    if !out.contains(n) {
                        out.push(n.clone());
                    }
                }
            }
        }
        let mut out = vec![];
        walk(&self.user, &mut out);
        out
    }

    /// Le opzioni per `alias`, come `ssh -G`. `user` e `port`: se scritti a mano, vincono.
    pub fn resolve(&self, alias: &str, user: &str, port: &str, me: &str) -> Options {
        let one = [("user", user), ("port", port)].into_iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| (k.into(), v.into())).collect();
        let mut w = Walk { host: alias.into(), original: alias, me, last: false, again: false, out: Options { one, ..Default::default() } };
        for last in [false, true] {
            w.last = last;
            w.run(&self.user, true, false, true);
            w.run(&self.system, true, false, false);
            let real = w.out.get("hostname");
            // Il nome composto non va composto di nuovo nel secondo giro.
            if !last {
                w.host = if real.is_empty() { alias.into() } else { real.replace("%h", alias).replace("%%", "%") };
                let host = w.host.clone();
                w.out.one.insert("hostname".into(), host.replace('%', "%%"));
            }
            if !w.again {
                break;
            }
        }
        let host = w.host.to_lowercase();
        w.out.one.insert("hostname".into(), host);
        w.out
    }
}

/// Connessioni trovate e, per ogni opzione non applicata, gli host che la usano.
#[derive(Default)]
pub struct Found {
    pub sessions: Vec<Session>,
    pub skipped: BTreeMap<String, Vec<String>>,
}

/// "utente@host:porta", con `ssh://` e parentesi per IPv6.
fn target(spec: &str) -> (&str, &str, &str) {
    let spec = spec.strip_prefix("ssh://").unwrap_or(spec).trim_end_matches('/');
    let (user, rest) = spec.rsplit_once('@').unwrap_or(("", spec));
    if let Some((host, after)) = rest.strip_prefix('[').and_then(|r| r.split_once(']')) {
        return (user, host, after.trim_start_matches(':'));
    }
    match rest.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') => (user, h, p),
        _ => (user, rest, ""),
    }
}

/// Secondi scritti come "30", "5m" oppure "1h30m".
fn seconds(text: &str) -> u32 {
    let (mut total, mut n) = (0u32, 0u32);
    for c in text.chars() {
        let unit = match c.to_ascii_lowercase() {
            '0'..='9' => {
                n = n.saturating_mul(10).saturating_add(c as u32 - '0' as u32);
                continue;
            }
            'm' => 60,
            'h' => 3600,
            _ => 1,
        };
        total = total.saturating_add(n.saturating_mul(unit));
        n = 0;
    }
    total.saturating_add(n)
}

/// Un tunnel, e se ascoltava anche su altri indirizzi.
fn tunnel(kind: &str, value: &str) -> Option<(TunnelSpec, bool)> {
    let (listen, to) = value.split_once(' ').unwrap_or((value, ""));
    let (bind, port) = listen.rsplit_once([':', '/']).unwrap_or(("", listen));
    let mut t = TunnelSpec { id: format!("{TUNNEL}{kind}-{listen}"), kind: kind.into(), listen_port: port.parse().ok()?, ..Default::default() };
    if kind != "dynamic" {
        if to.starts_with('/') && kind == "local" {
            t.target_host = to.into();
        } else {
            let (host, port) = to.rsplit_once([':', '/'])?;
            t.target_host = host.trim_matches(['[', ']']).into();
            t.target_port = port.parse().ok()?;
        }
    }
    Some((t, !matches!(bind.trim_matches(['[', ']']), "" | "localhost" | "127.0.0.1" | "::1")))
}

struct Build<'a> {
    config: &'a Config,
    me: &'a str,
    out: Found,
}

impl Build<'_> {
    fn skip(&mut self, what: String, name: &str) {
        self.out.skipped.entry(what).or_default().push(name.into());
    }

    /// Id della connessione per `spec`, creata se manca. `via`: nome del passaggio precedente.
    fn hop(&mut self, spec: &str, via: Option<(&str, &str)>) -> String {
        let name = via.map_or(spec.to_string(), |(before, _)| format!("{spec} via {before}"));
        if let Some(s) = self.out.sessions.iter().find(|s| s.name == name) {
            return s.id.clone();
        }
        let id = uuid::Uuid::new_v4().to_string();
        let at = self.out.sessions.len();
        let s = Session { id: id.clone(), name: name.clone(), folder: FOLDER.into(), linked: true, auth: "auto".into(), ..Default::default() };
        // Subito nell'elenco: due host che passano uno dall'altro non devono girare in tondo.
        self.out.sessions.push(s.clone());
        let (user, alias, port) = target(spec);
        let done = self.fill(s, alias, user, port, via.map(|(_, id)| id));
        self.out.sessions[at] = done;
        id
    }

    fn fill(&mut self, mut s: Session, alias: &str, user: &str, port: &str, via: Option<&str>) -> Session {
        let o = self.config.resolve(alias, user, port, self.me);
        s.host = o.get("hostname").into();
        s.port = o.get("port").parse().unwrap_or(22);
        s.user = if o.get("user").is_empty() { self.me.into() } else { o.get("user").into() };

        let home = dirs::home_dir().unwrap_or_default().display().to_string();
        let port_text = s.port.to_string();
        let path = |text: &str| {
            let mut out = String::new();
            let mut it = text.chars();
            while let Some(c) = it.next() {
                match (c, c == '%') {
                    (_, true) => match it.next() {
                        Some('%') => out.push('%'),
                        Some('d') => out += &home,
                        Some('h') => out += &s.host,
                        Some('n') => out += alias,
                        Some('p') => out += &port_text,
                        Some('r') => out += &s.user,
                        Some('u') => out += self.me,
                        other => out.extend(['%'].into_iter().chain(other)),
                    },
                    _ => out.push(c),
                }
            }
            // ${NOME} di una variabile che esiste.
            while let Some((a, rest)) = out.split_once("${") {
                let Some((name, b)) = rest.split_once('}') else { break };
                let Ok(v) = std::env::var(name) else { break };
                if v.contains("${") {
                    break;
                }
                out = format!("{a}{v}{b}");
            }
            out
        };
        // Tra più chiavi si prende la prima che esiste davvero.
        let pick = |list: &[String]| -> (String, Vec<String>) {
            let mut all: Vec<String> = list.iter().filter(|v| *v != "none").map(|v| path(v)).collect();
            if all.is_empty() {
                return Default::default();
            }
            let first = all.remove(all.iter().position(|p| expand_home(p).exists()).unwrap_or(0));
            (first, all)
        };
        let (key, more) = pick(o.list("identityfile"));
        // Come OpenSSH, un certificato che manca si ignora.
        let (certificate, more_certificates) = match pick(o.list("certificatefile")) {
            (first, mut more) if !first.is_empty() && !expand_home(&first).exists() => {
                more.insert(0, first);
                (String::new(), more)
            }
            found => found,
        };
        s.key_path = key;
        s.certificate = certificate;
        s.agent = match o.get("identityagent") {
            "none" => "none".into(),
            "" | "SSH_AUTH_SOCK" => String::new(),
            a => path(a),
        };
        if !s.key_path.is_empty() {
            s.auth = "key".into();
        } else if o.yes("identitiesonly") {
            // Solo i file di sempre, senza le chiavi dell'agent.
            s.agent = "none".into();
        }
        if matches!(o.get("pubkeyauthentication").to_lowercase().as_str(), "no" | "false") {
            s.auth = "password".into();
        }
        s.x11 = o.yes("forwardx11");
        match o.get("forwardagent") {
            "" | "no" | "false" => {}
            "yes" | "true" => s.agent_forward = true,
            a => {
                s.agent_forward = true;
                if s.agent.is_empty() {
                    s.agent = path(a);
                }
            }
        }
        s.keepalive = seconds(o.get("serveraliveinterval"));
        let mut odd = vec![];
        for v in o.get("setenv").lines() {
            match v.split_once('=') {
                Some(("TERM", t)) => s.term_type = t.into(),
                _ if is_var(v) => s.env_vars.push(v.into()),
                _ => odd.push(format!("SetEnv {v}")),
            }
        }

        let name = s.name.clone();
        for v in more {
            self.skip(format!("IdentityFile {v}"), &name);
        }
        for v in odd {
            self.skip(v, &name);
        }
        for v in more_certificates {
            self.skip(format!("CertificateFile {v}"), &name);
        }
        for (kind, word) in [("local", "LocalForward"), ("remote", "RemoteForward"), ("dynamic", "DynamicForward")] {
            for v in o.list(&word.to_lowercase()) {
                let found = tunnel(kind, v);
                if found.as_ref().is_none_or(|(_, wide)| *wide) {
                    self.skip(format!("{word} {v}"), &name);
                }
                s.tunnels.extend(found.map(|(t, _)| t));
            }
        }
        for w in &o.skipped {
            self.skip(w.clone(), &name);
        }

        if let Some(via) = via {
            // Come `ssh -J a,b`: la strada è già decisa da chi sta prima.
            s.jump = via.into();
            return s;
        }
        match (o.get("proxyjump"), o.get("proxycommand")) {
            ("", "") => {}
            ("none", "") | (_, "none") => s.proxy.kind = "none".into(),
            ("" | "none", c) => s.proxy = Proxy { kind: "command".into(), command: c.into(), ..Default::default() },
            (jumps, _) => {
                let mut before: Option<(String, String)> = None;
                for j in jumps.split(',').map(str::trim).filter(|j| !j.is_empty()) {
                    let id = self.hop(j, before.as_ref().map(|(n, i)| (n.as_str(), i.as_str())));
                    let full = before.map_or(j.to_string(), |(n, _)| format!("{j} via {n}"));
                    before = Some((full, id));
                }
                s.jump = before.map(|(_, id)| id).unwrap_or_default();
            }
        }
        s
    }
}

/// Le connessioni descritte dal file, con i loro jump host.
pub fn sessions(config: &Config, me: &str) -> Found {
    let mut b = Build { config, me, out: Found::default() };
    for name in config.names() {
        b.hop(&name, None);
    }
    b.out
}

fn known<'a>(all: &'a [Session], s: &Session) -> Option<&'a Session> {
    all.iter().find(|a| a.name == s.name && (a.linked || a.folder == FOLDER))
}

/// Allinea le connessioni collegate al file. Ciò che il file non dice (note,
/// etichette, preferiti, colori…) resta della persona. Dice se è cambiato qualcosa.
/// Chi non è più nel file si scollega e basta: può essere un salvataggio a metà, e se
/// torna [`known`] lo ritrova con il suo id.
pub fn follow(all: &mut Vec<Session>, found: Vec<Session>) -> bool {
    let before = serde_json::to_value(&*all).ok();
    let ids: HashMap<String, String> = found.iter().map(|s| (s.id.clone(), known(all, s).map_or(&s.id, |a| &a.id).clone())).collect();
    let mut fresh = vec![];
    for mut s in found {
        s.id = ids[&s.id].clone();
        s.jump = ids.get(&s.jump).cloned().unwrap_or_default();
        let Some(old) = all.iter_mut().find(|a| a.id == s.id) else {
            fresh.push(s);
            continue;
        };
        for t in &mut s.tunnels {
            t.auto_start = old.tunnels.iter().any(|o| o.id == t.id && o.auto_start);
        }
        s.tunnels.extend(old.tunnels.iter().filter(|t| !t.id.starts_with(TUNNEL)).cloned());
        let keep = old.clone();
        *old = Session {
            protocol: keep.protocol, legacy: keep.legacy, tags: keep.tags, env: keep.env, favorite: keep.favorite, notes: keep.notes,
            start_command: keep.start_command, open_with: keep.open_with, scheme: keep.scheme, log: keep.log, versions: keep.versions, history: keep.history, keep: keep.keep, paste_delay: keep.paste_delay,
            baud: keep.baud, data_bits: keep.data_bits, parity: keep.parity, stop_bits: keep.stop_bits, flow: keep.flow,
            ..s
        };
    }
    let here: BTreeSet<&String> = ids.values().collect();
    all.iter_mut().filter(|a| !here.contains(&a.id)).for_each(|a| a.linked = false);
    all.extend(fresh);
    before != serde_json::to_value(&*all).ok()
}

/// Come [`follow`]. Dice anche quali connessioni ora portano a un altro server, o ci arrivano per
/// un'altra strada: la password salvata era per quello di prima, e nemmeno un'identità le segue.
pub fn followed(all: &mut Vec<Session>, found: Vec<Session>, shared: &Shared) -> (bool, Vec<String>) {
    let start = all.clone();
    let changed = follow(all, found);
    let moved: Vec<String> = shared.moved(&start, shared, all).into_keys().collect();
    for s in all.iter_mut().filter(|s| !s.identity.is_empty() && moved.contains(&s.id)) {
        let _ = shared.fill(s);
        s.identity.clear();
    }
    (changed, moved)
}

/// Rilegge il file a intervalli, per tutta la vita dell'app. `read` dice se il
/// catalogo è cambiato; lo stesso problema si racconta una volta sola.
pub async fn watch(every: std::time::Duration, read: impl Fn() -> Res<bool>, tell: impl Fn(Result<(), String>)) {
    let mut last = String::new();
    loop {
        tokio::time::sleep(every).await;
        match tokio::task::block_in_place(&read) {
            Ok(changed) => {
                last.clear();
                if changed {
                    tell(Ok(()));
                }
            }
            Err(e) if e != last => {
                last = e.clone();
                tell(Err(e));
            }
            Err(_) => {}
        }
    }
}

/// Esito mostrato dopo la lettura.
#[derive(Default, Serialize)]
pub struct Report {
    /// Connessioni presenti nel file.
    pub count: usize,
    pub skipped: BTreeMap<String, Vec<String>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str) -> Vec<Session> {
        sessions(&Config::text(text), "me").sessions
    }

    #[test]
    fn importa_ssh_config() {
        let v = found(
            "Host web db\n HostName=%h.example.com\n Port 2222\n ProxyJump bast\nHost bast\n User root\n IdentityFile \"~/.ssh/k 1\"\n\
             Host z\n ProxyJump joe@j.it:99\nHost *\n User x\n",
        );
        let get = |n: &str| v.iter().find(|s| s.name == n).unwrap();
        assert_eq!(v.len(), 5);
        assert_eq!((get("web").host.as_str(), get("web").port, get("web").user.as_str()), ("web.example.com", 2222, "x"));
        assert_eq!(get("db").jump, get("bast").id);
        assert_eq!((get("bast").auth.as_str(), get("bast").key_path.as_str(), get("bast").user.as_str()), ("key", "~/.ssh/k 1", "root"));
        let j = get("joe@j.it:99");
        assert_eq!((j.user.as_str(), j.host.as_str(), j.port), ("joe", "j.it", 99));
        assert_eq!(get("z").jump, j.id);
        let c = crate::store::chain(get("db").clone(), &v).unwrap();
        assert_eq!(c[0].name, "bast");
    }

    #[test]
    fn piu_salti_e_altre_strade() {
        let v = found(
            "Host t\n ProxyJump a,joe@b:23\nHost a\n HostName a.it\nHost c\n ProxyCommand nc -X 5 -x p:1 %h %p # x\n ProxyJump a\n\
             Host n\n ProxyJump none\n ProxyCommand none\nHost x\n ProxyJump y\nHost y\n ProxyJump x\nHost *\n ProxyCommand mai\n",
        );
        let get = |n: &str| v.iter().find(|s| s.name == n).unwrap();
        let names: Vec<_> = crate::store::chain(get("t").clone(), &v).unwrap().into_iter().map(|s| s.host).collect();
        // "a" non ha una strada sua: prende quella di `Host *`.
        assert_eq!((names, get("a").proxy.command.as_str()), (vec!["a.it".into(), "b".to_string(), "t".into()], "mai"));
        assert_eq!((get("c").proxy.command.as_str(), get("c").jump.as_str()), ("nc -X 5 -x p:1 %h %p # x", ""));
        assert_eq!(get("n").proxy.kind, "none");
        assert!(crate::store::chain(get("x").clone(), &v).is_err());
    }

    #[test]
    fn dice_cosa_non_applica() {
        let f = sessions(&Config::text(
            "Host a\n Compression yes\n LocalForward 8080 localhost:80\n LocalForward 0.0.0.0:81 db:5432\n SetEnv TERM=vt100 \"A=b c\"\n\
             Host b\n ServerAliveInterval 1m\nMatch exec \"touch /tmp/mai\"\n User no\n"), "me");
        assert_eq!(f.skipped.keys().collect::<Vec<_>>(), ["Compression", "LocalForward 0.0.0.0:81 db:5432", "Match exec"]);
        assert_eq!(f.skipped["Match exec"], ["a", "b"]);
        let (a, b) = (&f.sessions[0], &f.sessions[1]);
        assert_eq!((a.term_type.as_str(), a.env_vars[0].as_str(), a.tunnels.len(), a.tunnels[0].target_port), ("vt100", "A=b c", 2, 80));
        assert_eq!((b.keepalive, b.user.as_str()), (60, "me"));
    }

    #[test]
    fn segue_il_file_e_rispetta_la_persona() {
        let mut all = vec![Session { id: "mia".into(), name: "web".into(), folder: "Altro".into(), ..Default::default() }];
        assert!(follow(&mut all, found("Host web\n HostName a\n LocalForward 1 x:2\nHost via\nHost db\n ProxyJump via\n")));
        assert_eq!(all.len(), 4);
        let id = all[1].id.clone();
        all[1].notes = "mie".into();
        all[1].versions = "off".into();
        all[1].history = "off".into();
        all[1].keep = true;
        all[1].tunnels[0].auto_start = true;
        all[1].tunnels.push(TunnelSpec { id: "mio".into(), ..Default::default() });
        let next = "Host web\n HostName b\n LocalForward 1 x:2\nHost db\n ProxyJump web\n";
        assert!(follow(&mut all, found(next)));
        assert_eq!((all.len(), all[1].id == id, all[1].host.as_str(), all[1].notes.as_str()), (4, true, "b", "mie"));
        assert_eq!((all[1].versions.as_str(), all[1].history.as_str(), all[1].keep), ("off", "off", true));
        assert!(all[1].tunnels[0].auto_start && all[1].tunnels[1].id == "mio");
        // Quella tolta dal file resta, ma non lo segue più.
        assert_eq!((all[2].name.as_str(), all[2].linked, all[3].linked), ("via", false, true));
        assert_eq!(all[3].jump, id);
        // Stesso file: niente da riscrivere.
        assert!(!follow(&mut all, found(next)));
        assert_eq!((all[0].host.as_str(), all[0].linked), ("", false));
        // Importare una volta sola scollega e aggiunge ciò che manca; un host già presente tiene il suo id.
        all.iter_mut().for_each(|s| s.linked = false);
        use crate::import;
        let new = import::compare(import::ssh_config(sessions(&Config::text("Host web\nHost nuovo\n ProxyJump web\n Compression yes\n"), "me")), &all);
        assert_eq!(new.skipped["Compression"], ["nuovo"]);
        let picks: Vec<_> = new.items.into_iter().filter(|i| i.state == "new").map(|i| import::Pick { session: i.session, into: None }).collect();
        assert_eq!(import::apply(&mut all, picks, &crate::identity::Shared::of(&Default::default(), &Default::default())).unwrap().added.len(), 1);
        assert_eq!((all[4].jump == id, all[4].linked), (true, false));
    }

    /// La password salvata per un nome del file era per l'indirizzo, o la strada, che aveva allora.
    #[test]
    fn un_nome_che_porta_altrove_lascia_la_password() {
        let shared = Shared::of(&serde_json::json!([{ "id": "i", "name": "D", "user": "deploy" }]), &serde_json::json!({}));
        let first = "Host web\n HostName a\nHost via\n HostName v\nHost db\n ProxyJump via\n";
        let mut all = vec![];
        assert_eq!(followed(&mut all, found(first), &shared), (true, vec![]));
        let id = |all: &[Session], n: &str| all.iter().find(|s| s.name == n).unwrap().id.clone();
        let (web, via, db) = (id(&all, "web"), id(&all, "via"), id(&all, "db"));
        // Una connessione della persona passa da un server del file: nemmeno la sua identità cambia strada.
        all.push(Session { id: "mia".into(), name: "mia".into(), host: "m".into(), port: 22, jump: via.clone(), identity: "i".into(), ..Default::default() });
        for (text, want) in [
            (first.to_string(), vec![]),
            (first.replace("HostName a", "HostName a\n User altro\n Compression yes"), vec![]),
            (first.replace("HostName a", "HostName b"), vec![web.clone()]),
            (first.replace("HostName a", "HostName a\n Port 23"), vec![web.clone()]),
            (first.replace("HostName a", "HostName a\n ProxyCommand nc x %h %p"), vec![web.clone()]),
            (first.replace("ProxyJump via", "ProxyJump none"), vec![db.clone()]),
            (first.replace("HostName v", "HostName altro"), vec![via, db, "mia".into()]),
        ] {
            let mut next = all.clone();
            let (_, mut moved) = followed(&mut next, found(&text), &shared);
            let mut want = want;
            (moved.sort(), want.sort());
            assert_eq!(moved, want, "{text}");
            let mine = next.iter().find(|s| s.id == "mia").unwrap();
            assert_eq!((mine.identity.as_str(), mine.user.as_str()), if moved.iter().any(|m| m == "mia") { ("", "deploy") } else { ("i", "") });
        }
        // Sparito e tornato con un altro indirizzo, ha ancora il suo id e non la sua password.
        followed(&mut all, found("Host via\n HostName v\n"), &shared);
        assert_eq!(followed(&mut all, found(&first.replace("HostName a", "HostName b")), &shared).1, [web]);
    }

    #[test]
    fn un_host_che_sparisce_e_torna() {
        let mut all = vec![];
        follow(&mut all, found("Host web\nHost db\n"));
        let id = all[1].id.clone();
        (all[1].notes, all[1].favorite) = ("mie".into(), true);
        all.push(Session { id: "mia".into(), name: "mia".into(), jump: id.clone(), ..Default::default() });
        assert!(follow(&mut all, found("Host web\n")));
        assert_eq!(crate::store::chain(all[2].clone(), &all).unwrap()[0].id, id);
        assert!(!follow(&mut all, found("Host web\n")));
        assert!(follow(&mut all, found("Host web\nHost db\n User io\n")));
        assert_eq!((all.len(), all[1].id == id, all[1].notes.as_str(), all[1].favorite, all[1].linked, all[1].user.as_str()), (3, true, "mie", true, true, "io"));
    }

    #[test]
    fn certificato_che_manca() {
        let d = tempfile::tempdir().unwrap();
        let here = d.path().join("c.pub").display().to_string();
        std::fs::write(&here, "").unwrap();
        let f = sessions(&Config::text(&format!("Host a\n CertificateFile /manca/a.pub\n CertificateFile {here}\nHost b\n CertificateFile /manca/b.pub\n")), "me");
        assert_eq!((f.sessions[0].certificate.as_str(), f.sessions[1].certificate.as_str()), (here.as_str(), ""));
        assert_eq!(f.skipped.keys().collect::<Vec<_>>(), ["CertificateFile /manca/a.pub", "CertificateFile /manca/b.pub"]);
    }

    /// Una voce di SetEnv che non è una variabile non entra, e si dice.
    #[test]
    fn variabili_non_valide() {
        let f = sessions(&Config::text("Host a\n SetEnv -Sid=1 A=2\n"), "me");
        assert_eq!((f.sessions[0].env_vars.as_slice(), f.skipped.keys().next().unwrap().as_str()), (&["A=2".to_string()][..], "SetEnv -Sid=1"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn il_file_cambia_e_le_connessioni_lo_seguono() {
        use std::sync::{Arc, Mutex};
        let d = tempfile::tempdir().unwrap();
        let (f, inner) = (d.path().join("config"), d.path().join("altro"));
        std::fs::write(&f, format!("Include {}\n", inner.display())).unwrap();
        std::fs::write(&inner, "Host web\n HostName a\n").unwrap();
        let all = Arc::new(Mutex::new(vec![]));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let (a, path) = (all.clone(), f.clone());
        let task = tokio::spawn(watch(
            std::time::Duration::from_millis(20),
            move || Ok(follow(&mut a.lock().unwrap(), sessions(&Config::read(&path, None)?, "me").sessions)),
            move |e| drop(tx.send(e)),
        ));
        assert!(rx.recv().await.unwrap().is_ok());
        // Conta anche un file incluso, e il file non viene mai riscritto.
        std::fs::write(&inner, "Host web\n HostName b\nHost db\n").unwrap();
        assert!(rx.recv().await.unwrap().is_ok());
        let hosts: Vec<_> = all.lock().unwrap().iter().map(|s| s.host.clone()).collect();
        assert_eq!(hosts, ["b", "db"]);
        std::fs::remove_file(&f).unwrap();
        assert!(rx.recv().await.unwrap().is_err());
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        assert!(rx.try_recv().is_err() && all.lock().unwrap().len() == 2);
        task.abort();
    }

    #[test]
    fn include_senza_fine() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("c");
        std::fs::write(&f, "Include c\nHost a\n").unwrap();
        assert_eq!(sessions(&Config::read(&f, None).unwrap(), "me").sessions.len(), 1);
        assert!(Config::read(&d.path().join("x"), None).is_err());
    }

    /// Gli stessi file letti da OpenSSH e da qui devono dire la stessa cosa.
    #[cfg(unix)]
    #[test]
    fn come_ssh_g() {
        let d = tempfile::tempdir().unwrap();
        let p = |n: &str| d.path().join(n);
        std::fs::create_dir(p("conf.d")).unwrap();
        std::fs::write(p("conf.d/20-b"), "Host inc\n Port 21\n User secondo\nHost *\n ServerAliveInterval 77\n").unwrap();
        std::fs::write(p("conf.d/10-a"), "Host inc\n Port 20\n").unwrap();
        std::fs::write(p("conf.d/.nascosto"), "Host *\n Port 1\n").unwrap();
        std::fs::write(p("solo"), "User dentro\nHost web\n Port 5\n").unwrap();
        let dir = d.path().display();
        let files = [
            "User primo\nHost *.it !no.it\n Port 24\nHost *\n Port 25\n User ultimo\n".to_string(),
            "Host web\n HostName %h.example.com\n User=\"io e te\"\n IdentityFile ~/.ssh/a\n IdentityFile ~/.ssh/b\nHost w?b db\n HostName altro\n Port = 2200\n IdentityFile ~/.ssh/c\n IdentityFile ~/.ssh/a\n".into(),
            format!("Include {dir}/conf.d/*\nHost inc\n User tardi\nHost web\n Include {dir}/solo\n Compression yes\nHost db\n Include {dir}/solo {dir}/manca\nMatch all\n User fine\n"),
            "Host web\n HostName web.lan\n User ada\nMatch host web.lan user ada\n Port 1000\nMatch host web\n Port 1001\nMatch originalhost web,db !user ada\n Port 1002\nMatch user !ada,*\n ForwardAgent yes\nMatch all\n Port 1003\n".into(),
            "Host web\n HostName a.lan\nHost a.lan\n User finale\nMatch final host *.lan\n Port 9\nMatch !final all\n ServerAliveInterval 5\n".into(),
            "Host web\n ProxyJump a,io@b:23\n ProxyCommand nc %h %p\nHost db\n ProxyCommand sh -c \"x '%h'\"  # y\n ProxyJump a\nHost *.it\n ProxyJump none\nHost *\n ProxyCommand mai %h\n".into(),
            "Host web\n SetEnv A=1 \"B=due parole\"\n SetEnv C=3\n IdentitiesOnly yes\n IdentityAgent /tmp/x.sock\n CertificateFile ~/.ssh/a-cert.pub\n ForwardX11 yes\n ForwardAgent no\n PubkeyAuthentication no\nHost *\n SetEnv D=4\n ServerAliveInterval 1m30s\n CertificateFile ~/.ssh/b-cert.pub\n".into(),
            "Host web\n LocalForward 8080 localhost:80\n LocalForward 127.0.0.1:81 db.lan:5432\n RemoteForward 9000 localhost:3000\n DynamicForward 1080\n LocalForward 8080 localhost:80\n".into(),
            "host WEB web\n\tuser   tab\t# commento\n   PORT 3\nHost \"db\" 'inc'\n User \"a\\\"b\"\n".into(),
        ];
        let squash = |t: &str| t.replace(['[', ']'], "");
        let mut seen = 0;
        for text in &files {
            std::fs::write(p("config"), text).unwrap();
            let config = Config::read(&p("config"), None).unwrap();
            for host in ["web", "db", "inc", "x.it", "no.it", "WEB"] {
                let out = std::process::Command::new("ssh").arg("-G").arg("-F").arg(p("config")).arg(host).output().unwrap();
                assert!(out.status.success(), "{text}\n{}", String::from_utf8_lossy(&out.stderr));
                let out = String::from_utf8(out.stdout).unwrap();
                let all = |k: &str| out.lines().filter_map(|l| l.strip_prefix(k)?.strip_prefix(' ')).map(squash).collect::<Vec<_>>();
                let o = config.resolve(host, "", "", &local_user());
                for (k, default) in [
                    ("hostname", host), ("user", &*local_user()), ("port", "22"), ("identitiesonly", "no"), ("identityagent", ""), ("proxyjump", ""),
                    ("proxycommand", ""), ("forwardx11", "no"), ("forwardagent", "no"), ("serveraliveinterval", "0"), ("pubkeyauthentication", "true"),
                ] {
                    let mut mine = if o.get(k).is_empty() { default.to_string() } else { o.get(k).to_string() };
                    if k == "serveraliveinterval" {
                        mine = seconds(&mine).to_string();
                    }
                    let mut theirs = all(k).first().cloned().unwrap_or_default();
                    // Dopo "ProxyJump none" alcune versioni ignorano ProxyCommand, altre più vecchie e più nuove no.
                    if k == "proxycommand" && o.get("proxyjump") == "none" && theirs.is_empty() {
                        mine.clear();
                    }
                    // "none" non viene stampato; sì e no cambiano nome da una versione all'altra.
                    if mine == "none" && theirs.is_empty() {
                        mine.clear();
                    }
                    for v in [&mut mine, &mut theirs] {
                        *v = match v.as_str() { "true" => "yes".into(), "false" => "no".into(), _ => std::mem::take(v) };
                    }
                    assert_eq!(mine, theirs, "{k} di {host} in\n{text}");
                    seen += 1;
                }
                assert_eq!(o.get("setenv").lines().collect::<Vec<_>>(), all("setenv"), "setenv di {host} in\n{text}");
                for k in MANY {
                    // Senza chiavi indicate OpenSSH elenca le sue.
                    if k != "identityfile" || !o.list(k).is_empty() {
                        assert_eq!(o.list(k).iter().map(|v| squash(v)).collect::<Vec<_>>(), all(k), "{k} di {host} in\n{text}");
                    }
                }
            }
        }
        assert_eq!(seen, files.len() * 6 * 11);
    }
}
