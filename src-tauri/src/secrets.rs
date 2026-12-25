//! Dove stanno i segreti: l'unica porta da cui passano tutti. Vedi docs/segreti.md.
//!
//! Password, passphrase e la chiave di versioni, cronologia e ritratti stanno nel portachiavi del
//! sistema oppure nella cassaforte (`vault.rs`). Una connessione può invece prendere la sua da un
//! gestore di password (`managers.rs`): qui resta solo dove trovarla.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use zeroize::Zeroizing;

use crate::managers::Reference;
use crate::ssh::{err, Res};
use crate::vault::{self, Cost, Entries, Open};
use crate::{backup, devices, disk, identity, past, store};

/// Si cancella dalla memoria quando non serve più.
pub type Secret = Zeroizing<String>;

pub const LOCKED: &str = "La cassaforte è bloccata";
/// Un secondo durato così tanto: il computer dormiva. macOS rallenta le app in secondo piano, ma avvisa prima.
const SLEPT: Duration = Duration::from_secs(if cfg!(target_os = "macos") { 90 } else { 15 });

/// Il portachiavi del sistema; nelle prove uno finto.
pub trait Chain: Send + Sync {
    fn get(&self, id: &str) -> Res<Option<Zeroizing<String>>>;
    fn set(&self, id: &str, value: &str) -> Res<()>;
    fn delete(&self, id: &str) -> Res<()>;
}

struct System;

impl System {
    fn entry(id: &str) -> Res<keyring::Entry> {
        keyring::Entry::new("Shellhen", id).map_err(|e| format!("Portachiavi: {e}"))
    }
}

impl Chain for System {
    fn get(&self, id: &str) -> Res<Option<Zeroizing<String>>> {
        match Self::entry(id)?.get_password() {
            Ok(s) => Ok(Some(Zeroizing::new(s))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(format!("Portachiavi: {e}")),
        }
    }
    fn set(&self, id: &str, value: &str) -> Res<()> {
        Self::entry(id)?.set_password(value).map_err(|e| format!("Portachiavi: {e}"))
    }
    fn delete(&self, id: &str) -> Res<()> {
        match Self::entry(id)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(format!("Portachiavi: {e}")),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Place {
    Keychain,
    Vault,
}

/// In un file suo, che non si esporta e non si importa: un file di altri non deve allungare il blocco.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Config {
    version: u32,
    place: Place,
    /// Minuti senza usare l'app prima del blocco; 0 = mai.
    #[serde(default = "quarter")]
    minutes: u32,
    #[serde(default = "yes")]
    sleep: bool,
    /// Copie nel portachiavi che non valgono più e che non ha ancora lasciato togliere: per chi legge non ci sono.
    #[serde(default)]
    left: BTreeSet<String>,
    /// Voci che il portachiavi non ha fatto leggere: valgono ancora, finché la cassaforte non ne sa di più.
    #[serde(default)]
    unread: BTreeSet<String>,
}

fn quarter() -> u32 {
    15
}
fn yes() -> bool {
    true
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct State {
    pub place: Place,
    pub locked: bool,
    pub minutes: u32,
    pub sleep: bool,
}

#[derive(Debug, Default, PartialEq, Serialize)]
pub struct Moved {
    pub count: usize,
    /// Copie rimaste nel posto di prima, da togliere più tardi.
    pub left: usize,
    /// Voci che il portachiavi non ha fatto leggere, lasciate dov'erano con il consenso della persona.
    pub unread: usize,
}

/// Ciò che serve per rimettere un segreto tolto da poco.
#[derive(Default)]
pub struct Kept {
    pub secret: Option<Zeroizing<String>>,
    pub from: Option<Reference>,
}

struct Watch {
    open: Option<Open>,
    /// L'ultima volta che la persona ha usato l'app.
    used: Instant,
    clock: SystemTime,
}

pub struct Secrets {
    dir: PathBuf,
    chain: Box<dyn Chain>,
    cost: Cost,
    /// Uno spostamento aspetta che finiscano gli altri, e gli altri aspettano lui.
    turn: RwLock<()>,
    watch: Mutex<Watch>,
    refs: Mutex<()>,
    /// Che cosa fare appena si blocca. Non deve aspettare nessuno: chi chiama può avere altri dati in mano.
    pub on_lock: OnceLock<Box<dyn Fn() + Send + Sync>>,
}

static ALL: LazyLock<Res<Secrets>> = LazyLock::new(|| Ok(Secrets::new(store::dir()?, Box::new(System), vault::COST)));

/// Quelli di questo computer.
pub fn all() -> Res<&'static Secrets> {
    ALL.as_ref().map_err(String::clone)
}

impl Secrets {
    pub fn new(dir: PathBuf, chain: Box<dyn Chain>, cost: Cost) -> Self {
        let watch = Mutex::new(Watch { open: None, used: Instant::now(), clock: SystemTime::now() });
        Secrets { dir, chain, cost, turn: RwLock::new(()), watch, refs: Mutex::new(()), on_lock: OnceLock::new() }
    }

    fn vault(&self) -> PathBuf {
        self.dir.join("vault.json")
    }

    fn config(&self) -> Res<Config> {
        let found = match std::fs::read(self.dir.join("secrets.json")) {
            Ok(b) => serde_json::from_slice::<Config>(&b).ok(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => return Err(err(e)),
        };
        if found.as_ref().is_some_and(|c| c.version > 1) {
            return Err("Le impostazioni delle password sono di una versione più recente di Shellhen: aggiorna l'app".into());
        }
        // Perso o rovinato: se c'è una cassaforte vale quella. Passare al portachiavi la farebbe sembrare vuota.
        let place = if self.vault().exists() { Place::Vault } else { Place::Keychain };
        Ok(found.unwrap_or(Config { version: 1, place, minutes: quarter(), sleep: true, left: Default::default(), unread: Default::default() }))
    }

    fn save(&self, c: &Config) -> Res<()> {
        disk::write(&self.dir.join("secrets.json"), &serde_json::to_vec_pretty(c).map_err(err)?)
    }

    // ---- blocco ----

    /// Prima di ogni uso: il tempo può essere scaduto senza che nessuno se ne sia ancora accorto.
    fn watch(&self, c: &Config) -> MutexGuard<'_, Watch> {
        let mut w = self.watch.lock().unwrap();
        let now = SystemTime::now();
        let gap = now.duration_since(w.clock).unwrap_or_else(|e| e.duration());
        let idle = c.minutes > 0 && w.used.elapsed() >= Duration::from_secs(c.minutes as u64 * 60);
        if idle || (c.sleep && gap > SLEPT) {
            self.shut(&mut w);
        }
        w
    }

    fn shut(&self, w: &mut Watch) {
        if w.open.take().is_some() {
            if let Some(f) = self.on_lock.get() {
                f();
            }
        }
    }

    /// Una volta al secondo, per tutta la vita dell'app.
    pub fn tick(&self) {
        // Se non si sa quanto aspettare, si blocca.
        let Ok(c) = self.config() else { return self.lock() };
        self.watch(&c).clock = SystemTime::now();
    }

    pub fn lock(&self) {
        self.shut(&mut self.watch.lock().unwrap());
    }

    /// Il computer sta per sospendersi.
    pub fn asleep(&self) {
        if self.config().map_or(true, |c| c.sleep) {
            self.lock();
        }
    }

    /// La persona sta usando l'app. Un tempo già scaduto resta scaduto.
    pub fn touch(&self) -> Res<()> {
        let c = self.config()?;
        self.watch(&c).used = Instant::now();
        Ok(())
    }

    pub fn state(&self) -> Res<State> {
        let c = self.config()?;
        let locked = c.place == Place::Vault && self.watch(&c).open.is_none();
        Ok(State { place: c.place, locked, minutes: c.minutes, sleep: c.sleep })
    }

    pub fn locked(&self) -> Res<bool> {
        Ok(self.state()?.locked)
    }

    pub fn unlock(&self, password: &str) -> Res<()> {
        let _turn = self.turn.read().unwrap();
        if self.config()?.place != Place::Vault {
            return Ok(());
        }
        let open = vault::unlock(&self.vault(), password)?;
        let mut w = self.watch.lock().unwrap();
        (w.open, w.used, w.clock) = (Some(open), Instant::now(), SystemTime::now());
        Ok(())
    }

    /// Con la cassaforte bloccata chi trova l'app aperta non può allungare il tempo.
    pub fn timing(&self, minutes: u32, sleep: bool) -> Res<()> {
        let _turn = self.turn.write().unwrap();
        let c = self.config()?;
        if c.place == Place::Vault && self.watch(&c).open.is_none() {
            return Err(LOCKED.into());
        }
        self.save(&Config { minutes, sleep, ..c })
    }

    // ---- segreti ----

    fn opened<T>(&self, c: &Config, act: impl FnOnce(&Open) -> Res<T>) -> Res<T> {
        let mut w = self.watch(c);
        let r = act(w.open.as_ref().ok_or(LOCKED)?);
        if r.as_ref().is_err_and(|e| e == vault::CHANGED) {
            self.shut(&mut w);
        }
        r
    }

    /// Cambia la cassaforte partendo da ciò che c'è sul disco, senza calpestare un'altra copia dell'app.
    fn change<T>(&self, c: &Config, act: impl FnOnce(&mut Entries) -> (T, bool)) -> Res<T> {
        self.opened(c, |open| {
            let _guard = self.alone()?;
            let mut all = vault::read(&self.vault(), open)?;
            let (out, changed) = act(&mut all);
            if changed {
                vault::write(&self.vault(), open, &all)?;
            }
            Ok(out)
        })
    }

    /// Non è il blocco del catalogo: chi legge la chiave delle versioni ha già in mano quello.
    fn alone(&self) -> Res<std::fs::File> {
        std::fs::create_dir_all(&self.dir).map_err(err)?;
        let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(self.dir.join(".vault.lock")).map_err(err)?;
        // Alcuni dischi di rete non lo permettono: come per il catalogo, si va avanti.
        let _ = f.lock();
        Ok(f)
    }

    fn at(&self, c: &Config, id: &str) -> Res<Option<Zeroizing<String>>> {
        match c.place {
            Place::Keychain if c.left.contains(id) => Ok(None),
            Place::Keychain => self.chain.get(id),
            Place::Vault => self.opened(c, |open| Ok(vault::read(&self.vault(), open)?.remove(id))),
        }
    }

    pub fn get(&self, id: &str) -> Res<Option<Zeroizing<String>>> {
        if id.is_empty() {
            return Ok(None);
        }
        let _turn = self.turn.read().unwrap();
        self.at(&self.config()?, id)
    }

    fn put(&self, c: &Config, id: &str, value: &str) -> Res<()> {
        match c.place {
            Place::Keychain => self.chain.set(id, value)?,
            Place::Vault => self.change(c, |all| (drop(all.insert(id.into(), Zeroizing::new(value.into()))), true))?,
        }
        self.settle(id)
    }

    /// `id` è cambiato nel posto in uso: nel portachiavi la voce ora è quella buona; con la cassaforte
    /// la copia mai letta che è rimasta di là non vale più.
    fn settle(&self, id: &str) -> Res<()> {
        let there = |c: &Config| if c.place == Place::Vault { c.unread.contains(id) } else { c.left.contains(id) };
        if !there(&self.config()?) {
            return Ok(());
        }
        let _guard = self.alone()?;
        // Riletto: un altro può averlo cambiato intanto.
        let mut c = self.config()?;
        if c.place == Place::Keychain {
            c.left.remove(id);
        } else if c.unread.remove(id) {
            c.left.insert(id.into());
        }
        self.save(&c)
    }

    /// Una password scritta a mano prende il posto di quella del gestore.
    pub fn set(&self, id: &str, value: &str) -> Res<()> {
        let _turn = self.turn.read().unwrap();
        self.put(&self.config()?, id, value)?;
        match self.reference(id)? {
            Some(r) if !r.item.is_empty() => self.refer(id, Some(Reference { item: String::new(), ..r })),
            _ => Ok(()),
        }
    }

    /// Il segreto salvato, o uno nuovo se non c'è. Se non si può leggere è un errore: scriverne un
    /// altro renderebbe inutile il primo.
    pub fn get_or(&self, id: &str, make: impl FnOnce() -> String) -> Res<Zeroizing<String>> {
        let _turn = self.turn.read().unwrap();
        let c = self.config()?;
        if let Some(s) = self.at(&c, id)? {
            return Ok(s);
        }
        let s = Zeroizing::new(make());
        self.put(&c, id, &s).map(|_| s)
    }

    fn drop_stored(&self, id: &str) -> Res<()> {
        let c = self.config()?;
        match c.place {
            // Già fuori uso: ci riprova `sweep`.
            Place::Keychain if c.left.contains(id) => Ok(()),
            Place::Keychain => self.chain.delete(id),
            Place::Vault => {
                self.change(&c, |all| { let had = all.remove(id).is_some(); ((), had) })?;
                self.settle(id)
            }
        }
    }

    /// Come [`Self::delete`], anche se il portachiavi non risponde: da ora la voce non si legge più, e
    /// si toglie appena si può. Risponde se c'era qualcosa. Da bloccata è un errore.
    pub fn void(&self, id: &str) -> Res<bool> {
        let _turn = self.turn.read().unwrap();
        let c = self.config()?;
        let had = self.at(&c, id).or_else(|e| if c.place == Place::Keychain { Ok(None) } else { Err(e) })?.is_some() || self.reference(id)?.is_some();
        self.refer(id, None)?;
        if let Err(e) = self.drop_stored(id) {
            if c.place != Place::Keychain {
                return Err(e);
            }
            let _guard = self.alone()?;
            let mut c = self.config()?;
            c.left.insert(id.into());
            self.save(&c)?;
        }
        Ok(had)
    }

    /// Toglie il segreto e dice com'era. Se non si può leggere è un errore: potrebbe esserci.
    pub fn take(&self, id: &str) -> Res<Kept> {
        let _turn = self.turn.read().unwrap();
        let kept = Kept { secret: self.at(&self.config()?, id)?, from: self.reference(id)? };
        self.refer(id, None)?;
        self.drop_stored(id)?;
        Ok(kept)
    }

    pub fn put_back(&self, id: &str, k: &Kept) -> Res<()> {
        if let Some(s) = &k.secret {
            self.set(id, s)?;
        }
        if k.from.is_some() { self.refer(id, k.from.clone()) } else { Ok(()) }
    }

    pub fn delete(&self, id: &str) -> Res<()> {
        let _turn = self.turn.read().unwrap();
        self.refer(id, None)?;
        self.drop_stored(id)
    }

    // ---- gestori di password ----

    fn references(&self) -> Res<BTreeMap<String, Reference>> {
        match std::fs::read(self.dir.join("references.json")) {
            Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("references.json è danneggiato: {e}")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
            Err(e) => Err(err(e)),
        }
    }

    pub fn reference(&self, id: &str) -> Res<Option<Reference>> {
        Ok(self.references()?.remove(id))
    }

    fn refer(&self, id: &str, r: Option<Reference>) -> Res<()> {
        let _guard = self.refs.lock().unwrap();
        let mut all = self.references()?;
        let r = r.filter(|r| !r.item.is_empty() || !r.code.is_empty());
        if all.get(id) == r.as_ref() {
            return Ok(());
        }
        match r {
            Some(r) => all.insert(id.into(), r),
            None => all.remove(id),
        };
        disk::write(&self.dir.join("references.json"), &serde_json::to_vec_pretty(&all).map_err(err)?)
    }

    /// Da ora la password arriva dal gestore: quella conservata qui non serve più. Risponde `false` se
    /// non si è potuta togliere: chi non ha un portachiavi deve poter usare lo stesso il suo gestore.
    pub fn set_reference(&self, id: &str, r: Option<Reference>) -> Res<bool> {
        if id.is_empty() {
            return Err("La connessione salvata non esiste più".into());
        }
        r.iter().try_for_each(Reference::check)?;
        let _turn = self.turn.read().unwrap();
        let mine = r.as_ref().is_some_and(|r| !r.item.is_empty());
        self.refer(id, r)?;
        Ok(!mine || self.drop_stored(id).is_ok())
    }

    // ---- spostamento ----

    /// Prima si scrive nel posto nuovo e si rilegge, poi si cambia posto, e solo alla fine si toglie
    /// dal vecchio: in qualunque momento si interrompa, un posto ha tutto. `ids`: le voci che possono
    /// esserci, perché il portachiavi non sa elencarle. `skip`: lascia dove sono quelle che non si leggono.
    pub fn move_to(&self, to: Place, password: &str, ids: &BTreeSet<String>, skip: bool) -> Res<Moved> {
        let _turn = self.turn.write().unwrap();
        let c = self.config()?;
        if c.place == to {
            return Err("Le password sono già lì".into());
        }
        let _guard = self.alone()?;
        match to {
            Place::Vault => {
                let (mut all, mut unread) = (Entries::new(), BTreeSet::new());
                for id in ids.iter().filter(|id| !c.left.contains(*id)) {
                    match self.chain.get(id) {
                        Ok(s) => drop(s.map(|s| all.insert(id.clone(), s))),
                        Err(_) if skip => drop(unread.insert(id.clone())),
                        Err(e) => return Err(e),
                    }
                }
                // Scritto prima: se ci si ferma a metà, il file che resta non passa per quello buono.
                self.save(&c)?;
                self.aside()?;
                let open = vault::create(&self.vault(), password, self.cost, &all)?;
                let (count, left) = (unread.len(), all.keys().chain(&c.left).cloned().collect());
                self.save(&Config { place: to, left, unread, ..c })?;
                let mut w = self.watch.lock().unwrap();
                (w.open, w.used, w.clock) = (Some(open), Instant::now(), SystemTime::now());
                drop(w);
                Ok(Moved { count: all.len(), left: self.sweep_now()?, unread: count })
            }
            Place::Keychain => {
                let all = self.opened(&c, |open| vault::read(&self.vault(), open))?;
                // Finché vale la cassaforte le copie di là non valgono, anche se ci si ferma a metà: si scrive
                // prima, così ciò che poi si elimina non torna con loro.
                self.save(&Config { left: c.left.iter().chain(all.keys()).cloned().collect(), ..c.clone() })?;
                let copy = all.iter().try_for_each(|(id, s)| {
                    self.chain.set(id, s)?;
                    if self.chain.get(id)?.as_ref() == Some(s) { Ok(()) } else { Err("Portachiavi: la password riletta è diversa da quella scritta".to_string()) }
                });
                if let Err(e) = copy {
                    // Quelle che non si tolgono ora restano nell'elenco: ci riprova `sweep`.
                    let _ = self.sweep_now();
                    return Err(e);
                }
                // Una copia che la cassaforte non ha è di una voce eliminata: non deve tornare.
                let left = c.left.iter().filter(|id| !all.contains_key(*id)).cloned().collect();
                self.save(&Config { place: to, left, unread: Default::default(), ..c })?;
                self.lock();
                let left = std::fs::remove_file(self.vault()).is_err() as usize;
                self.sweep_now()?;
                Ok(Moved { count: all.len(), left, unread: 0 })
            }
        }
    }

    /// Toglie dal portachiavi le copie che non valgono più. Restituisce quante ne restano.
    fn sweep_now(&self) -> Res<usize> {
        let mut c = self.config()?;
        // Se la cassaforte non c'è più, quelle copie sono le uniche rimaste.
        if c.left.is_empty() || (c.place == Place::Vault && !self.vault().exists()) {
            return Ok(0);
        }
        let before = c.left.len();
        c.left.retain(|id| self.chain.delete(id).is_err());
        if c.left.len() != before {
            self.save(&c)?;
        }
        Ok(c.left.len())
    }

    pub fn sweep(&self) -> Res<usize> {
        let _turn = self.turn.write().unwrap();
        self.sweep_now()
    }

    pub fn password(&self, old: &str, new: &str) -> Res<()> {
        let _turn = self.turn.write().unwrap();
        if self.config()?.place != Place::Vault {
            return Err("La cassaforte non è in uso".into());
        }
        let _guard = self.alone()?;
        let all = vault::read(&self.vault(), &vault::unlock(&self.vault(), old)?)?;
        let open = vault::create(&self.vault(), new, self.cost, &all)?;
        let mut w = self.watch.lock().unwrap();
        (w.open, w.used, w.clock) = (Some(open), Instant::now(), SystemTime::now());
        Ok(())
    }

    /// Mette da parte il file che c'è, senza eliminarlo. Restituisce il nome nuovo.
    fn aside(&self) -> Res<String> {
        if !self.vault().exists() {
            return Ok(String::new());
        }
        let name = format!("vault-{}.json", SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis()));
        std::fs::rename(self.vault(), self.dir.join(&name)).map_err(err)?;
        Ok(name)
    }

    /// Password principale dimenticata: si riparte dal portachiavi, senza i segreti di prima.
    pub fn reset(&self) -> Res<String> {
        let _turn = self.turn.write().unwrap();
        let c = self.config()?;
        if c.place != Place::Vault {
            return Err("La cassaforte non è in uso".into());
        }
        // Prima il posto: con il file già spostato e la scelta non scritta nulla si potrebbe leggere.
        // Le copie rimaste indietro sono segreti di prima, e valgono come tolte.
        self.save(&Config { place: Place::Keychain, unread: Default::default(), ..c })?;
        self.lock();
        let name = self.aside()?;
        self.sweep_now()?;
        Ok(name)
    }
}

/// Le voci che possono avere un segreto: connessioni, identità, proxy, la chiave delle versioni e
/// ciò che serve al file comune.
/// Si guardano anche le copie di sicurezza: un proxy di prima può avere ancora la sua password.
pub fn ids(dir: &Path) -> Res<BTreeSet<String>> {
    let mut out = BTreeSet::from([past::ENTRY, devices::PASSPHRASE, devices::HASH].map(String::from));
    fn proxies(v: &Value, out: &mut BTreeSet<String>) {
        if let Ok(p) = crate::proxy::Proxy::deserialize(&v["proxy"]) {
            if !p.host.is_empty() {
                out.insert(p.secret_id());
            }
        }
    }
    for name in ["sessions", "identities", "settings"] {
        // Uno che non si legge ferma tutto: le sue password resterebbero indietro in silenzio.
        let now = backup::load(dir, name)?;
        let old = backup::dates(dir, name).into_iter().filter_map(|at| backup::read_version(dir, name, at).ok());
        for v in now.into_iter().chain(old) {
            for x in v.as_array().into_iter().flatten() {
                if let Some(id) = x["id"].as_str().filter(|i| !i.is_empty()) {
                    out.insert(if name == "identities" { identity::secret_id(id) } else { id.into() });
                }
                proxies(x, &mut out);
            }
            v["folders"].as_object().into_iter().flatten().for_each(|(_, f)| proxies(f, &mut out));
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
