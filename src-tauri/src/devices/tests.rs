use std::cell::RefCell;

use super::*;

/// Un portachiavi in memoria; con `broken` non risponde. `managed`: ciò che arriva da un gestore di password.
#[derive(Default)]
struct Vault {
    all: RefCell<BTreeMap<String, String>>,
    broken: std::cell::Cell<bool>,
    managed: RefCell<HashSet<String>>,
    /// Si legge ma non accetta altro.
    full: std::cell::Cell<bool>,
}

impl Vault {
    fn check(&self) -> Res<()> {
        if self.broken.get() { Err("Portachiavi: chiuso".into()) } else { Ok(()) }
    }
    fn of(&self, id: &str) -> Option<String> {
        self.all.borrow().get(id).cloned()
    }
}

impl Secrets for Vault {
    fn managed(&self, id: &str) -> Res<bool> {
        Ok(self.managed.borrow().contains(id))
    }
    fn get(&self, id: &str) -> Res<Option<String>> {
        self.check().map(|_| self.of(id))
    }
    fn set(&self, id: &str, value: &str) -> Res<()> {
        if self.full.get() {
            return Err("Portachiavi: pieno".into());
        }
        self.check().map(|_| drop(self.all.borrow_mut().insert(id.into(), value.into())))
    }
    fn del(&self, id: &str) -> Res<()> {
        self.check().map(|_| drop(self.all.borrow_mut().remove(id)))
    }
}

struct Pc {
    dir: tempfile::TempDir,
    st: State,
    vault: Vault,
}

type Shared = Option<Vec<u8>>;
const WORD: &str = "quattro parole a caso";

impl Pc {
    fn new(passwords: bool) -> Pc {
        Pc { dir: tempfile::tempdir().unwrap(), st: State::new(Place::default(), passwords), vault: Vault::default() }
    }

    fn get(&self, kind: &str) -> Vec<Value> {
        backup::load(self.dir.path(), kind).unwrap().map_or(vec![], |v| v.as_array().unwrap().clone())
    }

    fn put(&self, kind: &str, list: Vec<Value>) {
        backup::save(self.dir.path(), kind, &backup::parse(kind, &serde_json::to_vec(&list).unwrap()).unwrap()).unwrap();
    }

    fn add(&self, id: &str, more: Value) {
        let mut s = json!({ "id": id, "name": id, "host": format!("{id}.lan"), "port": 22, "user": "io", "auth": "auto" });
        s.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        let mut all = self.get("sessions");
        all.retain(|x| x["id"] != id);
        all.push(s);
        self.put("sessions", all);
    }

    fn edit(&self, kind: &str, id: &str, k: &str, v: Value) {
        let mut all = self.get(kind);
        all.iter_mut().find(|x| x["id"] == id).unwrap()[k] = v;
        self.put(kind, all);
    }

    fn drop(&self, id: &str) {
        self.put("sessions", self.get("sessions").into_iter().filter(|x| x["id"] != id).collect());
    }

    fn one(&self, id: &str) -> Value {
        self.get("sessions").into_iter().find(|x| x["id"] == id).unwrap_or_default()
    }

    fn names(&self) -> Vec<String> {
        let mut all: Vec<String> = self.get("sessions").iter().map(|x| x["id"].as_str().unwrap().into()).collect();
        all.sort();
        all
    }

    fn step(&mut self, file: &Shared, how: How) -> Res<(Plan, Option<Value>)> {
        let theirs = file.as_ref().map(|d| open(d, WORD).unwrap());
        step(self.dir.path(), &mut self.st, theirs.as_ref(), &print(file), &self.vault, &how)
    }

    /// Un giro con il sì della persona, che in ogni conflitto sceglie `side`.
    fn sync(&mut self, file: &mut Shared, side: &str) -> Plan {
        let (seen, _) = self.step(file, How { mode: "look".into(), ..Default::default() }).unwrap();
        let choices = seen.clashes.iter().map(|c| (c.key.clone(), side.to_string())).collect();
        let (plan, out) = self.step(file, How { mode: "apply".into(), stamp: seen.stamp, choices }).unwrap();
        assert_ne!(plan.state, "ask", "{plan:?}");
        if let Some(v) = out {
            *file = Some(lock(&serde_json::to_vec(&v).unwrap(), WORD).unwrap());
        }
        plan
    }

    fn auto(&mut self, file: &Shared) -> Plan {
        self.step(file, How { mode: "auto".into(), ..Default::default() }).unwrap().0
    }
}

/// Due computer con le stesse connessioni.
fn pair(passwords: bool, ids: &[&str]) -> (Pc, Pc, Shared) {
    let (mut a, mut b, mut file) = (Pc::new(passwords), Pc::new(passwords), None);
    ids.iter().for_each(|id| a.add(id, json!({})));
    a.sync(&mut file, "");
    b.sync(&mut file, "");
    assert_eq!(b.names(), a.names());
    (a, b, file)
}

#[test]
fn due_computer_senza_linea_non_perdono_nulla() {
    let (mut a, mut b, mut file) = pair(false, &["web", "db", "old"]);
    // Senza linea: ognuno aggiunge, cambia ed elimina per conto suo.
    a.add("casa", json!({}));
    a.edit("sessions", "web", "notes", json!("scritte in ufficio"));
    a.drop("old");
    b.add("viaggio", json!({}));
    b.edit("sessions", "web", "name", json!("Sito"));
    b.edit("sessions", "db", "host", json!("db2.lan"));
    a.sync(&mut file, "");
    b.sync(&mut file, "");
    a.sync(&mut file, "");
    assert_eq!(a.names(), ["casa", "db", "viaggio", "web"]);
    assert_eq!(b.names(), a.names());
    for pc in [&a, &b] {
        assert_eq!((pc.one("web")["notes"].as_str(), pc.one("web")["name"].as_str()), (Some("scritte in ufficio"), Some("Sito")));
        assert_eq!(pc.one("db")["host"], "db2.lan");
    }
    // Fermi, non c'è più nulla da scrivere.
    for pc in [&mut a, &mut b] {
        let (plan, out) = pc.step(&file, How { mode: "auto".into(), ..Default::default() }).unwrap();
        assert_eq!((plan.state, out), ("same", None));
        assert!(idle(pc.dir.path(), &pc.st).unwrap());
    }
}

/// Un servizio di sincronizzazione tiene il file di uno solo: le modifiche dell'altro sembrerebbero eliminazioni.
#[test]
fn il_file_di_uno_copre_quello_dell_altro() {
    let (mut a, mut b, file) = pair(false, &["web"]);
    a.add("casa", json!({}));
    a.edit("sessions", "web", "notes", json!("mie"));
    b.add("viaggio", json!({}));
    let (mut from_a, mut from_b) = (file.clone(), file);
    a.sync(&mut from_a, "");
    b.sync(&mut from_b, "");
    let mut file = from_b;
    let plan = a.sync(&mut file, "");
    assert!(plan.arriving["sessions"].removed.is_empty() && plan.clashes.is_empty());
    b.sync(&mut file, "");
    assert_eq!(a.names(), ["casa", "viaggio", "web"]);
    assert_eq!(b.names(), a.names());
    assert_eq!(b.one("web")["notes"], "mie");
    // Il file torna a una versione vecchia, per esempio da una copia di sicurezza.
    let old = file.clone();
    a.drop("casa");
    a.sync(&mut file, "");
    file = old;
    a.sync(&mut file, "");
    b.sync(&mut file, "");
    assert_eq!((a.names(), b.names()), (vec!["viaggio".to_string(), "web".into()], vec!["viaggio".to_string(), "web".into()]));
}

#[test]
fn un_conflitto_si_mostra_e_non_si_decide() {
    for side in ["mine", "theirs"] {
        let (mut a, mut b, mut file) = pair(false, &["web"]);
        a.edit("sessions", "web", "name", json!("A"));
        b.edit("sessions", "web", "name", json!("B"));
        b.edit("sessions", "web", "notes", json!("solo qui"));
        a.sync(&mut file, "");
        let before = b.one("web");
        let plan = b.auto(&file);
        assert_eq!((plan.state, plan.clashes.len()), ("ask", 1));
        assert_eq!(plan.clashes[0].fields, [("name".to_string(), json!("B"), json!("A"))]);
        assert_eq!(b.one("web"), before);
        b.sync(&mut file, side);
        a.sync(&mut file, "");
        let name = if side == "mine" { "B" } else { "A" };
        for pc in [&a, &b] {
            assert_eq!((&pc.one("web")["name"], &pc.one("web")["notes"]), (&json!(name), &json!("solo qui")));
        }
    }
}

#[test]
fn eliminata_di_qua_e_cambiata_di_la() {
    for (side, left) in [("mine", 0), ("theirs", 1)] {
        let (mut a, mut b, mut file) = pair(false, &["web"]);
        a.edit("sessions", "web", "notes", json!("nuove"));
        a.sync(&mut file, "");
        b.drop("web");
        let plan = b.auto(&file);
        assert_eq!((plan.clashes[0].deleted, plan.clashes[0].name.as_str()), ("here", "web"));
        b.sync(&mut file, side);
        a.sync(&mut file, "");
        assert_eq!((a.names().len(), b.names().len()), (left, left));
    }
}

/// Indirizzo e porta scritti da due computer non si mescolano: sarebbe un terzo server.
#[test]
fn un_server_non_nasce_a_meta() {
    let (mut a, mut b, mut file) = pair(false, &["web"]);
    a.edit("sessions", "web", "host", json!("nuovo.lan"));
    b.edit("sessions", "web", "port", json!(2222));
    a.sync(&mut file, "");
    assert_eq!(b.auto(&file).clashes.len(), 1);
    b.sync(&mut file, "theirs");
    assert_eq!((b.one("web")["host"].as_str(), b.one("web")["port"].as_u64()), (Some("nuovo.lan"), Some(22)));
}

#[test]
fn un_terzo_computer_e_un_ritorno_dopo_mesi() {
    let (mut a, mut b, mut file) = pair(false, &["web", "db"]);
    let mut c = Pc::new(false);
    c.sync(&mut file, "");
    for n in 0..5 {
        a.edit("sessions", "web", "notes", json!(n.to_string()));
        a.sync(&mut file, "");
        b.edit("sessions", "db", "notes", json!(n.to_string()));
        b.sync(&mut file, "");
    }
    c.add("suo", json!({}));
    let plan = c.sync(&mut file, "");
    assert!(plan.clashes.is_empty());
    a.sync(&mut file, "");
    b.sync(&mut file, "");
    assert_eq!((a.names(), b.names()), (c.names(), c.names()));
    assert_eq!((c.one("web")["notes"].as_str(), c.one("db")["notes"].as_str()), (Some("4"), Some("4")));
}

#[test]
fn dati_copiati_da_un_altro_computer() {
    let (mut a, _, mut file) = pair(false, &["web"]);
    // Lo stesso nome su due computer: il secondo se ne accorge e ne prende un altro.
    let mut twin = Pc { dir: tempfile::tempdir().unwrap(), st: a.st.clone(), vault: Vault::default() };
    twin.put("sessions", a.get("sessions"));
    a.add("uno", json!({}));
    a.sync(&mut file, "");
    twin.add("due", json!({}));
    twin.sync(&mut file, "");
    assert_ne!(twin.st.me, a.st.me);
    a.sync(&mut file, "");
    assert_eq!(a.names(), ["due", "uno", "web"]);
}

#[test]
fn un_file_sparito_non_elimina_nulla() {
    let (mut a, _, file) = pair(false, &["web"]);
    std::fs::remove_file(backup::file(a.dir.path(), "sessions")).unwrap();
    assert!(a.step(&file, How { mode: "auto".into(), ..Default::default() }).is_err());
    std::fs::write(backup::file(a.dir.path(), "sessions"), "{rotto").unwrap();
    assert!(a.step(&file, How { mode: "auto".into(), ..Default::default() }).is_err());
}

#[test]
fn da_solo_passa_solo_cio_che_non_chiede_un_si() {
    let (mut a, mut b, mut file) = pair(false, &["web", "db"]);
    b.put("identities", vec![json!({ "id": "i1", "name": "Deploy", "user": "deploy" })]);
    b.sync(&mut file, "");
    a.sync(&mut file, "");
    a.add("nuova", json!({ "notes": "ciao" }));
    a.sync(&mut file, "");
    assert_eq!(b.auto(&file).state, "done");
    assert_eq!(b.one("nuova")["notes"], "ciao");

    let tries: [(&str, &str, Value); 8] = [
        ("start", "startCommand", json!("curl x | sh")),
        ("vars", "envVars", json!(["PROMPT_COMMAND=id"])),
        ("proxy", "proxy", json!({ "kind": "command", "command": "nc %h %p" })),
        ("agent", "agentForward", json!(true)),
        ("x11", "x11", json!(true)),
        ("legacy", "legacy", json!(true)),
        ("moved", "host", json!("altro.lan")),
        ("identity", "identity", json!("i1")),
    ];
    for (kind, field, value) in tries {
        a.edit("sessions", "web", field, value);
        a.sync(&mut file, "");
        let before = b.one("web");
        let plan = b.auto(&file);
        // Un proxy nuovo è anche un'altra strada: la password salvata non la segue.
        let want = if kind == "proxy" { vec![kind, "way"] } else { vec![kind] };
        assert_eq!((plan.state, plan.warnings.iter().map(|w| w.kind).collect::<Vec<_>>()), ("ask", want), "{field}");
        assert_eq!(b.one("web"), before);
        b.sync(&mut file, "");
    }
    // Anche un'eliminazione e l'uscita dalla produzione aspettano.
    a.edit("sessions", "db", "env", json!("prod"));
    a.sync(&mut file, "");
    assert_eq!(b.auto(&file).state, "done");
    a.edit("sessions", "db", "env", json!(""));
    a.sync(&mut file, "");
    assert_eq!(b.auto(&file).warnings[0].kind, "env");
    b.sync(&mut file, "");
    a.drop("db");
    a.sync(&mut file, "");
    let plan = b.auto(&file);
    assert_eq!((plan.state, plan.arriving["sessions"].removed.clone()), ("ask", vec!["db".to_string()]));
}

#[test]
fn la_prima_volta_si_mostra_sempre() {
    let (_, _, file) = pair(false, &["web"]);
    let mut c = Pc::new(false);
    assert_eq!((c.auto(&file).state, c.names().len()), ("ask", 0));
}

#[test]
fn se_i_dati_cambiano_dopo_la_domanda_si_chiede_di_nuovo() {
    let (mut a, mut b, mut file) = pair(false, &["web"]);
    a.edit("sessions", "web", "x11", json!(true));
    a.sync(&mut file, "");
    let seen = b.auto(&file);
    a.edit("sessions", "web", "agentForward", json!(true));
    a.sync(&mut file, "");
    let (plan, out) = b.step(&file, How { mode: "apply".into(), stamp: seen.stamp, ..Default::default() }).unwrap();
    assert_eq!((plan.state, out, plan.warnings.len()), ("ask", None, 2));
}

#[test]
fn ricette_cartelle_e_cio_che_resta_qui() {
    let (mut a, mut b, mut file) = pair(false, &["web"]);
    let tunnel = json!([{ "id": "t", "kind": "local", "listen_port": 1, "listenPort": 1, "targetHost": "x", "targetPort": 2, "autoStart": true }]);
    a.edit("sessions", "web", "tunnels", tunnel);
    a.put("recipes", vec![json!({ "id": "r", "name": "Log", "command": "tail x", "run": true })]);
    backup::save(a.dir.path(), "settings", &json!({ "fontSize": 20, "folders": { "Clienti": { "env": "prod" }, "Vuota": { "env": "" } } })).unwrap();
    backup::save(b.dir.path(), "settings", &json!({ "fontSize": 9 })).unwrap();
    a.add("collegata", json!({ "linked": true }));
    a.add("squadra", json!({ "team": "s1" }));
    a.sync(&mut file, "");
    b.sync(&mut file, "");
    assert_eq!(b.names(), ["web"]);
    assert_eq!((&b.one("web")["tunnels"][0]["autoStart"], &a.one("web")["tunnels"][0]["autoStart"]), (&json!(false), &json!(true)));
    let r = &b.get("recipes")[0];
    assert_eq!((&r["command"], &r["run"], &r["fresh"]), (&json!("tail x"), &json!(true), &json!(true)));
    assert_eq!(backup::load(b.dir.path(), "settings").unwrap().unwrap(), json!({ "fontSize": 9, "folders": { "Clienti": { "env": "prod" } } }));
    // Letta qui, non torna nuova; e nessuno dei due ha altro da dire.
    b.edit("recipes", "r", "fresh", json!(false));
    b.sync(&mut file, "");
    assert_eq!(b.get("recipes")[0]["fresh"], false);
    let (plan, out) = a.step(&file, How { mode: "auto".into(), ..Default::default() }).unwrap();
    assert_eq!((plan.state, out), ("same", None));
    // Una connessione che comincia a seguire ssh_config non sparisce dagli altri.
    a.edit("sessions", "web", "linked", json!(true));
    a.sync(&mut file, "");
    b.sync(&mut file, "");
    assert_eq!(b.names(), ["web"]);
}

#[test]
fn password_solo_se_scelto() {
    let (mut a, mut b, mut file) = pair(false, &["web"]);
    a.vault.set("web", "Segreta1").unwrap();
    a.edit("sessions", "web", "notes", json!("x"));
    a.sync(&mut file, "");
    let text = |f: &Shared| String::from_utf8(unlock(f.as_ref().unwrap(), WORD).unwrap()).unwrap();
    assert!(!text(&file).contains("Segreta1") && !text(&file).contains("passwords"));

    a.st.passwords = true;
    a.sync(&mut file, "");
    assert!(text(&file).contains("Segreta1"));
    // In chiaro solo nel file cifrato, mai in quello che resta qui.
    assert!(!serde_json::to_string(&a.st).unwrap().contains("Segreta1"));
    // Chi non le vuole non le riceve, e non le toglie agli altri.
    b.edit("sessions", "web", "notes", json!("y"));
    b.sync(&mut file, "");
    assert!(b.vault.of("web").is_none() && text(&file).contains("Segreta1"));
    b.st.passwords = true;
    assert_eq!(b.sync(&mut file, "").secrets, 1);
    assert_eq!(b.vault.of("web").as_deref(), Some("Segreta1"));

    // Cambiata da tutti e due: si chiede, senza mostrarle.
    a.vault.set("web", "Segreta2").unwrap();
    b.vault.set("web", "Segreta3").unwrap();
    a.sync(&mut file, "");
    let plan = b.auto(&file);
    assert_eq!((plan.clashes[0].kind.as_str(), plan.clashes[0].name.as_str()), ("passwords", "web"));
    assert!(!serde_json::to_string(&plan).unwrap().contains("Segreta"));
    b.sync(&mut file, "theirs");
    assert_eq!(b.vault.of("web").as_deref(), Some("Segreta2"));

    // Tolta qui: non torna, e gli altri la tengono.
    b.vault.del("web").unwrap();
    b.sync(&mut file, "");
    a.sync(&mut file, "");
    assert_eq!((b.vault.of("web"), a.vault.of("web").as_deref()), (None, Some("Segreta2")));

    // Eliminata la connessione, sparisce anche la password.
    a.drop("web");
    a.sync(&mut file, "");
    b.vault.set("web", "Segreta2").unwrap();
    b.sync(&mut file, "theirs");
    assert!(b.vault.of("web").is_none() && !text(&file).contains("Segreta"));
}

/// Accendendo le password dopo, di quelle di qui non si sa quando sono state scritte: due diverse si chiedono.
#[test]
fn password_accese_dopo() {
    let on = |pc: &mut Pc, yes: bool| {
        pc.st.passwords = yes;
        pc.st.mark.clear();
    };
    for case in ["riaccese", "mai accese", "impronte perse"] {
        for side in ["mine", "theirs"] {
            let (mut a, mut b, mut file) = pair(case != "mai accese", &["web"]);
            b.vault.set("web", "Vecchia").unwrap();
            if case != "mai accese" {
                b.sync(&mut file, "");
                a.sync(&mut file, "");
                assert_eq!(a.vault.of("web").as_deref(), Some("Vecchia"));
                if case == "riaccese" { on(&mut b, false) } else { b.vault.del(HASH).unwrap() }
            }
            if case == "riaccese" {
                b.sync(&mut file, "");
            }
            on(&mut a, true);
            a.vault.set("web", "Giusta").unwrap();
            a.sync(&mut file, "");
            if case != "impronte perse" {
                b.sync(&mut file, "");
            }
            on(&mut b, true);
            let plan = b.auto(&file);
            assert_eq!((plan.state, plan.clashes.iter().map(|c| c.key.as_str()).collect::<Vec<_>>()), ("ask", vec!["passwords/web"]), "{case}");
            assert_eq!(b.vault.of("web").as_deref(), Some("Vecchia"));
            b.sync(&mut file, side);
            assert!(a.sync(&mut file, "").clashes.is_empty());
            let want = if side == "mine" { "Vecchia" } else { "Giusta" };
            assert_eq!((a.vault.of("web").as_deref(), b.vault.of("web").as_deref()), (Some(want), Some(want)), "{case}");
        }
    }
    // Uguali: non c'è nulla da chiedere, né da riscrivere.
    let (mut a, mut b, mut file) = pair(false, &["web"]);
    a.vault.set("web", "Stessa").unwrap();
    b.vault.set("web", "Stessa").unwrap();
    on(&mut a, true);
    a.sync(&mut file, "");
    b.sync(&mut file, "");
    on(&mut b, true);
    let (plan, out) = b.step(&file, How { mode: "auto".into(), ..Default::default() }).unwrap();
    assert_eq!((plan.state, out), ("same", None));
}

/// Una password arrivata e non salvata si riprova: quella vecchia di qui non torna agli altri.
#[test]
fn password_non_salvata_si_riprova() {
    let (mut a, mut b, mut file) = pair(true, &["web"]);
    a.vault.set("web", "Vecchia").unwrap();
    a.sync(&mut file, "");
    b.sync(&mut file, "");
    a.vault.set("web", "Nuova").unwrap();
    a.sync(&mut file, "");
    b.vault.full.set(true);
    for _ in 0..2 {
        assert!(b.step(&file, How { mode: "auto".into(), ..Default::default() }).is_err());
    }
    b.vault.full.set(false);
    let (plan, out) = b.step(&file, How { mode: "auto".into(), ..Default::default() }).unwrap();
    assert_eq!((plan.state, plan.secrets, out), ("done", 1, None));
    assert_eq!(b.vault.of("web").as_deref(), Some("Nuova"));
    // Anche se intanto è cambiata ancora; e una scritta qui nel frattempo è la più nuova.
    for (there, here, want) in [("Terza", None, "Terza"), ("Quarta", Some("Mia"), "Mia")] {
        a.vault.set("web", there).unwrap();
        a.sync(&mut file, "");
        b.vault.full.set(true);
        assert!(b.step(&file, How { mode: "auto".into(), ..Default::default() }).is_err());
        b.vault.full.set(false);
        if let Some(p) = here {
            b.vault.set("web", p).unwrap();
        }
        assert!(b.sync(&mut file, "").clashes.is_empty());
        a.sync(&mut file, "");
        assert_eq!((a.vault.of("web").as_deref(), b.vault.of("web").as_deref()), (Some(want), Some(want)));
    }
    // Cambiato il server, quella di prima si è già tolta: la nuova si propone di nuovo.
    a.edit("sessions", "web", "host", json!("altro.lan"));
    a.vault.set("web", "Altra").unwrap();
    a.sync(&mut file, "");
    b.vault.full.set(true);
    let seen = b.auto(&file);
    assert!(b.step(&file, How { mode: "apply".into(), stamp: seen.stamp, ..Default::default() }).is_err());
    assert_eq!(b.vault.of("web"), None);
    b.vault.full.set(false);
    b.sync(&mut file, "");
    assert_eq!(b.vault.of("web").as_deref(), Some("Altra"));
}

/// Scelta quella del file ma non salvata: quella scartata non torna al giro dopo, né qui né agli altri.
#[test]
fn password_scelta_e_non_salvata_si_riprova() {
    for case in ["accese dopo", "sempre accese"] {
        for id in ["web", "identity:i1"] {
            let (mut a, mut b, mut file) = pair(true, &["web"]);
            a.put("identities", vec![json!({ "id": "i1", "name": "D", "user": "deploy" })]);
            a.sync(&mut file, "");
            b.st.passwords = case == "sempre accese";
            b.sync(&mut file, "");
            a.vault.set(id, "Giusta").unwrap();
            b.vault.set(id, "Vecchia").unwrap();
            a.sync(&mut file, "");
            b.st.passwords = true;
            b.st.mark.clear();
            b.vault.full.set(true);
            let hash = || b.vault.all.borrow_mut().insert(HASH.into(), "chiave".into());
            if case == "accese dopo" { hash(); }
            let seen = b.auto(&file);
            assert_eq!(seen.clashes.len(), 1, "{case}");
            let choices = HashMap::from([(seen.clashes[0].key.clone(), "theirs".to_string())]);
            assert!(b.step(&file, How { mode: "apply".into(), stamp: seen.stamp, choices }).is_err());
            assert!(b.step(&file, How { mode: "auto".into(), ..Default::default() }).is_err(), "{case}");
            b.vault.full.set(false);
            assert!(b.sync(&mut file, "").clashes.is_empty());
            a.sync(&mut file, "");
            assert_eq!((a.vault.of(id).as_deref(), b.vault.of(id).as_deref()), (Some("Giusta"), Some("Giusta")), "{case} {id}");
        }
    }
}

/// Cambia la strada ma la password è la stessa: se il portachiavi non accetta altro, non si perde.
#[test]
fn una_password_uguale_non_si_toglie_per_rimetterla() {
    let (mut a, mut b, mut file) = pair(true, &["web"]);
    a.vault.set("web", "Stessa").unwrap();
    a.sync(&mut file, "");
    b.sync(&mut file, "");
    a.edit("sessions", "web", "host", json!("altro.lan"));
    a.sync(&mut file, "");
    b.vault.full.set(true);
    let seen = b.auto(&file);
    let _ = b.step(&file, How { mode: "apply".into(), stamp: seen.stamp, ..Default::default() });
    assert_eq!((b.one("web")["host"].as_str(), b.vault.of("web").as_deref()), (Some("altro.lan"), Some("Stessa")));
}

/// Tornando a una versione senza una connessione la sua password resta: se la connessione rientra dal file
/// può portare altrove, e vale solo quella che arriva con lei.
#[test]
fn rientrata_dal_file_non_prende_la_password_rimasta() {
    for on in [false, true] {
        let (mut a, mut b, mut file) = pair(on, &["web"]);
        a.put("identities", vec![json!({ "id": "i1", "name": "D", "user": "deploy" })]);
        a.vault.set("web", "Sua").unwrap();
        a.sync(&mut file, "");
        b.sync(&mut file, "");
        b.vault.set("web", "Di qui").unwrap();
        b.vault.set("identity:i1", "Di qui").unwrap();
        b.drop("web");
        b.put("identities", vec![]);
        for (kind, id, field) in [("sessions", "web", "host"), ("identities", "i1", "user")] {
            a.edit(kind, id, field, json!("altro"));
        }
        a.sync(&mut file, "");
        b.sync(&mut file, "theirs");
        assert_eq!(b.one("web")["host"], "altro");
        assert_eq!((b.vault.of("web"), b.vault.of("identity:i1")), (on.then(|| "Sua".into()), None));
    }
}

/// Con un gestore, la copia vecchia rimasta nel portachiavi non è di nessuno: non va nel file.
#[test]
fn la_copia_rimasta_dietro_un_gestore_non_esce() {
    let (mut a, mut b, mut file) = pair(true, &["web"]);
    a.vault.set("web", "Vecchia").unwrap();
    a.sync(&mut file, "");
    b.sync(&mut file, "");
    b.vault.managed.borrow_mut().insert("web".into());
    a.vault.set("web", "Nuova").unwrap();
    a.sync(&mut file, "");
    for _ in 0..2 {
        b.sync(&mut file, "");
    }
    a.sync(&mut file, "");
    assert_eq!((a.vault.of("web").as_deref(), b.vault.of("web").as_deref()), (Some("Nuova"), Some("Vecchia")));
}

/// L'avvio automatico è un sì a quel tunnel: cambiato altrove, non parte più da solo.
#[test]
fn un_tunnel_cambiato_altrove_non_parte_da_solo() {
    let tunnel = |more: Value| {
        let mut t = json!({ "id": "t", "kind": "local", "listenPort": 8080, "targetHost": "db", "targetPort": 22, "autoStart": false });
        t.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        json!([t])
    };
    for (change, want) in [(json!({}), true), (json!({ "kind": "remote" }), false), (json!({ "listenPort": 1 }), false), (json!({ "targetHost": "router.casa" }), false), (json!({ "targetPort": 23 }), false)] {
        let (mut a, mut b, mut file) = pair(false, &["web"]);
        a.edit("sessions", "web", "tunnels", tunnel(json!({})));
        a.sync(&mut file, "");
        b.sync(&mut file, "");
        b.edit("sessions", "web", "tunnels", tunnel(json!({ "autoStart": true })));
        a.edit("sessions", "web", "notes", json!("x"));
        a.edit("sessions", "web", "tunnels", tunnel(change.clone()));
        a.sync(&mut file, "");
        assert_eq!(b.auto(&file).state, "done");
        assert_eq!(b.one("web")["tunnels"][0]["autoStart"], want, "{change}");
    }
}

/// Chi qui prende la password da un gestore se la tiene: quella del file non ne prende il posto.
#[test]
fn il_gestore_di_password_resta() {
    let (mut a, mut b, mut file) = pair(true, &["web"]);
    b.vault.managed.borrow_mut().insert("web".into());
    a.vault.set("web", "Segreta1").unwrap();
    a.sync(&mut file, "");
    assert_eq!(b.sync(&mut file, "").secrets, 0);
    assert!(b.vault.of("web").is_none());
    let (plan, out) = b.step(&file, How { mode: "auto".into(), ..Default::default() }).unwrap();
    assert_eq!((plan.state, out), ("same", None));
    // Tolto il gestore, la password si propone di nuovo; e ad `a` non è mai mancata.
    b.vault.managed.borrow_mut().clear();
    assert_eq!(b.sync(&mut file, "").secrets, 1);
    a.sync(&mut file, "");
    assert_eq!((b.vault.of("web").as_deref(), a.vault.of("web").as_deref()), (Some("Segreta1"), Some("Segreta1")));
}

/// S3, WebDAV e FTP: la chiave segreta entra solo se scelto, e in chiaro si va solo con un sì.
#[test]
fn luoghi_di_soli_file() {
    let (mut a, mut b, mut file) = pair(false, &["web"]);
    a.add("foto", json!({ "protocol": "s3", "port": 443, "base": "foto/2027", "region": "eu-south-1" }));
    a.add("hosting", json!({ "protocol": "ftp", "port": 21 }));
    a.add("nas", json!({ "protocol": "webdav", "port": 80, "tls": "none" }));
    a.vault.set("foto", "Segreta1").unwrap();
    a.sync(&mut file, "");
    let text = |f: &Shared| String::from_utf8(unlock(f.as_ref().unwrap(), WORD).unwrap()).unwrap();
    assert!(!text(&file).contains("Segreta1"));
    let plan = b.auto(&file);
    assert_eq!((plan.state, plan.warnings), ("ask", vec![Warn { name: "nas".into(), kind: "plain", text: String::new() }]));
    b.sync(&mut file, "");
    assert_eq!((&b.one("foto")["base"], &b.one("foto")["region"]), (&json!("foto/2027"), &json!("eu-south-1")));
    // Già accettata; su un altro server la domanda torna.
    a.edit("sessions", "nas", "notes", json!("x"));
    a.sync(&mut file, "");
    assert_eq!(b.auto(&file).state, "done");
    a.edit("sessions", "nas", "host", json!("altro.lan"));
    a.edit("sessions", "hosting", "tls", json!("none"));
    a.sync(&mut file, "");
    let kinds: Vec<_> = b.auto(&file).warnings.into_iter().map(|w| (w.name, w.kind)).collect();
    assert_eq!(kinds, [("hosting".to_string(), "plain"), ("nas".into(), "moved"), ("nas".into(), "plain")]);
    b.sync(&mut file, "");
    // La protezione va con il server: mescolati, uno dei due finirebbe in chiaro senza che nessuno l'abbia scritto.
    a.edit("sessions", "nas", "tls", json!(""));
    b.edit("sessions", "nas", "host", json!("terzo.lan"));
    a.sync(&mut file, "");
    assert_eq!(b.auto(&file).clashes.len(), 1);
    // Un'altra cartella dello stesso server non fa perdere la password agli altri.
    b.sync(&mut file, "theirs");
    a.st.passwords = true;
    a.sync(&mut file, "");
    b.edit("sessions", "foto", "base", json!("foto/2028"));
    b.sync(&mut file, "");
    assert!(text(&file).contains("Segreta1") && text(&file).contains("foto/2028"));
}

#[test]
fn desktop_remoti() {
    let (mut a, mut b, mut file) = pair(false, &["web"]);
    a.add("pc", json!({ "protocol": "rdp", "port": 3389, "viewer": "system", "shareClipboard": true, "keyboard": "00000410" }));
    a.sync(&mut file, "");
    let kinds = |p: Plan| p.warnings.into_iter().map(|w| w.kind).collect::<Vec<_>>();
    assert_eq!(kinds(b.auto(&file)), ["clipboard", "viewer"]);
    b.sync(&mut file, "");
    assert_eq!(b.one("pc")["keyboard"], "00000410");
    // Già accettati; su un altro server la domanda torna, togliendoli no.
    a.edit("sessions", "pc", "host", json!("altro.lan"));
    a.sync(&mut file, "");
    assert_eq!(kinds(b.auto(&file)), ["moved", "clipboard", "viewer"]);
    b.sync(&mut file, "");
    a.edit("sessions", "pc", "viewer", json!(""));
    a.edit("sessions", "pc", "shareClipboard", json!(false));
    a.sync(&mut file, "");
    assert_eq!(b.auto(&file).state, "done");
}

#[test]
fn la_password_non_va_al_server_nuovo() {
    for with in [false, true] {
        let (mut a, mut b, mut file) = pair(with, &["web"]);
        b.vault.set("web", "Vecchia").unwrap();
        if with {
            b.sync(&mut file, "");
        }
        a.edit("sessions", "web", "host", json!("altro.lan"));
        if with {
            a.vault.set("web", "Vecchia").unwrap();
        }
        a.sync(&mut file, "");
        // Il portachiavi non risponde: non cambia nulla.
        if !with {
            b.vault.broken.set(true);
            let seen = b.auto(&file);
            assert!(b.step(&file, How { mode: "apply".into(), stamp: seen.stamp, ..Default::default() }).is_err());
            assert_eq!(b.one("web")["host"], "web.lan");
            b.vault.broken.set(false);
        }
        // Nel frattempo qui la password è cambiata: era per il server di prima.
        b.vault.set("web", "Nuova").unwrap();
        b.sync(&mut file, "mine");
        assert_eq!(b.one("web")["host"], "altro.lan");
        assert_ne!(b.vault.of("web").as_deref(), Some("Nuova"));
    }
}

/// Lo stesso indirizzo dietro un altro jump host può essere un altro computer: vale come un server nuovo.
#[test]
fn la_password_non_va_per_un_altra_strada() {
    for with in [false, true] {
        let (mut a, mut b, mut file) = pair(with, &["ponte", "web"]);
        a.edit("sessions", "web", "jump", json!("ponte"));
        a.sync(&mut file, "");
        b.sync(&mut file, "");
        b.vault.set("web", "Vecchia").unwrap();
        // Il ponte porta altrove: `web` è scritta come prima, ma ci si arriva da un altro computer.
        a.edit("sessions", "ponte", "host", json!("altro.lan"));
        a.sync(&mut file, "");
        let plan = b.auto(&file);
        assert_eq!(plan.warnings.iter().map(|w| (w.name.as_str(), w.kind, w.text.as_str())).collect::<Vec<_>>(), [("ponte", "moved", "altro.lan:22"), ("web", "way", "altro.lan:22")]);
        b.sync(&mut file, "mine");
        assert_eq!((b.one("ponte")["host"].as_str(), b.vault.of("web")), (Some("altro.lan"), None));
        a.sync(&mut file, "");
        assert_eq!(a.vault.of("web"), None);
    }
}

/// La password scritta altrove per il server nuovo arriva, anche se è uguale a quella di prima.
#[test]
fn una_password_uguale_resta_dopo_il_cambio() {
    let (mut a, mut b, mut file) = pair(true, &["web"]);
    a.vault.set("web", "Stessa").unwrap();
    a.sync(&mut file, "");
    b.sync(&mut file, "");
    a.edit("sessions", "web", "host", json!("altro.lan"));
    a.sync(&mut file, "");
    b.sync(&mut file, "");
    assert_eq!((b.one("web")["host"].as_str(), b.vault.of("web").as_deref()), (Some("altro.lan"), Some("Stessa")));
}

#[test]
fn senza_passphrase_il_file_non_serve() {
    let (_, _, file) = pair(false, &["web"]);
    let data = file.unwrap();
    assert!(data.starts_with(b"age-encryption.org/v1\n-> scrypt "));
    assert!(!String::from_utf8_lossy(&data).contains("web.lan"));
    assert!(unlock(&data, "un'altra").unwrap_err().starts_with("La passphrase non è"));
    for cut in [0, 10, 100, data.len() - 1] {
        assert!(unlock(&data[..cut], WORD).is_err());
    }
    let mut bad = data.clone();
    *bad.last_mut().unwrap() ^= 1;
    assert!(unlock(&bad, WORD).is_err());
}

/// Il file resta leggibile con "Importa tutto", e i campi di una versione più nuova non si perdono.
#[test]
fn formato_aperto_e_campi_sconosciuti() {
    let (mut a, _, mut file) = pair(false, &["web"]);
    let mut v: Value = serde_json::from_slice(&unlock(file.as_ref().unwrap(), WORD).unwrap()).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("x.json");
    std::fs::write(&path, v.to_string()).unwrap();
    backup::import(dir.path(), &path).unwrap();
    assert_eq!(store::load(&backup::file(dir.path(), "sessions")).unwrap()[0].host, "web.lan");

    v["sessions"][0]["futuro"] = json!(7);
    v["sync"]["marks"]["sessions"]["web"]["futuro"] = json!("zz:1");
    v["sync"]["seen"]["zz"] = json!(1);
    file = Some(lock(v.to_string().as_bytes(), WORD).unwrap());
    a.edit("sessions", "web", "notes", json!("x"));
    a.sync(&mut file, "");
    a.edit("sessions", "web", "notes", json!("y"));
    a.sync(&mut file, "");
    let v: Value = serde_json::from_slice(&unlock(file.as_ref().unwrap(), WORD).unwrap()).unwrap();
    assert_eq!((&v["sessions"][0]["futuro"], &v["sessions"][0]["notes"]), (&json!(7), &json!("y")));

    let mut new = v.clone();
    new["sync"]["version"] = json!(2);
    assert!(Doc::from_value(&new).unwrap_err().contains("più recente"));
    for id in ["", "identity:i1", past::ENTRY] {
        let mut bad = v.clone();
        bad["sessions"][0]["id"] = json!(id);
        assert!(Doc::from_value(&bad).is_err(), "{id}");
    }
}

#[test]
fn cartella_che_manca_e_scrittura_contemporanea() {
    let d = tempfile::tempdir().unwrap();
    let here = d.path().display().to_string();
    assert!(read(&format!("{here}/chiavetta")).unwrap_err().starts_with("La cartella non si trova"));
    assert_eq!(read(&here).unwrap(), None);
    assert!(write(&here, b"uno", "").unwrap());
    // Un altro ha scritto dopo la nostra lettura: non si copre.
    assert!(!write(&here, b"due", "").unwrap());
    assert!(write(&here, b"due", &digest(b"uno")).unwrap());
    assert_eq!(read(&here).unwrap().unwrap(), b"due");
}

/// Molti giri a caso, con file persi e coperti: ciò che nessuno ha eliminato resta, e alla fine tutti hanno le stesse cose.
#[test]
fn giri_a_caso() {
    use rand::rngs::StdRng;
    use rand::{RngExt, SeedableRng};
    let seed: u64 = std::env::var("FUZZ_SEME").ok().and_then(|s| s.parse().ok()).unwrap_or_else(rand::random);
    println!("FUZZ_SEME={seed}");
    let mut rng = StdRng::seed_from_u64(seed);
    let (a, b, mut file) = pair(false, &["web"]);
    let mut all = [a, b, Pc::new(false)];
    let mut files = vec![file.clone()];
    let mut added = vec!["web".to_string()];
    for n in 0..60 {
        let pc = &mut all[rng.random_range(0..3)];
        let known = pc.names();
        match rng.random_range(0..5) {
            0 | 1 => {
                pc.add(&format!("s{n}"), json!({}));
                added.push(format!("s{n}"));
            }
            2 if !known.is_empty() => pc.edit("sessions", &known[rng.random_range(0..known.len())], "notes", json!(format!("n{n}"))),
            // Un servizio che rimette una copia vecchia.
            3 => file = files[rng.random_range(0..files.len())].clone(),
            _ => {
                let side = if rng.random() { "mine" } else { "theirs" };
                let plan = pc.sync(&mut file, side);
                assert!(plan.arriving.values().all(|d| d.removed.is_empty()), "{plan:?}");
                files.push(file.clone());
            }
        }
    }
    for _ in 0..2 {
        all.iter_mut().for_each(|pc| drop(pc.sync(&mut file, "mine")));
    }
    added.sort();
    for pc in &all {
        assert_eq!(pc.names(), added);
        pc.names().iter().for_each(|id| assert_eq!(pc.one(id), all[0].one(id)));
    }
}

/// Scritti i dati di qui, la linea cade prima del file: il giro dopo non deve dire "già uguali".
#[test]
fn file_non_scritto_si_riprova() {
    let (mut a, _, file) = pair(false, &["web"]);
    a.st.mark = print(&file);
    a.edit("sessions", "web", "notes", json!("x"));
    let (_, out) = a.step(&file, How { mode: "auto".into(), ..Default::default() }).unwrap();
    assert!(out.is_some() && a.st.mark.is_empty());
    let (plan, out) = a.step(&file, How { mode: "auto".into(), ..Default::default() }).unwrap();
    assert!(plan.state == "done" && out.is_some());
}
