//! Connessioni dai file esportati da altri programmi: prima si leggono e si
//! confrontano con il catalogo, poi si aggiungono solo quelle scelte.
//! Le password presenti nei file si contano e basta: non si leggono né si decifrano.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::backup::clean;
use crate::config;
use crate::identity::{self, Shared, ACCESS, NONE};
use crate::proxy::Proxy;
use crate::ssh::{err, expand_home, Res};
use crate::store::{is_var, Session};
use crate::tunnel::TunnelSpec;

#[derive(Debug, Serialize)]
pub struct Item {
    /// Con l'id che ha nel file; `jump` punta a un altro id del file o del catalogo.
    pub session: Session,
    /// "new", "same" oppure "different"
    pub state: &'static str,
    /// La connessione del catalogo a cui corrisponde.
    pub existing: Option<String>,
    /// Campi diversi da quella del catalogo.
    pub changes: Vec<&'static str>,
    /// Che cosa mancherà per collegarsi: "", "password" oppure "key"
    pub needs: &'static str,
    /// Ciò che non si è potuto portare.
    pub note: String,
}

#[derive(Debug, Serialize)]
pub struct Problem {
    pub file: String,
    /// Zero se riguarda tutto il file.
    pub line: usize,
    pub name: String,
    pub reason: String,
}

#[derive(Debug, Default, Serialize)]
pub struct Found {
    pub items: Vec<Item>,
    pub problems: Vec<Problem>,
    /// Connessioni che nel file hanno una password.
    pub passwords: usize,
    /// Opzioni di ssh_config che l'app non applica, con i loro host.
    pub skipped: BTreeMap<String, Vec<String>>,
}

/// `into`: connessione del catalogo da aggiornare; assente = nuova.
#[derive(Deserialize)]
pub struct Pick {
    pub session: Session,
    pub into: Option<String>,
}

/// Ciò che serve per tornare a prima dell'importazione.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Undo {
    pub added: Vec<Session>,
    before: Vec<Session>,
    after: Vec<Session>,
    /// Connessioni che ora portano a un altro computer, con il luogo di prima: vedi [`Shared::moved`].
    #[serde(default)]
    pub moved: BTreeMap<String, String>,
}

const MAX: u64 = 20 << 20;

// ---- raccolta ----

/// Ciò che si è letto finora di un file.
pub(crate) struct Reader<'a> {
    pub file: &'a str,
    pub out: &'a mut Found,
}

impl Reader<'_> {
    pub fn problem(&mut self, line: usize, name: &str, reason: impl Into<String>) {
        self.out.problems.push(Problem { file: self.file.into(), line, name: name.into(), reason: reason.into() });
    }

    /// Una connessione buona entra nell'elenco, le altre tra i problemi.
    pub fn add(&mut self, line: usize, s: Session, note: String) {
        let name = if s.name.is_empty() { s.host.clone() } else { s.name.clone() };
        match check(s) {
            Ok(session) => self.out.items.push(Item { needs: needs(&session), session, state: "new", existing: None, changes: vec![], note }),
            Err(e) => self.problem(line, &name, e),
        }
    }
}

/// Gli stessi valori di partenza di una connessione nuova.
pub(crate) fn blank(protocol: &str) -> Session {
    let port = match protocol {
        "telnet" => 23,
        "vnc" => 5900,
        "rdp" => 3389,
        "serial" => 0,
        "s3" | "webdav" => 443,
        "ftp" => 21,
        _ => 22,
    };
    Session {
        protocol: protocol.into(),
        id: uuid::Uuid::new_v4().to_string(),
        port,
        auth: "auto".into(),
        baud: 115200,
        data_bits: 8,
        stop_bits: 1,
        ..Default::default()
    }
}

/// Sistema e controlla ciò che arriva da fuori.
fn check(mut s: Session) -> Res<Session> {
    if s.protocol.is_empty() {
        s.protocol = "ssh".into();
    }
    if !["ssh", "telnet", "serial", "vnc", "rdp", "s3", "webdav", "ftp"].contains(&s.protocol.as_str()) {
        return Err(format!("Protocollo non gestito: {}", s.protocol));
    }
    s.host = s.host.trim().into();
    s.user = s.user.trim().into();
    if s.host.is_empty() {
        return Err("Manca l'indirizzo".into());
    }
    if s.protocol != "serial" {
        if let Some((user, host)) = s.host.clone().rsplit_once('@') {
            if s.user.is_empty() {
                s.user = user.into();
            }
            s.host = host.into();
        }
        s.host = s.host.trim_start_matches('[').trim_end_matches(']').into();
        // Un trattino iniziale verrebbe letto come opzione da altri programmi.
        if s.host.is_empty() || s.host.starts_with('-') || !s.host.chars().all(|c| c.is_alphanumeric() || ".-_:%".contains(c)) {
            return Err(format!("Indirizzo non valido: {}", s.host));
        }
        if s.port == 0 {
            return Err("Porta non valida: 0".into());
        }
    }
    if s.user.starts_with('-') || [&s.host, &s.user, &s.name, &s.folder, &s.key_path, &s.start_command, &s.base, &s.region].iter().any(|t| t.chars().any(char::is_control)) {
        return Err("Contiene caratteri non ammessi".into());
    }
    // Nemmeno ciò che non si vedrebbe nell'anteprima e nella domanda prima di eseguirlo.
    for text in [&mut s.start_command, &mut s.proxy.command].into_iter().chain(&mut s.env_vars) {
        *text = clean(text);
    }
    if s.proxy.command.contains('\n') {
        return Err("Contiene caratteri non ammessi".into());
    }
    if let Some(v) = s.env_vars.iter().find(|v| !is_var(v)) {
        return Err(format!("Variabile d'ambiente non valida: {v}"));
    }
    if !s.key_path.is_empty() && s.protocol == "ssh" && s.auth == "auto" {
        s.auth = "key".into();
    }
    // Le connessioni salvate dalle prime versioni non hanno questi numeri.
    s.data_bits = if s.data_bits == 0 { 8 } else { s.data_bits };
    s.stop_bits = s.stop_bits.max(1);
    // Un file ricevuto da altri non deve far partire connessioni all'avvio.
    s.tunnels.iter_mut().for_each(|t| t.auto_start = false);
    // Né abbassare le difese: la compatibilità la accende solo la persona.
    s.legacy = false;
    // E anche una connessione in chiaro.
    if s.tls != "implicit" {
        s.tls.clear();
    }
    s.linked = false;
    s.team.clear();
    s.share_clipboard = false;
    // Né scegliere un altro programma di questo computer.
    s.viewer.clear();
    // Né decidere che cosa si conserva qui; un "mai" toglie e basta.
    for keep in [&mut s.history, &mut s.log] {
        if keep != "off" {
            keep.clear();
        }
    }
    s.versions.clear();
    // Né usare le identità di qui, che possono avere una password: chi le vuole le sceglie dopo.
    s.identity.clear();
    s.folder = s.folder.split('/').map(str::trim).filter(|p| !p.is_empty()).collect::<Vec<_>>().join("/");
    Ok(s)
}

fn needs(s: &Session) -> &'static str {
    match s.protocol.as_str() {
        "ssh" if s.auth == "agent" => "",
        "ssh" if s.auth == "key" => if expand_home(&s.key_path).is_file() { "" } else { "key" },
        "ssh" | "vnc" | "rdp" | "s3" => "password",
        "webdav" | "ftp" if !s.user.is_empty() => "password",
        _ => "",
    }
}

pub(crate) fn port(text: &str, default: u16) -> Res<u16> {
    match text.trim() {
        "" => Ok(default),
        t => t.parse().ok().filter(|p| *p != 0).ok_or_else(|| format!("Porta non valida: {t}")),
    }
}

fn through(host: &str) -> String {
    format!("Passa da un altro server ({host}): indicalo tu in Modifica, Avanzate")
}

// ---- lettura dei file ----

pub fn files(paths: &[PathBuf]) -> Found {
    let mut out = Found::default();
    for path in paths {
        let file = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let data = match std::fs::metadata(path).map_err(err) {
            Ok(m) if m.len() > MAX => Err("File troppo grande (massimo 20 MB)".to_string()),
            Ok(_) => std::fs::read(path).map_err(err),
            Err(e) => Err(e),
        };
        let mut r = Reader { file: &file, out: &mut out };
        match data {
            Ok(d) => read(&mut r, path, &decode(&d)),
            Err(e) => r.problem(0, "", e),
        }
    }
    out
}

/// Un elenco che non viene da un file scelto qui. `file` è il nome che si mostra, anche vuoto.
pub fn text(file: &str, data: &[u8]) -> Found {
    let read = |path: &str| {
        let mut out = Found::default();
        read(&mut Reader { file, out: &mut out }, Path::new(path), &decode(data));
        out
    };
    let out = read(file);
    // Un indirizzo o un comando non dicono che è una tabella.
    let table = out.problems.first().is_some_and(|p| p.reason == "Formato non riconosciuto");
    if table { Some(read("elenco.csv")).filter(|t| !t.items.is_empty()).unwrap_or(out) } else { out }
}

pub fn ssh_config(found: config::Found) -> Found {
    let mut out = Found::default();
    hosts(&mut Reader { file: "config", out: &mut out }, found);
    out
}

fn hosts(r: &mut Reader, found: config::Found) {
    found.sessions.into_iter().for_each(|s| r.add(0, s, String::new()));
    for (what, mut hosts) in found.skipped {
        r.out.skipped.entry(what).or_default().append(&mut hosts);
    }
}

/// Su Windows si usa ancora UTF-16; i file vecchi non sono nemmeno Unicode.
pub(crate) fn decode(data: &[u8]) -> String {
    let wide = |f: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = data[2..].chunks_exact(2).map(|c| f([c[0], c[1]])).collect();
        String::from_utf16_lossy(&units)
    };
    match data {
        [0xff, 0xfe, ..] => wide(u16::from_le_bytes),
        [0xfe, 0xff, ..] => wide(u16::from_be_bytes),
        _ => std::str::from_utf8(data).map_or_else(|_| data.iter().map(|&b| b as char).collect(), |t| t.trim_start_matches('\u{feff}').into()),
    }
}

/// Il formato si riconosce dal contenuto: i nomi dei file li sceglie chi esporta.
fn read(r: &mut Reader, path: &Path, text: &str) {
    let start = text.trim_start();
    let has = |f: fn(&str) -> bool| text.lines().any(|l| f(l.trim_start()));
    let ext = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    let (found, before) = (r.out.items.len(), r.out.problems.len());
    if start.starts_with(r"Windows Registry Editor") || start.starts_with("REGEDIT4") {
        putty(r, text);
    } else if start.starts_with('<') {
        filezilla(r, text);
    } else if has(|l| l.starts_with("[remmina]")) {
        remmina(r, text);
    } else if has(|l| l.starts_with("[Sessions\\")) {
        winscp(r, text);
    } else if start.starts_with(['[', '{']) {
        own(r, text);
    } else if ["csv", "tsv", "txt"].contains(&ext.as_str()) {
        csv(r, text);
    } else if has(|l| l.to_lowercase().starts_with("host ")) {
        hosts(r, config::sessions(&config::Config::text(text), ""));
        // Un file ricevuto da altri non ne fa leggere altri di questo computer.
        if has(|l| l.to_lowercase().starts_with("include ")) {
            r.out.skipped.entry("Include".into()).or_default().push(r.file.into());
        }
    } else {
        return r.problem(0, "", "Formato non riconosciuto");
    }
    if r.out.items.len() == found && r.out.problems.len() == before {
        r.problem(0, "", "Il file non contiene connessioni");
    }
}

/// Il file "Esporta sessioni", o la parte con le sessioni di "Esporta tutto".
fn own(r: &mut Reader, text: &str) {
    let v: Value = match serde_json::from_str(text) {
        Ok(v) => v,
        Err(e) => return r.problem(e.line(), "", "Il file è danneggiato"),
    };
    let Some(list) = v.as_array().or_else(|| v.get("sessions")?.as_array()) else {
        return r.problem(0, "", "Il file non contiene connessioni");
    };
    let mut good = vec![];
    for mut x in list.iter().cloned() {
        // Un elenco scritto a mano può dire solo dove sono i server.
        if let Some(o) = x.as_object_mut().filter(|o| !o.contains_key("port")) {
            let kind = o.get("protocol").and_then(Value::as_str).unwrap_or("ssh");
            o.insert("port".into(), blank(kind).port.into());
        }
        let name = x.get("name").and_then(Value::as_str).unwrap_or_default();
        match Session::deserialize(&x) {
            Ok(s) => good.push(s),
            Err(_) => r.problem(0, name, "Contiene valori non validi"),
        }
    }
    // Di "Esporta tutto" entrano solo le connessioni: portano con sé ciò che davano identità e cartelle del file.
    let part = |name| v.get(name).cloned().unwrap_or_default();
    let mut settings = part("settings");
    identity::migrate(&mut settings);
    Shared::of(&part("identities"), &settings).spell(&mut good);
    for mut s in good {
        if s.id.is_empty() || r.out.items.iter().any(|i| i.session.id == s.id) {
            s.id = uuid::Uuid::new_v4().to_string();
        }
        r.add(0, s, String::new());
    }
}

// ---- file a sezioni: PuTTY, WinSCP e Remmina ----

struct Section {
    name: String,
    line: usize,
    /// Nomi in minuscolo.
    values: HashMap<String, String>,
    /// Righe che non si capiscono.
    bad: Vec<usize>,
}

impl Section {
    fn get(&self, key: &str) -> &str {
        self.values.get(key).map_or("", String::as_str).trim()
    }

    fn on(&self, key: &str) -> bool {
        !matches!(self.get(key), "" | "0")
    }

    /// C'è una password? Il valore non serve a nulla.
    fn secret(&self) -> bool {
        const KEYS: [&str; 9] = [
            "password", "passwordplain", "tunnelpassword", "tunnelpasswordplain", "proxypassword", "ssh_password", "ssh_passphrase",
            "ssh_tunnel_password", "ssh_tunnel_passphrase",
        ];
        KEYS.iter().any(|k| !self.get(k).is_empty())
    }
}

fn sections(text: &str, registry: bool) -> Vec<Section> {
    let mut out: Vec<Section> = vec![];
    // Nel registro un valore lungo continua sulla riga dopo.
    let mut more = false;
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        let skip = std::mem::replace(&mut more, registry && line.ends_with('\\'));
        if skip || line.is_empty() || line.starts_with([';', '#']) {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            out.push(Section { name: name.into(), line: i + 1, values: HashMap::new(), bad: vec![] });
            continue;
        }
        let Some(s) = out.last_mut() else { continue };
        let pair = if registry { registry_value(line) } else { line.split_once('=').map(|(k, v)| (k.trim().to_string(), v.trim().to_string())) };
        match pair {
            Some((k, v)) => drop(s.values.insert(k.to_lowercase(), v)),
            None => s.bad.push(i + 1),
        }
    }
    out
}

/// `"Nome"="testo"` oppure `"Nome"=dword:00000016`, che diventa un numero decimale.
fn registry_value(line: &str) -> Option<(String, String)> {
    fn quoted(t: &str) -> Option<(String, &str)> {
        let (mut out, mut chars) = (String::new(), t.strip_prefix('"')?.char_indices());
        while let Some((i, c)) = chars.next() {
            match c {
                '"' => return Some((out, &t[i + 2..])),
                '\\' => out.push(chars.next()?.1),
                c => out.push(c),
            }
        }
        None
    }
    let (key, rest) = quoted(line)?;
    let value = rest.trim_start().strip_prefix('=')?;
    Some(match value.strip_prefix("dword:") {
        Some(n) => (key, u32::from_str_radix(n.trim(), 16).ok()?.to_string()),
        // Gli altri tipi non servono.
        None if value.starts_with("hex") => (key, String::new()),
        None => (key, quoted(value)?.0),
    })
}

/// `%20` e simili.
fn percent(text: &str) -> String {
    let (b, mut out, mut i) = (text.as_bytes(), vec![], 0);
    while i < b.len() {
        let code = (b[i] == b'%').then(|| text.get(i + 1..i + 3)).flatten().and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(code.unwrap_or(b[i]));
        i += if code.is_some() { 3 } else { 1 };
    }
    decode(&out)
}

fn bad_lines(r: &mut Reader, s: &Section, name: &str) {
    s.bad.iter().for_each(|&l| r.problem(l, name, "Riga non leggibile: il resto della connessione è stato letto"));
}

/// Esportazione della chiave di registro in cui PuTTY tiene le sessioni.
fn putty(r: &mut Reader, text: &str) {
    for s in sections(text, true) {
        let Some((_, name)) = s.name.split_once("\\PuTTY\\Sessions\\") else { continue };
        let name = percent(name);
        // Il modello delle sessioni nuove non è una connessione.
        if name == r"Default Settings" && s.get("hostname").is_empty() {
            continue;
        }
        bad_lines(r, &s, &name);
        r.out.passwords += usize::from(s.secret());
        let kind = if s.get("protocol").is_empty() { "ssh" } else { s.get("protocol") };
        let mut x = Session { name: name.clone(), ..blank(kind) };
        if kind == "serial" {
            x.host = s.get("serialline").into();
            x.baud = s.get("serialspeed").parse().unwrap_or(9600);
            x.data_bits = s.get("serialdatabits").parse().unwrap_or(8);
            // PuTTY conta i mezzi bit di stop.
            x.stop_bits = if s.get("serialstophalfbits") == "4" { 2 } else { 1 };
            x.parity = match s.get("serialparity") { "1" => "odd", "2" => "even", _ => "" }.into();
            x.flow = match s.get("serialflowcontrol") { "1" => "xonxoff", "2" => "rtscts", _ => "" }.into();
            r.add(s.line, x, String::new());
            continue;
        }
        x.host = s.get("hostname").into();
        x.port = match port(s.get("portnumber"), x.port) {
            Ok(p) => p,
            Err(e) => { r.problem(s.line, &name, e); continue }
        };
        x.user = s.get("username").into();
        if kind == "ssh" {
            x.key_path = s.get("publickeyfile").into();
            (x.x11, x.agent_forward) = (s.on("x11forward"), s.on("agentfwd"));
            x.tunnels = s.get("portforwardings").split(',').filter_map(forward).collect();
        }
        let note = if s.on("proxymethod") { through(s.get("proxyhost")) } else { String::new() };
        r.add(s.line, x, note);
    }
}

/// `L8080=localhost:80`, `R9000=localhost:9000` oppure `D1080`. Prima della porta
/// può esserci l'indirizzo su cui ascoltare, che qui è sempre questo computer.
fn forward(text: &str) -> Option<TunnelSpec> {
    let text = text.trim().trim_start_matches(['4', '6']);
    let (from, to) = text.split_once('=').unwrap_or((text, ""));
    let kind = match from.chars().next()? { 'L' => "local", 'R' => "remote", 'D' => "dynamic", _ => return None };
    let listen = from[1..].rsplit(':').next()?.parse().ok()?;
    let (host, port) = if kind == "dynamic" { ("", 0) } else { to.rsplit_once(':').and_then(|(h, p)| Some((h, p.parse().ok()?)))? };
    Some(TunnelSpec { id: uuid::Uuid::new_v4().to_string(), kind: kind.into(), listen_port: listen, target_host: host.into(), target_port: port, auto_start: false })
}

fn winscp(r: &mut Reader, text: &str) {
    for s in sections(text, false) {
        let Some(name) = s.name.strip_prefix("Sessions\\") else { continue };
        let (folder, name) = name.rsplit_once('/').unwrap_or(("", name));
        let (folder, name) = (percent(folder), percent(name));
        if name == r"Default Settings" {
            continue;
        }
        bad_lines(r, &s, &name);
        r.out.passwords += usize::from(s.secret());
        // Oltre a SCP e SFTP gestisce anche FTP, WebDAV e S3.
        let other = match s.get("fsprotocol") { "5" => "FTP", "6" => "WebDAV", "7" => "S3", _ => "" };
        if !other.is_empty() {
            r.problem(s.line, &name, format!("Protocollo non gestito: {other}"));
            continue;
        }
        let port = match port(s.get("portnumber"), 22) {
            Ok(p) => p,
            Err(e) => { r.problem(s.line, &name, e); continue }
        };
        let value = |k| percent(s.get(k));
        let x = Session {
            name, folder, port, host: value("hostname"), user: value("username"), key_path: value("publickeyfile"), open_with: "files".into(), ..blank("ssh")
        };
        let hop = if s.on("tunnel") { value("tunnelhostname") } else if s.on("proxymethod") { value("proxyhost") } else { String::new() };
        r.add(s.line, x, if hop.is_empty() { hop } else { through(&hop) });
    }
}

/// Un file per connessione.
fn remmina(r: &mut Reader, text: &str) {
    for s in sections(text, false).into_iter().filter(|s| s.name == "remmina") {
        let name = s.get("name").to_string();
        bad_lines(r, &s, &name);
        r.out.passwords += usize::from(s.secret());
        let kind = match s.get("protocol") { "SSH" | "SFTP" => "ssh", "VNC" => "vnc", "RDP" => "rdp", other => {
            r.problem(s.line, &name, format!("Protocollo non gestito: {other}"));
            continue;
        } };
        let mut x = Session { name: name.clone(), folder: s.get("group").into(), ..blank(kind) };
        // "host:porta"; un indirizzo IPv6 con la porta sta tra parentesi.
        let server = s.get("server");
        let (host, number) = match server.rsplit_once(':') {
            Some((h, p)) if !h.contains(':') || h.ends_with(']') => (h, p),
            _ => (server, ""),
        };
        x.host = host.into();
        x.port = match port(number, x.port) {
            Ok(p) => p,
            Err(e) => { r.problem(s.line, &name, e); continue }
        };
        let either = |a, b| if s.get(a).is_empty() { s.get(b) } else { s.get(a) }.to_string();
        if kind == "ssh" {
            x.user = either("ssh_username", "username");
            x.key_path = either("ssh_privatekey", "privatekey");
            if s.get("protocol") == "SFTP" {
                x.open_with = "files".into();
            }
        } else {
            x.user = s.get("username").into();
        }
        let hop = s.on("ssh_tunnel_enabled") || (kind != "ssh" && s.on("ssh_enabled"));
        r.add(s.line, x, if hop { through(&either("ssh_tunnel_server", "ssh_server")) } else { String::new() });
    }
}

// ---- FileZilla ----

enum Xml {
    Open(String),
    Close(String),
    Text(String),
}

/// Quanto basta per un elenco di siti: elementi e testo, senza attributi.
fn xml(text: &str) -> Vec<(usize, Xml)> {
    let (mut out, mut rest, mut line) = (vec![], text, 1);
    while !rest.is_empty() {
        let (event, len) = if let Some(t) = rest.strip_prefix("<![CDATA[") {
            let n = t.find("]]>").unwrap_or(t.len());
            (Some(Xml::Text(t[..n].into())), (n + 12).min(rest.len()))
        } else if rest.starts_with("<!--") {
            (None, rest.find("-->").map_or(rest.len(), |n| n + 3))
        } else if rest.starts_with('<') {
            // Un "<" prima della fine: il tag è rotto, si riparte da quello dopo.
            let end = rest[1..].find(['>', '<']).map_or(rest.len(), |n| n + 1);
            let whole = rest[end..].starts_with('>');
            let tag = &rest[1..end];
            let name = |t: &str| t.split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or_default().to_string();
            let event = match tag.chars().next() {
                _ if !whole => None,
                Some('/') => Some(Xml::Close(name(&tag[1..]))),
                Some('?' | '!') | None => None,
                _ if tag.ends_with('/') => None,
                _ => Some(Xml::Open(name(tag))),
            };
            (event, end + usize::from(whole))
        } else {
            let n = rest.find('<').unwrap_or(rest.len());
            (Some(Xml::Text(entities(&rest[..n]))), n)
        };
        if let Some(e) = event {
            out.push((line, e));
        }
        line += rest[..len].matches('\n').count();
        rest = &rest[len..];
    }
    out
}

fn entities(text: &str) -> String {
    let (mut out, mut rest) = (String::new(), text);
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let end = rest.find(';').unwrap_or(0);
        let c = match rest.get(1..end).unwrap_or_default() {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            n => match n.strip_prefix("#x") {
                Some(h) => u32::from_str_radix(h, 16).ok().and_then(char::from_u32),
                None => n.strip_prefix('#').and_then(|d| d.parse().ok()).and_then(char::from_u32),
            },
        };
        out.push(c.unwrap_or('&'));
        rest = &rest[if c.is_some() { end + 1 } else { 1 }..];
    }
    out + rest
}

fn filezilla(r: &mut Reader, text: &str) {
    /// Un sito mentre lo si legge: elemento e testo.
    type Site = (usize, HashMap<String, String>);
    fn close(r: &mut Reader, folders: &[String], site: Option<Site>, whole: bool) {
        let Some((line, v)) = site else { return };
        let get = |k: &str| v.get(k).map_or("", |t| t.trim());
        let name = if get("Name").is_empty() { get("Server") } else { get("Name") };
        r.out.passwords += usize::from(!get("Pass").is_empty());
        if !whole {
            return r.problem(line, name, "La connessione non è scritta per intero");
        }
        match get("Protocol") {
            "1" => {}
            "0" | "3" | "4" | "6" => return r.problem(line, name, "Protocollo non gestito: FTP"),
            other => return r.problem(line, name, format!("Protocollo non gestito: {other}")),
        }
        let port = match port(get("Port"), 22) {
            Ok(p) => p,
            Err(e) => return r.problem(line, name, e),
        };
        let x = Session {
            name: name.into(), folder: folders.join("/"), host: get("Host").into(), port, user: get("User").into(), key_path: get("Keyfile").into(),
            notes: get("Comments").into(), open_with: "files".into(), ..blank("ssh")
        };
        r.add(line, x, String::new());
    }
    let mut folders: Vec<String> = vec![];
    // Elemento in cui ci si trova: il testo appartiene a lui.
    let mut path: Vec<String> = vec![];
    let mut site: Option<Site> = None;
    for (line, event) in xml(text) {
        match event {
            Xml::Open(n) => {
                match n.as_str() {
                    "Folder" => folders.push(String::new()),
                    "Server" => {
                        // Il sito di prima non è mai finito.
                        close(r, &folders, site.take(), false);
                        site = Some((line, HashMap::new()));
                    }
                    _ => {}
                }
                path.push(n);
            }
            Xml::Text(t) => match (path.last(), &mut site) {
                (Some(n), Some((_, v))) => v.entry(n.clone()).or_default().push_str(&t),
                (Some(n), None) if n == "Folder" => {
                    if let Some(f) = folders.last_mut().filter(|f| f.is_empty()) {
                        *f = t.trim().replace('/', "-");
                    }
                }
                _ => {}
            },
            Xml::Close(n) => {
                // Una chiusura senza apertura si ignora.
                let Some(at) = path.iter().rposition(|p| *p == n) else { continue };
                let closed = path.split_off(at);
                if closed.iter().any(|p| p == "Server") {
                    close(r, &folders, site.take(), n == "Server");
                }
                let gone = closed.iter().filter(|p| *p == "Folder").count();
                folders.truncate(folders.len() - gone);
            }
        }
    }
    close(r, &folders, site, false);
}

// ---- CSV ----

/// Colonne riconosciute, con i nomi più comuni in italiano e in inglese.
const COLUMNS: [(&str, &[&str]); 10] = [
    ("name", &["name", "nome", "label", "title", "titolo"]),
    ("host", &["host", "hostname", "address", "indirizzo", "server", "ip"]),
    ("port", &["port", "porta"]),
    ("user", &["user", "username", "utente", "login"]),
    ("protocol", &["protocol", "protocollo", "type", "tipo"]),
    ("folder", &["folder", "cartella", "group", "gruppo"]),
    ("key", &["key", "keyfile", "chiave", r"private key", r"chiave privata"]),
    ("tags", &["tags", "etichette"]),
    ("notes", &["notes", "note", "comment", "comments", "commenti", "description", "descrizione"]),
    ("password", &["password", "pass"]),
];

/// Una riga, che tra virgolette può andare a capo, e ciò che resta. `None`: virgolette mai chiuse.
fn record(text: &str, sep: char) -> Option<(Vec<String>, &str)> {
    let (mut row, mut cell, mut quoted) = (vec![], String::new(), false);
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' if quoted && chars.peek().is_some_and(|x| x.1 == '"') => {
                chars.next();
                cell.push('"');
            }
            '"' if quoted => quoted = false,
            '"' if cell.trim().is_empty() => {
                quoted = true;
                cell.clear();
            }
            c if quoted => cell.push(c),
            '\n' => {
                row.push(cell.trim().to_string());
                return Some((row, &text[i + 1..]));
            }
            c if c == sep => row.push(std::mem::take(&mut cell).trim().to_string()),
            c => cell.push(c),
        }
    }
    row.push(cell.trim().to_string());
    (!quoted).then_some((row, ""))
}

fn csv(r: &mut Reader, text: &str) {
    let head = text.lines().next().unwrap_or_default();
    let sep = [',', ';', '\t'].into_iter().max_by_key(|c| head.matches(*c).count()).unwrap_or(',');
    let column = |t: &str| COLUMNS.iter().find(|(_, names)| names.contains(&t.trim_matches('"').trim().to_lowercase().as_str())).map(|c| c.0);
    let columns: Vec<Option<&str>> = head.split(sep).map(column).collect();
    if !columns.contains(&Some("host")) {
        return r.problem(1, "", "La prima riga deve avere i nomi delle colonne, almeno \"indirizzo\"");
    }
    let mut rest = text.split_once('\n').map_or("", |x| x.1);
    let mut line = 2;
    while !rest.is_empty() {
        let at = line;
        let (row, after) = match record(rest, sep) {
            Some(x) => x,
            None => {
                // Senza questa riga le altre si leggono ancora.
                r.problem(at, "", "Virgolette non chiuse");
                rest = rest.split_once('\n').map_or("", |x| x.1);
                line += 1;
                continue;
            }
        };
        line += rest[..rest.len() - after.len()].matches('\n').count();
        rest = after;
        if row.iter().all(String::is_empty) {
            continue;
        }
        let get = |k: &str| columns.iter().position(|c| *c == Some(k)).and_then(|i| row.get(i)).map_or("", String::as_str);
        r.out.passwords += usize::from(!get("password").is_empty());
        let kind = match get("protocol").to_lowercase().as_str() { "" | "sftp" | "scp" | "ssh2" => "ssh".to_string(), "seriale" => "serial".into(), k => k.into() };
        let base = blank(&kind);
        let port = match port(get("port"), base.port) {
            Ok(p) => p,
            Err(e) => { r.problem(at, get("name"), e); continue }
        };
        let text = |k: &str| get(k).to_string();
        let tags = get("tags").split([',', ';']).map(str::trim).filter(|t| !t.is_empty()).map(String::from).collect();
        let x = Session { name: text("name"), host: text("host"), port, user: text("user"), folder: text("folder"), key_path: text("key"), notes: text("notes"), tags, ..base };
        r.add(at, x, String::new());
    }
}

// ---- confronto con il catalogo ----

fn protocol(s: &Session) -> &str {
    if s.protocol.is_empty() { "ssh" } else { &s.protocol }
}

/// La stessa porta dello stesso computer, con lo stesso utente.
fn place(s: &Session) -> (&str, String, u16, &str) {
    (protocol(s), s.host.to_lowercase(), s.port, &s.user)
}

/// La stessa cartella, anche se l'importazione l'aveva messa dentro un'altra.
fn beside(old: &str, new: &str) -> bool {
    old == new || (!new.is_empty() && old.strip_suffix(new).is_some_and(|p| p.ends_with('/')))
}

const FIELDS: [&str; 32] = [
    "name", "host", "port", "user", "auth", "keyPath", "certificate", "agent", "agentKey", "proxy", "x11", "agentForward", "keepalive", "baud", "dataBits", "parity", "stopBits", "flow", "pasteDelay",
    "tags", "env", "notes", "startCommand", "scheme", "termType", "envVars", "log", "keep", "versions", "tls", "base", "region",
];
/// In una connessione collegata a ssh_config il resto lo decide quel file.
const OURS: [&str; 8] = ["tags", "env", "notes", "startCommand", "scheme", "log", "keep", "versions"];

fn missing<'a>(new: &'a Session, old: &'a Session) -> impl Iterator<Item = &'a TunnelSpec> {
    let key = |t: &'a TunnelSpec| (&t.kind, t.listen_port, &t.target_host, t.target_port);
    new.tunnels.iter().filter(move |t| !old.tunnels.iter().any(|o| key(o) == key(t)))
}

/// Aggiornando `old` si arriverebbe a un altro computer? In `old` sono già scritti i valori della cartella.
fn turns(new: &Session, old: &Session) -> bool {
    let way = |j: &str| if j == NONE { String::new() } else { j.to_string() };
    let straight = |p: &Proxy| p.kind.is_empty() || p.kind == NONE;
    !new.same_place(old)
        || (!new.jump.is_empty() && way(&new.jump) != way(&old.jump))
        || (new.proxy != Proxy::default() && new.proxy != old.proxy && !(straight(&new.proxy) && straight(&old.proxy)))
}

/// Che cosa cambierebbe aggiornando `old`. Ciò che il file non dice non conta:
/// le note o i colori aggiunti qui restano.
fn changes(new: &Session, old: &Session, turns: bool) -> Vec<&'static str> {
    let v = |s: &Session| serde_json::to_value(s).unwrap_or_default();
    let mut old = old.clone();
    old.data_bits = if old.data_bits == 0 { 8 } else { old.data_bits };
    old.stop_bits = old.stop_bits.max(1);
    if old.host.eq_ignore_ascii_case(&new.host) {
        old.host = new.host.clone();
    }
    let (n, o, base) = (v(new), v(&old), v(&blank(protocol(new))));
    // Con un'identità l'accesso lo decide lei, ma un altro server non la eredita.
    let leaves = !old.fixed() && !old.identity.is_empty() && turns;
    let mut out: Vec<_> = FIELDS.into_iter().filter(|f| !old.fixed() || OURS.contains(f)).filter(|f| old.identity.is_empty() || leaves || !ACCESS.contains(f)).filter(|f| (n[f] != base[f] || matches!(*f, "host" | "port")) && n[f] != o[f]).collect();
    if leaves {
        out.push("identity");
    }
    if missing(new, &old).next().is_some() {
        out.push("tunnels");
    }
    if !new.jump.is_empty() && new.jump != old.jump && !old.fixed() {
        out.push("jump");
    }
    out
}

/// Dice quali connessioni ci sono già, così importare due volte non le raddoppia.
pub fn compare(mut found: Found, all: &[Session]) -> Found {
    // Lo stesso elenco può arrivare da due file scelti insieme.
    let mut seen: HashMap<(String, String, String, u16, String, String), String> = HashMap::new();
    let mut twins: HashMap<String, String> = HashMap::new();
    found.items.retain(|i| {
        let (s, (p, h, n, u)) = (&i.session, place(&i.session));
        match seen.entry((s.name.clone(), p.into(), h, n, u.into(), s.folder.clone())) {
            std::collections::hash_map::Entry::Occupied(e) => {
                twins.insert(s.id.clone(), e.get().clone());
                false
            }
            std::collections::hash_map::Entry::Vacant(e) => {
                e.insert(s.id.clone());
                true
            }
        }
    });
    // Dalla somiglianza più sicura alla meno sicura; ogni connessione vale una volta sola.
    let rules: [fn(&Session, &Session) -> bool; 5] = [
        |o, n| o.id == n.id,
        |o, n| place(o) == place(n) && o.name == n.name && beside(&o.folder, &n.folder),
        |o, n| place(o) == place(n) && o.name == n.name,
        |o, n| place(o) == place(n),
        // L'indirizzo di una collegata non si può cambiare qui: con un altro è un'altra connessione.
        |o, n| !o.fixed() && protocol(o) == protocol(n) && !n.name.is_empty() && o.name == n.name && beside(&o.folder, &n.folder),
    ];
    let mut used = HashSet::new();
    for rule in rules {
        for i in found.items.iter_mut().filter(|i| i.existing.is_none()) {
            if let Some(o) = all.iter().find(|o| !used.contains(o.id.as_str()) && rule(o, &i.session)) {
                used.insert(o.id.as_str());
                i.existing = Some(o.id.clone());
            }
        }
    }
    let here: HashSet<String> = found.items.iter().map(|i| i.session.id.clone()).chain(all.iter().map(|s| s.id.clone())).collect();
    let known: HashMap<String, String> = found.items.iter().filter_map(|i| Some((i.session.id.clone(), i.existing.clone()?))).collect();
    for i in &mut found.items {
        let jump = twins.get(&i.session.jump).unwrap_or(&i.session.jump);
        if !jump.is_empty() && jump != NONE && !here.contains(jump) {
            i.note = "Passa da un altro server che qui non c'è: indicalo tu in Modifica, Avanzate".into();
        }
        i.session.jump = known.get(jump).unwrap_or(jump).clone();
        if let Some(o) = i.existing.as_ref().and_then(|id| all.iter().find(|o| o.id == *id)) {
            i.changes = changes(&i.session, o, turns(&i.session, o));
            i.state = if i.changes.is_empty() { "same" } else { "different" };
        }
    }
    found
}

/// Aggiunge o aggiorna le connessioni scelte. `shared`: identità e cartelle di questo computer.
pub fn apply(all: &mut Vec<Session>, picks: Vec<Pick>, shared: &Shared) -> Res<Undo> {
    let start = all.clone();
    let mut spelled = start.clone();
    shared.spell(&mut spelled);
    let mut undo = Undo::default();
    let exists = |all: &[Session], id: &str| all.iter().any(|s| s.id == id);
    let ids: HashMap<String, String> = picks
        .iter()
        .map(|p| {
            let into = p.into.clone().filter(|id| exists(all, id));
            (p.session.id.clone(), into.unwrap_or_else(|| uuid::Uuid::new_v4().to_string()))
        })
        .collect();
    for Pick { session, into } in picks {
        let mut s = check(session)?;
        let lost = s.jump != NONE && !ids.contains_key(&s.jump) && !exists(all, &s.jump);
        // Un jump host che manca resta scritto: senza, la connessione diventerebbe diretta.
        s.jump = ids.get(&s.jump).cloned().unwrap_or(s.jump);
        let Some(old) = into.and_then(|id| all.iter_mut().find(|o| o.id == id)) else {
            s.id = ids[&s.id].clone();
            all.push(s.clone());
            undo.added.push(s);
            continue;
        };
        undo.before.push(old.clone());
        if lost && !old.jump.is_empty() {
            s.jump = old.jump.clone();
        }
        let (n, mut o) = (serde_json::to_value(&s).map_err(err)?, serde_json::to_value(&*old).map_err(err)?);
        let turns = spelled.iter().any(|o| o.id == old.id && turns(&s, o));
        for f in changes(&s, old, turns).into_iter().filter(|f| *f != "tunnels") {
            o[f] = n[f].clone();
        }
        let mut updated: Session = serde_json::from_value(o).map_err(err)?;
        for t in missing(&s, old) {
            updated.tunnels.push(TunnelSpec { id: uuid::Uuid::new_v4().to_string(), ..t.clone() });
        }
        *old = updated;
        undo.after.push(old.clone());
    }
    undo.moved = shared.moved(&start, shared, all);
    // Anche chi non è tra le scelte può passare da un jump host che ora è un altro: nemmeno
    // l'identità, che può avere una password, lo segue.
    for s in all.iter_mut().filter(|s| undo.moved.contains_key(&s.id) && !s.identity.is_empty()) {
        let was = s.clone();
        let _ = shared.fill(s);
        s.identity.clear();
        match undo.after.iter_mut().find(|a| a.id == s.id) {
            Some(a) => *a = s.clone(),
            None => {
                undo.before.push(was);
                undo.after.push(s.clone());
            }
        }
    }
    Ok(undo)
}

/// Toglie ciò che era stato aggiunto e riporta indietro i campi aggiornati;
/// le altre modifiche fatte nel frattempo restano.
pub fn revert(all: &mut Vec<Session>, undo: &Undo) -> Res<()> {
    all.retain(|s| !undo.added.iter().any(|a| a.id == s.id));
    for (before, after) in undo.before.iter().zip(&undo.after) {
        if let Some(s) = all.iter_mut().find(|s| s.id == before.id) {
            *s = crate::merge_session(Some(after), before.clone(), s)?;
        }
    }
    Ok(())
}
