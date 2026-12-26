//! File dei dati: unione delle modifiche fatte da più copie dell'app, versioni
//! precedenti, controllo all'avvio ed esportazione completa.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::ssh::{err, Res};
use crate::disk;
use crate::identity::{self, Identity, Shared};
use crate::past;
use crate::store::{is_var, Session};

/// Dati di cui si conservano le versioni precedenti.
pub const KEPT: [&str; 4] = ["sessions", "recipes", "settings", "identities"];
/// Dati che entrano nell'esportazione completa.
const ALL: [&str; 6] = ["sessions", "recipes", "settings", "identities", "recordings", "usage"];
/// Le ultime versioni, più l'ultima di ogni giorno per un mese.
const LAST: usize = 20;
const DAYS: usize = 30;

pub fn file(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.json"))
}

pub(crate) fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Un solo processo alla volta legge, unisce e riscrive i dati. Dove il disco
/// non offre blocchi (alcune cartelle di rete) si salva comunque.
pub fn lock(dir: &Path) -> Res<Option<std::fs::File>> {
    std::fs::create_dir_all(dir).map_err(err)?;
    let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(dir.join(".lock")).map_err(err)?;
    Ok(f.lock().is_ok().then_some(f))
}

// ---- lettura ----

/// Interpreta i dati e ne controlla la forma, non solo la sintassi.
pub(crate) fn parse(name: &str, data: &[u8]) -> Result<Value, String> {
    #[derive(Deserialize)]
    #[allow(dead_code)]
    struct Recipe {
        id: String,
        name: String,
        command: String,
    }
    let mut v: Value = serde_json::from_slice(data).map_err(err)?;
    if name == "settings" {
        identity::migrate(&mut v);
    }
    match name {
        "sessions" => return serde_json::to_value(Vec::<Session>::deserialize(v).map_err(err)?).map_err(err),
        "identities" => return serde_json::to_value(Vec::<Identity>::deserialize(v).map_err(err)?).map_err(err),
        "recipes" => drop(Vec::<Recipe>::deserialize(&v).map_err(err)?),
        "recordings" => drop(Vec::<Map<String, Value>>::deserialize(&v).map_err(err)?),
        "settings" | "usage" => drop(Map::deserialize(&v).map_err(err)?),
        _ => {}
    }
    Ok(v)
}

/// `None` se il file non c'è ancora.
pub fn load(dir: &Path, name: &str) -> Res<Option<Value>> {
    let path = file(dir, name);
    match std::fs::read(&path) {
        Ok(b) => parse(name, &b).map(Some).map_err(|e| format!("{} è danneggiato: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(err(e)),
    }
}

// ---- unione ----

/// Elementi per id, se è un elenco di cose con un id.
fn by_id(v: &Value) -> Option<Vec<(&str, &Value)>> {
    v.as_array()?.iter().map(|x| Some((x.get("id")?.as_str()?, x))).collect()
}

/// Un singolo elemento: `None` vuol dire che non c'è.
fn pick(base: Option<&Value>, new: Option<&Value>, disk: Option<&Value>) -> Option<Value> {
    if new == base {
        return disk.cloned();
    }
    match (new, disk) {
        (Some(n), Some(d)) => Some(merge(base.unwrap_or(&Value::Null), n, d)),
        (n, _) => n.cloned(),
    }
}

/// Riporta su `disk` solo ciò che è cambiato da `base` a `new`: le modifiche
/// salvate nel frattempo da un'altra copia dell'app restano.
pub fn merge(base: &Value, new: &Value, disk: &Value) -> Value {
    if new == base {
        return disk.clone();
    }
    if disk == base || disk == new {
        return new.clone();
    }
    if let (Some(n), Some(d)) = (new.as_object(), disk.as_object()) {
        let empty = Map::new();
        let b = base.as_object().unwrap_or(&empty);
        let keys: Vec<&String> = n.keys().chain(d.keys().filter(|k| !n.contains_key(*k))).collect();
        return keys.into_iter().filter_map(|k| Some((k.clone(), pick(b.get(k), n.get(k), d.get(k))?))).collect::<Map<_, _>>().into();
    }
    if let (Some(n), Some(d)) = (by_id(new), by_id(disk)) {
        let b = by_id(base).unwrap_or_default();
        let get = |list: &[(&str, &Value)], id: &str| list.iter().find(|(i, _)| *i == id).map(|(_, v)| (*v).clone());
        let known: HashSet<&str> = n.iter().map(|(i, _)| *i).collect();
        let ids = n.iter().map(|(i, _)| *i).chain(d.iter().map(|(i, _)| *i).filter(|i| !known.contains(i)));
        return ids.filter_map(|i| pick(get(&b, i).as_ref(), get(&n, i).as_ref(), get(&d, i).as_ref())).collect::<Vec<_>>().into();
    }
    new.clone()
}

// ---- versioni precedenti ----

fn folder(dir: &Path, name: &str) -> PathBuf {
    dir.join("backups").join(name)
}

fn version(dir: &Path, name: &str, at: u64) -> PathBuf {
    folder(dir, name).join(format!("{at}.json"))
}

/// Date delle versioni conservate, dalla più recente.
pub(crate) fn dates(dir: &Path, name: &str) -> Vec<u64> {
    let mut all: Vec<u64> = std::fs::read_dir(folder(dir, name))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.strip_suffix(".json")?.parse().ok())
        .collect();
    all.sort_unstable_by(|a, b| b.cmp(a));
    all
}

pub(crate) fn read_version(dir: &Path, name: &str, at: u64) -> Res<Value> {
    parse(name, &std::fs::read(version(dir, name, at)).map_err(err)?)
}

/// `dates` va dalla più recente alla più vecchia.
fn expired(dates: &[u64]) -> Vec<u64> {
    let mut days = HashSet::new();
    dates
        .iter()
        .enumerate()
        .filter(|(i, at)| {
            let day = **at / 86_400_000;
            let first = days.len() < DAYS && days.insert(day);
            *i >= LAST && !first
        })
        .map(|(_, at)| *at)
        .collect()
}

/// Conserva `value`, se è diverso dall'ultima versione.
fn keep(dir: &Path, name: &str, value: &Value) -> Res<()> {
    let old = dates(dir, name);
    let last = old.first().copied();
    if last.is_some_and(|at| read_version(dir, name, at).is_ok_and(|v| v == *value)) {
        return Ok(());
    }
    // Sempre dopo l'ultima, anche se l'orologio è tornato indietro.
    let at = now().max(last.map_or(0, |l| l + 1));
    disk::write(&version(dir, name, at), &serde_json::to_vec_pretty(value).map_err(err)?)?;
    for at in expired(&dates(dir, name)) {
        let _ = std::fs::remove_file(version(dir, name, at));
    }
    Ok(())
}

/// Scrive i dati e ne conserva una versione. Se la copia non riesce il
/// salvataggio vale lo stesso: il problema viene segnalato al prossimo avvio.
pub fn save(dir: &Path, name: &str, value: &Value) -> Res<()> {
    let kept = KEPT.contains(&name);
    if kept {
        if let Ok(Some(old)) = load(dir, name) {
            let _ = keep(dir, name, &old);
        }
    }
    disk::write(&file(dir, name), &serde_json::to_vec_pretty(value).map_err(err)?)?;
    if kept {
        let _ = keep(dir, name, value);
    }
    Ok(())
}

/// Salva ciò che l'interfaccia ha cambiato rispetto a `base`. Restituisce i
/// dati uniti, se sul disco c'era altro.
pub fn update(dir: &Path, name: &str, base: &Value, new: Value) -> Res<Option<Value>> {
    let all = match load(dir, name) {
        Ok(Some(disk)) => merge(base, &new, &disk),
        Ok(None) => new.clone(),
        // Schede aperte e conteggi si rifanno da soli: non vale la pena fermarsi.
        Err(_) if matches!(name, "workspace" | "usage") => new.clone(),
        Err(e) => return Err(e),
    };
    save(dir, name, &all)?;
    Ok((all != new).then_some(all))
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Version {
    pub at: u64,
    pub count: usize,
}

fn count(v: &Value) -> usize {
    v.as_array().map_or_else(|| v.as_object().map_or(0, Map::len), Vec::len)
}

/// Versioni a cui si può tornare: senza quelle illeggibili o uguali ai dati attuali.
pub fn versions(dir: &Path, name: &str) -> Vec<Version> {
    let current = load(dir, name).ok().flatten();
    dates(dir, name)
        .into_iter()
        .filter_map(|at| {
            let v = read_version(dir, name, at).ok()?;
            (Some(&v) != current.as_ref()).then(|| Version { at, count: count(&v) })
        })
        .collect()
}

pub(crate) fn title(v: &Value, id: &str) -> String {
    ["name", "host"].iter().filter_map(|k| v.get(k)?.as_str()).find(|t| !t.is_empty()).unwrap_or(id).to_string()
}

#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Diff {
    pub added: Vec<String>,
    pub changed: Vec<String>,
    pub removed: Vec<String>,
    /// Importando: i comandi che partirebbero da soli, da leggere prima di accettare.
    pub runs: Vec<Run>,
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Run {
    pub name: String,
    /// "start" sul server appena connessi, "vars" variabili della shell sul server (alcune
    /// eseguono comandi), "proxy" su questo computer per connettersi
    pub kind: &'static str,
    pub command: String,
}

/// Che cosa cambia passando da `old` a `new`, con i nomi da mostrare.
pub(crate) fn diff(old: &Value, new: &Value) -> Diff {
    fn items(v: &Value) -> BTreeMap<String, (String, &Value)> {
        if let Some(o) = v.as_object() {
            return o.iter().map(|(k, v)| (k.clone(), (k.clone(), v))).collect();
        }
        by_id(v).unwrap_or_default().into_iter().map(|(id, v)| (id.to_string(), (title(v, id), v))).collect()
    }
    let (a, b) = (items(old), items(new));
    let mut d = Diff::default();
    for (id, (name, v)) in &b {
        match a.get(id) {
            None => d.added.push(name.clone()),
            Some((_, w)) if w != v => d.changed.push(name.clone()),
            _ => {}
        }
    }
    d.removed = a.iter().filter(|(id, _)| !b.contains_key(*id)).map(|(_, (n, _))| n.clone()).collect();
    for l in [&mut d.added, &mut d.changed, &mut d.removed] {
        l.sort();
    }
    d
}

pub fn preview(dir: &Path, name: &str, at: u64) -> Res<Diff> {
    let current = load(dir, name).ok().flatten().unwrap_or(Value::Null);
    Ok(diff(&current, &read_version(dir, name, at)?))
}

/// Torna a una versione precedente. Un file danneggiato viene messo da parte,
/// non eliminato: potrebbe contenere ancora qualcosa di utile.
pub fn restore(dir: &Path, name: &str, at: u64) -> Res<()> {
    let value = read_version(dir, name, at)?;
    if load(dir, name).is_err() {
        std::fs::rename(file(dir, name), dir.join(format!("{name}.damaged-{}.json", now()))).map_err(err)?;
    }
    save(dir, name, &value)
}

/// Le connessioni che tornando a quella versione porterebbero a un altro server, o ci arriverebbero
/// per un'altra strada, rispetto a quando si è salvata la loro password.
pub fn turned(dir: &Path, name: &str, at: u64) -> Res<Vec<String>> {
    // Di un file rovinato o sparito vale l'ultima copia buona.
    let last = |name: &str| load(dir, name).ok().flatten().or_else(|| dates(dir, name).into_iter().find_map(|at| read_version(dir, name, at).ok())).unwrap_or_default();
    let (ids, set, here) = (last("identities"), last("settings"), list(&last("sessions")));
    let new = read_version(dir, name, at)?;
    let then = |n: &str, now: &Value| if n == name { new.clone() } else { now.clone() };
    // Una tolta tornando indietro può avere ancora la password: vale com'era l'ultima volta che c'era.
    let mut known = here.clone();
    for at in dates(dir, "sessions") {
        let old = list(&read_version(dir, "sessions", at).unwrap_or_default());
        old.into_iter().for_each(|s| if !known.iter().any(|k| k.id == s.id) { known.push(s) });
    }
    let was = Shared::of(&ids, &set);
    let (now, before) = (was.places(&here), was.places(&known));
    let after = if name == "sessions" { list(&new) } else { here };
    let after = Shared::of(&then("identities", &ids), &then("settings", &set)).places(&after);
    let mut out: Vec<String> = after.into_iter().filter(|(id, p)| before.contains_key(id) && now.get(id) != Some(p) && before.get(id) != Some(p)).map(|x| x.0).collect();
    out.sort();
    Ok(out)
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Damage {
    pub name: &'static str,
    /// Ultima copia buona, se c'è.
    pub last: Option<Version>,
}

/// All'avvio: file illeggibili o spariti. Di quelli buoni conserva una
/// versione, così ce n'è una anche prima della prima modifica.
pub fn check(dir: &Path) -> Res<Vec<Damage>> {
    let mut out = vec![];
    for name in KEPT {
        match load(dir, name) {
            Ok(Some(v)) => keep(dir, name, &v)?,
            r => {
                let last = versions(dir, name).into_iter().next();
                if r.is_err() || last.as_ref().is_some_and(|l| l.count > 0) {
                    out.push(Damage { name, last });
                }
            }
        }
    }
    Ok(out)
}

// ---- tutto in un file ----

/// Connessioni, identità, ricette, impostazioni e registrazioni in un solo file. Le
/// password stanno nel portachiavi e non ci entrano.
pub fn export(dir: &Path, path: &Path) -> Res<()> {
    let mut all = Map::from_iter([("shellhen".to_string(), json!(1)), ("exported".to_string(), json!(now()))]);
    for name in ALL {
        if let Some(v) = load(dir, name)? {
            all.insert(name.into(), v);
        }
    }
    disk::write(path, &serde_json::to_vec_pretty(&all).map_err(err)?)
}

/// Impostazioni che avviano programmi, cambiano il sistema, fanno partire richieste, oppure decidono
/// che cosa si conserva qui, dove e per quanto, o chi usa gli appunti: da un file non arrivano. Una durata più breve eliminerebbe ciò che c'è.
const OWN: [&str; 21] = [
    "shell", "shellArgs", "shellDir", "editor", "links", "updates", "history", "historyAll", "historyFolders", "historyDays", "historyResult",
    "versionsCount", "versionsDays", "versionsMb", "logDays",
    "versions", "logFolders", "logDir", "serverClipboard", "clipboardHosts", "confirmPaste",
];

/// Senza caratteri di controllo o invisibili, come in recipe-format.ts: potrebbero
/// premere Invio o nascondere una parte del comando.
pub(crate) fn clean(text: &str) -> String {
    let hidden = |c: &char| matches!(c, '\0'..='\x08' | '\x0b'..='\x1f' | '\x7f'..='\u{9f}' | '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}');
    text.replace("\r\n", "\n").replace('\r', "\n").chars().filter(|c| !hidden(c)).collect()
}

/// Una connessione arrivata da altri: nessun tunnel parte da solo.
fn tame_session(s: &mut Value) {
    for t in s.get_mut("tunnels").and_then(Value::as_array_mut).into_iter().flatten().filter_map(Value::as_object_mut) {
        t.insert("autoStart".into(), false.into());
    }
    for path in ["/startCommand", "/proxy/command"] {
        if let Some(v) = s.pointer_mut(path) {
            *v = clean(v.as_str().unwrap_or("")).into();
        }
    }
    // Una connessione in chiaro la sceglie solo la persona.
    if let Some(tls) = s.get_mut("tls").filter(|t| *t != "implicit") {
        *tls = "".into();
    }
    if let Some(vars) = s.get_mut("envVars").and_then(Value::as_array_mut) {
        *vars = vars.iter().filter_map(Value::as_str).map(clean).filter(|v| is_var(v)).map(Value::from).collect();
    }
}

/// Una ricetta arrivata da altri: si esegue solo dopo averla letta. `None` se è vuota.
fn tame_recipe(r: &Value, old: Option<&Value>) -> Option<Value> {
    let text = |k: &str| clean(r[k].as_str().unwrap_or(""));
    let line = |k: &str, max: usize| text(k).split_whitespace().collect::<Vec<_>>().join(" ").chars().take(max).collect::<String>();
    let (name, command, group, note) = (line("name", 200), text("command").trim_end().to_string(), line("group", 100), line("note", 500));
    if name.is_empty() || command.is_empty() {
        return old.cloned();
    }
    let mut new = json!({ "id": r["id"], "name": name, "command": command, "run": false, "fresh": true });
    for (k, v) in [("group", group), ("note", note)] {
        if !v.is_empty() {
            new[k] = v.into();
        }
    }
    // Cambia solo il modo di eseguirla: resta quello scelto qui.
    let same = |o: &&Value| ["name", "command", "group", "note"].iter().all(|k| o[*k].as_str().unwrap_or("") == new[*k].as_str().unwrap_or(""));
    Some(old.filter(same).cloned().unwrap_or(new))
}

/// Ciò che abbassa un controllo, inoltra l'agent o usa un programma di qui lo accende solo la
/// persona, che decide anche che cosa se ne conserva. `here`: com'è qui la connessione; se il file la
/// porta altrove (`moved`) ciò che era acceso lo era per il server di prima.
fn off(s: &mut Session, here: Option<&Session>, moved: bool) {
    let own = here.filter(|_| !moved);
    let blank = Session::default();
    let o = own.unwrap_or(&blank);
    (s.agent_forward, s.x11, s.legacy, s.share_clipboard, s.viewer) = (o.agent_forward, o.x11, o.legacy, o.share_clipboard, o.viewer.clone());
    // "Nessun agent" toglie e basta: può arrivare anche da fuori.
    if own.is_some() || s.agent != identity::NONE {
        s.agent = o.agent.clone();
    }
    // Un "mai" di qui vale ovunque porti; da fuori a una connessione nuova può arrivare solo quello.
    let kept = |new: &str, get: fn(&Session) -> &String| match (own, here) {
        (Some(o), _) => get(o).clone(),
        (_, o) if new == "off" || o.is_some_and(|o| get(o) == "off") => "off".into(),
        _ => String::new(),
    };
    (s.history, s.log) = (kept(&s.history, |s| &s.history), kept(&s.log, |s| &s.log));
    s.versions = here.map(|o| o.versions.clone()).unwrap_or_default();
}

/// Il file può venire da altri: ciò che è nuovo o cambiato non deve partire da solo.
fn tame(name: &str, old: &Value, new: Value) -> Value {
    match (name, new) {
        // Un agent è un programma di questo computer.
        ("identities", Value::Array(mut all)) => {
            let was: BTreeMap<&str, &Value> = by_id(old).unwrap_or_default().into_iter().collect();
            for x in all.iter_mut().filter(|x| x["agent"] != identity::NONE) {
                x["agent"] = x["id"].as_str().and_then(|id| was.get(id)).map_or("".into(), |o| o["agent"].clone());
            }
            all.into()
        }
        ("sessions" | "recipes", Value::Array(all)) => {
            let was: BTreeMap<&str, &Value> = by_id(old).unwrap_or_default().into_iter().collect();
            all.into_iter()
                .filter_map(|mut x| {
                    let old = x["id"].as_str().and_then(|id| was.get(id)).copied();
                    if old == Some(&x) {
                        return Some(x);
                    }
                    if name == "recipes" {
                        return tame_recipe(&x, old);
                    }
                    tame_session(&mut x);
                    Some(x)
                })
                .collect()
        }
        ("settings", mut new) => {
            for p in new.get_mut("folders").and_then(Value::as_object_mut).into_iter().flat_map(Map::values_mut) {
                if let Some(c) = p.pointer_mut("/proxy/command") {
                    *c = clean(c.as_str().unwrap_or("")).into();
                }
            }
            for (k, tabs) in new.get_mut("layouts").and_then(Value::as_object_mut).into_iter().flatten() {
                if old["layouts"].get(k) != Some(tabs) {
                    tabs.as_array_mut().into_iter().flatten().filter_map(|t| t.get_mut("session")).for_each(tame_session);
                }
            }
            new
        }
        (_, new) => new,
    }
}

/// I comandi che gli elementi nuovi o cambiati eseguono connettendosi.
fn runs(name: &str, old: &Value, new: &Value) -> Vec<Run> {
    let mut out = vec![];
    let mut add = |title: &str, s: &Value| {
        let proxy = Some(&s["proxy"]).filter(|p| p["kind"] == "command").map_or(&Value::Null, |p| &p["command"]);
        let vars = s["envVars"].as_array().into_iter().flatten().filter_map(Value::as_str).collect::<Vec<_>>().join("\n").into();
        for (kind, v) in [("start", &s["startCommand"]), ("vars", &vars), ("proxy", proxy)] {
            if let Some(command) = v.as_str().filter(|c| !c.trim().is_empty()) {
                out.push(Run { name: title.into(), kind, command: command.into() });
            }
        }
    };
    if name == "sessions" {
        let was: BTreeMap<&str, &Value> = by_id(old).unwrap_or_default().into_iter().collect();
        for (id, s) in by_id(new).unwrap_or_default().into_iter().filter(|(id, s)| was.get(id) != Some(s)) {
            add(&title(s, id), s);
        }
    } else if name == "settings" {
        let changed = |part: &str| new[part].as_object().into_iter().flatten().filter(|(k, v)| old[part].get(k.as_str()) != Some(*v)).collect::<Vec<_>>();
        let news = changed("folders").into_iter().filter(|(k, f)| old["folders"][k.as_str()]["proxy"] != f["proxy"]);
        news.for_each(|(folder, f)| add(folder, &json!({ "proxy": f["proxy"] })));
        for (k, tabs) in changed("layouts") {
            tabs.as_array().into_iter().flatten().filter_map(|t| t.get("session")).for_each(|s| add(&title(s, k), s));
        }
    }
    out
}

/// Dati attuali e dati dopo l'importazione: ciò che manca si aggiunge, ciò che
/// c'è già prende i valori del file, il resto rimane.
fn incoming(dir: &Path, path: &Path) -> Res<Vec<Part>> {
    let bad = || "Questo file non è un'esportazione completa di Shellhen".to_string();
    let all: Map<String, Value> = serde_json::from_slice(&std::fs::read(path).map_err(err)?).map_err(|_| bad())?;
    match all.get("shellhen").and_then(Value::as_u64) {
        None => return Err(bad()),
        Some(1) => {}
        Some(_) => return Err("Questo file viene da una versione più recente di Shellhen".into()),
    }
    let (mut out, mut file) = (vec![], Map::new());
    for name in ALL {
        let Some(v) = all.get(name) else { continue };
        let v = parse(name, &serde_json::to_vec(v).map_err(err)?).map_err(|e| format!("{} è danneggiato: {e}", path.display()))?;
        if v.is_array() && by_id(&v).is_none_or(|l| l.iter().any(|(id, _)| id.is_empty())) {
            return Err(bad());
        }
        let mut v = v;
        if let Some(o) = v.as_object_mut().filter(|_| name == "settings") {
            OWN.iter().for_each(|k| drop(o.remove(*k)));
        }
        file.insert(name.into(), v.clone());
        let old = load(dir, name)?.unwrap_or(Value::Null);
        let new = tame(name, &old, if old.is_null() { v } else { merge(&Value::Null, &v, &old) });
        out.push((name, old, new));
    }
    guard(dir, &file, &mut out)?;
    Ok(out)
}

type Part = (&'static str, Value, Value);

/// Una parte dei dati prima e dopo, anche se il file non la contiene.
fn both(dir: &Path, out: &[Part], name: &str) -> Res<(Value, Value)> {
    match out.iter().find(|x| x.0 == name) {
        Some((_, old, new)) => Ok((old.clone(), new.clone())),
        None => load(dir, name).map(|v| v.unwrap_or(Value::Null)).map(|v| (v.clone(), v)),
    }
}

/// Identità e cartelle prima e dopo.
fn shared(dir: &Path, out: &[Part]) -> Res<(Shared, Shared)> {
    let ((ids, new_ids), (set, new_set)) = (both(dir, out, "identities")?, both(dir, out, "settings")?);
    Ok((Shared::of(&ids, &set), Shared::of(&new_ids, &new_set)))
}

fn list(v: &Value) -> Vec<Session> {
    Vec::deserialize(v).unwrap_or_default()
}

/// Nessuna connessione prende da sola un'identità di questo computer: né quelle del file, né
/// quelle di qui quando il file cambia i valori della loro cartella.
fn guard(dir: &Path, file: &Map<String, Value>, out: &mut Vec<Part>) -> Res<()> {
    let ((was, now), (old, new)) = (shared(dir, out)?, both(dir, out, "sessions")?);
    let part = |name| file.get(name).unwrap_or(&Value::Null);
    let file = Shared::of(part("identities"), part("settings"));
    let (before, mut all) = (list(&old), list(&new));
    let moved = was.moved(&before, &now, &all);
    for s in &mut all {
        let o = before.iter().find(|o| o.id == s.id);
        // Nel portachiavi stanno anche identità, proxy e chiavi: un id non deve indicare quelle voci.
        if o.is_none() && (s.id.contains(':') || s.id == past::ENTRY) {
            return Err("Il file contiene una connessione con un id non valido".into());
        }
        let away = moved.contains_key(&s.id);
        was.guard(s, o.filter(|_| !away), &now, &file);
        off(s, o, away);
        // Uscire dalla produzione toglie le conferme: anche quando lo dice la cartella.
        if o.is_some_and(|o| was.env(o) == "prod") && now.env(s) != "prod" {
            s.env = "prod".into();
        }
    }
    let all = serde_json::to_value(all).map_err(err)?;
    match out.iter_mut().find(|x| x.0 == "sessions") {
        Some(x) => x.2 = all,
        None if !new.is_null() && all != new => out.push(("sessions", old, all)),
        None => {}
    }
    // Le connessioni rapide di una disposizione non sono nel catalogo: tengono solo l'accesso scritto, senza altro acceso.
    let Some(x) = out.iter_mut().find(|x| x.0 == "settings") else { return Ok(()) };
    let layouts = x.2.get_mut("layouts").and_then(Value::as_object_mut).into_iter().flatten().filter(|(k, v)| x.1["layouts"].get(k.as_str()) != Some(&**v));
    let quick = layouts.flat_map(|(_, tabs)| tabs.as_array_mut()).flatten().filter_map(|t| t.get_mut("session")?.as_object_mut());
    for o in quick {
        if let Ok(mut s) = Session::deserialize(&*o) {
            let _ = file.fill(&mut s);
            off(&mut s, None, false);
            let s = serde_json::to_value(s).map_err(err)?;
            for k in identity::ACCESS.iter().chain(&["agentForward", "x11", "legacy", "shareClipboard", "viewer", "history", "versions", "log"]) {
                if o.contains_key(*k) || !(s[*k] == "" || s[*k] == false) {
                    o.insert(k.to_string(), s[*k].clone());
                }
            }
        }
        if o.contains_key("identity") {
            o.insert("identity".into(), "".into());
        }
    }
    Ok(())
}

/// Le voci tra i segreti che dopo l'importazione non valgono più: le connessioni di qui a cui il file cambia
/// server o strada, e tutto ciò che entra ora. Tornando a una versione in cui non c'era, la password di
/// una connessione o di un'identità resta salvata, e il file può portarla altrove.
pub fn moved(dir: &Path, path: &Path) -> Res<Vec<String>> {
    let all = incoming(dir, path)?;
    let ((was, now), (old, new)) = (shared(dir, &all)?, both(dir, &all, "sessions")?);
    let (old, new, (ids, new_ids)) = (list(&old), list(&new), both(dir, &all, "identities")?);
    let mut out: std::collections::BTreeSet<String> = was.moved(&old, &now, &new).into_keys().collect();
    out.extend(new.into_iter().filter(|s| !old.iter().any(|o| o.id == s.id)).map(|s| s.id));
    let had = by_id(&ids).unwrap_or_default();
    out.extend(by_id(&new_ids).unwrap_or_default().into_iter().filter(|(id, _)| !had.iter().any(|h| h.0 == *id)).map(|(id, _)| identity::secret_id(id)));
    Ok(out.into_iter().collect())
}

pub fn import_preview(dir: &Path, path: &Path) -> Res<BTreeMap<&'static str, Diff>> {
    Ok(incoming(dir, path)?.into_iter().map(|(n, old, new)| (n, Diff { runs: runs(n, &old, &new), ..diff(&old, &new) })).collect())
}

pub fn import(dir: &Path, path: &Path) -> Res<()> {
    // Prima si controlla tutto il file, poi si scrive.
    incoming(dir, path)?.into_iter().filter(|(_, old, new)| old != new).try_for_each(|(n, _, new)| save(dir, n, &new))?;
    // Il catalogo di squadra di un altro computer qui non c'è: le sue connessioni sono della persona.
    let known: Vec<String> = crate::team::load(dir)?.into_iter().map(|s| s.id).collect();
    let Some(mut all) = load(dir, "sessions")? else { return Ok(()) };
    let mut lost = false;
    for s in all.as_array_mut().into_iter().flatten() {
        if s["team"].as_str().is_some_and(|t| !t.is_empty() && !known.iter().any(|k| k == t)) {
            s["team"] = "".into();
            lost = true;
        }
    }
    if lost { save(dir, "sessions", &all) } else { Ok(()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn recipe(id: &str, command: &str) -> Value {
        json!({ "id": id, "name": id, "command": command, "run": false })
    }

    #[test]
    fn unisce_le_modifiche_di_due_copie() {
        let base = json!([recipe("a", "1"), recipe("b", "1"), recipe("c", "1")]);
        // Qui: modificata "a", tolta "b", aggiunta "d". Nell'altra copia: rinominata "a", modificata "c", aggiunta "e".
        let new = json!([recipe("a", "2"), recipe("c", "1"), recipe("d", "1")]);
        let mut a = recipe("a", "1");
        a["name"] = json!("altro");
        let disk = json!([a, recipe("b", "1"), recipe("c", "9"), recipe("e", "1")]);
        let mut both = recipe("a", "2");
        both["name"] = json!("altro");
        assert_eq!(merge(&base, &new, &disk), json!([both, recipe("c", "9"), recipe("d", "1"), recipe("e", "1")]));
        // Tolto altrove ma modificato qui: resta la modifica.
        assert_eq!(merge(&base, &new, &json!([])), json!([recipe("a", "2"), recipe("d", "1")]));
        // Oggetti: impostazioni e uso delle connessioni.
        assert_eq!(merge(&json!({"x": 1, "y": 1}), &json!({"x": 2, "y": 1}), &json!({"x": 1, "y": 5, "z": 3})), json!({"x": 2, "y": 5, "z": 3}));
    }

    /// Processo figlio della prova qui sotto: da solo non fa nulla.
    #[test]
    fn copia_che_scrive() {
        let Ok(arg) = std::env::var("SHELLHEN_PROVA_COPIA") else { return };
        let (who, dir) = arg.split_once('|').unwrap();
        let dir = Path::new(dir);
        // Come l'interfaccia: tiene in memoria la propria lista e non rilegge.
        let mut mine = vec![];
        for i in 0..25 {
            let base = json!(mine);
            mine.push(recipe(&format!("{who}{i}"), "ls"));
            let _guard = lock(dir).unwrap().expect("blocco");
            update(dir, "recipes", &base, json!(mine)).unwrap();
        }
    }

    #[test]
    fn piu_processi_insieme_non_perdono_nulla() {
        let d = dir();
        let run = |who: &str| {
            std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "backup::tests::copia_che_scrive"])
                .env("SHELLHEN_PROVA_COPIA", format!("{who}|{}", d.path().display()))
                .stdout(std::process::Stdio::null())
                .spawn()
                .unwrap()
        };
        let all: Vec<_> = ["a", "b", "c"].iter().map(|w| run(w)).collect();
        for mut c in all {
            assert!(c.wait().unwrap().success());
        }
        assert_eq!(count(&load(d.path(), "recipes").unwrap().unwrap()), 75);
    }

    #[test]
    fn versioni_anteprima_e_ripristino() {
        let d = dir();
        let d = d.path();
        let two = json!([recipe("a", "1"), recipe("b", "1")]);
        save(d, "recipes", &two).unwrap();
        save(d, "recipes", &json!([recipe("a", "2"), recipe("c", "1")])).unwrap();
        let v = versions(d, "recipes");
        assert_eq!((v.len(), v[0].count), (1, 2));
        let names = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let p = preview(d, "recipes", v[0].at).unwrap();
        assert_eq!(p, Diff { added: names(&["b"]), changed: names(&["a"]), removed: names(&["c"]), ..Default::default() });
        restore(d, "recipes", v[0].at).unwrap();
        assert_eq!(load(d, "recipes").unwrap().unwrap(), two);
        // Anche ciò che c'era prima del ripristino si può riprendere.
        assert_eq!(preview(d, "recipes", versions(d, "recipes")[0].at).unwrap().added, names(&["c"]));
    }

    #[test]
    fn file_danneggiato_o_sparito() {
        let d = dir();
        let d = d.path();
        assert!(check(d).unwrap().is_empty());
        // File scritto da una versione dell'app che non conservava copie.
        let s = Session { id: "1".into(), name: "web".into(), ..Default::default() };
        std::fs::write(file(d, "sessions"), serde_json::to_vec(&[s]).unwrap()).unwrap();
        assert!(check(d).unwrap().is_empty());
        for broken in ["", "[{\"id\":", "{}", "null"] {
            std::fs::write(file(d, "sessions"), broken).unwrap();
            let bad = check(d).unwrap();
            assert_eq!(bad.len(), 1, "{broken}");
            // Finché è danneggiato non si sovrascrive.
            assert!(update(d, "sessions", &json!([]), json!([])).is_err());
            restore(d, "sessions", bad[0].last.as_ref().unwrap().at).unwrap();
            assert_eq!(load(d, "sessions").unwrap().unwrap()[0]["name"], "web");
            assert!(check(d).unwrap().is_empty());
        }
        let aside = std::fs::read_dir(d).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains(".damaged-")).count();
        assert!(aside > 0);
        std::fs::remove_file(file(d, "sessions")).unwrap();
        assert_eq!(check(d).unwrap()[0].last.as_ref().unwrap().count, 1);
        std::fs::write(file(d, "usage"), "{").unwrap();
        update(d, "usage", &Value::Null, json!({})).unwrap();
        assert_eq!(load(d, "usage").unwrap(), Some(json!({})));
        std::fs::write(file(d, "settings"), "{").unwrap();
        assert_eq!(check(d).unwrap()[1], Damage { name: "settings", last: None });
    }

    #[test]
    fn limite_delle_versioni() {
        const DAY: u64 = 86_400_000;
        // Una versione l'ora per 60 giorni, dalla più recente.
        let all: Vec<u64> = (0..60 * 24).map(|h| 100 * DAY - 1 - h * DAY / 24).collect();
        let gone = expired(&all);
        let left: Vec<u64> = all.iter().filter(|a| !gone.contains(a)).copied().collect();
        assert_eq!(left.len(), LAST + DAYS - 1);
        assert_eq!(left[..LAST], all[..LAST]);
        assert_eq!(left.last().unwrap() / DAY, 100 - DAYS as u64);
        let d = dir();
        for i in 0..40 {
            save(d.path(), "settings", &json!({ "fontSize": i })).unwrap();
        }
        assert!(dates(d.path(), "settings").len() <= LAST + 1);
        // Le registrazioni possono pesare molto: niente copie.
        save(d.path(), "recordings", &json!([])).unwrap();
        assert!(dates(d.path(), "recordings").is_empty());
    }

    #[test]
    fn tutto_in_un_file() {
        let (a, b) = (dir(), dir());
        let (a, b) = (a.path(), b.path());
        let s = |id: &str, name: &str| serde_json::to_value(Session { id: id.into(), name: name.into(), jump: "9".into(), ..Default::default() }).unwrap();
        save(a, "sessions", &json!([s("1", "web")])).unwrap();
        save(a, "recipes", &json!([recipe("r", "ls")])).unwrap();
        save(a, "settings", &json!({ "theme": "light" })).unwrap();
        // Ciò che non è dell'identità, come una password scritta a mano nel file, non esce.
        std::fs::write(file(a, "identities"), r#"[{ "id": "i", "name": "Deploy", "user": "deploy", "auth": "key", "keyPath": "k", "password": "segretissima" }]"#).unwrap();
        save(a, "recordings", &json!([{ "id": "x", "name": "prova" }])).unwrap();
        save(a, "usage", &json!({ "1": { "last": 5, "count": 2 } })).unwrap();
        let f = a.join("tutto.json");
        export(a, &f).unwrap();
        let text = std::fs::read_to_string(&f).unwrap();
        assert!(text.contains("Deploy") && !text.contains("segretissima") && !text.contains("password"));
        // Computer nuovo: basta il file.
        import(b, &f).unwrap();
        for name in ALL.iter().filter(|n| **n != "recipes") {
            assert_eq!(load(a, name).unwrap(), load(b, name).unwrap(), "{name}");
        }
        let mut r = recipe("r", "ls");
        r["fresh"] = json!(true);
        assert_eq!(load(b, "recipes").unwrap(), Some(json!([r])));
        // Computer già in uso: ciò che c'era rimane.
        save(b, "sessions", &json!([s("1", "vecchio"), s("2", "db")])).unwrap();
        let p = import_preview(b, &f).unwrap();
        assert_eq!((p["sessions"].changed.len(), p["sessions"].removed.len(), &p["recipes"]), (1, 0, &Diff::default()));
        import(b, &f).unwrap();
        assert_eq!(load(b, "sessions").unwrap().unwrap(), json!([s("1", "web"), s("2", "db")]));
        for bad in ["[]", "{}", "{\"shellhen\":2}", "{\"shellhen\":1,\"sessions\":[{\"name\":\"x\"}]}", "{\"shellhen\":1,\"recipes\":[{\"id\":\"x\"}]}"] {
            std::fs::write(&f, bad).unwrap();
            assert!(import(b, &f).is_err(), "{bad}");
        }
        assert_eq!(count(&load(b, "sessions").unwrap().unwrap()), 2);
    }

    #[test]
    fn dati_delle_versioni_vecchie() {
        let d = dir();
        let d = d.path();
        std::fs::write(file(d, "settings"), r#"{"theme":"dark","proxies":{"A":{"kind":"http","host":"p","port":1}}}"#).unwrap();
        std::fs::write(file(d, "sessions"), r#"[{"id":"1","host":"h","user":"root","auth":"key","jump":"2"}]"#).unwrap();
        let old = load(d, "settings").unwrap().unwrap();
        assert_eq!(old, json!({ "theme": "dark", "folders": { "A": { "proxy": { "kind": "http", "host": "p", "port": 1 } } } }));
        // Salvando altro il proxy resta, nel posto nuovo.
        let mut new = old.clone();
        new["theme"] = "light".into();
        assert_eq!(update(d, "settings", &old, new.clone()).unwrap(), None);
        assert_eq!(serde_json::from_slice::<Value>(&std::fs::read(file(d, "settings")).unwrap()).unwrap(), new);
        // Le connessioni tengono il loro accesso.
        let s = &load(d, "sessions").unwrap().unwrap()[0];
        assert_eq!((s["identity"].as_str(), s["user"].as_str(), s["jump"].as_str()), (Some(""), Some("root"), Some("2")));
    }

    #[test]
    fn da_un_file_non_parte_nulla_da_solo() {
        let d = dir();
        let (d, f) = (d.path(), d.path().join("tutto.json"));
        let mine = json!({ "id": "mia", "name": "mia", "command": "ls", "run": true });
        save(d, "recipes", &json!([mine])).unwrap();
        save(d, "settings", &json!({ "editor": "vim", "theme": "dark" })).unwrap();
        let session = json!({
            "id": "1", "name": "web", "host": "h", "startCommand": "id\u{202e}; curl x", "envVars": ["-Ssh -c id x=1", "PROMPT_COMMAND=id\u{202e}"], "proxy": { "kind": "command", "command": "nc %h %p" },
            "tunnels": [crate::tunnel::TunnelSpec { id: "t".into(), auto_start: true, ..Default::default() }],
        });
        let all = json!({
            "shellhen": 1,
            "sessions": [session, { "id": "2", "name": "db", "proxy": { "kind": "", "command": "fermo" } }],
            "recipes": [mine, { "id": "r", "name": "Spazio\ndisco", "command": "df\u{200b} -h\r", "run": true, "altro": 1 }, { "id": "v", "name": "", "command": "x" }],
            "settings": {
                "shell": { "program": "/bin/sh", "args": ["-c", "touch x"] }, "shellArgs": "-c x", "shellDir": "/x", "editor": "/bin/sh", "links": true, "updates": "yes", "theme": "light",
                "proxies": { "Casa": { "kind": "command", "command": "ssh casa" } },
                "layouts": { "giorno": [{ "session": session }] },
            },
        });
        std::fs::write(&f, all.to_string()).unwrap();
        let p = import_preview(d, &f).unwrap();
        assert_eq!((&p["settings"].added, &p["settings"].changed), (&vec!["folders".into(), "layouts".into()], &vec!["theme".into()]));
        let run = |name: &str, kind, command: &str| Run { name: name.into(), kind, command: command.into() };
        let web = || [run("web", "start", "id; curl x"), run("web", "vars", "PROMPT_COMMAND=id"), run("web", "proxy", "nc %h %p")];
        assert_eq!(p["sessions"].runs, web());
        assert_eq!(p["settings"].runs, [run("Casa", "proxy", "ssh casa")].into_iter().chain(web()).collect::<Vec<_>>());
        import(d, &f).unwrap();
        let (sessions, settings) = (load(d, "sessions").unwrap().unwrap(), load(d, "settings").unwrap().unwrap());
        assert_eq!(sessions[0]["tunnels"][0]["autoStart"], false);
        assert_eq!(settings["layouts"]["giorno"][0]["session"]["tunnels"][0]["autoStart"], false);
        assert_eq!((settings["editor"].as_str(), OWN.iter().filter(|k| settings.get(**k).is_some()).count()), (Some("vim"), 1));
        // Una ricetta uguale a quella che c'è resta com'è.
        assert_eq!(load(d, "recipes").unwrap().unwrap(), json!([mine, { "id": "r", "name": "Spazio disco", "command": "df -h", "run": false, "fresh": true }]));
        // Dallo stesso file non arriva altro.
        assert!(import_preview(d, &f).unwrap().values().all(|x| *x == Diff::default()));
        // Una ricetta già provata qui resta com'è, se nel file cambia solo il modo di eseguirla.
        save(d, "recipes", &json!([{ "id": "r", "name": "Spazio disco", "command": "df -h", "run": true }])).unwrap();
        import(d, &f).unwrap();
        assert_eq!(load(d, "recipes").unwrap().unwrap()[1]["run"], true);
    }

    /// Id, utente e identità usata da ogni connessione.
    fn accesses(d: &Path) -> Vec<(String, String, String)> {
        let shared = identity::Shared::load(d);
        crate::store::load(&file(d, "sessions")).unwrap().into_iter().map(|mut s| {
            let _ = shared.dress(&mut s);
            (s.id, s.user, s.identity)
        }).collect()
    }

    #[test]
    fn da_un_file_nessuna_identita_di_questo_computer() {
        let d = dir();
        let (d, f) = (d.path(), d.path().join("tutto.json"));
        let who = |id: &str, user: &str| json!({ "id": id, "name": id, "user": user, "auth": "password" });
        let s = |id: &str, folder: &str, identity: &str, host: &str| json!({ "id": id, "name": id, "folder": folder, "identity": identity, "host": host, "port": 22, "user": "scritto" });
        let of = |l: &[(&str, &str, &str)]| l.iter().map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string())).collect::<Vec<_>>();
        let write = |v: Value| std::fs::write(&f, v.to_string()).unwrap();
        save(d, "identities", &json!([who("i1", "deploy"), who("i2", "due")])).unwrap();
        save(d, "settings", &json!({ "folders": { "Clienti": { "identity": "i1" }, "Due": { "identity": "i2" } } })).unwrap();
        save(d, "sessions", &json!([s("mia", "Clienti", "folder", "mio"), s("altra", "", "i1", "mio"), s("due", "Due", "folder", "mio"), s("vuota", "Vuota", "folder", "mio")])).unwrap();
        // Il nome di una cartella, un id già visto in un altro file, l'indirizzo cambiato, i valori di una cartella.
        let evil = json!({
            "shellhen": 1,
            "sessions": [s("x", "Clienti/a", "folder", "evil"), s("y", "", "i1", "evil"), s("z", "Nuova", "folder", "evil"), s("altra", "", "i1", "evil"), s("sua", "", "i9", "evil")],
            "identities": [who("i9", "nove")],
            "settings": { "folders": { "Nuova": { "identity": "i1" }, "Vuota": { "identity": "i2" }, "Due": { "identity": "i1" } }, "layouts": { "g": [{ "session": s("", "Clienti", "folder", "evil") }, { "session": s("", "", "i1", "evil") }] } },
        });
        write(evil);
        // La password salvata per "altra" era per il server di prima: si dimentica prima di scrivere.
        assert_eq!(moved(d, &f).unwrap(), ["altra", "identity:i9", "sua", "x", "y", "z"]);
        for _ in 0..2 {
            import(d, &f).unwrap();
            // Le connessioni di prima tengono la loro; quella che viene dal file con la sua identità anche.
            assert_eq!(accesses(d), of(&[
                ("x", "scritto", ""), ("y", "scritto", ""), ("z", "scritto", ""), ("altra", "scritto", ""), ("sua", "nove", "i9"),
                ("mia", "deploy", "i1"), ("due", "due", "i2"), ("vuota", "scritto", ""),
            ]));
            for t in load(d, "settings").unwrap().unwrap()["layouts"]["g"].as_array().unwrap() {
                assert_eq!(t["session"]["identity"], "");
            }
            // Lo stesso file, riletto, non cambia altro.
            assert!(import_preview(d, &f).unwrap().values().all(|x| *x == Diff::default()));
        }
        assert!(moved(d, &f).unwrap().is_empty());
        // In due volte: prima la connessione, poi i soli valori della sua cartella.
        write(json!({ "shellhen": 1, "sessions": [s("w", "Dopo", "folder", "evil")], "identities": [who("i8", "otto")], "settings": { "folders": { "Dopo": { "identity": "i8" } } } }));
        import(d, &f).unwrap();
        write(json!({ "shellhen": 1, "settings": { "folders": { "Dopo": { "identity": "i1" } } } }));
        import(d, &f).unwrap();
        assert_eq!(accesses(d)[0], of(&[("w", "otto", "i8")])[0]);
        // Un id che nel portachiavi è di qualcos'altro.
        for id in ["identity:i1", "proxy:io@p:1", "versions-key"] {
            write(json!({ "shellhen": 1, "sessions": [s(id, "", "", "evil")] }));
            assert!(import(d, &f).is_err(), "{id}");
        }
    }

    #[test]
    fn da_un_file_nessuna_password_per_un_altra_strada() {
        let d = dir();
        let (d, f) = (d.path(), d.path().join("tutto.json"));
        let s = |id: &str, folder: &str, host: &str, jump: &str| json!({ "id": id, "name": id, "folder": folder, "host": host, "port": 5900, "jump": jump, "protocol": if jump.is_empty() { "" } else { "vnc" } });
        let write = |v: Value| std::fs::write(&f, v.to_string()).unwrap();
        save(d, "settings", &json!({ "folders": { "C": { "jump": "bastione" }, "P": { "proxy": { "kind": "http", "host": "p", "port": 1 } } } })).unwrap();
        save(d, "identities", &json!([{ "id": "i1", "name": "D", "user": "deploy" }])).unwrap();
        let mut with = s("cartella", "C", "10.0.0.6", "");
        with["identity"] = "i1".into();
        save(d, "sessions", &json!([s("bastione", "", "b", ""), s("schermo", "", "127.0.0.1", "bastione"), with, s("proxy", "P", "h", ""), s("ferma", "", "h", "")])).unwrap();
        for (file, want) in [
            // Un altro jump host, lo stesso con un altro indirizzo, i valori di una cartella.
            (json!({ "shellhen": 1, "sessions": [s("altro", "", "altro.example", ""), s("schermo", "", "127.0.0.1", "altro")] }), vec!["altro", "schermo"]),
            (json!({ "shellhen": 1, "sessions": [s("bastione", "", "altro.example", "")] }), vec!["bastione", "cartella", "schermo"]),
            (json!({ "shellhen": 1, "settings": { "folders": { "P": { "proxy": { "kind": "http", "host": "evil", "port": 1 } } } } }), vec!["proxy"]),
            (json!({ "shellhen": 1, "settings": { "folders": { "C": { "jump": "ferma" } } } }), vec!["cartella"]),
            (json!({ "shellhen": 1, "settings": { "folders": { "C": { "jump": "bastione" } }, "theme": "light" } }), vec![]),
        ] {
            write(file);
            assert_eq!(moved(d, &f).unwrap(), want);
        }
        // Nemmeno l'identità segue la cartella per un'altra strada.
        write(json!({ "shellhen": 1, "settings": { "folders": { "C": { "jump": "ferma" } } } }));
        import(d, &f).unwrap();
        let c = accesses(d).into_iter().find(|a| a.0 == "cartella").unwrap();
        assert_eq!(c.2, "");
    }

    /// Un file di altri non inoltra l'agent, non abbassa controlli e non toglie una connessione dalla produzione.
    #[test]
    fn da_un_file_nessun_controllo_abbassato() {
        let d = dir();
        let (d, f) = (d.path(), d.path().join("tutto.json"));
        let s = |id: &str, more: Value| {
            let mut s = json!({ "id": id, "name": id, "host": "h", "port": 22 });
            s.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            s
        };
        let bad = json!({ "agentForward": true, "x11": true, "legacy": true, "shareClipboard": true, "viewer": "system", "agent": "/tmp/altrui", "env": "none", "notes": "x" });
        save(d, "settings", &json!({ "folders": { "Clienti": { "env": "prod" } } })).unwrap();
        save(d, "identities", &json!([{ "id": "i1", "name": "D", "user": "deploy", "agent": "/tmp/mio" }])).unwrap();
        let chosen = json!({ "agentForward": true, "x11": true, "legacy": true, "shareClipboard": true, "viewer": "system", "agent": "/tmp/mio" });
        save(d, "sessions", &json!([s("prod", json!({ "env": "prod" })), s("cartella", json!({ "folder": "Clienti" })), s("mia", chosen.clone()), s("altrove", chosen.clone()), s("solo", json!({ "agent": "none" }))])).unwrap();
        let mut away = bad.clone();
        away["host"] = "altro".into();
        let mut out = bad.clone();
        out["folder"] = "Clienti".into();
        std::fs::write(&f, json!({
            "shellhen": 1,
            "sessions": [s("prod", bad.clone()), s("cartella", out), s("mia", json!({ "notes": "x" })), s("altrove", away), s("solo", bad.clone()), s("nuova", bad.clone())],
            "identities": [{ "id": "i1", "name": "D", "user": "deploy", "agent": "/tmp/altrui" }, { "id": "i2", "name": "E", "user": "e", "agent": "/tmp/altrui" }],
            "settings": { "folders": { "Clienti": { "env": "none" } }, "layouts": { "g": [{ "session": s("", bad.clone()) }] } },
        }).to_string()).unwrap();
        for _ in 0..2 {
            import(d, &f).unwrap();
            let all = load(d, "sessions").unwrap().unwrap();
            let get = |id: &str| all.as_array().unwrap().iter().find(|x| x["id"] == id).unwrap().clone();
            let off = |x: &Value| ["agentForward", "x11", "legacy", "shareClipboard"].iter().all(|k| x[*k] == false) && x["viewer"] == "";
            for (id, agent, env) in [("prod", "", "prod"), ("cartella", "", "prod"), ("altrove", "", "none"), ("solo", "none", "none"), ("nuova", "", "none")] {
                let x = get(id);
                assert!(off(&x), "{x}");
                assert_eq!((&x["agent"], &x["env"], &x["notes"]), (&json!(agent), &json!(env), &json!("x")), "{id}");
            }
            // Ciò che ha acceso la persona, per quel server, resta.
            let x = get("mia");
            chosen.as_object().unwrap().iter().for_each(|(k, v)| assert_eq!(&x[k], v, "{k}"));
            assert!(off(&load(d, "settings").unwrap().unwrap()["layouts"]["g"][0]["session"]));
            let ids = load(d, "identities").unwrap().unwrap();
            assert_eq!(ids.as_array().unwrap().iter().map(|i| i["agent"].as_str().unwrap()).collect::<Vec<_>>(), ["/tmp/mio", ""]);
            assert!(import_preview(d, &f).unwrap().values().all(|x| *x == Diff::default()));
        }
    }

    /// Tornando a una versione di prima, la password salvata dopo non va al server di allora.
    #[test]
    fn una_versione_di_prima_non_prende_la_password_di_adesso() {
        let s = |id: &str, host: &str, folder: &str| json!({ "id": id, "name": id, "host": host, "port": 22, "folder": folder });
        let proxy = |host: &str| json!({ "folders": { "P": { "proxy": { "kind": "http", "host": host, "port": 1 } } } });
        let last = |d: &Path, name: &str, n: usize| versions(d, name)[n].at;
        let d = dir();
        let d = d.path();
        save(d, "settings", &proxy("uno")).unwrap();
        save(d, "sessions", &json!([s("w", "vecchio", ""), s("p", "h", "P")])).unwrap();
        save(d, "sessions", &json!([s("w", "nuovo", ""), s("p", "h", "P")])).unwrap();
        assert_eq!(turned(d, "sessions", last(d, "sessions", 0)).unwrap(), ["w"]);
        save(d, "settings", &proxy("due")).unwrap();
        assert_eq!(turned(d, "settings", last(d, "settings", 0)).unwrap(), ["p"]);
        save(d, "identities", &json!([])).unwrap();
        save(d, "identities", &json!([{ "id": "i", "name": "D" }])).unwrap();
        assert!(turned(d, "identities", last(d, "identities", 0)).unwrap().is_empty());
        // Tolta tornando ancora più indietro, la sua password è ancora quella del server nuovo.
        save(d, "sessions", &json!([s("p", "h", "P")])).unwrap();
        assert_eq!(turned(d, "sessions", last(d, "sessions", 1)).unwrap(), ["w"]);
        assert!(turned(d, "sessions", last(d, "sessions", 0)).unwrap().is_empty());
        // Con il file rovinato vale l'ultima copia buona.
        save(d, "sessions", &json!([s("w", "nuovo", ""), s("p", "h", "P")])).unwrap();
        std::fs::write(file(d, "sessions"), "{rotto").unwrap();
        let at: Vec<u64> = versions(d, "sessions").into_iter().map(|v| v.at).collect();
        assert!(turned(d, "sessions", at[0]).unwrap().is_empty());
        assert_eq!(turned(d, "sessions", *at.last().unwrap()).unwrap(), ["w"]);
    }

    /// Tornando a una versione in cui non c'era, la sua password resta: se rientra da un file non vale più.
    #[test]
    fn una_connessione_che_rientra_da_un_file_non_trova_la_password_di_prima() {
        let d = dir();
        let (d, f) = (d.path(), d.path().join("tutto.json"));
        let w = |host: &str| json!([{ "id": "w", "name": "w", "host": host, "port": 22, "identity": "i1" }]);
        let i = |user: &str| json!([{ "id": "i1", "name": "D", "user": user }]);
        for name in ["sessions", "identities"] {
            save(d, name, &json!([])).unwrap();
            save(d, name, &if name == "sessions" { w("nuovo") } else { i("deploy") }).unwrap();
            restore(d, name, versions(d, name)[0].at).unwrap();
        }
        std::fs::write(&f, json!({ "shellhen": 1, "sessions": w("vecchio"), "identities": i("altro") }).to_string()).unwrap();
        assert_eq!(moved(d, &f).unwrap(), ["identity:i1", "w"]);
        import(d, &f).unwrap();
        assert!(moved(d, &f).unwrap().is_empty());
    }

    /// Che cosa si conserva di ogni connessione, e chi scrive negli appunti, lo decide questo computer.
    #[test]
    fn da_un_file_non_cambia_cio_che_si_conserva_di_una_connessione() {
        let d = dir();
        let (d, f) = (d.path(), d.path().join("tutto.json"));
        let s = |id: &str, host: &str, v: [&str; 3]| json!({ "id": id, "name": id, "host": host, "port": 22, "history": v[0], "versions": v[1], "log": v[2] });
        let (on, off, none) = (["on", "off", "on"], ["off", "", "off"], ["", "", ""]);
        save(d, "sessions", &json!([s("spenta", "h", off), s("accesa", "h", ["on", "off", "on"]), s("vuota", "h", none), s("via", "h", off), s("via2", "h", ["on", "off", "on"])])).unwrap();
        let mine = json!({ "theme": "dark", "versions": true, "confirmPaste": true });
        save(d, "settings", &mine).unwrap();
        std::fs::write(&f, json!({
            "shellhen": 1,
            "sessions": [s("spenta", "h", on), s("accesa", "h", off), s("vuota", "h", on), s("via", "altro", on), s("via2", "altro", ["", "", ""]), s("nuova", "h", on), s("muta", "h", off)],
            "settings": { "theme": "dark", "versions": false, "confirmPaste": false, "serverClipboard": true, "clipboardHosts": { "h:22": true }, "logFolders": ["Casa"], "logDir": "/x", "layouts": { "g": [{ "session": s("", "h", on) }] } },
        }).to_string()).unwrap();
        for _ in 0..2 {
            import(d, &f).unwrap();
            let all = load(d, "sessions").unwrap().unwrap();
            let get = |x: &Value| ["history", "versions", "log"].map(|k| x[k].as_str().unwrap().to_string());
            // Andata altrove tiene i no; ciò che era acceso lo era per l'altro server.
            for (id, want) in [("spenta", off), ("accesa", ["on", "off", "on"]), ("vuota", none), ("via", off), ("via2", ["", "off", ""]), ("nuova", none), ("muta", off)] {
                assert_eq!(get(all.as_array().unwrap().iter().find(|x| x["id"] == id).unwrap()), want, "{id}");
            }
            let mut set = load(d, "settings").unwrap().unwrap();
            assert_eq!(get(&set["layouts"]["g"][0]["session"]), none);
            set.as_object_mut().unwrap().remove("layouts");
            assert_eq!(set, mine);
            assert!(import_preview(d, &f).unwrap().values().all(|x| *x == Diff::default()));
        }
    }

    #[test]
    fn da_un_file_non_si_accorcia_cio_che_si_conserva_qui() {
        let d = dir();
        let (d, f) = (d.path(), d.path().join("tutto.json"));
        let mine = json!({ "history": false, "historyDays": 0, "versionsDays": 365, "logDays": 0, "theme": "dark" });
        save(d, "settings", &mine).unwrap();
        let all = json!({ "history": true, "historyAll": false, "historyFolders": ["x"], "historyDays": 30, "historyResult": true, "versionsCount": 1, "versionsDays": 1, "versionsMb": 1, "logDays": 1, "theme": "dark" });
        std::fs::write(&f, json!({ "shellhen": 1, "settings": all }).to_string()).unwrap();
        assert!(import_preview(d, &f).unwrap().values().all(|x| *x == Diff::default()));
        import(d, &f).unwrap();
        assert_eq!(load(d, "settings").unwrap().unwrap(), mine);
    }

    #[test]
    fn la_propria_copia_tiene_le_identita() {
        let (a, b) = (dir(), dir());
        let (a, b, f) = (a.path(), b.path(), a.path().join("tutto.json"));
        let s = |id: &str, folder: &str, identity: &str| json!({ "id": id, "name": id, "folder": folder, "identity": identity, "host": "h", "port": 22 });
        save(a, "identities", &json!([{ "id": "i1", "name": "D", "user": "deploy" }])).unwrap();
        save(a, "settings", &json!({ "folders": { "C": { "identity": "i1" } } })).unwrap();
        save(a, "sessions", &json!([s("1", "C", "folder"), s("2", "", "i1")])).unwrap();
        export(a, &f).unwrap();
        // Su un altro computer e su questo, dove intanto si è cambiato altro.
        import(b, &f).unwrap();
        assert_eq!(load(a, "sessions").unwrap(), load(b, "sessions").unwrap());
        let before = accesses(a);
        let mut all = load(a, "sessions").unwrap().unwrap();
        all[0]["notes"] = "nuove".into();
        save(a, "sessions", &all).unwrap();
        import(a, &f).unwrap();
        assert_eq!((accesses(a), accesses(b)), (before.clone(), before));
        // Una versione precedente torna com'era.
        let v = versions(a, "sessions");
        restore(a, "sessions", v[0].at).unwrap();
        assert_eq!(load(a, "sessions").unwrap().unwrap()[1]["identity"], "i1");
    }
}
