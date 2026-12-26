//! Gli stessi dati su più computer, senza un servizio in mezzo: un file cifrato che ogni
//! computer legge, unisce ai suoi dati e riscrive. Il progetto è in docs/dati-condivisi.md.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use age::secrecy::SecretString;
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

use crate::backup::{self, clean, Diff};
use crate::disk;
use crate::identity::{self, Shared, ACCESS};
use crate::past;
use crate::put::mark as digest;
use crate::ssh::{err, Res};
use crate::secrets;
use crate::store::{self, Session};

pub const FILE: &str = "shellhen.age";
const MAX: u64 = 20 << 20;
/// Voci tra i segreti. I due punti le tengono lontane dagli id delle connessioni.
pub(crate) const PASSPHRASE: &str = "devices:passphrase";
pub(crate) const HASH: &str = "devices:hash";
/// Quanto costa ogni tentativo a chi prova a indovinare la passphrase: circa un secondo.
const WORK: u8 = if cfg!(debug_assertions) { 10 } else { 18 };

type Obj = Map<String, Value>;
/// Tipo ("sessions", "identities", "recipes", "folders") e id.
type Key = (String, String);
/// Chi ha scritto un valore, e la quante volte.
type Dot = (String, u64);
type Seen = BTreeMap<String, u64>;
/// Le voci divise in gruppi di campi. Il gruppo "" segna la nascita.
type View = BTreeMap<Key, BTreeMap<String, Obj>>;
type Item = BTreeMap<String, (Dot, Obj)>;

const LISTS: [&str; 3] = ["sessions", "identities", "recipes"];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Doc {
    seen: Seen,
    items: BTreeMap<Key, Item>,
    /// Per voce tra i segreti. In `devices.json` c'è l'impronta al posto della password.
    passwords: BTreeMap<String, (Dot, String)>,
}

// ---- forma dei dati ----

/// Campi che cambiano insieme: mescolati darebbero un server o un accesso che nessuno ha scritto.
fn group(kind: &str, field: &str) -> String {
    match (kind, field) {
        ("sessions", "protocol" | "host" | "port" | "tls" | "base" | "region") => "place",
        ("sessions" | "identities", f) if f == "identity" || ACCESS.contains(&f) => "access",
        ("sessions" | "folders", "jump" | "proxy") => "road",
        ("recipes", "command" | "run") => "command",
        _ => field,
    }
    .into()
}

/// Toglie ciò che resta di ogni computer e scrive per intero ciò che può mancare.
fn tidy(kind: &str, o: &mut Obj) {
    let scrub = |v: Option<&mut Value>| {
        if let Some(Value::String(t)) = v {
            *t = clean(t);
        }
    };
    o.remove("id");
    match kind {
        "sessions" => {
            for k in ["linked", "team"] {
                o.remove(k);
            }
            for t in o.get_mut("tunnels").and_then(Value::as_array_mut).into_iter().flatten().filter_map(Value::as_object_mut) {
                t.insert("autoStart".into(), false.into());
            }
            scrub(o.get_mut("startCommand"));
            scrub(o.get_mut("proxy").and_then(|p| p.get_mut("command")));
            o.get_mut("envVars").and_then(Value::as_array_mut).into_iter().flatten().for_each(|v| scrub(Some(v)));
        }
        "recipes" => {
            o.remove("fresh");
            for k in ["name", "command", "group", "note"] {
                let v = o.entry(k).or_insert_with(|| "".into());
                scrub(Some(v));
            }
            o.entry("run").or_insert_with(|| false.into());
        }
        "folders" => {
            for k in ["proxy", "identity", "jump", "env", "color"] {
                let v = o.entry(k).or_insert(Value::Null);
                if v == "" || (k == "proxy" && v["kind"].as_str().is_none_or(str::is_empty)) {
                    *v = Value::Null;
                }
            }
            scrub(o.get_mut("proxy").and_then(|p| p.get_mut("command")));
        }
        _ => {}
    }
}

fn split(kind: &str, mut o: Obj) -> BTreeMap<String, Obj> {
    tidy(kind, &mut o);
    let mut out = BTreeMap::from([(String::new(), Obj::new())]);
    for (k, v) in o {
        out.entry(group(kind, &k)).or_default().insert(k, v);
    }
    out
}

fn bare(o: &Obj) -> bool {
    o.values().all(|v| v.is_null() || v == "" || v == false)
}

fn join(item: &Item) -> Obj {
    item.values().flat_map(|(_, o)| o.clone()).collect()
}

fn valid_id(id: &str) -> bool {
    !id.is_empty() && !id.contains(':') && id != past::ENTRY
}

impl Doc {
    /// Lo stesso JSON di "Esporta tutto": senza Shellhen si legge con `age -d`.
    fn to_value(&self) -> Value {
        let (mut lists, mut folders, mut marks) = (BTreeMap::from(LISTS.map(|k| (k, vec![]))), Obj::new(), json!({}));
        for ((kind, id), item) in &self.items {
            let mut o = join(item);
            let stamps: Obj = item.iter().map(|(g, ((who, n), _))| (g.clone(), format!("{who}:{n}").into())).collect();
            marks[kind][id] = stamps.into();
            if kind == "folders" {
                o.retain(|_, v| !v.is_null());
                folders.insert(id.clone(), o.into());
            } else if let Some(list) = lists.get_mut(kind.as_str()) {
                if kind == "recipes" {
                    o.retain(|k, v| !(["group", "note"].contains(&k.as_str()) && v == ""));
                }
                o.insert("id".into(), id.clone().into());
                list.push(Value::Object(o));
            }
        }
        for (id, ((who, n), _)) in &self.passwords {
            marks["passwords"][id] = format!("{who}:{n}").into();
        }
        let mut out = json!({ "shellhen": 1, "settings": { "folders": folders }, "sync": { "version": 1, "seen": self.seen, "marks": marks } });
        for (k, list) in lists {
            out[k] = list.into();
        }
        if !self.passwords.is_empty() {
            out["passwords"] = self.passwords.iter().map(|(k, (_, v))| (k.clone(), v.clone().into())).collect::<Obj>().into();
        }
        out
    }

    fn from_value(v: &Value) -> Res<Doc> {
        let bad = |what: &str| format!("Il file comune è danneggiato: {what}");
        match v["sync"]["version"].as_u64() {
            Some(1) => {}
            Some(_) => return Err("Il file comune viene da una versione più recente di Shellhen: aggiorna questo computer".into()),
            None => return Err(bad("sync")),
        }
        let dot = |v: &Value| -> Option<Dot> {
            let (who, n) = v.as_str()?.split_once(':')?;
            Some((who.into(), n.parse().ok()?))
        };
        let marks = &v["sync"]["marks"];
        let mut doc = Doc { seen: Seen::deserialize(&v["sync"]["seen"]).map_err(|e| bad(&e.to_string()))?, ..Default::default() };
        let mut raw: Vec<(Key, Obj)> = vec![];
        for kind in LISTS {
            // Solo la forma: i campi di una versione più nuova devono restare nel file.
            backup::parse(kind, &serde_json::to_vec(&v[kind]).map_err(err)?).map_err(|e| bad(&e))?;
            for o in v[kind].as_array().into_iter().flatten().filter_map(Value::as_object) {
                let id = o.get("id").and_then(Value::as_str).filter(|id| valid_id(id)).ok_or_else(|| bad(kind))?;
                raw.push(((kind.into(), id.into()), o.clone()));
            }
        }
        for (name, o) in v["settings"]["folders"].as_object().into_iter().flatten() {
            identity::Defaults::deserialize(o).map_err(|e| bad(&e.to_string()))?;
            raw.push((("folders".into(), name.clone()), o.as_object().cloned().unwrap_or_default()));
        }
        for (key, o) in raw {
            let at = &marks[&key.0][&key.1];
            let mut item = Item::new();
            for (g, fields) in split(&key.0, o) {
                match dot(&at[&g]) {
                    Some(d) => drop(item.insert(g, (d, fields))),
                    // Un campo che chi ha scritto il file non conosceva.
                    None if !g.is_empty() && bare(&fields) => {}
                    None => return Err(bad(&key.0)),
                }
            }
            if doc.items.insert(key, item).is_some() {
                return Err(bad("id"));
            }
        }
        for (id, p) in v["passwords"].as_object().into_iter().flatten() {
            let d = dot(&marks["passwords"][id]).ok_or_else(|| bad("passwords"))?;
            doc.passwords.insert(id.clone(), (d, p.as_str().unwrap_or_default().into()));
        }
        Ok(doc)
    }

    /// Segna ciò che è cambiato qui dall'ultima volta.
    fn note(&mut self, now: &View, skip: &HashSet<String>, me: &str) -> bool {
        let dot: Dot = (me.into(), self.seen.get(me).unwrap_or(&0) + 1);
        let before = self.items.len();
        self.items.retain(|k, _| now.contains_key(k) || (k.0 == "sessions" && skip.contains(&k.1)));
        let mut used = self.items.len() != before;
        for (key, groups) in now {
            let item = self.items.entry(key.clone()).or_default();
            for (g, fields) in groups {
                if item.get(g).is_none_or(|(_, old)| old != fields) {
                    item.insert(g.clone(), (dot.clone(), fields.clone()));
                    used = true;
                }
            }
        }
        if used {
            self.seen.insert(dot.0, dot.1);
        }
        used
    }

    fn name(&self, key: &Key) -> Option<String> {
        let o = Value::Object(join(self.items.get(key)?));
        Some(backup::title(&o, if key.0 == "folders" { &key.1 } else { "" }))
    }
}

/// La connessione o l'identità di una voce tra i segreti.
fn owner(secret: &str) -> Key {
    match secret.strip_prefix("identity:") {
        Some(id) => ("identities".into(), id.into()),
        None => ("sessions".into(), secret.into()),
    }
}

// ---- unione ----

#[derive(Clone, Copy, Debug, PartialEq)]
enum Side {
    Mine,
    Theirs,
    Clash,
}

fn knows(seen: &Seen, d: &Dot) -> bool {
    seen.get(&d.0).is_some_and(|n| *n >= d.1)
}

/// Vale il valore scritto da chi aveva già visto l'altro.
fn newer<T: PartialEq>(a: &(Dot, T), b: &(Dot, T), mine: &Seen, theirs: &Seen) -> Side {
    match (knows(theirs, &a.0), knows(mine, &b.0)) {
        (true, false) => Side::Theirs,
        (false, true) => Side::Mine,
        // Scritto uguale da tutti e due: un segno solo, lo stesso ovunque.
        _ if a.1 == b.1 => if a.0 >= b.0 { Side::Mine } else { Side::Theirs },
        _ => Side::Clash,
    }
}

#[derive(Debug, PartialEq, Serialize)]
pub struct Clash {
    pub key: String,
    pub kind: String,
    pub name: String,
    /// "here" o "there": da una parte è stata eliminata, dall'altra cambiata.
    pub deleted: &'static str,
    /// Campo, valore di qui e valore del file. Delle password si dice solo che sono diverse.
    pub fields: Vec<(String, Value, Value)>,
}

/// `choices`: per voce in conflitto, "mine" o "theirs". `unsure`: password di `a` che non si sa
/// quando sono state scritte; se nel file ce n'è un'altra si chiede.
fn merge(a: &Doc, b: &Doc, me: &str, choices: &HashMap<String, String>, unsure: &HashSet<String>) -> (Doc, Vec<Clash>) {
    let mut out = Doc { seen: a.seen.clone(), ..Default::default() };
    for (who, n) in &b.seen {
        let mine = out.seen.entry(who.clone()).or_default();
        *mine = (*mine).max(*n);
    }
    let dot: Dot = (me.into(), out.seen.get(me).unwrap_or(&0) + 1);
    let (mut clashes, mut chose) = (vec![], false);
    let keys: std::collections::BTreeSet<&Key> = a.items.keys().chain(b.items.keys()).collect();
    for key in keys {
        let id = format!("{}/{}", key.0, key.1);
        let choice = choices.get(&id).map(String::as_str);
        let mut clash = |deleted, fields| clashes.push(Clash { key: id.clone(), kind: key.0.clone(), name: a.name(key).or_else(|| b.name(key)).unwrap_or_default(), deleted, fields });
        match (a.items.get(key), b.items.get(key)) {
            (Some(x), Some(y)) => {
                let (mut item, mut fields) = (Item::new(), vec![]);
                for g in x.keys().chain(y.keys().filter(|g| !x.contains_key(*g))) {
                    let one = match (x.get(g), y.get(g)) {
                        (Some(m), Some(t)) => match newer(m, t, &a.seen, &b.seen) {
                            Side::Mine => m.clone(),
                            Side::Theirs => t.clone(),
                            Side::Clash => {
                                fields.extend(m.1.iter().filter(|(k, v)| t.1.get(*k) != Some(v)).map(|(k, v)| (k.clone(), v.clone(), t.1.get(k).cloned().unwrap_or_default())));
                                (dot.clone(), if choice == Some("theirs") { t.1.clone() } else { m.1.clone() })
                            }
                        },
                        (m, t) => m.or(t).cloned().unwrap_or_default(),
                    };
                    item.insert(g.clone(), one);
                }
                if !fields.is_empty() {
                    if choice.is_none() { clash("", fields) } else { chose = true }
                }
                out.items.insert(key.clone(), item);
            }
            (one, other) => {
                let (item, seen, here) = match (one, other) {
                    (Some(x), _) => (x, &b.seen, true),
                    (_, Some(y)) => (y, &a.seen, false),
                    _ => continue,
                };
                let fresh = |g: &str| item.get(g).is_some_and(|(d, _)| !knows(seen, d));
                if fresh("") {
                    out.items.insert(key.clone(), item.clone());
                    continue;
                }
                // Tutto già visto da chi non l'ha più: l'ha eliminata.
                let new: Vec<&String> = item.keys().filter(|g| fresh(g)).collect();
                if new.is_empty() {
                    continue;
                }
                let keep = if here { "mine" } else { "theirs" };
                match choice {
                    None => {
                        let side = |v: &Value| if here { (v.clone(), Value::Null) } else { (Value::Null, v.clone()) };
                        let fields = new.iter().flat_map(|g| &item[*g].1).map(|(k, v)| (k.clone(), side(v).0, side(v).1)).collect();
                        clash(if here { "there" } else { "here" }, fields);
                        out.items.insert(key.clone(), item.clone());
                    }
                    Some(c) => {
                        chose = true;
                        if c == keep {
                            // Un segno nuovo: chi l'aveva eliminata la riconosce come nuova.
                            out.items.insert(key.clone(), item.iter().map(|(g, (_, o))| (g.clone(), (dot.clone(), o.clone()))).collect());
                        }
                    }
                }
            }
        }
    }
    // Contano la strada, con jump host e proxy, e la cifratura; cartella e regione no: il server è lo stesso.
    let places = |d: &Doc| -> HashMap<String, (String, String)> {
        let l = as_local(d);
        let all = sessions(&l.lists["sessions"]);
        let mut to = l.shared().places(&all);
        all.into_iter().filter_map(|s| Some((s.id.clone(), (to.remove(&s.id)?, s.tls)))).collect()
    };
    let some = !(a.passwords.is_empty() && b.passwords.is_empty());
    let (of_a, of_b, of_out) = if some { (places(a), places(b), places(&out)) } else { Default::default() };
    let ids: std::collections::BTreeSet<&String> = a.passwords.keys().chain(b.passwords.keys()).collect();
    for id in ids {
        let key = owner(id);
        // Eliminata la connessione se ne va anche la password.
        if !out.items.contains_key(&key) {
            continue;
        }
        // Una password vale per il server per cui è stata scritta: se ha vinto l'altro, si perde.
        let fits = |d: &HashMap<_, _>| key.0 != "sessions" || d.get(&key.1) == of_out.get(&key.1);
        let one = match (a.passwords.get(id).filter(|_| fits(&of_a)), b.passwords.get(id).filter(|_| fits(&of_b))) {
            (Some(m), Some(t)) => match newer(m, t, &a.seen, &b.seen) {
                // Già arrivata, ma qui non si era riusciti a salvarla: vedi `step`.
                _ if m.0 == t.0 => t.clone(),
                Side::Mine if !unsure.contains(id) => m.clone(),
                Side::Theirs if !unsure.contains(id) => t.clone(),
                _ => {
                    let at = format!("passwords/{id}");
                    let choice = choices.get(&at);
                    if choice.is_none() {
                        clashes.push(Clash { key: at, kind: "passwords".into(), name: out.name(&key).unwrap_or_default(), deleted: "", fields: vec![] });
                    }
                    chose |= choice.is_some();
                    (dot.clone(), if choice.is_some_and(|c| c == "theirs") { t.1.clone() } else { m.1.clone() })
                }
            },
            (m, t) => match m.or(t) {
                Some(x) => x.clone(),
                None => continue,
            },
        };
        out.passwords.insert(id.clone(), one);
    }
    if chose {
        out.seen.insert(dot.0, dot.1);
    }
    (out, clashes)
}

// ---- dati di questo computer ----

#[derive(Clone, Debug, PartialEq)]
struct Local {
    lists: BTreeMap<&'static str, Value>,
    settings: Value,
}

fn sessions(v: &Value) -> Vec<Session> {
    Vec::deserialize(v).unwrap_or_default()
}

impl Local {
    /// Un file sparito non è un elenco vuoto: eliminerebbe tutto anche dagli altri computer.
    fn load(dir: &Path, doc: &Doc) -> Res<Local> {
        let had = |kind: &str| doc.items.keys().any(|k| k.0 == kind);
        let read = |name: &'static str, kind: &str, empty: Value| match backup::load(dir, name)? {
            Some(v) => Ok(v),
            None if had(kind) => Err(format!("Manca un file dei dati di questo computer: {}. Riapri Shellhen per recuperare l'ultima copia", backup::file(dir, name).display())),
            None => Ok(empty),
        };
        let mut lists = BTreeMap::new();
        for k in LISTS {
            lists.insert(k, read(k, k, json!([]))?);
        }
        Ok(Local { lists, settings: read("settings", "folders", json!({}))? })
    }

    /// Connessioni che non passano da qui: le decide ~/.ssh/config, oppure la squadra.
    fn skip(&self) -> HashSet<String> {
        sessions(&self.lists["sessions"]).into_iter().filter(|s| s.linked || !s.team.is_empty()).map(|s| s.id).collect()
    }

    fn view(&self, skip: &HashSet<String>) -> View {
        let mut out = View::new();
        for (kind, list) in &self.lists {
            for o in list.as_array().into_iter().flatten().filter_map(Value::as_object) {
                let id = o.get("id").and_then(Value::as_str).unwrap_or_default();
                if valid_id(id) && !(*kind == "sessions" && skip.contains(id)) {
                    out.insert((kind.to_string(), id.into()), split(kind, o.clone()));
                }
            }
        }
        for (name, o) in self.settings["folders"].as_object().into_iter().flatten() {
            let groups = split("folders", o.as_object().cloned().unwrap_or_default());
            if !groups.values().all(bare) {
                out.insert(("folders".into(), name.clone()), groups);
            }
        }
        out
    }

    /// I dati di qui dopo l'unione: cambia solo ciò che è diverso.
    fn with(&self, doc: &Doc, skip: &HashSet<String>) -> Res<Local> {
        let was = self.view(skip);
        let mut out = self.clone();
        for (kind, list) in &mut out.lists {
            let mut left: BTreeMap<&str, &Item> = doc.items.iter().filter(|(k, _)| k.0 == *kind).map(|(k, i)| (k.1.as_str(), i)).collect();
            let mut all = vec![];
            for x in list.as_array().into_iter().flatten() {
                let id = x["id"].as_str().unwrap_or_default();
                let apart = !valid_id(id) || (*kind == "sessions" && skip.contains(id));
                match left.remove(id) {
                    _ if apart => all.push(x.clone()),
                    Some(item) => all.push(overlay(kind, x, item, was.get(&(kind.to_string(), id.into())))),
                    None => {}
                }
            }
            all.extend(left.into_iter().filter(|(id, _)| !(*kind == "sessions" && skip.contains(*id))).map(|(id, item)| overlay(kind, &json!({ "id": id }), item, None)));
            *list = backup::parse(kind, &serde_json::to_vec(&all).map_err(err)?)?;
        }
        let mut folders = out.settings["folders"].as_object().cloned().unwrap_or_default();
        folders.retain(|k, _| !was.contains_key(&("folders".into(), k.clone())) || doc.items.contains_key(&("folders".into(), k.clone())));
        for ((_, name), item) in doc.items.iter().filter(|(k, _)| k.0 == "folders") {
            let old = folders.get(name).cloned().unwrap_or_else(|| json!({}));
            let mut new = overlay("folders", &old, item, was.get(&("folders".into(), name.clone())));
            if let Some(o) = new.as_object_mut() {
                o.retain(|_, v| !v.is_null());
            }
            folders.insert(name.clone(), new);
        }
        if !folders.is_empty() || !out.settings["folders"].is_null() {
            out.settings["folders"] = folders.into();
        }
        Ok(out)
    }

    fn shared(&self) -> Shared {
        Shared::of(&self.lists["identities"], &self.settings)
    }
}

/// `x` con i gruppi cambiati di `item`. Resta ciò che è solo di questo computer.
fn overlay(kind: &str, x: &Value, item: &Item, was: Option<&BTreeMap<String, Obj>>) -> Value {
    let mut out = x.clone();
    for (g, (_, fields)) in item.iter().filter(|(g, (_, f))| was.and_then(|w| w.get(*g)) != Some(f)) {
        for (k, v) in fields {
            out[k] = v.clone();
        }
        // Una ricetta arrivata o cambiata altrove si legge prima di usarla.
        if kind == "recipes" && g == "command" {
            out["fresh"] = true.into();
        }
    }
    // Avviarsi da solo è un sì a quel tunnel: con un'altra porta o destinazione è un altro.
    let same = |a: &Value, b: &Value| ["id", "kind", "listenPort", "targetHost", "targetPort"].iter().all(|k| a[*k] == b[*k]);
    let auto: Vec<&Value> = x["tunnels"].as_array().into_iter().flatten().filter(|t| t["autoStart"] == true).collect();
    for t in out.get_mut("tunnels").and_then(Value::as_array_mut).into_iter().flatten() {
        let on = auto.iter().any(|o| same(o, t));
        t["autoStart"] = on.into();
    }
    out
}

/// Ciò che non passa senza un sì.
#[derive(Debug, PartialEq, Serialize)]
pub struct Warn {
    pub name: String,
    /// "start", "vars", "proxy", "agent", "x11", "legacy", "plain", "clipboard", "viewer", "socket", "env", "identity" oppure "moved"
    pub kind: &'static str,
    /// Il comando per intero, l'identità o l'indirizzo nuovo.
    pub text: String,
}

fn warnings(old: &Local, new: &Local) -> Vec<Warn> {
    let mut out = vec![];
    let (was, now) = (old.shared(), new.shared());
    let known: HashMap<String, String> = Vec::<identity::Identity>::deserialize(&old.lists["identities"]).unwrap_or_default().into_iter().map(|i| (i.id, i.name)).collect();
    let (before, after) = (sessions(&old.lists["sessions"]), sessions(&new.lists["sessions"]));
    let (turned, places) = (was.moved(&before, &now, &after), now.places(&after));
    for s in after {
        let o = before.iter().find(|o| o.id == s.id);
        let name = if s.name.is_empty() { s.host.clone() } else { s.name.clone() };
        let mut add = |kind, text: String| out.push(Warn { name: name.clone(), kind, text });
        let blank = Session::default();
        let b = o.unwrap_or(&blank);
        for (kind, a, b) in [("start", &s.start_command, &b.start_command), ("vars", &s.env_vars.join("\n"), &b.env_vars.join("\n")), ("proxy", &s.proxy.command, &b.proxy.command)] {
            if !a.trim().is_empty() && a != b {
                add(kind, a.clone());
            }
        }
        for (kind, a, b) in [("agent", s.agent_forward, b.agent_forward), ("x11", s.x11, b.x11), ("legacy", s.legacy, b.legacy)] {
            if a && !b {
                add(kind, String::new());
            }
        }
        if !matches!(s.agent.as_str(), "" | "none") && s.agent != b.agent {
            add("socket", s.agent.clone());
        }
        let moved = turned.contains_key(&s.id);
        if o.is_some_and(|o| !o.same_place(&s)) {
            add("moved", format!("{}:{}", s.host, s.port));
        } else if moved {
            // Il server è lo stesso, ma ci si arriva da un altro jump host o proxy.
            add("way", places[&s.id].lines().skip(1).map(|l| if l.starts_with('?') { "?" } else { l }).collect::<Vec<_>>().join(", "));
        }
        // In chiaro verso un altro server è una scelta nuova.
        if s.is_place() && s.tls == "none" && (moved || b.tls != "none") {
            add("plain", String::new());
        }
        // Gli appunti di qui si leggono da quel server; il programma del sistema parte su questo computer.
        if s.protocol == "rdp" {
            if s.share_clipboard && (moved || !b.share_clipboard) {
                add("clipboard", String::new());
            }
            if s.viewer == "system" && (moved || b.viewer != s.viewer) {
                add("viewer", String::new());
            }
        }
        if o.is_some_and(|o| was.env(o) == "prod") && now.env(&s) != "prod" {
            add("env", String::new());
        }
        let used = |x: &Shared, s: &Session| x.identity(s).ok().flatten().map(|i| i.id.clone()).unwrap_or_default();
        let id = used(&now, &s);
        if let Some(i) = known.get(&id).filter(|_| moved || o.is_none_or(|o| used(&was, o) != id)) {
            add("identity", i.clone());
        }
    }
    for i in Vec::<identity::Identity>::deserialize(&new.lists["identities"]).unwrap_or_default() {
        let same = Vec::<identity::Identity>::deserialize(&old.lists["identities"]).unwrap_or_default().iter().any(|o| o.id == i.id && o.agent == i.agent);
        if !same && !matches!(i.agent.as_str(), "" | "none") {
            out.push(Warn { name: i.name, kind: "socket", text: i.agent });
        }
    }
    for (name, f) in new.settings["folders"].as_object().into_iter().flatten() {
        let c = &f["proxy"]["command"];
        if c.as_str().is_some_and(|c| !c.trim().is_empty()) && old.settings["folders"][name]["proxy"]["command"] != *c {
            out.push(Warn { name: name.clone(), kind: "proxy", text: c.as_str().unwrap_or_default().into() });
        }
    }
    out
}

// ---- un giro ----

/// Dove si leggono e si scrivono le password. Nelle prove è un elenco in memoria.
pub trait Secrets {
    /// Qui arriva da un gestore di password: quella del file non deve prenderne il posto.
    fn managed(&self, id: &str) -> Res<bool>;
    fn get(&self, id: &str) -> Res<Option<String>>;
    fn set(&self, id: &str, value: &str) -> Res<()>;
    fn del(&self, id: &str) -> Res<()>;
}

/// Quelli di questo computer: portachiavi o cassaforte.
struct Mine;

impl Secrets for Mine {
    fn managed(&self, id: &str) -> Res<bool> {
        Ok(secrets::all()?.reference(id)?.is_some_and(|r| !r.item.is_empty()))
    }
    fn get(&self, id: &str) -> Res<Option<String>> {
        Ok(secrets::all()?.get(id)?.map(|s| s.to_string()))
    }
    fn set(&self, id: &str, value: &str) -> Res<()> {
        secrets::all()?.set(id, value)
    }
    fn del(&self, id: &str) -> Res<()> {
        secrets::all()?.delete(id)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Place {
    /// "folder" oppure "server"
    pub kind: String,
    /// La cartella di questo computer, oppure il file sul server.
    pub path: String,
    /// Il server: una connessione salvata.
    pub session: String,
}

/// Ciò che questo computer ricorda dell'ultima unione.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub place: Place,
    /// Mette nel file, e prende da lì, anche le password.
    pub passwords: bool,
    me: String,
    /// Quando è finito bene l'ultimo giro; zero = mai.
    pub last: u64,
    /// Impronta del file comune com'era allora.
    mark: String,
    doc: Value,
}

impl State {
    pub fn new(place: Place, passwords: bool) -> State {
        State { place, passwords, me: name(), doc: Doc::default().to_value(), ..Default::default() }
    }

    pub fn load(dir: &Path) -> Res<Option<State>> {
        let path = dir.join("devices.json");
        match std::fs::read(&path) {
            Ok(b) => serde_json::from_slice(&b).map(Some).map_err(|e| format!("{} è danneggiato: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(err(e)),
        }
    }

    pub fn save(&self, dir: &Path) -> Res<()> {
        disk::write(&dir.join("devices.json"), &serde_json::to_vec(self).map_err(err)?)
    }
}

fn name() -> String {
    uuid::Uuid::new_v4().simple().to_string()[..8].into()
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub struct How {
    /// "auto": passa solo ciò che non chiede un sì. "look": non cambia nulla. "apply": la persona ha visto `stamp`.
    pub mode: String,
    pub stamp: String,
    pub choices: HashMap<String, String>,
}

#[derive(Debug, Default, Serialize)]
pub struct Plan {
    /// "same", "done", "ask" oppure "locked": da solo aspetta che si sblocchi la cassaforte
    pub state: &'static str,
    /// Ciò che cambia qui.
    pub arriving: BTreeMap<&'static str, Diff>,
    /// Ciò che cambia nel file.
    pub leaving: BTreeMap<&'static str, Diff>,
    pub clashes: Vec<Clash>,
    pub warnings: Vec<Warn>,
    /// Password che arrivano qui.
    pub secrets: usize,
    pub stamp: String,
    /// Connessioni e identità eliminate da questo giro.
    pub gone: Vec<String>,
    /// I dati di qui sono cambiati: vanno riletti anche se poi serve un altro sì.
    pub wrote: bool,
}

fn differ(old: &Local, new: &Local) -> BTreeMap<&'static str, Diff> {
    let folders = |l: &Local| l.settings.get("folders").cloned().unwrap_or_else(|| json!({}));
    let mut out: BTreeMap<_, _> = LISTS.into_iter().map(|k| (k, backup::diff(&old.lists[k], &new.lists[k]))).collect();
    out.insert("folders", backup::diff(&folders(old), &folders(new)));
    out.retain(|_, d| *d != Diff::default());
    out
}

fn as_local(doc: &Doc) -> Local {
    let v = doc.to_value();
    Local { lists: LISTS.into_iter().map(|k| (k, v[k].clone())).collect(), settings: v["settings"].clone() }
}

fn hash(key: &str, value: &str) -> String {
    let mut m = Hmac::<sha2::Sha256>::new_from_slice(key.as_bytes()).expect("una chiave di qualunque lunghezza");
    m.update(value.as_bytes());
    m.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect()
}

/// Un giro: legge i dati di qui, li unisce a quelli del file e, se si può, scrive qui. Restituisce
/// che cosa è successo e, se il file va riscritto, il suo contenuto. Prima i dati di qui, poi ciò
/// che si ricorda: interrotto a metà, il giro dopo ritrova tutto.
pub fn step(dir: &Path, st: &mut State, theirs: Option<&Doc>, mark: &str, vault: &dyn Secrets, how: &How) -> Res<(Plan, Option<Value>)> {
    let mut mine = Doc::from_value(&st.doc)?;
    let there = theirs.cloned().unwrap_or_default();
    // I dati di qui vengono da una copia più vecchia: con lo stesso nome si confonderebbero due modifiche.
    if st.me.is_empty() || there.seen.get(&st.me) > mine.seen.get(&st.me) {
        st.me = name();
    }
    let local = Local::load(dir, &mine)?;
    let skip = local.skip();
    let view = local.view(&skip);
    mine.note(&view, &skip, &st.me);

    // Le password che ci sono qui, con il segno dell'ultima volta se sono le stesse.
    let mut hashed = std::mem::take(&mut mine.passwords);
    let mut unsure = HashSet::new();
    let mut here: BTreeMap<String, Option<String>> = BTreeMap::new();
    let mut key = String::new();
    if st.passwords {
        key = match vault.get(HASH)? {
            Some(k) => k,
            None => {
                let k = format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple());
                vault.set(HASH, &k)?;
                // Le impronte di prima non dicono più nulla.
                hashed.clear();
                k
            }
        };
        let dot: Dot = (st.me.clone(), mine.seen.get(&st.me).unwrap_or(&0) + 1);
        let mut used = false;
        for (kind, id) in view.keys().filter(|k| k.0 == "sessions" || k.0 == "identities") {
            let id = if kind == "identities" { identity::secret_id(id) } else { id.clone() };
            // Arriva da un gestore: una copia rimasta qui è vecchia, e non deve andare agli altri.
            if vault.managed(&id)? {
                continue;
            }
            let value = vault.get(&id)?;
            if let Some(v) = &value {
                let old = match (hashed.get(&id), there.passwords.get(&id)) {
                    (Some((d, h)), _) => (*h == hash(&key, v)).then(|| d.clone()),
                    // Mai vista da un giro: uguale a quella del file è la stessa, altrimenti non si sa quale vale.
                    (None, Some((d, t))) if t == v => Some(d.clone()),
                    (None, t) => {
                        if t.is_some() {
                            unsure.insert(id.clone());
                        }
                        None
                    }
                };
                used |= old.is_none();
                mine.passwords.insert(id.clone(), (old.unwrap_or_else(|| dot.clone()), v.clone()));
            }
            here.insert(id, value);
        }
        if used {
            mine.seen.insert(dot.0, dot.1);
        }
    }

    let (merged, clashes) = merge(&mine, &there, &st.me, &how.choices, &unsure);
    let after = local.with(&merged, &skip)?;
    let warnings = warnings(&local, &after);
    let arriving = differ(&local, &after);
    let leaving = differ(&as_local(&there), &as_local(&merged));
    let mut away = HashSet::new();
    for id in merged.passwords.keys().filter(|_| st.passwords) {
        if vault.managed(id)? {
            away.insert(id.clone());
        }
    }
    let list = |l: &Local| sessions(&l.lists["sessions"]);
    let (old, new) = (list(&local), list(&after));
    let moved = local.shared().moved(&old, &after.shared(), &new);
    let come: Vec<(String, String)> = merged
        .passwords
        .iter()
        .filter(|(id, _)| st.passwords && !skip.contains(*id) && !away.contains(*id))
        .filter(|(id, (dot, v))| match here.get(*id) {
            // A chi cambia luogo la password si toglie: quella che vale per il nuovo si rimette, anche se è uguale.
            Some(Some(old)) => old != v || moved.contains_key(*id),
            // Entra ora: ciò che era salvato con quel nome non è suo.
            None => true,
            // Tolta qui apposta: non torna.
            Some(None) => hashed.get(*id).is_none_or(|(d, _)| d != dot),
        })
        .map(|(id, (_, v))| (id.clone(), v.clone()))
        .collect();
    let stamp = digest(format!("{mark}\n{:?}\n{:?}", local.lists, local.settings["folders"]).as_bytes());
    let removed = arriving.values().any(|d| !d.removed.is_empty());
    let mut plan = Plan { state: "ask", arriving, leaving, clashes, warnings, secrets: come.len(), stamp, gone: vec![], wrote: false };
    let quiet = plan.warnings.is_empty() && !removed && st.last > 0;
    let agreed = match how.mode.as_str() {
        "auto" => quiet,
        "apply" => how.stamp == plan.stamp,
        _ => false,
    };
    // Con "look" resta da fare solo se c'è davvero qualcosa.
    let nothing = plan.clashes.is_empty() && plan.arriving.is_empty() && plan.secrets == 0 && theirs.is_some() && merged.items == there.items && merged.passwords == there.passwords;
    if !plan.clashes.is_empty() || !(agreed || nothing) {
        return Ok((plan, None));
    }

    let ids = |l: &Local| Vec::<identity::Identity>::deserialize(&l.lists["identities"]).unwrap_or_default().into_iter().map(|i| i.id).collect::<Vec<_>>();
    // Prima di scrivere: se non si riesce a toglierla, la password vecchia non va al server nuovo. Può essere
    // rimasta anche a chi qui non c'era più: vedi `backup::moved`. Quella che resta uguale non si tocca.
    let same = |id: &str| come.iter().any(|(i, v)| i == id && here.get(id).is_some_and(|h| h.as_ref() == Some(v)));
    moved.keys().filter(|id| !same(id)).try_for_each(|id| vault.del(id))?;
    new.iter().filter(|s| !old.iter().any(|o| o.id == s.id)).try_for_each(|s| vault.del(&s.id))?;
    let had = ids(&local);
    ids(&after).iter().filter(|i| !had.contains(i)).try_for_each(|i| vault.del(&identity::secret_id(i)))?;
    let lost: Vec<String> = old.iter().filter(|o| !new.iter().any(|s| s.id == o.id)).map(|o| o.id.clone()).collect();
    if !lost.is_empty() {
        store::removing(dir, &lost)?;
    }
    for k in LISTS {
        if after.lists[k] != local.lists[k] {
            backup::save(dir, k, &after.lists[k])?;
        }
    }
    if after.settings != local.settings {
        backup::save(dir, "settings", &after.settings)?;
    }
    plan.state = if nothing { "same" } else { "done" };
    plan.gone = lost;
    let left = ids(&after);
    let dead: Vec<String> = plan.gone.iter().cloned().chain(had.into_iter().filter(|i| !left.contains(i)).map(|i| identity::secret_id(&i))).collect();
    let mut failed = dead.iter().find_map(|id| vault.del(id).err());
    let mut keep = merged.clone();
    // Non presa: se un giorno non arriva più dal gestore, si propone di nuovo.
    keep.passwords.retain(|id, _| !away.contains(id));
    for (id, v) in &come {
        if let Err(e) = vault.set(id, v) {
            // Al prossimo giro si riprova: resta il segno che ha nel file, non quello nuovo di una scelta, con il
            // valore che c'è qui, che così non sembra una modifica. Se qui non ce n'è, si dimentica.
            match here.get(id).and_then(Option::as_ref).filter(|_| !moved.contains_key(id)).zip(there.passwords.get(id)) {
                Some((old, (dot, _))) => drop(keep.passwords.insert(id.clone(), (dot.clone(), old.clone()))),
                None => drop(keep.passwords.remove(id)),
            }
            failed = Some(e);
        }
    }
    if st.passwords {
        keep.passwords.values_mut().for_each(|(_, v)| *v = hash(&key, v));
    } else {
        keep.passwords.clear();
    }
    st.doc = keep.to_value();
    let write = theirs.is_none() || merged.items != there.items || merged.passwords != there.passwords;
    // Finché il file non è scritto, il prossimo giro non deve credere di avere già finito.
    st.mark = if write || failed.is_some() { String::new() } else { mark.into() };
    st.last = backup::now();
    st.save(dir)?;
    if let Some(e) = failed {
        return Err(e);
    }
    Ok((plan, write.then(|| merged.to_value())))
}

/// Qui non è cambiato nulla dall'ultimo giro?
fn idle(dir: &Path, st: &State) -> Res<bool> {
    let mut doc = Doc::from_value(&st.doc)?;
    let local = Local::load(dir, &doc)?;
    let skip = local.skip();
    Ok(!doc.note(&local.view(&skip), &skip, &st.me))
}

// ---- cifratura ----

pub fn lock(text: &[u8], passphrase: &str) -> Res<Vec<u8>> {
    let mut to = age::scrypt::Recipient::new(SecretString::from(passphrase.to_string()));
    to.set_work_factor(WORK);
    age::encrypt(&to, text).map_err(err)
}

pub fn unlock(data: &[u8], passphrase: &str) -> Res<Vec<u8>> {
    let mut with = age::scrypt::Identity::new(SecretString::from(passphrase.to_string()));
    // Un file fatto apposta non deve tenere occupato il computer per ore.
    with.set_max_work_factor(20);
    age::decrypt(&with, data).map_err(|e| match e {
        age::DecryptError::DecryptionFailed | age::DecryptError::KeyDecryptionFailed | age::DecryptError::NoMatchingKeys => "La passphrase non è quella di questo file. Il file non è stato toccato".into(),
        _ => "Il file comune è danneggiato o incompleto. Non è stato toccato: se la cartella si sta ancora sincronizzando, aspetta e riprova".into(),
    })
}

fn open(data: &[u8], passphrase: &str) -> Res<Doc> {
    Doc::from_value(&serde_json::from_slice(&unlock(data, passphrase)?).map_err(|e| format!("Il file comune è danneggiato: {e}"))?)
}

// ---- il file comune ----

/// Legge il file in una cartella di qui; `None` se la cartella c'è e il file no.
fn read(folder: &str) -> Res<Option<Vec<u8>>> {
    let dir = PathBuf::from(folder);
    if !dir.is_dir() {
        return Err(format!("La cartella non si trova: {folder}. Collega il disco o la chiavetta, oppure scegline un'altra"));
    }
    let path = dir.join(FILE);
    match std::fs::metadata(&path) {
        Ok(m) if m.len() > MAX => Err("File troppo grande (massimo 20 MB)".into()),
        Ok(_) => std::fs::read(&path).map(Some).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", path.display())),
    }
}

fn print(data: &Option<Vec<u8>>) -> String {
    data.as_deref().map(digest).unwrap_or_default()
}

/// Scrive solo se il file è ancora quello letto.
fn write(folder: &str, data: &[u8], base: &str) -> Res<bool> {
    if print(&read(folder)?) != base {
        return Ok(false);
    }
    disk::write(&Path::new(folder).join(FILE), data).map(|_| true)
}

// ---- comandi ----

use std::sync::{Arc, LazyLock};

use tauri::{AppHandle, State as Shelf};

use crate::{files, many, settle, ssh::Conn, unlock, App};

/// Un giro alla volta: due insieme scriverebbero la stessa versione due volte.
static TURN: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(Default::default);

enum Link {
    Folder(String),
    Server(Arc<Conn>, String),
}

impl Link {
    async fn open(handle: &AppHandle, owner: &str, place: &Place) -> Res<Link> {
        if place.path.trim().is_empty() {
            return Err("Scegli dove tenere il file".into());
        }
        if place.kind != "server" {
            return Ok(Link::Folder(place.path.clone()));
        }
        let all = store::load(&store::file()?)?;
        let s = all.into_iter().find(|s| s.id == place.session).filter(Session::is_ssh).ok_or("Il server scelto per il file comune non è più nel catalogo: scegline un altro")?;
        Ok(Link::Server(many::held(handle.clone(), owner.into(), s).await?, place.path.clone()))
    }

    async fn read(&self) -> Res<Option<Vec<u8>>> {
        match self {
            Link::Folder(p) => {
                let p = p.clone();
                tokio::task::spawn_blocking(move || read(&p)).await.map_err(err)?
            }
            Link::Server(c, p) => files::read_bytes(c, p, MAX).await,
        }
    }

    async fn write(&self, data: Vec<u8>, base: String) -> Res<bool> {
        match self {
            Link::Folder(p) => {
                let p = p.clone();
                tokio::task::spawn_blocking(move || write(&p, &data, &base)).await.map_err(err)?
            }
            Link::Server(c, p) => files::write_bytes(c, p, &data, &base).await,
        }
    }
}

#[derive(Serialize)]
pub(crate) struct Status {
    place: Place,
    passwords: bool,
    last: u64,
}

#[tauri::command(async)]
pub(crate) fn devices_status() -> Res<Option<Status>> {
    Ok(State::load(&store::dir()?)?.map(|s| Status { place: s.place, passwords: s.passwords, last: s.last }))
}

/// C'è già un file in quel posto? `owner`: a chi vanno le domande della connessione, che resta
/// aperta fino a `pool_close`.
#[tauri::command]
pub(crate) async fn devices_find(handle: AppHandle, owner: String, place: Place) -> Res<bool> {
    Ok(Link::open(&handle, &owner, &place).await?.read().await?.is_some())
}

/// Collega questo computer. Con un file che c'è già la passphrase deve aprirlo.
#[tauri::command]
pub(crate) async fn devices_start(handle: AppHandle, owner: String, place: Place, passphrase: String, passwords: bool) -> Res<()> {
    unlock::open(&handle).await?;
    let _turn = TURN.lock().await;
    let there = Link::open(&handle, &owner, &place).await?.read().await?;
    tokio::task::spawn_blocking(move || {
        match there {
            Some(data) => drop(open(&data, &passphrase)?),
            None if passphrase.chars().count() < 12 => return Err("La passphrase è troppo corta: servono almeno 12 caratteri".into()),
            None => {}
        }
        secrets::all()?.set(PASSPHRASE, &passphrase)?;
        State::new(place, passwords).save(&store::dir()?)
    })
    .await
    .map_err(err)?
}

/// Questo computer smette. Il file comune e i dati di qui restano come sono.
#[tauri::command]
pub(crate) async fn devices_stop(handle: AppHandle) -> Res<()> {
    // La passphrase deve sparire: da bloccata non si potrebbe togliere.
    unlock::open(&handle).await?;
    let _turn = TURN.lock().await;
    match std::fs::remove_file(store::dir()?.join("devices.json")) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(err(e)),
        _ => {}
    }
    let safe = secrets::all()?;
    safe.delete(PASSPHRASE).and(safe.delete(HASH))
}

#[tauri::command]
pub(crate) async fn devices_passwords(on: bool) -> Res<()> {
    let _turn = TURN.lock().await;
    let dir = store::dir()?;
    let mut st = State::load(&dir)?.ok_or("Questo computer non usa un file comune")?;
    st.passwords = on;
    // Il prossimo giro deve rileggere tutto.
    st.mark.clear();
    st.save(&dir)
}

#[tauri::command]
pub(crate) async fn devices_sync(handle: AppHandle, app: Shelf<'_, App>, owner: String, mut how: How) -> Res<Plan> {
    let auto = how.mode == "auto";
    let _turn = TURN.lock().await;
    let dir = store::dir()?;
    let Some(mut st) = State::load(&dir)? else { return Ok(Plan { state: "same", ..Default::default() }) };
    // Un server può fare domande: da solo si usa soltanto una cartella.
    if auto && (st.place.kind == "server" || st.last == 0) {
        return Ok(Plan { state: "same", ..Default::default() });
    }
    let link = Link::open(&handle, &owner, &st.place).await?;
    let mut first: Option<Plan> = None;
    let mut passphrase: Option<String> = None;
    for _ in 0..4 {
        let data = link.read().await?;
        if auto && data.is_none() {
            return Err(format!("{FILE} non è più nella cartella. Per rimetterlo sincronizza a mano"));
        }
        let mark = print(&data);
        if auto && first.is_none() && mark == st.mark && tokio::task::block_in_place(|| idle(&dir, &st))? {
            return Ok(Plan { state: "same", ..Default::default() });
        }
        if secrets::all()?.locked()? {
            if auto {
                // Nessuno l'ha chiesto ora: la domanda comparirebbe da sola.
                return Ok(Plan { state: "locked", wrote: first.is_some(), ..Default::default() });
            }
            unlock::open(&handle).await?;
        }
        let word = match passphrase.clone() {
            Some(p) => p,
            None => tokio::task::spawn_blocking(|| Mine.get(PASSPHRASE)).await.map_err(err)??.ok_or("Manca la passphrase del file comune: scollega questo computer e ricollegalo")?,
        };
        passphrase = Some(word.clone());
        let w = word.clone();
        let theirs = tokio::task::spawn_blocking(move || data.map(|d| open(&d, &w)).transpose()).await.map_err(err)??;
        let (mut plan, out) = tokio::task::block_in_place(|| {
            let _guard = app.lock()?;
            // Un'altra finestra dell'app può aver finito un giro nel frattempo.
            st = State::load(&dir)?.ok_or("Questo computer non usa un file comune")?;
            let r = step(&dir, &mut st, theirs.as_ref(), &mark, &Mine, &how);
            settle(&app);
            r
        })?;
        plan.wrote = first.is_some() || plan.state == "done";
        if plan.state == "done" && plan.secrets > 0 {
            // Quelle scritte a mano non devono valere al posto delle nuove.
            app.typed.clear();
        }
        if !plan.gone.is_empty() {
            tokio::task::block_in_place(|| crate::sweep(&handle));
        }
        let Some(out) = out else {
            // Al secondo tentativo ciò che è già stato fatto va detto lo stesso.
            return Ok(match first {
                Some(f) if plan.state == "same" => f,
                _ => plan,
            });
        };
        first.get_or_insert(plan);
        let text = serde_json::to_vec_pretty(&out).map_err(err)?;
        let sealed = tokio::task::spawn_blocking(move || lock(&text, &word)).await.map_err(err)??;
        let new = digest(&sealed);
        if link.write(sealed, mark).await? {
            st.mark = new;
            st.save(&dir)?;
            return Ok(first.unwrap_or_default());
        }
        // Un altro computer ha scritto proprio ora: si uniscono anche le sue modifiche.
        how = How { mode: "auto".into(), ..Default::default() };
    }
    Err("Un altro computer continua a cambiare il file comune: riprova tra poco".into())
}

/// Ciò che si legge si riscrive uguale, e unito a sé stesso non cambia.
#[cfg(test)]
pub fn again(v: &Value) {
    let Ok(doc) = Doc::from_value(v) else { return };
    assert_eq!(Doc::from_value(&doc.to_value()).unwrap(), doc);
    let (same, clashes) = merge(&doc, &doc, "me", &HashMap::new(), &HashSet::new());
    assert!(same == doc && clashes.is_empty());
}

#[cfg(test)]
mod tests;
