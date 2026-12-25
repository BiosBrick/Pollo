use super::*;
use crate::vault::FAST;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::sync::Arc;

const PW: &str = "quattro parole a caso";
const NEW: &str = "altre quattro parole";

/// Un portachiavi finto, che si può guastare.
#[derive(Default)]
struct Fake {
    all: Mutex<HashMap<String, String>>,
    /// Voci che non si leggono, non si scrivono o non si tolgono; "*" = tutte.
    deaf: Mutex<Vec<&'static str>>,
    full: Mutex<Vec<&'static str>>,
    stuck: Mutex<Vec<&'static str>>,
    /// Dice di aver scritto, ma non è vero.
    liar: Mutex<Vec<&'static str>>,
    /// Scrivendola l'app si chiude.
    last: Mutex<Vec<&'static str>>,
}

fn hit(list: &Mutex<Vec<&'static str>>, id: &str) -> Res<()> {
    if list.lock().unwrap().iter().any(|x| *x == id || *x == "*") { Err("Portachiavi: chiuso".into()) } else { Ok(()) }
}

impl Chain for Arc<Fake> {
    fn get(&self, id: &str) -> Res<Option<Zeroizing<String>>> {
        hit(&self.deaf, id)?;
        Ok(self.all.lock().unwrap().get(id).cloned().map(Zeroizing::new))
    }
    fn set(&self, id: &str, value: &str) -> Res<()> {
        hit(&self.full, id)?;
        assert!(hit(&self.last, id).is_ok(), "chiusa a metà");
        if hit(&self.liar, id).is_ok() {
            self.all.lock().unwrap().insert(id.into(), value.into());
        }
        Ok(())
    }
    fn delete(&self, id: &str) -> Res<()> {
        hit(&self.stuck, id)?;
        self.all.lock().unwrap().remove(id);
        Ok(())
    }
}

struct Try {
    dir: tempfile::TempDir,
    chain: Arc<Fake>,
    s: Secrets,
}

fn start() -> Try {
    let (dir, chain) = (tempfile::tempdir().unwrap(), Arc::new(Fake::default()));
    let s = Secrets::new(dir.path().into(), Box::new(chain.clone()), FAST);
    for (k, v) in [("a", "uno"), ("identity:b", "due"), ("versions-key", "tre")] {
        s.set(k, v).unwrap();
    }
    Try { dir, chain, s }
}

fn known() -> BTreeSet<String> {
    ["a", "identity:b", "versions-key", "mai-salvata"].map(String::from).into()
}

impl Try {
    fn read(&self, id: &str) -> Option<String> {
        self.s.get(id).unwrap().map(|s| s.to_string())
    }
    fn whole(&self) {
        assert_eq!(["a", "identity:b", "versions-key"].map(|k| self.read(k).unwrap()), ["uno", "due", "tre"]);
    }
    fn vaulted(self) -> Self {
        self.s.move_to(Place::Vault, PW, &known(), false).unwrap();
        self
    }
    /// L'app riaperta: resta solo ciò che è sul disco.
    fn again(&self) -> Secrets {
        Secrets::new(self.dir.path().into(), Box::new(self.chain.clone()), FAST)
    }
}

#[test]
fn andata_e_ritorno_senza_perdite() {
    let t = start();
    assert_eq!(t.s.move_to(Place::Vault, PW, &known(), false).unwrap(), Moved { count: 3, left: 0, unread: 0 });
    assert!(t.chain.all.lock().unwrap().is_empty());
    t.whole();
    t.s.set("nuova", "quattro").unwrap();
    t.s.delete("a").unwrap();
    assert!(t.chain.all.lock().unwrap().is_empty());
    let s = t.again();
    assert!(s.locked().unwrap());
    s.unlock(PW).unwrap();
    assert_eq!(s.move_to(Place::Keychain, "", &BTreeSet::new(), false).unwrap(), Moved { count: 3, left: 0, unread: 0 });
    let all = t.chain.all.lock().unwrap().clone();
    assert_eq!(all, [("identity:b", "due"), ("versions-key", "tre"), ("nuova", "quattro")].map(|(a, b)| (a.to_string(), b.to_string())).into());
    assert!(!t.dir.path().join("vault.json").exists());
    assert!(s.move_to(Place::Keychain, "", &BTreeSet::new(), false).is_err());
}

#[test]
fn un_guasto_non_perde_nulla() {
    // Verso la cassaforte: una voce che non si legge ferma tutto prima di cominciare.
    let t = start();
    t.chain.deaf.lock().unwrap().push("identity:b");
    assert!(t.s.move_to(Place::Vault, PW, &known(), false).is_err());
    assert!(t.s.move_to(Place::Vault, "corta", &known(), true).is_err());
    t.chain.deaf.lock().unwrap().clear();
    assert_eq!(t.s.state().unwrap().place, Place::Keychain);
    t.whole();
    // Una che non si toglie resta anche di là, e se ne va più tardi.
    t.chain.stuck.lock().unwrap().push("a");
    assert_eq!(t.s.move_to(Place::Vault, PW, &known(), false).unwrap().left, 1);
    t.whole();
    assert_eq!((t.s.sweep(), t.chain.all.lock().unwrap().len()), (Ok(1), 1));
    t.chain.stuck.lock().unwrap().clear();
    assert_eq!((t.s.sweep(), t.chain.all.lock().unwrap().len()), (Ok(0), 0));
    // Sparita la cassaforte, una copia rimasta indietro non si tocca.
    let u = start();
    u.chain.stuck.lock().unwrap().push("a");
    let u = u.vaulted();
    u.chain.stuck.lock().unwrap().clear();
    std::fs::remove_file(u.s.vault()).unwrap();
    assert_eq!((u.s.sweep(), u.chain.all.lock().unwrap().len()), (Ok(0), 1));
    // Verso il portachiavi: pieno, o che dice di aver scritto e non è vero.
    for list in [&t.chain.full, &t.chain.liar] {
        list.lock().unwrap().push("identity:b");
        assert!(t.s.move_to(Place::Keychain, "", &known(), false).is_err());
        list.lock().unwrap().clear();
        assert_eq!(t.s.state().unwrap().place, Place::Vault);
        assert!(t.chain.all.lock().unwrap().is_empty());
        t.whole();
    }
}

/// Ciò che si elimina o si cambia nella cassaforte non torna con la copia rimasta nel portachiavi.
#[test]
fn una_copia_rimasta_indietro_non_torna() {
    for guasto in ["non si toglie", "non si legge"] {
        for back in ["riporta", "ricomincia"] {
            for act in ["elimina", "cambia"] {
                for still in [false, true] {
                    let name = format!("{guasto}, {back}, {act}, {still}");
                    let t = start();
                    let skip = guasto == "non si legge";
                    let list = if skip { &t.chain.deaf } else { &t.chain.stuck };
                    list.lock().unwrap().push("a");
                    t.s.move_to(Place::Vault, PW, &known(), skip).unwrap();
                    if act == "elimina" { t.s.delete("a").unwrap() } else { t.s.set("a", "nuova").unwrap() }
                    list.lock().unwrap().clear();
                    // Il portachiavi non la lascia togliere nemmeno ora.
                    if still {
                        t.chain.stuck.lock().unwrap().push("a");
                    }
                    if back == "riporta" { drop(t.s.move_to(Place::Keychain, "", &BTreeSet::new(), false).unwrap()) } else { drop(t.s.reset().unwrap()) }
                    let want = (act == "cambia" && back == "riporta").then(|| "nuova".to_string());
                    assert_eq!((t.read("a"), t.again().get("a").unwrap().map(|s| s.to_string())), (want.clone(), want), "{name}");
                    // Una nuova vale, e nessuno la toglie dopo.
                    t.s.set("a", "ultima").unwrap();
                    t.chain.stuck.lock().unwrap().clear();
                    t.s.sweep().unwrap();
                    assert_eq!(t.read("a").as_deref(), Some("ultima"), "{name}");
                }
            }
        }
    }
    // Quella che non si è letta, e che nessuno ha toccato, è ancora l'unica copia.
    let t = start();
    t.chain.deaf.lock().unwrap().push("a");
    t.s.move_to(Place::Vault, PW, &known(), true).unwrap();
    t.chain.deaf.lock().unwrap().clear();
    t.s.sweep().unwrap();
    t.s.move_to(Place::Keychain, "", &BTreeSet::new(), false).unwrap();
    assert_eq!(t.read("a").as_deref(), Some("uno"));
}

/// Un ritorno interrotto lascia copie nel portachiavi: vale la cassaforte, e ciò che lì si elimina non torna.
#[test]
fn un_ritorno_a_meta_non_riporta_le_eliminate() {
    for how in ["non si scrive", "si rilegge diversa", "si chiude"] {
        for back in ["riporta", "ricomincia"] {
            for still in [false, true] {
                let name = format!("{how}, {back}, {still}");
                let t = start().vaulted();
                let list = match how { "non si scrive" => &t.chain.full, "si chiude" => &t.chain.last, _ => &t.chain.liar };
                list.lock().unwrap().push("identity:b");
                t.chain.stuck.lock().unwrap().push("a");
                let go = std::panic::AssertUnwindSafe(|| t.s.move_to(Place::Keychain, "", &BTreeSet::new(), false));
                assert!(!matches!(std::panic::catch_unwind(go), Ok(Ok(_))), "{name}");
                assert_eq!(t.chain.all.lock().unwrap().get("a").map(String::as_str), Some("uno"));
                list.lock().unwrap().clear();
                let s = t.again();
                s.unlock(PW).unwrap();
                assert_eq!((s.sweep(), s.get("a").unwrap().unwrap().as_str()), (Ok(1), "uno"), "{name}");
                s.delete("a").unwrap();
                if !still {
                    t.chain.stuck.lock().unwrap().clear();
                }
                if back == "riporta" { drop(s.move_to(Place::Keychain, "", &BTreeSet::new(), false).unwrap()) } else { drop(s.reset().unwrap()) }
                assert_eq!(s.get("a").unwrap(), None, "{name}");
                assert_eq!(s.get("identity:b").unwrap().is_some(), back == "riporta", "{name}");
                assert_eq!(t.chain.all.lock().unwrap().contains_key("a"), still, "{name}");
            }
        }
    }
}

/// Tolta anche se il portachiavi non risponde: da ora non si legge, e se ne va appena si può.
#[test]
fn tolta_anche_senza_portachiavi() {
    let t = start();
    t.chain.stuck.lock().unwrap().push("a");
    t.chain.deaf.lock().unwrap().push("a");
    assert!(t.s.delete("a").is_err());
    assert_eq!((t.s.void("a"), t.s.void("mai")), (Ok(false), Ok(false)));
    t.chain.deaf.lock().unwrap().clear();
    assert_eq!((t.read("a"), t.again().get("a").unwrap()), (None, None));
    // Nemmeno passando dalla cassaforte.
    t.s.move_to(Place::Vault, PW, &known(), false).unwrap();
    assert_eq!(t.read("a"), None);
    t.s.move_to(Place::Keychain, "", &known(), false).unwrap();
    assert_eq!((t.read("a"), t.s.sweep()), (None, Ok(1)));
    t.chain.stuck.lock().unwrap().clear();
    assert_eq!((t.s.sweep(), t.chain.all.lock().unwrap().contains_key("a")), (Ok(0), false));
    // Se risponde dice se c'era; da bloccata non si può.
    assert_eq!(t.s.void("identity:b"), Ok(true));
    let t = t.vaulted();
    t.s.lock();
    assert_eq!(t.s.void("versions-key").unwrap_err(), LOCKED);
}

#[test]
fn interrotto_a_meta() {
    // La cassaforte è scritta, ma la scelta ancora no: vale il portachiavi, e il file resta da parte.
    let t = start();
    t.s.save(&t.s.config().unwrap()).unwrap();
    vault::create(&t.s.vault(), NEW, FAST, &Entries::new()).unwrap();
    let s = t.again();
    assert_eq!((s.state().unwrap().place, s.get("a").unwrap().unwrap().as_str()), (Place::Keychain, "uno"));
    s.move_to(Place::Vault, PW, &known(), false).unwrap();
    assert_eq!(s.get("a").unwrap().unwrap().as_str(), "uno");
    assert!(std::fs::read_dir(t.dir.path()).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("vault-")));
    // Persa la scelta, la cassaforte che c'è non diventa un portachiavi vuoto.
    for broken in [None, Some("{rotto")] {
        let f = t.dir.path().join("secrets.json");
        broken.map_or_else(|| std::fs::remove_file(&f), |b| std::fs::write(&f, b)).unwrap();
        let s = t.again();
        assert_eq!(s.get("a").unwrap_err(), LOCKED);
        s.unlock(PW).unwrap();
        assert_eq!(s.get("a").unwrap().unwrap().as_str(), "uno");
    }
}

#[test]
fn senza_portachiavi() {
    let t = start();
    t.chain.deaf.lock().unwrap().push("*");
    t.chain.full.lock().unwrap().push("*");
    t.chain.stuck.lock().unwrap().push("*");
    assert!(t.s.move_to(Place::Vault, PW, &known(), false).is_err());
    assert_eq!(t.s.move_to(Place::Vault, PW, &known(), true).unwrap(), Moved { count: 0, left: 0, unread: 4 });
    t.s.set("a", "nuova").unwrap();
    assert_eq!(t.read("a").unwrap(), "nuova");
}

#[test]
fn da_bloccata_niente() {
    let t = start().vaulted();
    static SHUT: AtomicUsize = AtomicUsize::new(0);
    assert!(t.s.on_lock.set(Box::new(|| { SHUT.fetch_add(1, SeqCst); })).is_ok());
    t.s.lock();
    t.s.lock();
    assert_eq!(SHUT.load(SeqCst), 1);
    assert!(t.s.watch.lock().unwrap().open.is_none());
    let e = |r: Res<()>| assert_eq!(r.unwrap_err(), LOCKED);
    e(t.s.get("a").map(drop));
    e(t.s.set("a", "x"));
    e(t.s.delete("a"));
    e(t.s.take("a").map(drop));
    e(t.s.get_or("altra", || unreachable!()).map(drop));
    e(t.s.timing(0, false));
    e(t.s.move_to(Place::Keychain, "", &known(), false).map(drop));
    assert!(t.s.unlock("sbagliata sbagliata").is_err() && t.s.locked().unwrap());
    t.s.unlock(PW).unwrap();
    t.whole();
}

#[test]
fn si_blocca_da_sola() {
    let t = start().vaulted();
    let back = |secs| Instant::now().checked_sub(Duration::from_secs(secs)).unwrap();
    // Prima del tempo no; dopo sì, anche se nessuno ha ancora guardato l'orologio.
    t.s.watch.lock().unwrap().used = back(14 * 60);
    t.whole();
    t.s.watch.lock().unwrap().used = back(15 * 60);
    assert_eq!(t.s.get("a").unwrap_err(), LOCKED);
    // Chi torna dopo la scadenza non la riapre toccando un tasto.
    t.s.unlock(PW).unwrap();
    t.s.watch.lock().unwrap().used = back(16 * 60);
    t.s.touch().unwrap();
    assert!(t.s.locked().unwrap());
    // Risveglio: l'orologio ha fatto un salto, in avanti o indietro.
    for clock in [SystemTime::now() - SLEPT * 2, SystemTime::now() + SLEPT * 2] {
        t.s.unlock(PW).unwrap();
        t.s.watch.lock().unwrap().clock = clock;
        assert_eq!(t.s.get("a").unwrap_err(), LOCKED);
    }
    t.s.unlock(PW).unwrap();
    t.s.asleep();
    assert!(t.s.locked().unwrap());
    // Se la persona ha scelto di no, resta aperta.
    t.s.unlock(PW).unwrap();
    t.s.timing(0, false).unwrap();
    let mut w = t.s.watch.lock().unwrap();
    (w.used, w.clock) = (back(16 * 60), SystemTime::now() - SLEPT * 2);
    drop(w);
    t.s.asleep();
    t.s.tick();
    t.whole();
}

#[test]
fn password_principale_nuova_o_dimenticata() {
    let t = start().vaulted();
    let other = t.again();
    other.unlock(PW).unwrap();
    assert!(t.s.password("sbagliata sbagliata", NEW).is_err() && t.s.password(PW, "corta").is_err());
    t.whole();
    t.s.password(PW, NEW).unwrap();
    t.whole();
    // Un'altra copia dell'app aperta con quella di prima deve sbloccare di nuovo.
    assert_eq!(other.set("a", "x").unwrap_err(), vault::CHANGED);
    assert!(other.locked().unwrap() && other.unlock(PW).is_err());
    other.unlock(NEW).unwrap();
    assert_eq!(other.get("a").unwrap().unwrap().as_str(), "uno");
    let name = t.s.reset().unwrap();
    assert_eq!((t.s.state().unwrap().place, t.read("a")), (Place::Keychain, None));
    assert!(vault::unlock(&t.dir.path().join(name), NEW).is_ok());
}

#[test]
fn scritture_insieme() {
    let t = start().vaulted();
    std::thread::scope(|x| {
        for i in 0..8 {
            let s = &t.s;
            x.spawn(move || s.set(&format!("n{i}"), "v").unwrap());
        }
        for _ in 0..4 {
            x.spawn(|| assert_eq!(t.s.get_or("una-sola", || rand::random::<u64>().to_string()).unwrap().len() > 0, true));
        }
    });
    assert!((0..8).all(|i| t.read(&format!("n{i}")).is_some()));
    t.whole();
}

#[test]
fn password_da_un_gestore() {
    let t = start();
    let r = |item: &str, code: &str| Some(Reference { manager: "pass".into(), item: item.into(), code: code.into() });
    // La copia che c'era qui se ne va; una scritta a mano riprende il posto, ma il codice resta al gestore.
    assert!(t.s.set_reference("a", r("web", "web-codice")).unwrap());
    assert_eq!((t.read("a"), t.s.reference("a").unwrap()), (None, r("web", "web-codice")));
    t.s.set("a", "a mano").unwrap();
    assert_eq!(t.s.reference("a").unwrap(), r("", "web-codice"));
    // Tolta e rimessa, torna com'era.
    let k = t.s.take("a").unwrap();
    assert_eq!((t.read("a"), t.s.reference("a").unwrap()), (None, None));
    t.s.put_back("a", &k).unwrap();
    assert_eq!((t.read("a").unwrap().as_str(), t.s.reference("a").unwrap()), ("a mano", r("", "web-codice")));
    t.s.delete("a").unwrap();
    assert!(t.s.reference("a").unwrap().is_none());
    assert!(t.s.set_reference("a", r("-c", "")).is_err() && t.s.set_reference("", r("x", "")).is_err());
    // Chi non ha un portachiavi può usarlo lo stesso.
    t.chain.stuck.lock().unwrap().push("*");
    assert!(!t.s.set_reference("a", r("web", "")).unwrap());
    assert_eq!(t.s.reference("a").unwrap(), r("web", ""));
    // Un elenco rovinato non sembra vuoto.
    std::fs::write(t.dir.path().join("references.json"), "{").unwrap();
    assert!(t.s.reference("a").is_err());
}

#[test]
fn tutte_le_voci_da_spostare() {
    let d = tempfile::tempdir().unwrap();
    let j = |t: &str| serde_json::from_str::<Value>(t).unwrap();
    // Un proxy di prima, rimasto solo in una copia.
    backup::save(d.path(), "sessions", &j(r#"[{"id":"s1","proxy":{"kind":"http","host":"vecchio","port":1,"user":"u"}}]"#)).unwrap();
    backup::save(d.path(), "sessions", &j(r#"[{"id":"s1"},{"id":"s2","protocol":"s3"}]"#)).unwrap();
    backup::save(d.path(), "identities", &j(r#"[{"id":"i1","name":"Anna","user":"anna"}]"#)).unwrap();
    backup::save(d.path(), "settings", &j(r#"{"folders":{"Clienti":{"proxy":{"kind":"socks5","host":"p","port":2,"user":""}}}}"#)).unwrap();
    let want = ["devices:hash", "devices:passphrase", "identity:i1", "proxy:@p:2", "proxy:u@vecchio:1", "s1", "s2", "versions-key"].map(String::from);
    assert_eq!(ids(d.path()).unwrap(), want.into());
    std::fs::write(d.path().join("sessions.json"), "{").unwrap();
    assert!(ids(d.path()).is_err());
}
