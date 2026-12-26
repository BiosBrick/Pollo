//! Ciò che più connessioni hanno in comune: le identità (chi entra e come) e i valori
//! predefiniti delle cartelle. Nel catalogo resta la scelta; qui si ricava ciò che vale.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::backup;
use crate::proxy::Proxy;
use crate::ssh::{err, Res};
use crate::store::{self, Session};

/// "Nessuno", dove il vuoto vuol dire "come la cartella".
pub const NONE: &str = "none";
/// In una connessione: l'identità è quella della cartella.
pub const FOLDER: &str = "folder";

/// Ciò che in una connessione decide l'identità.
pub const ACCESS: [&str; 6] = ["user", "auth", "keyPath", "certificate", "agent", "agentKey"];

/// Un utente e il suo modo di entrare. La password o la passphrase è nel portachiavi.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Identity {
    pub id: String,
    pub name: String,
    pub user: String,
    pub auth: String,
    pub key_path: String,
    pub certificate: String,
    pub agent: String,
    pub agent_key: String,
}

/// I valori di una cartella, per ciò che contiene. Vuoto = come la cartella che la contiene.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Defaults {
    pub proxy: Proxy,
    pub identity: String,
    pub jump: String,
    pub env: String,
    pub color: String,
}

pub fn secret_id(id: &str) -> String {
    format!("identity:{id}")
}

pub fn load(dir: &Path) -> Res<Vec<Identity>> {
    serde_json::from_value(backup::load(dir, "identities")?.unwrap_or_else(|| Value::Array(vec![]))).map_err(err)
}

pub fn save(dir: &Path, all: &[Identity]) -> Res<()> {
    backup::save(dir, "identities", &serde_json::to_value(all).map_err(err)?)
}

/// Le prime versioni avevano solo il proxy, in una voce a parte.
pub fn migrate(settings: &mut Value) {
    let Some(Value::Object(old)) = settings.as_object_mut().and_then(|s| s.remove("proxies")) else { return };
    for key in old.keys() {
        // Un file cambiato a mano può avere qualunque cosa al suo posto.
        for at in [&["folders"][..], &["folders", key]] {
            let to = at.iter().fold(&mut *settings, |v, k| &mut v[*k]);
            if !to.is_object() {
                *to = Value::Object(Default::default());
            }
        }
    }
    for (folder, proxy) in old {
        let to = &mut settings["folders"][folder];
        if to["proxy"].is_null() {
            to["proxy"] = proxy;
        }
    }
}

impl Session {
    /// Prende utente e accesso dall'identità.
    fn take(&mut self, i: &Identity) {
        let i = i.clone();
        (self.user, self.auth, self.key_path) = (i.user, i.auth, i.key_path);
        (self.certificate, self.agent, self.agent_key) = (i.certificate, i.agent, i.agent_key);
    }
}

/// Segreto, connessione che lo usa e luogo a cui porta: vedi [`Shared::own`].
pub struct Own(Vec<(String, String, String)>);

impl Own {
    /// Il segreto salvato adesso è ancora per il posto in cui si sta andando? Una scheda aperta, la
    /// Flotta o un tunnel possono avere una strada di prima. Ciò che non è nell'elenco, come la
    /// password di un proxy, ha già l'indirizzo nel nome.
    pub fn mine(&self, secret: &str, now: &Shared, all: &[Session]) -> bool {
        let places = now.places(all);
        self.0.iter().filter(|(s, ..)| s == secret).all(|(_, id, was)| match places.get(id) {
            Some(place) => place == was,
            // Fuori dal catalogo vale solo un'identità, che è scelta a parte.
            None => secret != id,
        })
    }
}

pub struct Shared {
    /// Un file illeggibile ferma solo chi usa un'identità.
    identities: Res<Vec<Identity>>,
    /// Impostazioni illeggibili fermano solo chi prende qualcosa dalla sua cartella.
    folders: Res<HashMap<String, Defaults>>,
}

impl Shared {
    fn new(identities: Res<Vec<Identity>>, settings: &Value) -> Self {
        let folders = settings["folders"].as_object().into_iter().flatten();
        let folders = folders.filter_map(|(k, v)| Some((k.clone(), Defaults::deserialize(v).ok()?))).collect();
        Self { identities, folders: Ok(folders) }
    }

    pub fn load(dir: &Path) -> Self {
        match backup::load(dir, "settings") {
            Ok(v) => Self::new(load(dir), &v.unwrap_or_default()),
            Err(e) => Self { identities: load(dir), folders: Err(e) },
        }
    }

    /// Da dati già letti, per esempio quelli di un file.
    pub fn of(identities: &Value, settings: &Value) -> Self {
        Self::new(Ok(Vec::deserialize(identities).unwrap_or_default()), settings)
    }

    /// Senza sapere che cosa dice la cartella non si va: la connessione potrebbe diventare
    /// diretta, o non essere più in produzione, senza che nessuno se ne accorga.
    fn sure(&self, s: &Session) -> Res<()> {
        let way = if s.is_ours() { s.proxy.kind.is_empty() && (s.jump.is_empty() || s.jump == NONE) } else { s.jump.is_empty() && s.protocol != "serial" };
        let asks = !s.folder.is_empty() && (way || s.env.is_empty() || (s.is_ssh() && s.identity == FOLDER));
        if asks { self.folders.as_ref().map(drop).map_err(String::clone) } else { Ok(()) }
    }

    /// Il valore della cartella più vicina che ne sceglie uno.
    fn near<'a>(&'a self, folder: &str, pick: impl Fn(&'a Defaults) -> &'a str) -> Option<&'a Defaults> {
        let mut at = folder;
        while !at.is_empty() {
            if let Some(d) = self.folders.as_ref().ok()?.get(at).filter(|d| !pick(d).is_empty()) {
                return Some(d);
            }
            at = at.rsplit_once('/').map_or("", |(up, _)| up);
        }
        None
    }

    /// L'identità che usa una connessione; `None` se ha un accesso suo.
    pub fn identity(&self, s: &Session) -> Res<Option<&Identity>> {
        let id = match s.identity.as_str() {
            _ if !s.is_ssh() => return Ok(None),
            "" => return Ok(None),
            FOLDER => match self.near(&s.folder, |d| &d.identity).map(|d| d.identity.as_str()) {
                Some(id) if id != NONE => id,
                _ if s.user.is_empty() => return Err("La cartella non ha un'identità: scegline una in Modifica, Accesso".into()),
                _ => return Ok(None),
            },
            id => id,
        };
        let found = self.identities.as_ref().map_err(String::clone)?.iter().find(|i| i.id == id);
        found.map(Some).ok_or_else(|| "L'identità di questa connessione non esiste più: scegline un'altra in Modifica, Accesso".into())
    }

    /// Copia nella connessione l'accesso della sua identità, che resta indicata com'era.
    pub fn fill(&self, s: &mut Session) -> Res<()> {
        if let Some(i) = self.identity(s)? {
            s.take(i);
        }
        Ok(())
    }

    fn jump(&self, s: &Session, all: &[Session]) -> String {
        if s.jump == NONE {
            return String::new();
        }
        // Chi ha scelto un proxy ha già scelto la sua strada.
        if !s.jump.is_empty() || s.protocol == "serial" || (s.is_ours() && !s.proxy.kind.is_empty()) {
            return s.jump.clone();
        }
        let Some(first) = self.near(&s.folder, |d| &d.jump).map(|d| d.jump.as_str()).filter(|j| *j != NONE) else { return String::new() };
        // Il jump host della cartella può stare nella cartella stessa: lui, e chi lo precede, va diretto.
        let (mut at, mut seen) = (first, HashSet::new());
        while !at.is_empty() && at != NONE && seen.insert(at) {
            if at == s.id {
                return String::new();
            }
            at = all.iter().find(|x| x.id == at).map_or("", |x| &x.jump);
        }
        first.into()
    }

    /// Scrive in ogni connessione il jump host che vale davvero, prima di seguire la strada.
    pub fn route(&self, s: &mut Session, all: &mut [Session]) {
        let jumps: Vec<String> = all.iter().map(|x| self.jump(x, all)).collect();
        s.jump = self.jump(s, all);
        all.iter_mut().zip(jumps).for_each(|(x, j)| x.jump = j);
    }

    /// L'ambiente, che nel catalogo può essere quello della cartella.
    pub fn env(&self, s: &Session) -> String {
        let env = if s.env.is_empty() { self.near(&s.folder, |d| &d.env).map_or("", |d| &d.env) } else { &s.env };
        if env == NONE { String::new() } else { env.into() }
    }

    /// Una connessione pronta da usare: accesso e proxy sono quelli che valgono davvero.
    pub fn dress(&self, s: &mut Session) -> Res<()> {
        let id = self.identity(s)?.map(|i| i.id.clone()).unwrap_or_default();
        self.fill(s)?;
        s.identity = id;
        if s.proxy.kind.is_empty() {
            s.proxy = self.near(&s.folder, |d| &d.proxy.kind).map(|d| d.proxy.clone()).unwrap_or_default();
        }
        s.env = self.env(s);
        Ok(())
    }

    /// La strada fino alla destinazione, che per gli altri protocolli resta fuori: ogni salto è pronto da usare.
    pub fn road(&self, mut s: Session, mut all: Vec<Session>) -> Res<Vec<Session>> {
        let ours = s.is_ours();
        self.sure(&s)?;
        self.route(&mut s, &mut all);
        let mut chain = store::chain(s, &all)?;
        if !ours {
            chain.pop();
        }
        chain.iter_mut().try_for_each(|s| self.sure(s).and_then(|_| self.dress(s)))?;
        Ok(chain)
    }

    /// A quale computer porta davvero ogni connessione: indirizzo, jump host e proxy, anche quelli
    /// della cartella. È il luogo a cui appartiene la sua password.
    pub fn places(&self, all: &[Session]) -> HashMap<String, String> {
        let jumps: HashMap<&str, (&Session, String)> = all.iter().map(|s| (s.id.as_str(), (s, self.jump(s, all)))).collect();
        let at = |s: &Session| format!("{}:{}", s.host.to_lowercase(), s.port);
        let place = |s: &Session| {
            let (mut first, mut way, mut seen) = (s, vec![], HashSet::from([s.id.as_str()]));
            while let Some((_, jump)) = jumps.get(first.id.as_str()).filter(|(_, j)| !j.is_empty()) {
                match jumps.get(jump.as_str()).filter(|(n, _)| seen.insert(&n.id)) {
                    Some((next, _)) => (first = next, way.push(at(next))).1,
                    // Una strada interrotta è diversa da quella intera.
                    None => {
                        way.push(format!("?{jump}"));
                        break;
                    }
                }
            }
            let own = Some(&first.proxy).filter(|p| !p.kind.is_empty());
            let proxy = own.or_else(|| self.near(&first.folder, |d| &d.proxy.kind).map(|d| &d.proxy)).filter(|p| first.is_ours() && p.kind != NONE);
            way.extend(proxy.map(|p| if p.kind == "command" { format!("command {}", p.command) } else { format!("{} {}:{}", p.kind, p.host.to_lowercase(), p.port) }));
            let kind = if s.is_ssh() { "ssh" } else { &s.protocol };
            [vec![format!("{kind} {}", at(s))], way].concat().join("\n")
        };
        all.iter().map(|s| (s.id.clone(), place(s))).collect()
    }

    /// Il luogo di `s` se nel catalogo fosse scritta così: una scheda aperta può avere dati di prima.
    pub fn place(&self, s: &Session, all: &[Session]) -> String {
        let mut all: Vec<Session> = all.iter().filter(|x| x.id != s.id).cloned().collect();
        all.push(s.clone());
        self.places(&all).remove(&s.id).unwrap_or_default()
    }

    /// I segreti che servono a `s`, che può avere dati di prima, lungo `road`: ognuno con il luogo a cui andrebbe.
    pub fn own(&self, s: &Session, all: &[Session], road: &[Session]) -> Own {
        let places = self.places(all);
        // Chi non si apre da qui non è nella strada, ma ha la sua password.
        let last = (!s.is_ours()).then_some(s);
        let at = road.iter().chain(last).map(|h| {
            let place = if h.id == s.id { self.place(s, all) } else { places.get(&h.id).cloned().unwrap_or_default() };
            (h.secret_id(), h.id.clone(), place)
        });
        Own(at.collect())
    }

    /// Le connessioni che da `old` a `new` portano a un altro computer, con il luogo di prima: la
    /// loro password era per quello. `now`: ciò che varrà dopo.
    pub fn moved(&self, old: &[Session], now: &Shared, new: &[Session]) -> BTreeMap<String, String> {
        let after = now.places(new);
        self.places(old).into_iter().filter(|(id, was)| after.get(id).is_some_and(|p| p != was)).collect()
    }

    /// Scrive in ogni connessione ciò che prende dall'identità e dalla cartella. "Nessuno" resta
    /// scritto: altrove potrebbe finire in una cartella che ha i suoi valori.
    pub fn spell(&self, all: &mut [Session]) {
        let jumps: Vec<String> = all.iter().map(|s| self.jump(s, all)).collect();
        for (s, jump) in all.iter_mut().zip(jumps) {
            if !jump.is_empty() {
                s.jump = jump;
            } else if let Some(d) = self.near(&s.folder, |d| &d.proxy.kind).filter(|_| s.is_ours() && s.proxy.kind.is_empty()) {
                s.proxy = d.proxy.clone();
            }
            let env = self.env(s);
            if !env.is_empty() {
                s.env = env;
            }
            let _ = self.fill(s);
        }
    }

    /// Per un file da dare ad altri: identità e cartelle restano qui.
    pub fn alone(&self, all: &mut [Session]) -> Res<()> {
        all.iter().try_for_each(|s| self.sure(s))?;
        if all.iter().any(|s| !s.identity.is_empty()) {
            self.identities.as_ref().map_err(String::clone)?;
        }
        self.spell(all);
        all.iter_mut().for_each(|s| s.identity.clear());
        Ok(())
    }

    /// Una cartella manda le sue connessioni da questo jump host?
    pub fn leads(&self, id: &str) -> Res<bool> {
        Ok(self.folders.as_ref().map_err(String::clone)?.values().any(|d| d.jump == id))
    }

    /// L'identità che usa davvero; vuoto = un accesso suo.
    fn used(&self, s: &Session) -> String {
        self.identity(s).ok().flatten().map(|i| i.id.clone()).unwrap_or_default()
    }

    /// Dopo un'importazione: un'identità di questo computer, che può avere una password, resta solo
    /// a chi la usava già verso lo stesso server. Gli altri la scelgono, se vogliono. `old` manca
    /// anche se la strada è cambiata: vedi [`Self::moved`].
    /// `self` è ciò che c'era, `now` ciò che varrà, `file` ciò che il file porta con sé.
    pub fn guard(&self, s: &mut Session, old: Option<&Session>, now: &Shared, file: &Shared) {
        let old = old.filter(|o| o.same_place(s));
        let (id, before) = (now.used(s), old.map(|o| self.used(o)).unwrap_or_default());
        let known = self.identities.iter().flatten().any(|i| i.id == id);
        if s.identity.is_empty() || (!id.is_empty() && (id == before || !known)) {
            return;
        }
        let Some(o) = old else {
            let _ = file.fill(s);
            return s.identity.clear();
        };
        let o = o.clone();
        s.identity = if now.used(&o) == before { o.identity } else { before };
        (s.user, s.auth, s.key_path) = (o.user, o.auth, o.key_path);
        (s.certificate, s.agent, s.agent_key) = (o.certificate, o.agent, o.agent_key);
    }

    /// Prima di eliminare un'identità: chi la usa ne tiene una copia sua, senza la password.
    /// Restituisce le connessioni cambiate.
    pub fn release(&self, id: &str, all: &mut [Session], settings: &mut Value) -> Vec<Session> {
        let mut changed = vec![];
        for s in all {
            let Some(i) = self.identity(s).ok().flatten().filter(|i| i.id == id) else { continue };
            s.take(i);
            s.identity.clear();
            changed.push(s.clone());
        }
        for d in settings["folders"].as_object_mut().into_iter().flatten().filter_map(|(_, d)| d.as_object_mut()) {
            if d.get("identity").is_some_and(|i| i == id) {
                d.remove("identity");
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::chain;
    use serde_json::json;

    fn session(id: &str, folder: &str) -> Session {
        Session { id: id.into(), folder: folder.into(), host: format!("{id}.lan"), user: "suo".into(), auth: "auto".into(), ..Default::default() }
    }

    fn deploy() -> Identity {
        Identity { id: "i1".into(), name: "Deploy".into(), user: "deploy".into(), auth: "key".into(), key_path: "~/.ssh/deploy".into(), ..Default::default() }
    }

    fn dressed(shared: &Shared, s: &Session) -> Session {
        let mut s = s.clone();
        shared.dress(&mut s).unwrap();
        s
    }

    #[test]
    fn cambiare_un_identita_cambia_tutte_le_connessioni() {
        let mut list: Vec<_> = (0..30).map(|n| Session { identity: "i1".into(), ..session(&n.to_string(), "") }).collect();
        list[7].identity = FOLDER.into();
        list[7].folder = "Clienti/Acme".into();
        let settings = json!({ "folders": { "Clienti": { "identity": "i1" } } });
        for user in ["deploy", "nuovo"] {
            let shared = Shared::new(Ok(vec![Identity { user: user.into(), ..deploy() }]), &settings);
            for s in &list {
                let s = dressed(&shared, s);
                assert_eq!((s.user.as_str(), s.auth.as_str(), s.key_path.as_str()), (user, "key", "~/.ssh/deploy"));
                // Anche il segreto è uno solo.
                assert_eq!(s.secret_id(), "identity:i1");
            }
        }
        let own = dressed(&Shared::new(Ok(vec![deploy()]), &settings), &session("x", "Clienti"));
        assert_eq!((own.user.as_str(), own.secret_id().as_str()), ("suo", "x"));
    }

    #[test]
    fn identita_mancante_o_di_un_altro_tipo() {
        let shared = Shared::new(Ok(vec![deploy()]), &json!({ "folders": { "A": { "identity": "i1" }, "A/B": { "identity": "none" } } }));
        let with = |identity: &str, folder: &str| Session { identity: identity.into(), ..session("s", folder) };
        assert!(shared.identity(&with("persa", "")).unwrap_err().contains("non esiste più"));
        // Senza identità della cartella vale l'accesso scritto, se c'è.
        for folder in ["", "A/B", "A/B/C"] {
            assert!(shared.identity(&with(FOLDER, folder)).unwrap().is_none());
            assert!(shared.identity(&Session { user: String::new(), ..with(FOLDER, folder) }).is_err());
        }
        assert!(shared.identity(&Session { protocol: "vnc".into(), ..with("i1", "A") }).unwrap().is_none());
    }

    #[test]
    fn eliminata_lascia_a_ognuno_il_suo_accesso() {
        let mut settings = json!({ "folders": { "A": { "identity": "i1", "env": "prod" }, "B": { "identity": "i2" } } });
        let mut all = vec![
            Session { identity: "i1".into(), ..session("diretta", "") },
            Session { identity: FOLDER.into(), user: String::new(), ..session("cartella", "A/x") },
            Session { identity: FOLDER.into(), ..session("altra", "B") },
            session("sua", "A"),
        ];
        let two = Identity { id: "i2".into(), user: "due".into(), ..Default::default() };
        let shared = Shared::new(Ok(vec![deploy(), two.clone()]), &settings);
        let changed = shared.release("i1", &mut all, &mut settings);
        assert_eq!(changed.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["diretta", "cartella"]);
        assert_eq!(settings, json!({ "folders": { "A": { "env": "prod" }, "B": { "identity": "i2" } } }));
        let after = Shared::new(Ok(vec![two]), &settings);
        let users: Vec<_> = all.iter().map(|s| dressed(&after, s).user).collect();
        assert_eq!(users, ["deploy", "deploy", "due", "suo"]);
        assert_eq!((all[1].key_path.as_str(), all[1].identity.as_str()), ("~/.ssh/deploy", ""));
    }

    #[test]
    fn valori_della_cartella_piu_vicina() {
        let p = |kind: &str| json!({ "kind": kind, "host": "p", "port": 1 });
        let shared = Shared::new(Ok(vec![]), &json!({ "folders": {
            "A": { "proxy": p("http"), "env": "prod" }, "A/B": { "proxy": p("none"), "env": "none" }, "A/B/C": { "proxy": p("") }, "D": { "proxy": 7 },
        } }));
        let of = |folder: &str| { let s = dressed(&shared, &session("s", folder)); (s.proxy.kind, s.env) };
        for (folder, proxy, env) in [("A", "http", "prod"), ("A/x/y", "http", "prod"), ("A/B", "none", ""), ("A/B/C/d", "none", ""), ("", "", ""), ("AB", "", ""), ("D", "", "")] {
            assert_eq!(of(folder), (proxy.into(), env.into()), "{folder}");
        }
        let own = Session { env: "test".into(), proxy: Proxy { kind: "socks5".into(), ..Default::default() }, ..session("s", "A") };
        assert_eq!((dressed(&shared, &own).proxy.kind.as_str(), dressed(&shared, &own).env.as_str()), ("socks5", "test"));
        assert_eq!(dressed(&shared, &Session { env: NONE.into(), ..own }).env, "");
    }

    #[test]
    fn jump_host_della_cartella() {
        let shared = Shared::new(Ok(vec![]), &json!({ "folders": { "A": { "jump": "bastione" }, "A/diretti": { "jump": "none" } } }));
        let all = vec![
            session("web", "A"),
            // Sta nella cartella che lo usa, e passa a sua volta da un altro che ci sta.
            Session { jump: "fuori".into(), ..session("bastione", "A") },
            session("fuori", "A"),
            session("dmz", "A/diretti"),
            Session { jump: NONE.into(), ..session("no", "A") },
            Session { jump: "dmz".into(), ..session("suo", "A") },
            Session { proxy: Proxy { kind: "none".into(), ..Default::default() }, ..session("proxy", "A") },
            Session { protocol: "vnc".into(), ..session("vnc", "A") },
            Session { protocol: "serial".into(), ..session("cavo", "A") },
        ];
        let road = |id: &str| {
            let (mut all, mut s) = (all.clone(), all.iter().find(|s| s.id == id).unwrap().clone());
            shared.route(&mut s, &mut all);
            chain(s, &all).unwrap().into_iter().map(|s| s.id).collect::<Vec<_>>().join(" ")
        };
        for (id, way) in [("web", "fuori bastione web"), ("bastione", "fuori bastione"), ("fuori", "fuori"), ("dmz", "dmz"), ("no", "no"), ("suo", "dmz suo"), ("proxy", "proxy"), ("vnc", "fuori bastione vnc"), ("cavo", "cavo")] {
            assert_eq!(road(id), way, "{id}");
        }
        // Il jump host eliminato non diventa una connessione diretta.
        let (mut s, mut left) = (all[0].clone(), vec![all[0].clone()]);
        shared.route(&mut s, &mut left);
        assert!(chain(s, &left).is_err());
    }

    /// Una scheda aperta tiene la strada di quando si è aperta: spostato il jump host, il luogo non è più quello.
    #[test]
    fn il_luogo_di_una_scheda_aperta() {
        let shared = Shared::of(&json!([]), &json!({}));
        let web = Session { host: "web".into(), port: 443, protocol: "webdav".into(), jump: "ponte".into(), ..session("web", "") };
        let mut all = vec![Session { host: "a".into(), port: 22, ..session("ponte", "") }, web.clone()];
        let was = shared.place(&web, &all);
        assert_eq!(shared.places(&all)["web"], was);
        assert_ne!(shared.place(&Session { jump: String::new(), ..web.clone() }, &all), was);
        all[0].host = "b".into();
        assert_ne!(shared.places(&all)["web"], was);
        // Non ancora salvata: il luogo c'è lo stesso.
        assert_eq!(shared.place(&Session { id: String::new(), jump: String::new(), ..web }, &all), "webdav web:443");
    }

    /// Una scheda che si riconnette va dove andava: ciò che è stato salvato dopo, per un altro posto, non è per lei.
    #[test]
    fn i_segreti_di_una_scheda_aperta() {
        let sets = |proxy: &str| json!({ "folders": { "P": { "proxy": { "kind": "http", "host": proxy, "port": 1 } }, "N": { "jump": "ponte" } } });
        let shared = Shared::of(&json!([{ "id": "i1", "name": "D", "user": "deploy" }]), &sets("p"));
        let all = vec![
            Session { port: 22, ..session("ponte", "") }, Session { port: 22, jump: "ponte".into(), ..session("web", "") }, Session { port: 22, ..session("proxy", "P") },
            Session { port: 22, identity: "i1".into(), ..session("con", "") }, Session { port: 22, jump: NONE.into(), ..session("diretta", "N") },
            Session { port: 5900, protocol: "vnc".into(), jump: "ponte".into(), ..session("vnc", "") },
        ];
        let own = |s: &Session| shared.own(s, &all, &shared.road(s.clone(), all.clone()).unwrap());
        let of = |id: &str| own(all.iter().find(|s| s.id == id).unwrap());
        let (web, proxy, con, vnc) = (of("web"), of("proxy"), of("con"), of("vnc"));
        // Non è cambiato nulla: ognuna legge il suo, e quello del suo jump host.
        for (own, ids) in [(&web, vec!["web", "ponte"]), (&proxy, vec!["proxy"]), (&con, vec!["identity:i1"]), (&vnc, vec!["vnc", "ponte"]), (&of("diretta"), vec!["diretta"])] {
            ids.iter().for_each(|id| assert!(own.mine(id, &shared, &all), "{id}"));
        }
        let with = |id: &str, edit: fn(&mut Session)| {
            let mut all = all.clone();
            edit(all.iter_mut().find(|s| s.id == id).unwrap());
            all
        };
        let far: fn(&mut Session) = |s| s.host = "altro".into();
        // Un altro indirizzo: né la password, né l'identità che può averne presa una nuova.
        assert!(!web.mine("web", &shared, &with("web", far)) && web.mine("ponte", &shared, &with("web", far)));
        assert!(!con.mine("identity:i1", &shared, &with("con", far)));
        // Un altro jump host, o lo stesso con un altro indirizzo, vale per tutti quelli che ci passano.
        for (own, id) in [(&web, "web"), (&web, "ponte"), (&vnc, "vnc")] {
            assert!(!own.mine(id, &shared, &with("ponte", far)), "{id}");
        }
        assert!(!web.mine("web", &shared, &with("web", |s| s.jump = NONE.into())));
        assert!(!proxy.mine("proxy", &Shared::of(&json!([]), &sets("altro")), &all));
        // Le note, il nome e l'utente non spostano nulla.
        assert!(web.mine("web", &shared, &with("web", |s| (s.name, s.notes, s.user) = ("n".into(), "x".into(), "io".into()))));
        // Non più nel catalogo: la sua password non c'è; l'identità scelta a mano per una connessione rapida vale.
        assert!(!web.mine("web", &shared, &all[..1]));
        let quick = Session { id: String::new(), identity: "i1".into(), port: 22, ..session("rapida", "") };
        assert!(own(&quick).mine("identity:i1", &shared, &all));
        // Ciò che non è della strada, come la password di un proxy, ha già l'indirizzo nel nome.
        assert!(web.mine("proxy:io@p:1", &shared, &with("web", far)));
        // Una scheda con i dati di prima non riceve ciò che è di adesso, e viceversa.
        let old = Session { host: "vecchio".into(), ..all[1].clone() };
        assert!(!own(&old).mine("web", &shared, &all));
    }

    #[test]
    fn un_file_per_altri_basta_a_se_stesso() {
        let p = |kind: &str| json!({ "kind": kind, "host": "p", "port": 1 });
        let shared = Shared::new(Ok(vec![deploy()]), &json!({ "folders": {
            "A": { "jump": "bastione", "env": "prod", "identity": "i1" }, "P": { "proxy": p("http") }, "P/n": { "proxy": p("none"), "env": "none" },
        } }));
        let mut all = vec![
            Session { identity: FOLDER.into(), ..session("web", "A") }, session("bastione", "A"), Session { jump: NONE.into(), env: NONE.into(), ..session("no", "A") },
            session("dietro", "P/x"), session("n", "P/n"), Session { jump: "web".into(), identity: "persa".into(), ..session("suo", "P") }, session("fuori", ""),
        ];
        let road = |shared: &Shared, all: &[Session], id: &str| {
            let s = all.iter().find(|s| s.id == id).unwrap().clone();
            shared.road(s, all.to_vec()).unwrap().into_iter().map(|s| (s.id, s.user, s.key_path, s.proxy.kind, s.env)).collect::<Vec<_>>()
        };
        let before = all.clone();
        shared.alone(&mut all).unwrap();
        // Dove arriva il file non ci sono né cartelle né identità.
        let away = Shared::new(Ok(vec![]), &Value::Null);
        for id in ["web", "bastione", "no", "dietro", "fuori"] {
            assert_eq!(road(&away, &all, id), road(&shared, &before, id), "{id}");
        }
        assert!(all.iter().all(|s| s.identity.is_empty()));
        // Le scelte di chi non vuole i valori della cartella restano tali anche dentro un'altra.
        assert_eq!((all[2].jump.as_str(), all[2].env.as_str(), all[4].proxy.kind.as_str()), (NONE, NONE, "none"));
        assert_eq!((all[5].jump.as_str(), all[5].proxy.kind.as_str()), ("web", ""));
    }

    #[test]
    fn impostazioni_illeggibili_nessuna_strada_diretta() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("settings.json"), "{").unwrap();
        let shared = Shared::load(d.path());
        let road = |s: Session| shared.road(s, vec![session("b", "")]).map(|c| c.len());
        let own = Session { proxy: Proxy { kind: "none".into(), ..Default::default() }, env: NONE.into(), ..session("web", "A") };
        for s in [
            session("web", "A"), Session { jump: NONE.into(), env: "dev".into(), ..session("web", "A") }, Session { identity: FOLDER.into(), ..own.clone() },
            Session { env: String::new(), ..own.clone() }, Session { protocol: "vnc".into(), env: NONE.into(), ..session("web", "A") },
        ] {
            assert!(road(s).unwrap_err().contains("è danneggiato"));
        }
        // Chi non lascia nulla alla cartella si collega lo stesso.
        for (s, hops) in [(session("web", ""), 1), (own.clone(), 1), (Session { jump: "b".into(), proxy: Proxy::default(), ..own }, 2)] {
            assert_eq!(road(s).unwrap(), hops);
        }
        assert!(shared.alone(&mut [session("web", "A")]).is_err());
    }

    #[test]
    fn i_proxy_delle_versioni_vecchie_restano() {
        let mut v = json!({ "theme": "dark", "proxies": { "A": { "kind": "http" }, "B": { "kind": "socks5" } }, "folders": { "B": { "proxy": { "kind": "none" }, "env": "dev" } } });
        migrate(&mut v);
        let new = json!({ "theme": "dark", "folders": { "A": { "proxy": { "kind": "http" } }, "B": { "proxy": { "kind": "none" }, "env": "dev" } } });
        assert_eq!(v, new);
        migrate(&mut v);
        assert_eq!(v, new);
        for odd in [json!(null), json!({ "proxies": 3 }), json!({ "proxies": { "A": 1 }, "folders": {} }), json!({ "proxies": { "A": 1 }, "folders": 3 }), json!({ "proxies": { "A": 1 }, "folders": { "A": "x" } })] {
            migrate(&mut odd.clone());
        }
    }
}
