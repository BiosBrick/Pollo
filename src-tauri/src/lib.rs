//! Comandi esposti all'interfaccia.

#[cfg_attr(not(unix), allow(dead_code, unused_imports))]
pub mod agent;
mod agents;
pub mod admin;
pub mod ai;
pub mod ansible;
pub mod config;
pub mod devices;
pub mod diary;
pub mod disk;
pub mod backup;
pub mod cert;
pub mod checkup;
pub mod cli;
mod dav;
pub mod files;
pub mod fleet;
pub mod flow;
mod ftp;
pub mod gate;
pub mod guests;
pub mod history;
pub mod identity;
pub mod import;
pub mod jobs;
pub mod keep;
#[cfg(test)]
mod fuzz;
pub mod keys;
pub mod known;
mod leash;
pub mod line;
pub mod logs;
pub mod managers;
mod many;
pub mod mcp;
pub mod modem;
pub mod net;
pub mod past;
mod place;
pub mod pool;
pub mod proxy;
pub mod put;
pub mod queue;
pub mod rdp;
pub mod record;
pub mod replay;
mod s3;
pub mod safe;
pub mod secrets;
pub mod serial;
pub mod server;
mod shell;
mod sleep;
pub mod ssh;
pub mod store;
pub mod sync;
pub mod team;
pub mod term;
pub mod tunnel;
mod unlock;
mod update;
pub mod vault;
mod web;
mod wire;
pub mod x11;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Mutex};

use serde::Serialize;
use tauri::ipc::{Channel, InvokeBody, InvokeResponseBody, Request};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::{oneshot, Notify, Semaphore};
use zeroize::Zeroizing;

use files::Progress;
use identity::{Identity, Shared};
use ssh::{err, Answer, Ask, Conn, Env, Hop, Res};
use store::Session;
use term::{Term, TermCmd, TermOut};
use tunnel::{Keeper, Tunnel, TunnelSpec};

// Le build finite non contengono il driver delle prove: vedi scripts/senza-driver.mjs.
#[cfg(all(feature = "webdriver", not(debug_assertions)))]
compile_error!("webdriver serve solo alle prove dell'interfaccia: non va nelle versioni da distribuire");

type Map<T> = Mutex<HashMap<String, T>>;

struct OpenConn {
    conn: Arc<Conn>,
    /// Sessione salvata; vuota per le connessioni rapide.
    session_id: String,
    /// Strada fino al server, come in [`past::address`].
    route: String,
    tunnels: HashMap<String, Tunnel>,
}

struct OpenTerm {
    term: Term,
    rec: record::Slot,
}

#[derive(Default)]
struct App {
    conns: Map<OpenConn>,
    connecting: Map<Arc<Notify>>,
    terms: Map<OpenTerm>,
    logs: Map<Arc<Mutex<record::Log>>>,
    /// Desktop remoti aperti in una scheda.
    desks: Map<rdp::Desk>,
    /// Ricerche nei file, che si possono fermare.
    searches: Map<Arc<Notify>>,
    /// Lavori di Flotta, log, controllo dei server e guide ripetute.
    jobs: jobs::Jobs,
    /// Connessioni di Flotta e log.
    pool: Arc<pool::Pool>,
    /// Agenti AI.
    guests: Arc<guests::Hub>,
    /// Le shell in cui si ripete una guida: scheda e server.
    replays: Map<Arc<tokio::sync::Mutex<replay::Slot>>>,
    prompts: Map<oneshot::Sender<Option<Answer>>>,
    transfers: Map<Arc<AtomicBool>>,
    queues: Map<Arc<Queue>>,
    speed: Arc<queue::Speed>,
    /// Modifiche esterne in conflitto che l'utente ha scelto di forzare.
    forced: Map<Arc<AtomicBool>>,
    store: Mutex<()>,
    typed: Arc<ssh::Typed>,
    net: Arc<line::Net>,
    /// Connessioni appena eliminate, con la password: per un minuto si può annullare.
    deleted: Mutex<Vec<(Session, secrets::Kept)>>,
    /// Password di connessioni a cui un'importazione ha cambiato server o strada, per id e luogo di prima: tornano annullandola.
    moved: Map<secrets::Kept>,
    gate: unlock::Gate,
    keeper: Arc<Keeper>,
    /// Richieste da riga di comando o collegamenti che la pagina deve ancora leggere.
    requests: Mutex<Vec<cli::Request>>,
    ai: ai::Ai,
    history: history::Book,
    /// Le connessioni collegate seguono ~/.ssh/config.
    follow: AtomicBool,
}

/// Un trasferimento, che dura più della connessione.
struct Queue {
    ctl: queue::Control,
    work: tokio::sync::Mutex<queue::Transfer>,
}

impl App {
    fn enqueue(&self, id: &str, t: queue::Transfer) {
        let ctl = queue::Control::new(self.speed.clone());
        self.queues.lock().unwrap().insert(id.into(), Arc::new(Queue { ctl, work: tokio::sync::Mutex::new(t) }));
    }

    async fn transfer(&self, conn_id: &str, from: Option<&str>, id: &str, answer: queue::Answer, on_progress: Channel<Progress>) -> Res<files::Report> {
        let queue = self.queues.lock().unwrap().get(id).cloned().ok_or("Trasferimento annullato")?;
        // Caduta prima ancora di cominciare: si aspetta la prossima.
        let Ok(conn) = self.conn(conn_id) else { return Ok(files::Report { lost: true, ..Default::default() }) };
        let Ok(source) = from.map_or_else(|| Ok(conn.clone()), |f| self.conn(f)) else { return Ok(files::Report { lost: true, lost_from: true, ..Default::default() }) };
        let cancel = Arc::new(AtomicBool::new(false));
        self.transfers.lock().unwrap().insert(id.into(), cancel.clone());
        let tell = move |p: Progress| {
            let _ = on_progress.send(p);
        };
        let result = queue.work.lock().await.run_from(&conn, &source, &cancel, &queue.ctl, &tell, &answer).await;
        self.transfers.lock().unwrap().remove(id);
        result
    }

    fn conn(&self, id: &str) -> Res<Arc<Conn>> {
        let conns = self.conns.lock().unwrap();
        conns.get(id).map(|c| c.conn.clone()).ok_or_else(|| "Connessione chiusa".into())
    }

    /// Da tenere mentre si leggono e riscrivono i dati: ferma gli altri comandi
    /// e le altre copie dell'app.
    fn lock(&self) -> Res<(std::sync::MutexGuard<'_, ()>, Option<std::fs::File>)> {
        let guard = self.store.lock().unwrap();
        Ok((guard, backup::lock(&store::dir()?)?))
    }
    /// Sessione salvata di una connessione aperta, e la sua strada.
    fn session_of(&self, conn_id: &str) -> (String, String) {
        self.conns.lock().unwrap().get(conn_id).map(|c| (c.session_id.clone(), c.route.clone())).unwrap_or_default()
    }
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

// ---- sessioni ----

#[tauri::command]
fn sessions_list() -> Res<Vec<Session>> {
    store::load(&store::file()?)
}

fn save_sessions(app: &App, all: &[Session]) -> Res<()> {
    backup::save(&store::dir()?, "sessions", &serde_json::to_value(all).map_err(err)?)?;
    settle(app);
    Ok(())
}

/// Dopo un cambiamento del catalogo un tunnel senza terminale può portare al
/// server sbagliato, o appartenere a una connessione eliminata: va fermato.
fn settle(app: &App) {
    let (keeper, pool) = (app.keeper.clone(), app.pool.clone());
    tauri::async_runtime::spawn(async move {
        let route = |id: &str| {
            let found = store::load(&store::file()?)?.into_iter().find(|s| s.id == id);
            // Una strada che non si può più percorrere è diversa da quella di prima.
            Ok(found.map(|s| road(s).map(|h| past::address(&h)).unwrap_or_default()))
        };
        keeper.settle(route).await;
        pool.settle(|id| route(id).ok().map(Option::unwrap_or_default)).await;
    });
}

/// Riporta su `disk` solo i campi cambiati rispetto a `base`, cioè a ciò che
/// l'interfaccia aveva davanti.
pub(crate) fn merge_session(base: Option<&Session>, new: Session, disk: &Session) -> Res<Session> {
    let Some(base) = base else { return Ok(new) };
    let v = |s: &Session| serde_json::to_value(s).map_err(err);
    serde_json::from_value(backup::merge(&v(base)?, &v(&new)?, &v(disk)?)).map_err(err)
}

fn keep_secret(id: &str, secret: Option<Zeroizing<String>>) -> Res<()> {
    match secret.as_ref().map(|s| s.as_str()) {
        None => Ok(()),
        Some("") => secrets::all()?.delete(id),
        Some(s) => secrets::all()?.set(id, s),
    }
}

/// `secret`: assente = invariato, vuoto = elimina, altrimenti salva.
#[tauri::command(async)]
fn session_save(handle: AppHandle, app: State<App>, mut session: Session, base: Option<Session>, secret: Option<String>) -> Res<Session> {
    let secret = secret.map(Zeroizing::new);
    // Prima di salvare: una password scritta non deve andare persa perché la cassaforte è bloccata.
    if secret.is_some() {
        unlock::ready(&handle)?;
    }
    let guard = app.lock()?;
    let mut all = store::load(&store::file()?)?;
    if session.id.is_empty() {
        session.id = new_id();
    }
    match all.iter_mut().find(|s| s.id == session.id) {
        Some(s) => {
            session = merge_session(base.as_ref(), session, s)?;
            *s = session.clone();
        }
        None => {
            // Una copia non è nel file: non ha nulla da seguire.
            (session.linked, session.team) = (false, String::new());
            all.push(session.clone());
        }
    }
    save_sessions(&app, &all)?;
    // Il portachiavi può chiedere conferma: intanto gli altri possono salvare.
    drop(guard);
    if secret.is_some() {
        app.typed.clear();
    }
    keep_secret(&session.id, secret)?;
    Ok(session)
}

#[tauri::command(async)]
fn sessions_delete(handle: AppHandle, app: State<App>, ids: Vec<String>) -> Res<()> {
    unlock::ready(&handle)?;
    let guard = app.lock()?;
    let dir = store::dir()?;
    store::removing(&dir, &ids)?;
    let (gone, left): (Vec<_>, Vec<_>) = store::load(&store::file()?)?.into_iter().partition(|s| ids.contains(&s.id));
    save_sessions(&app, &left)?;
    // Prima di lasciare il catalogo: finché si può annullare, `sweep` non deve toccarle.
    app.deleted.lock().unwrap().extend(gone.iter().map(|s| (s.clone(), secrets::Kept::default())));
    drop(guard);
    let (safe, mut errors) = (secrets::all()?, std::collections::BTreeSet::new());
    let old: Vec<String> = gone.into_iter().map(|s| s.id).collect();
    for id in &old {
        let from = safe.reference(id).ok().flatten();
        // Un segreto che non si legge va tolto lo stesso: senza la connessione non lo troverebbe più nessuno.
        let kept = safe.take(id).unwrap_or_else(|e| {
            errors.insert(e);
            let _ = safe.delete(id);
            secrets::Kept { secret: None, from }
        });
        if let Some(d) = app.deleted.lock().unwrap().iter_mut().find(|(s, _)| s.id == *id) {
            d.1 = kept;
        }
    }
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        handle.state::<App>().deleted.lock().unwrap().retain(|(s, _)| !old.contains(&s.id));
        // Passato il tempo per ripensarci se ne vanno anche le versioni dei file, che possono contenere segreti.
        let _ = tokio::task::spawn_blocking(move || store::sweep(&dir, |id| old.iter().any(|o| o == id), |id| forget(&handle, id))).await;
    });
    if errors.is_empty() { Ok(()) } else { Err(errors.into_iter().collect::<Vec<_>>().join("; ")) }
}

/// Rimette nel catalogo connessioni appena eliminate, password comprese.
#[tauri::command(async)]
fn sessions_undo(handle: AppHandle, app: State<App>, ids: Vec<String>) -> Res<()> {
    if app.deleted.lock().unwrap().iter().any(|(s, k)| ids.contains(&s.id) && k.secret.is_some()) {
        unlock::ready(&handle)?;
    }
    let guard = app.lock()?;
    let mut deleted = app.deleted.lock().unwrap();
    let mut all = store::load(&store::file()?)?;
    for (s, _) in deleted.iter().filter(|(s, _)| ids.contains(&s.id)) {
        if !all.iter().any(|x| x.id == s.id) {
            all.push(s.clone());
        }
    }
    save_sessions(&app, &all)?;
    drop(guard);
    let (back, left): (Vec<_>, Vec<_>) = std::mem::take(&mut *deleted).into_iter().partition(|(s, _)| ids.contains(&s.id));
    *deleted = left;
    drop(deleted);
    let safe = secrets::all()?;
    back.iter().try_for_each(|(s, k)| safe.put_back(&s.id, k))
}

/// Aggiorna più sessioni in una volta sola (tag, cartelle, preferiti…).
#[tauri::command(async)]
fn sessions_update(app: State<App>, sessions: Vec<Session>, base: Vec<Session>) -> Res<()> {
    let _guard = app.lock()?;
    let mut all = store::load(&store::file()?)?;
    for s in sessions {
        if let Some(old) = all.iter_mut().find(|o| o.id == s.id) {
            *old = merge_session(base.iter().find(|b| b.id == s.id), s, old)?;
        }
    }
    save_sessions(&app, &all)
}

// ---- identità ----

#[tauri::command(async)]
fn identities_list() -> Res<Vec<Identity>> {
    identity::load(&store::dir()?)
}

/// `secret` come in [`session_save`]. `adopt`: connessioni che da ora usano questa identità.
#[tauri::command(async)]
fn identity_save(handle: AppHandle, app: State<App>, mut identity: Identity, base: Option<Identity>, secret: Option<String>, adopt: Vec<String>) -> Res<Identity> {
    let secret = secret.map(Zeroizing::new);
    if secret.is_some() || (identity.auth == "key" && !adopt.is_empty()) {
        unlock::ready(&handle)?;
    }
    let (guard, dir) = (app.lock()?, store::dir()?);
    let mut all = identity::load(&dir)?;
    if identity.id.is_empty() {
        identity.id = new_id();
    }
    let v = |i: &Identity| serde_json::to_value(i).map_err(err);
    match all.iter_mut().find(|i| i.id == identity.id) {
        Some(old) => {
            if let Some(base) = &base {
                identity = serde_json::from_value(backup::merge(&v(base)?, &v(&identity)?, &v(old)?)).map_err(err)?;
            }
            *old = identity.clone();
        }
        None => all.push(identity.clone()),
    }
    identity::save(&dir, &all)?;
    let mut sessions = store::load(&store::file()?)?;
    sessions.iter_mut().filter(|s| adopt.contains(&s.id)).for_each(|s| s.identity = identity.id.clone());
    // Anche senza adottarne nessuna: può essere cambiato l'utente dei tunnel aperti.
    save_sessions(&app, &sessions)?;
    drop(guard);
    let id = identity::secret_id(&identity.id);
    // La chiave è la stessa, quindi anche la passphrase già salvata.
    let secret = match secret {
        None if identity.auth == "key" => adopt.iter().find_map(|s| secrets::all().and_then(|x| x.get(s)).transpose()).transpose()?,
        s => s,
    };
    if secret.is_some() {
        app.typed.clear();
    }
    keep_secret(&id, secret)?;
    Ok(identity)
}

/// Elimina un'identità. Chi la usava ne tiene una copia; restituisce quelle connessioni.
#[tauri::command(async)]
fn identity_delete(handle: AppHandle, app: State<App>, id: String) -> Res<Vec<Session>> {
    unlock::ready(&handle)?;
    let (guard, dir) = (app.lock()?, store::dir()?);
    let (shared, mut sessions) = (Shared::load(&dir), store::load(&store::file()?)?);
    let old = backup::load(&dir, "settings")?.unwrap_or_default();
    let mut settings = old.clone();
    let changed = shared.release(&id, &mut sessions, &mut settings);
    // Per ultima l'identità: se qualcosa si ferma prima, nessuno resta senza accesso.
    save_sessions(&app, &sessions)?;
    if settings != old {
        backup::save(&dir, "settings", &settings)?;
    }
    let left: Vec<_> = identity::load(&dir)?.into_iter().filter(|i| i.id != id).collect();
    identity::save(&dir, &left)?;
    drop(guard);
    secrets::all()?.delete(&identity::secret_id(&id))?;
    Ok(changed)
}

#[derive(serde::Deserialize)]
struct Target {
    id: String,
    host: String,
    port: u16,
}

/// Millisecondi per aprire una connessione TCP, o `None` se non risponde.
#[tauri::command]
async fn probe(targets: Vec<Target>) -> Res<HashMap<String, Option<u64>>> {
    let slots = Arc::new(Semaphore::new(32));
    let mut tasks = tokio::task::JoinSet::new();
    for t in targets {
        let slots = slots.clone();
        tasks.spawn(async move {
            let _slot = slots.acquire_owned().await;
            let start = std::time::Instant::now();
            let open = tokio::net::TcpStream::connect((t.host.as_str(), t.port));
            let ok = tokio::time::timeout(std::time::Duration::from_secs(4), open).await;
            (t.id, matches!(ok, Ok(Ok(_))).then(|| start.elapsed().as_millis() as u64))
        });
    }
    let mut out = HashMap::new();
    while let Some(r) = tasks.join_next().await {
        if let Ok((id, ms)) = r {
            out.insert(id, ms);
        }
    }
    Ok(out)
}

/// Legge ~/.ssh/config, senza mai scriverlo.
fn config_file() -> Res<config::Found> {
    let system = if cfg!(windows) { r"C:\ProgramData\ssh\ssh_config" } else { "/etc/ssh/ssh_config" };
    let read = config::Config::read(&ssh::expand_home("~/.ssh/config"), Some(system.as_ref()))?;
    Ok(config::sessions(&read, &config::local_user()))
}

/// Legge connessioni da file di altri programmi, senza ancora aggiungere nulla.
/// Senza file legge ~/.ssh/config.
#[tauri::command(async)]
fn import_read(paths: Vec<PathBuf>) -> Res<import::Found> {
    let mut all = store::load(&store::file()?)?;
    let shared = Shared::load(&store::dir()?);
    // Per riconoscerle conta ciò che vale davvero, come nei file esportati.
    shared.spell(&mut all);
    let found = if paths.is_empty() { import::ssh_config(config_file()?) } else { import::files(&paths) };
    Ok(import::compare(found, &all))
}

/// Aggiunge le connessioni scelte e restituisce ciò che serve per annullare.
#[tauri::command(async)]
fn import_apply(handle: AppHandle, app: State<App>, picks: Vec<import::Pick>) -> Res<import::Undo> {
    // A chi cambia server si toglie la password.
    if picks.iter().any(|p| p.into.is_some()) {
        unlock::ready(&handle)?;
    }
    let _guard = app.lock()?;
    let mut all = store::load(&store::file()?)?;
    let undo = import::apply(&mut all, picks, &Shared::load(&store::dir()?))?;
    for (id, was) in &undo.moved {
        let kept = secrets::all()?.take(id)?;
        app.moved.lock().unwrap().insert(format!("{id} {was}"), kept);
    }
    save_sessions(&app, &all)?;
    Ok(undo)
}

#[tauri::command(async)]
fn import_undo(handle: AppHandle, app: State<App>, undo: import::Undo) -> Res<()> {
    unlock::ready(&handle)?;
    let safe = secrets::all()?;
    let guard = app.lock()?;
    let mut all = store::load(&store::file()?)?;
    import::revert(&mut all, &undo)?;
    let (dir, added) = (store::dir()?, undo.added.iter().map(|s| s.id.clone()).collect::<Vec<_>>());
    store::removing(&dir, &added)?;
    save_sessions(&app, &all)?;
    let places = Shared::load(&dir).places(&all);
    drop(guard);
    // Nel frattempo può essersi salvata una password, o la versione di un file.
    for id in &added {
        let _ = safe.delete(id);
    }
    let _ = store::sweep(&dir, |id| added.iter().any(|a| a == id), |id| forget(&handle, id));
    // Tornate al server di prima, riprendono la sua password al posto di quella dell'altro.
    for (id, was) in undo.moved.iter().filter(|(id, was)| places.get(*id) == Some(*was)) {
        safe.delete(id)?;
        let kept = app.moved.lock().unwrap().remove(&format!("{id} {was}"));
        kept.map_or(Ok(()), |k| safe.put_back(id, &k))?;
    }
    Ok(())
}

/// Allinea al file le connessioni collegate. `still`: è la rilettura periodica,
/// che non conta più se nel frattempo si è smesso.
fn follow_file(handle: &AppHandle, still: bool) -> Res<(config::Report, bool)> {
    let app = &*handle.state::<App>();
    let found = config_file()?;
    let _guard = app.lock()?;
    if still && !app.follow.load(Ordering::Relaxed) {
        return Ok((config::Report { count: 0, skipped: found.skipped }, false));
    }
    let mut all = store::load(&store::file()?)?;
    // Un file vuoto è più spesso un salvataggio a metà che una scelta.
    let count = found.sessions.len();
    let linked = all.iter().any(|s| s.linked);
    let (changed, moved) = if count > 0 { config::followed(&mut all, found.sessions, &Shared::load(&store::dir()?)) } else { (false, vec![]) };
    if !moved.is_empty() && secrets::all()?.locked()? {
        // Chi seguiva già il file ci riprova da solo; fino ad allora valgono indirizzi e password di prima.
        app.follow.fetch_or(linked, Ordering::Relaxed);
        return Err("Il file ~/.ssh/config ora porta alcune connessioni a un altro server. Sblocca la cassaforte: Shellhen deve prima togliere la password salvata per quello di prima".into());
    }
    // Prima di scrivere: la password di prima non va al server nuovo.
    let mut lost = vec![];
    for id in &moved {
        if secrets::all()?.void(id)? {
            lost.extend(all.iter().find(|s| s.id == *id).map(|s| s.name.clone()));
        }
    }
    if changed {
        save_sessions(app, &all)?;
    }
    if !lost.is_empty() {
        let _ = handle.emit("notice", format!("Il file ~/.ssh/config ora porta altrove queste connessioni, e la loro password salvata è stata tolta: {}", lost.join(", ")));
    }
    app.follow.store(true, Ordering::Relaxed);
    Ok((config::Report { count, skipped: found.skipped }, changed))
}

/// `on`: da ora le connessioni seguono ~/.ssh/config; altrimenti quelle collegate
/// restano com'erano.
#[tauri::command(async)]
fn link_ssh_config(handle: AppHandle, app: State<App>, on: bool) -> Res<config::Report> {
    if on {
        return follow_file(&handle, false).map(|(r, _)| r);
    }
    let _guard = app.lock()?;
    let mut all = store::load(&store::file()?)?;
    all.iter_mut().for_each(|s| s.linked = false);
    save_sessions(&app, &all)?;
    app.follow.store(false, Ordering::Relaxed);
    Ok(config::Report::default())
}

async fn follow_ssh_config(handle: AppHandle) {
    let read = || {
        let app = handle.state::<App>();
        if app.follow.load(Ordering::Relaxed) { follow_file(&handle, true).map(|(_, changed)| changed) } else { Ok(false) }
    };
    config::watch(std::time::Duration::from_secs(3), read, |event| {
        let _ = match event {
            Ok(()) => handle.emit("catalog", ()),
            Err(e) => handle.emit("notice", e),
        };
    })
    .await;
}

/// Agent SSH di questo computer, con le loro chiavi.
#[tauri::command]
async fn agents_list(extra: String) -> Res<Vec<agent::Info>> {
    Ok(agent::list(&extra).await)
}

/// Come sono protetti i salti di una connessione aperta.
#[tauri::command]
fn conn_info(app: State<App>, conn_id: String) -> Res<Vec<ssh::Info>> {
    Ok(app.conn(&conn_id)?.info())
}

// ---- connessione ----

fn asker(app: AppHandle, conn_id: String) -> ssh::AskFn {
    #[derive(Clone, Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Prompt {
        id: String,
        conn_id: String,
        ask: Ask,
    }
    Arc::new(move |ask| {
        let (app, conn_id) = (app.clone(), conn_id.clone());
        Box::pin(async move {
            let id = new_id();
            let (tx, rx) = oneshot::channel();
            app.state::<App>().prompts.lock().unwrap().insert(id.clone(), tx);
            app.emit("prompt", Prompt { id, conn_id, ask }).ok()?;
            rx.await.ok().flatten()
        })
    })
}

fn env(handle: &AppHandle, conn_id: &str) -> Env {
    let app = handle.clone();
    let (at, id) = (handle.clone(), conn_id.to_string());
    Env {
        ask: asker(handle.clone(), conn_id.into()),
        known_hosts: ssh::expand_home("~/.ssh/known_hosts"),
        use_agent: true,
        notice: Arc::new(move |m| {
            let _ = app.emit("notice", m);
        }),
        mode: ssh::Mode {
            automatic: false,
            again: false,
            typed: handle.state::<App>().typed.clone(),
            net: handle.state::<App>().net.clone(),
            trusted: store::dir().map(|d| d.join("trusted.json")).unwrap_or_default(),
            secrets: Some(unlock::reader(handle)),
            touch: Some(Arc::new(move |who, on| drop(at.emit("touch", (&id, who, on))))),
            ..Default::default()
        },
    }
}

fn catalog() -> Res<(Shared, Vec<Session>)> {
    Ok((Shared::load(&store::dir()?), store::load(&store::file()?)?))
}

/// Salti SSH da percorrere. Per gli altri protocolli solo i jump host: può essere vuoto.
/// I segreti si leggono durante l'accesso, solo se il server li chiede.
fn road(session: Session) -> Res<Vec<Hop>> {
    owned_road(session).map(|(hops, _)| hops)
}

/// La strada, e a quali luoghi appartengono i segreti che le servono: chi si collega usa [`own_secrets`].
fn owned_road(session: Session) -> Res<(Vec<Hop>, Arc<identity::Own>)> {
    let (shared, all) = catalog()?;
    let chain = shared.road(session.clone(), all.clone())?;
    let own = shared.own(&session, &all, &chain);
    Ok((chain.into_iter().map(|session| Hop { secret: None, session }).collect(), Arc::new(own)))
}

/// Con un catalogo che non si legge non si sa: meglio chiedere la password.
fn mine(own: &identity::Own, id: &str) -> bool {
    catalog().is_ok_and(|(shared, all)| own.mine(id, &shared, &all))
}

/// Un segreto si legge quando il server lo chiede, anche molto dopo: se intanto la connessione porta a
/// un altro server, o ci arriva per un'altra strada, quello salvato non è più per chi lo chiede.
fn own_secrets(own: Arc<identity::Own>, env: &mut Env) {
    let Some(read) = env.mode.secrets.take() else { return };
    env.mode.secrets = Some(Arc::new(move |id: String, need, alone| {
        let (own, read) = (own.clone(), read.clone());
        Box::pin(async move {
            if !mine(&own, &id) {
                return Ok(None);
            }
            // Mentre si aspetta lo sblocco può cambiare tutto.
            let found = read(id.clone(), need, alone).await?;
            Ok(found.filter(|_| mine(&own, &id)))
        })
    }));
}

#[tauri::command]
fn prompt_reply(app: State<App>, id: String, answer: Option<Answer>) {
    if let Some(tx) = app.prompts.lock().unwrap().remove(&id) {
        let _ = tx.send(answer);
    }
}

/// Riconnessioni automatiche nello stesso momento.
static SLOTS: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(4)));

/// Conserva ciò che l'utente ha chiesto di ricordare.
async fn save_secrets(handle: &AppHandle, conn: &Conn, own: &identity::Own) -> Res<()> {
    let remember = std::mem::take(&mut *conn.remember.lock().unwrap());
    save_typed(handle, remember, own).await;
    Ok(())
}

async fn save_typed(handle: &AppHandle, mut remember: Vec<(String, String)>, own: &identity::Own) {
    // Scritta per il server di prima, andrebbe a quello nuovo.
    let all = remember.len();
    remember.retain(|(id, _)| mine(own, id));
    if remember.len() < all {
        let _ = handle.emit("notice", "Password non salvata. Intanto la connessione salvata porta a un altro server, o ci arriva per un'altra strada");
    }
    if !remember.is_empty() {
        let write = move || {
            let safe = secrets::all()?;
            remember.into_iter().try_for_each(|(id, s)| safe.set(&id, &Zeroizing::new(s)))
        };
        let saved = match unlock::open(handle).await {
            Ok(()) => tokio::task::spawn_blocking(write).await.map_err(err).and_then(|r| r),
            e => e,
        };
        if let Err(e) = saved {
            let _ = handle.emit("notice", format!("Password non salvata. {e}"));
        }
    }
}

/// `detail`: racconta ogni passo dell'accesso. `automatic`: riparte da sola dopo una caduta. `again`: la scheda era già connessa.
#[tauri::command]
async fn connect(
    handle: AppHandle,
    app: State<'_, App>,
    conn_id: String,
    session: Session,
    automatic: bool,
    again: bool,
    detail: Option<bool>,
) -> Res<()> {
    let session_id = session.id.clone();
    let (hops, own) = owned_road(session)?;
    if hops.is_empty() {
        return Ok(());
    }
    let address = past::address(&hops);
    let mut env = env(&handle, &conn_id);
    (env.mode.automatic, env.mode.again) = (automatic, again);
    own_secrets(own.clone(), &mut env);
    if detail == Some(true) {
        let (app, id) = (handle.clone(), conn_id.clone());
        env.mode.trace = Some(Arc::new(move |s| drop(app.emit("step", (&id, s)))));
    }
    diary::note("Connessione SSH in corso");
    let cancel = Arc::new(Notify::new());
    app.connecting.lock().unwrap().insert(conn_id.clone(), cancel.clone());
    let open = async {
        if automatic {
            let turn = SLOTS.clone().acquire_owned().await.ok();
            *env.mode.slot.lock().unwrap() = turn;
        }
        ssh::connect(hops, env).await
    };
    let result = tokio::select! {
        r = open => r,
        _ = cancel.notified() => Err("Connessione annullata".into()),
    };
    app.connecting.lock().unwrap().remove(&conn_id);
    let conn = result?;
    diary::note("Connessione SSH riuscita");
    save_secrets(&handle, &conn, &own).await?;
    let _ = conn.past.set(past::Past { dir: store::dir()?, id: session_id.clone(), address: address.clone(), key: unlock::key(&handle) });
    let weak = Arc::downgrade(&conn);
    app.conns
        .lock()
        .unwrap()
        .insert(conn_id.clone(), OpenConn { conn, session_id, route: address, tunnels: HashMap::new() });
    let net = app.net.clone();
    tauri::async_runtime::spawn(async move {
        line::watch(weak, net, |secs| {
            let _ = handle.emit("silence", (&conn_id, secs));
        })
        .await;
        // Chi non ha un terminale aperto non si accorgerebbe della caduta.
        // Se l'ha chiusa l'utente non c'è più nulla da avvisare.
        if handle.state::<App>().conns.lock().unwrap().contains_key(&conn_id) {
            let _ = handle.emit("closed", &conn_id);
        }
    });
    Ok(())
}

/// Annulla una connessione in corso o chiude quella aperta.
#[tauri::command]
async fn disconnect(app: State<'_, App>, conn_id: String) -> Res<()> {
    if let Some(n) = app.connecting.lock().unwrap().get(&conn_id) {
        n.notify_one();
    }
    let open = app.conns.lock().unwrap().remove(&conn_id);
    if let Some(open) = open {
        for t in open.tunnels.into_values() {
            tunnel::stop(&open.conn, t).await;
        }
        open.conn.disconnect().await;
    }
    Ok(())
}

// ---- terminali ----

fn output(ch: Channel<InvokeResponseBody>, rec: record::Slot) -> impl Fn(TermOut) + Send + 'static {
    move |o| {
        if let TermOut::Data(d) = &o {
            let mut rec = rec.lock().unwrap();
            if rec.as_mut().is_some_and(|r| r.output(d).is_err()) {
                *rec = None; // Disco pieno o rimosso: il terminale continua.
            }
        }
        let _ = ch.send(match o {
            TermOut::Data(d) => InvokeResponseBody::Raw(d),
            TermOut::Note(n) => InvokeResponseBody::Json(serde_json::json!({ "note": n }).to_string()),
            TermOut::Exit(r) => InvokeResponseBody::Json(serde_json::json!({ "exit": r }).to_string()),
        });
    }
}

/// `keep`: nome della sessione da continuare sul server. Risponde "new" o "back";
/// vuoto se è una shell normale.
#[tauri::command]
async fn shell_open(
    app: State<'_, App>,
    conn_id: String,
    term_id: String,
    keep: Option<String>,
    cols: u32,
    rows: u32,
    on_output: Channel<InvokeResponseBody>,
) -> Res<&'static str> {
    let rec = record::Slot::default();
    let (conn, out) = (app.conn(&conn_id)?, output(on_output, rec.clone()));
    let (term, there) = match keep {
        Some(name) => conn.shell_kept(&name, cols, rows, out).await?,
        None => (conn.shell(cols, rows, out).await?, None),
    };
    app.terms.lock().unwrap().insert(term_id, OpenTerm { term, rec });
    Ok(match there {
        None => "",
        Some(false) => "new",
        Some(true) => "back",
    })
}

/// Sessioni rimaste aperte sul server; `None` se manca tmux.
#[tauri::command]
async fn keep_list(app: State<'_, App>, conn_id: String) -> Res<Option<Vec<keep::Kept>>> {
    keep::list(&*app.conn(&conn_id)?).await
}

#[tauri::command]
async fn keep_end(app: State<'_, App>, conn_id: String, name: String) -> Res<()> {
    keep::end(&*app.conn(&conn_id)?, &name).await
}

#[tauri::command]
async fn local_open(
    app: State<'_, App>,
    term_id: String,
    shell: term::Shell,
    cols: u32,
    rows: u32,
    on_output: Channel<InvokeResponseBody>,
) -> Res<()> {
    let rec = record::Slot::default();
    let term = term::local(&shell, cols, rows, output(on_output, rec.clone()))?;
    app.terms.lock().unwrap().insert(term_id, OpenTerm { term, rec });
    Ok(())
}

#[tauri::command]
async fn shells_list() -> Vec<term::Shell> {
    term::shells().await
}

/// Telnet, seriale e VNC. Se la sessione ha un jump host, `conn_id` è già connesso.
#[tauri::command]
async fn net_open(
    app: State<'_, App>,
    conn_id: String,
    term_id: String,
    session: Session,
    cols: u32,
    rows: u32,
    on_output: Channel<InvokeResponseBody>,
) -> Res<()> {
    let rec = record::Slot::default();
    let out = output(on_output, rec.clone());
    let term = if session.protocol == "serial" {
        serial::open(&session, out)?
    } else {
        let via = if road(session.clone())?.is_empty() { None } else { Some(app.conn(&conn_id)?) };
        let stream = net::dial(via, &session.host, session.port).await?;
        match session.protocol.as_str() {
            "telnet" => net::telnet(stream, session.terminal(), cols, rows, out),
            "vnc" => net::raw(stream, out),
            p => return Err(format!("Protocollo sconosciuto: {p}")),
        }
    };
    app.terms.lock().unwrap().insert(term_id, OpenTerm { term, rec });
    Ok(())
}

#[tauri::command(async)]
fn serial_ports() -> Res<Vec<serial::Port>> {
    serial::ports()
}

async fn serial_do(app: &App, id: &str, action: serial::Action) -> Res<()> {
    let (tx, rx) = oneshot::channel();
    let to = app.terms.lock().unwrap().get(id).map(|t| t.term.tx.clone()).ok_or("Terminale chiuso")?;
    let _ = to.send(TermCmd::Serial(action, tx));
    rx.await.map_err(|_| "Porta chiusa")?
}

/// `on` assente = Break; altrimenti accende o spegne il segnale `line`.
#[tauri::command]
async fn serial_signal(app: State<'_, App>, id: String, line: String, on: Option<bool>) -> Res<()> {
    let action = match (line.as_str(), on) {
        ("dtr", Some(on)) => serial::Action::Dtr(on),
        ("rts", Some(on)) => serial::Action::Rts(on),
        _ => serial::Action::Break,
    };
    serial_do(&app, &id, action).await
}

/// Si ferma con `transfer_cancel`, come gli altri trasferimenti.
#[tauri::command]
async fn serial_send(
    app: State<'_, App>,
    id: String,
    transfer_id: String,
    path: PathBuf,
    kind: modem::Kind,
    on_progress: Channel<(u64, u64)>,
) -> Res<()> {
    let cancel = Arc::new(AtomicBool::new(false));
    app.transfers.lock().unwrap().insert(transfer_id.clone(), cancel.clone());
    let report = Box::new(move |done, total| {
        let _ = on_progress.send((done, total));
    });
    let result = serial_do(&app, &id, serial::Action::Send(modem::Job { path, kind, cancel, report })).await;
    app.transfers.lock().unwrap().remove(&transfer_id);
    result
}

/// Password VNC salvata: solo VNC la verifica nell'interfaccia, i segreti SSH
/// non escono mai dal motore.
#[tauri::command(async)]
async fn vnc_secret(handle: AppHandle, session: Session) -> Res<Option<String>> {
    let (id, (_, all)) = (session.id.clone(), catalog()?);
    let vnc = session.protocol == "vnc" && all.iter().any(|s| s.id == id && s.protocol == "vnc");
    if !vnc {
        return Ok(None);
    }
    let mut env = env(&handle, "");
    own_secrets(owned_road(session)?.1, &mut env);
    let Some(read) = env.mode.secrets else { return Ok(None) };
    Ok(read(id, ssh::Need::Secret, false).await?.map(|s| s.to_string()))
}

/// Apre un Desktop remoto nella scheda. Torna subito: domande, schermo ed errori arrivano da soli.
/// Se la sessione ha un jump host, `conn_id` è già connesso.
#[tauri::command]
async fn rdp_connect(handle: AppHandle, app: State<'_, App>, conn_id: String, id: String, session: Session, size: (u16, u16), layout: u32, on_output: Channel<InvokeResponseBody>) -> Res<()> {
    let (hops, own) = owned_road(session.clone())?;
    let jump = !hops.is_empty();
    // La password salvata vale solo per il server, la strada e l'utente con cui è stata salvata.
    let known = catalog()?.1.iter().any(|s| !s.id.is_empty() && s.id == session.id && s.protocol == "rdp" && s.user == session.user);
    let saved = known && mine(&own, &session.id);
    let mut env = env(&handle, &conn_id);
    own_secrets(own.clone(), &mut env);
    let (key, id_of, keeper) = (session.id.clone(), session.id.clone(), handle.clone());
    let (host, port, to, h) = (session.host.clone(), session.port, conn_id.clone(), handle.clone());
    let setup = rdp::Setup {
        host: session.host,
        port,
        user: session.user,
        saved: saved.then(|| -> rdp::Saved {
            Arc::new(move || {
                let (env, id) = (env.clone(), key.clone());
                Box::pin(async move { env.saved(&id).await })
            })
        }),
        remember: saved.then(|| -> rdp::Remember {
            Arc::new(move |p| {
                let (h, id, own) = (keeper.clone(), id_of.clone(), own.clone());
                Box::pin(async move { save_typed(&h, vec![(id, p)], &own).await })
            })
        }),
        size,
        layout,
        trusted: store::dir()?.join("places.json"),
        ask: asker(handle, conn_id),
        dial: Arc::new(move || {
            let (host, via) = (host.clone(), if jump { h.state::<App>().conn(&to).map(Some) } else { Ok(None) });
            Box::pin(async move { net::dial(via?, &host, port).await })
        }),
    };
    let desk = rdp::open(setup, move |o| {
        let raw = |kind: u8, v: Vec<u8>| InvokeResponseBody::Raw([&[kind][..], &v].concat());
        let json = |v: serde_json::Value| InvokeResponseBody::Json(v.to_string());
        let _ = on_output.send(match o {
            rdp::Out::Frame(v) => raw(1, v),
            rdp::Out::Pointer(v) => raw(2, v),
            rdp::Out::Size(w, h) => json(serde_json::json!({ "size": [w, h] })),
            rdp::Out::Ready(unicode) => json(serde_json::json!({ "ready": unicode })),
            rdp::Out::Cursor(c) => json(serde_json::json!({ "cursor": c })),
            rdp::Out::Clip(t) => json(serde_json::json!({ "clip": t })),
            rdp::Out::Note(t) => json(serde_json::json!({ "note": t })),
            rdp::Out::Exit(t) => json(serde_json::json!({ "exit": t })),
        });
    })?;
    app.desks.lock().unwrap().insert(id, desk);
    Ok(())
}

#[tauri::command]
fn rdp_do(app: State<App>, id: String, action: rdp::Cmd) {
    if let Some(d) = app.desks.lock().unwrap().get(&id) {
        d.send(action);
    }
}

#[tauri::command]
fn rdp_close(app: State<App>, id: String) {
    app.desks.lock().unwrap().remove(&id);
}

/// Avvia il client Desktop remoto; `port` è quella di un tunnel locale, se c'è.
#[tauri::command(async)]
fn rdp_open(session: Session, port: Option<u16>) -> Res<()> {
    match port {
        Some(p) => net::rdp(&session, "127.0.0.1", p),
        None => net::rdp(&session, &session.host, session.port),
    }
}

/// Byte grezzi per VNC: corpo binario, id nell'intestazione.
#[tauri::command]
fn pipe_write(app: State<App>, request: Request<'_>) -> Res<()> {
    let id = request.headers().get("term-id").and_then(|v| v.to_str().ok()).ok_or("id mancante")?;
    let InvokeBody::Raw(data) = request.body() else { return Err("dati non validi".into()) };
    if let Some(t) = app.terms.lock().unwrap().get(id) {
        let _ = t.term.tx.send(TermCmd::Data(data.clone()));
    }
    Ok(())
}

#[tauri::command(async)]
fn record_start(app: State<App>, id: String, path: PathBuf, cols: u32, rows: u32) -> Res<()> {
    let terms = app.terms.lock().unwrap();
    let t = terms.get(&id).ok_or("Terminale chiuso")?;
    *t.rec.lock().unwrap() = Some(record::Recorder::new(&path, cols, rows)?);
    Ok(())
}

#[tauri::command(async)]
fn record_stop(app: State<App>, id: String) -> Res<()> {
    let rec = app.terms.lock().unwrap().get(&id).and_then(|t| t.rec.lock().unwrap().take());
    rec.map_or(Ok(()), |r| r.finish())
}

fn log_dir(dir: &str) -> Res<PathBuf> {
    if dir.is_empty() { Ok(store::dir()?.join("logs")) } else { Ok(dir.into()) }
}

/// Crea il registro di un terminale; `days` = 0 conserva per sempre i vecchi.
#[tauri::command(async)]
fn log_start(app: State<App>, id: String, dir: String, name: String, head: String, days: u32) -> Res<PathBuf> {
    let dir = log_dir(&dir)?;
    let log = record::Log::new(&dir, &name, &head)?;
    let path = log.path.clone();
    app.logs.lock().unwrap().insert(id, Arc::new(Mutex::new(log)));
    if days > 0 {
        let logs: Vec<_> = app.logs.lock().unwrap().values().cloned().collect();
        let open: Vec<_> = logs.iter().map(|l| l.lock().unwrap().path.clone()).collect();
        record::prune(&dir, days, &open);
    }
    Ok(path)
}

#[tauri::command(async)]
fn log_write(app: State<App>, id: String, text: String) -> Res<()> {
    // Il disco può essere lento: gli altri registri non devono aspettare.
    let log = app.logs.lock().unwrap().get(&id).cloned().ok_or("Registro chiuso")?;
    let mut log = log.lock().unwrap();
    log.write(&text)
}

#[tauri::command]
fn log_stop(app: State<App>, id: String) {
    app.logs.lock().unwrap().remove(&id);
}

/// Mostra la cartella dei registri nel gestore file del sistema.
#[tauri::command(async)]
fn log_folder(app: AppHandle, dir: String) -> Res<()> {
    use tauri_plugin_opener::OpenerExt;
    let dir = log_dir(&dir)?;
    std::fs::create_dir_all(&dir).map_err(err)?;
    app.opener().open_path(dir.to_string_lossy(), None::<&str>).map_err(err)
}

#[tauri::command]
fn term_write(app: State<App>, ids: Vec<String>, data: String) {
    let terms = app.terms.lock().unwrap();
    for t in ids.iter().filter_map(|id| terms.get(id)) {
        let _ = t.term.tx.send(TermCmd::Data(data.clone().into_bytes()));
    }
}

#[tauri::command]
fn term_resize(app: State<App>, id: String, cols: u32, rows: u32) {
    if let Some(t) = app.terms.lock().unwrap().get(&id) {
        let _ = t.term.tx.send(TermCmd::Resize(cols, rows));
        if let Some(r) = t.rec.lock().unwrap().as_mut() {
            r.resize(cols, rows);
        }
    }
}

#[tauri::command]
fn term_ack(app: State<App>, id: String, bytes: usize) {
    if let Some(t) = app.terms.lock().unwrap().get(&id) {
        t.term.flow.ack(bytes);
    }
}

#[tauri::command]
fn term_close(app: State<App>, id: String) {
    if let Some(t) = app.terms.lock().unwrap().remove(&id) {
        t.term.close();
        if let Some(r) = t.rec.lock().unwrap().take() {
            let _ = r.finish();
        }
    }
}

// ---- file ----

#[tauri::command]
async fn sftp_list(app: State<'_, App>, conn_id: String, path: String) -> Res<files::Listing> {
    files::list(&*app.conn(&conn_id)?, &path).await
}

#[tauri::command(async)]
fn local_list(path: String) -> Res<files::LocalListing> {
    files::local_list(&path)
}

#[tauri::command]
async fn sftp_mkdir(app: State<'_, App>, conn_id: String, path: String) -> Res<()> {
    app.conn(&conn_id)?.sftp().await?.create_dir(path).await.map_err(err)
}

#[tauri::command]
async fn sftp_rename(app: State<'_, App>, conn_id: String, from: String, to: String) -> Res<()> {
    app.conn(&conn_id)?.sftp().await?.rename(from, to).await.map_err(err)
}

#[tauri::command]
async fn sftp_chmod(app: State<'_, App>, conn_id: String, path: String, mode: u32) -> Res<()> {
    files::chmod(&*app.conn(&conn_id)?, &path, mode).await
}

#[tauri::command]
async fn sftp_delete(app: State<'_, App>, conn_id: String, path: String) -> Res<()> {
    files::delete(&*app.conn(&conn_id)?, &path).await
}

#[tauri::command]
async fn sftp_read_text(app: State<'_, App>, conn_id: String, path: String) -> Res<files::Text> {
    files::read_text(&*app.conn(&conn_id)?, &path).await
}

/// `base`: impronta del testo che si crede di sostituire, vuota per un file nuovo.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn sftp_write_text(app: State<'_, App>, conn_id: String, path: String, text: String, encoding: String, base: String, mode: Option<u32>, direct: bool) -> Res<files::Saved> {
    files::write_as(&*app.conn(&conn_id)?, &path, &text, &encoding, &base, mode, direct).await
}

// ---- versioni precedenti ----

#[tauri::command]
async fn past_list(app: State<'_, App>, conn_id: String, path: String, admin: bool) -> Res<past::Timeline> {
    past::timeline(&*app.conn(&conn_id)?, &path, admin).await
}

#[tauri::command]
async fn past_text(app: State<'_, App>, conn_id: String, path: String, at: u64) -> Res<Option<String>> {
    past::text(&*app.conn(&conn_id)?, &path, at).await
}

/// `now`: com'era il file nell'elenco mostrato. Se nel frattempo è cambiato non si tocca.
#[tauri::command]
async fn past_restore(app: State<'_, App>, conn_id: String, path: String, at: u64, now: String, direct: bool, admin: bool) -> Res<files::Saved> {
    past::restore(&*app.conn(&conn_id)?, &path, at, &now, direct, admin).await
}

/// Ciò che si conserva qui di una connessione che non c'è più: può contenere segreti.
fn forget(handle: &AppHandle, id: &str) -> Res<()> {
    let dir = store::dir()?;
    let history = handle.state::<App>().history.forget(&dir, past::key, &history::What::Server { server: id.into() });
    past::forget(&dir, id, past::key).and(history).and(checkup::forget(&dir, id))
}

/// Toglie ciò che resta delle connessioni eliminate, tranne quelle che si possono ancora riavere con Annulla.
/// Senza la chiave non si sa quali dati siano: si riprende quando la cassaforte si sblocca.
pub(crate) fn sweep(handle: &AppHandle) {
    let kept = |id: &str| handle.state::<App>().deleted.lock().unwrap().iter().any(|(s, _)| s.id == id);
    let _ = store::dir().and_then(|d| store::sweep(&d, |id| !kept(id), |id| forget(handle, id)));
}

/// Quante versioni ci sono e quanto occupano, dopo aver applicato i limiti.
#[tauri::command(async)]
fn past_usage() -> Res<(usize, u64)> {
    past::usage(&store::dir()?)
}

#[tauri::command(async)]
fn past_clear() -> Res<()> {
    past::clear(&store::dir()?)
}

// ---- cronologia dei comandi ----

#[tauri::command(async)]
fn history_add(app: State<App>, list: Vec<history::Done>) -> Res<()> {
    app.history.add(&store::dir()?, past::key, list)
}

#[tauri::command(async)]
fn history_find(handle: AppHandle, app: State<App>, query: history::Query) -> Res<history::Found> {
    app.history.find(&store::dir()?, || unlock::ready(&handle).and_then(|_| past::key()), &query)
}

#[tauri::command(async)]
fn history_forget(handle: AppHandle, app: State<App>, what: history::What) -> Res<()> {
    app.history.forget(&store::dir()?, || unlock::ready(&handle).and_then(|_| past::key()), &what)
}

/// Quanto occupa, dopo aver tolto ciò che è scaduto.
#[tauri::command(async)]
fn history_usage() -> Res<u64> {
    history::usage(&store::dir()?)
}

// ---- ritratti dei server ----

#[tauri::command]
fn checkup_commands() -> Vec<(&'static str, &'static str)> {
    checkup::commands()
}

#[tauri::command(async)]
fn picture_save(handle: AppHandle, id: String, at: u64, picture: serde_json::Value) -> Res<()> {
    checkup::save(&store::dir()?, &id, at, &picture, || unlock::ready(&handle).and_then(|_| past::key()))
}

#[tauri::command(async)]
fn picture_list() -> Res<std::collections::BTreeMap<String, Vec<u64>>> {
    checkup::list(&store::dir()?)
}

#[tauri::command(async)]
fn picture_load(handle: AppHandle, id: String, at: u64) -> Res<serde_json::Value> {
    checkup::load(&store::dir()?, &id, at, || unlock::ready(&handle).and_then(|_| past::key()))
}

#[tauri::command(async)]
fn picture_forget(id: String) -> Res<()> {
    checkup::forget(&store::dir()?, &id)
}

/// Come passano i file di una connessione, e che cosa quel server non può fare.
#[derive(serde::Serialize, Default)]
#[serde(rename_all = "camelCase")]
struct Place {
    /// Non offre SFTP: ai file pensa la shell.
    by_shell: bool,
    /// Esegue comandi: servono per cercare nelle sottocartelle.
    commands: bool,
    /// Un luogo di soli file, e che cosa sa fare.
    only: Option<place::Can>,
}

#[tauri::command]
async fn place_info(app: State<'_, App>, conn_id: String) -> Res<Place> {
    let conn = app.conn(&conn_id)?;
    conn.sftp().await?;
    if conn.place.is_some() {
        return Ok(Place { only: conn.place.clone(), ..Default::default() });
    }
    Ok(Place { only: None, by_shell: conn.by_shell(), commands: conn.has_shell().await })
}

/// Un trasferimento da cominciare.
#[derive(serde::Deserialize)]
struct Order {
    upload: bool,
    paths: Vec<String>,
    dest: String,
    /// Conserva date e permessi.
    keep: bool,
}

/// Comincia un trasferimento oppure, senza `order`, continua quello con lo stesso `id`: dopo
/// una domanda, una caduta della linea o qualche file non riuscito. `from`: connessione del
/// server da cui si legge, quando si copia da un server a un altro.
#[tauri::command]
async fn sftp_transfer(app: State<'_, App>, conn_id: String, from: Option<String>, id: String, order: Option<Order>, answer: queue::Answer, on_progress: Channel<Progress>) -> Res<files::Report> {
    if let Some(o) = order {
        let t = if from.is_some() {
            queue::Transfer::between(o.paths, o.dest, o.keep, None)
        } else if o.upload {
            queue::Transfer::upload(o.paths.into_iter().map(PathBuf::from).collect(), o.dest, o.keep, None)
        } else {
            queue::Transfer::download(o.paths, o.dest.into(), o.keep)
        };
        app.enqueue(&id, t);
    }
    app.transfer(&conn_id, from.as_deref(), &id, answer, on_progress).await
}

/// Copie di file del server da consegnare ad altre applicazioni.
fn drag_root() -> Res<PathBuf> {
    Ok(dirs::cache_dir().ok_or("Cartella temporanea non trovata")?.join("shellhen").join("trascinati"))
}

/// Toglie le copie di oltre un giorno: chi le ha ricevute può leggerle in ritardo.
fn drag_clean(root: &std::path::Path) {
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(86400);
    for e in std::fs::read_dir(root).into_iter().flatten().flatten() {
        if e.metadata().and_then(|m| m.modified()).is_ok_and(|t| t < old) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

#[derive(serde::Serialize)]
struct DragDir {
    root: PathBuf,
    dir: PathBuf,
}

#[tauri::command]
async fn drag_dir() -> Res<DragDir> {
    let root = drag_root()?;
    drag_clean(&root);
    let dir = root.join(new_id());
    std::fs::create_dir_all(&dir).map_err(err)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).map_err(err)?;
    }
    Ok(DragDir { root, dir })
}

/// Durante il trascinamento di sistema la pagina non vede il rilascio del mouse:
/// senza questo evento ignorerebbe la pressione successiva.
#[cfg(target_os = "macos")]
fn release_mouse(window: &tauri::WebviewWindow) {
    use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType, NSView};
    let _ = window.with_webview(|w| {
        // `with_webview` gira nel thread principale e il puntatore è la WKWebView, una NSView.
        let Some(view) = (unsafe { w.inner().cast::<NSView>().as_ref() }) else { return };
        let Some(win) = view.window() else { return };
        let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            NSEventType::LeftMouseUp,
            objc2_foundation::NSPoint::new(-1.0, -1.0),
            NSEventModifierFlags::empty(),
            0.0,
            win.windowNumber(),
            None,
            0,
            1,
            0.0,
        );
        if let Some(e) = event {
            view.mouseUp(&e);
        }
    });
}

/// Consegna file locali al trascinamento del sistema, con il pulsante già premuto.
#[tauri::command]
async fn drag_out(window: tauri::WebviewWindow, paths: Vec<PathBuf>) -> Res<()> {
    // `components` uniforma i separatori, che su Windows arrivano misti.
    let paths: Vec<PathBuf> = paths.iter().map(|p| p.components().collect()).collect();
    if let Some(p) = paths.iter().find(|p| !p.is_absolute() || p.symlink_metadata().is_err()) {
        return Err(format!("File non trovato: {}", p.display()));
    }
    let (tx, rx) = oneshot::channel();
    let w = window.clone();
    #[cfg(target_os = "macos")]
    let page = window.clone();
    window
        .run_on_main_thread(move || {
            #[cfg(target_os = "linux")]
            let handle = match w.gtk_window() {
                Ok(h) => h,
                Err(e) => return drop(tx.send(Err(err(e)))),
            };
            #[cfg(not(target_os = "linux"))]
            let handle = w;
            let image = drag::Image::Raw(include_bytes!("../icons/32x32.png").to_vec());
            let end = move |_, _| {
                #[cfg(target_os = "macos")]
                release_mouse(&page);
            };
            let r = drag::start_drag(&handle, drag::DragItem::Files(paths), image, end, drag::Options::default());
            let _ = tx.send(r.map_err(err));
        })
        .map_err(err)?;
    rx.await.map_err(err)?
}

#[tauri::command]
fn transfer_cancel(app: State<App>, id: String) {
    if let Some(c) = app.transfers.lock().unwrap().get(&id) {
        c.store(true, Ordering::Relaxed);
    }
}

#[tauri::command]
fn transfer_pause(app: State<App>, id: String, on: bool) {
    if let Some(q) = app.queues.lock().unwrap().get(&id) {
        q.ctl.hold.store(on, Ordering::Relaxed);
    }
}

/// Stato dei file di un trasferimento, prima quelli che contano.
#[tauri::command]
fn transfer_files(app: State<App>, id: String) -> Vec<queue::FileState> {
    app.queues.lock().unwrap().get(&id).map(|q| q.ctl.files(500)).unwrap_or_default()
}

/// Velocità massima di tutti i trasferimenti insieme, in byte al secondo; zero = nessuna.
#[tauri::command]
fn transfer_speed(app: State<App>, max: u64) {
    app.speed.set(max);
}

/// Il trasferimento non continuerà: si dimentica, e se si può si tolgono le copie a metà.
#[tauri::command]
async fn transfer_end(app: State<'_, App>, conn_id: String, id: String) -> Res<()> {
    let queue = app.queues.lock().unwrap().remove(&id);
    if let (Some(q), Ok(conn)) = (queue, app.conn(&conn_id)) {
        q.work.lock().await.clean(&conn).await;
    }
    Ok(())
}

#[tauri::command]
async fn sync_plan(
    app: State<'_, App>,
    conn_id: String,
    id: String,
    local: String,
    remote: String,
    upload: bool,
    skip: Vec<String>,
) -> Res<sync::Plan> {
    let conn = app.conn(&conn_id)?;
    let cancel = Arc::new(AtomicBool::new(false));
    app.transfers.lock().unwrap().insert(id.clone(), cancel.clone());
    let result = sync::plan(&conn, &local, &remote, upload, skip, &cancel).await;
    app.transfers.lock().unwrap().remove(&id);
    result
}

/// Come `sftp_transfer`, che serve anche a continuarla.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn sync_run(
    app: State<'_, App>,
    conn_id: String,
    id: String,
    local: String,
    remote: String,
    upload: bool,
    picks: Vec<sync::Pick>,
    keep: bool,
    on_progress: Channel<Progress>,
) -> Res<files::Report> {
    app.enqueue(&id, queue::Transfer::sync(local.into(), remote, upload, picks, keep));
    app.transfer(&conn_id, None, &id, Default::default(), on_progress).await
}

/// Termina quando l'utente smette di seguire il file (`transfer_cancel`).
#[tauri::command]
async fn edit_external(
    app: State<'_, App>,
    conn_id: String,
    id: String,
    path: String,
    editor: String,
    on_event: Channel<sync::EditEvent>,
) -> Res<()> {
    let conn = app.conn(&conn_id)?;
    let stop = Arc::new(AtomicBool::new(false));
    let force = Arc::new(AtomicBool::new(false));
    app.transfers.lock().unwrap().insert(id.clone(), stop.clone());
    app.forced.lock().unwrap().insert(id.clone(), force.clone());
    let alive = || app.conns.lock().unwrap().contains_key(&conn_id);
    let out = move |e| {
        let _ = on_event.send(e);
    };
    let result = sync::external(&conn, sync::External { path, editor, stop, force }, alive, out).await;
    app.transfers.lock().unwrap().remove(&id);
    app.forced.lock().unwrap().remove(&id);
    result
}

#[tauri::command]
fn edit_force(app: State<App>, id: String) {
    if let Some(f) = app.forced.lock().unwrap().get(&id) {
        f.store(true, Ordering::Relaxed);
    }
}

// ---- tunnel ----

#[tauri::command]
async fn tunnel_start(app: State<'_, App>, conn_id: String, spec: TunnelSpec) -> Res<u16> {
    let conn = app.conn(&conn_id)?;
    // Se è già aperto senza terminale verso lo stesso server, si usa quello.
    let (session_id, route) = app.session_of(&conn_id);
    if let Some(port) = app.keeper.port(&session_id, &route, &spec.id) {
        return Ok(port);
    }
    let t = tunnel::start(conn.clone(), &spec).await?;
    let port = t.port;
    // La connessione potrebbe essersi chiusa nel frattempo.
    let orphan = match app.conns.lock().unwrap().get_mut(&conn_id) {
        Some(c) => c.tunnels.insert(spec.id, t),
        None => Some(t),
    };
    if let Some(t) = orphan {
        tunnel::stop(&conn, t).await;
    }
    Ok(port)
}

#[tauri::command]
async fn tunnel_stop(app: State<'_, App>, conn_id: String, id: String) -> Res<()> {
    let conn = app.conn(&conn_id)?;
    let t = app.conns.lock().unwrap().get_mut(&conn_id).and_then(|c| c.tunnels.remove(&id));
    match t {
        Some(t) => tunnel::stop(&conn, t).await,
        None => app.keeper.stop(&app.session_of(&conn_id).0, &id).await,
    }
    Ok(())
}

/// Tutti i tunnel in funzione, dei terminali e non.
#[tauri::command]
fn tunnels_list(app: State<App>) -> Vec<tunnel::Status> {
    let mut out = app.keeper.list();
    for (id, c) in app.conns.lock().unwrap().iter() {
        if !c.conn.handle.is_closed() {
            out.extend(c.tunnels.values().map(|t| tunnel::Status::of(t, &c.session_id, id)));
        }
    }
    out
}

/// Tiene aperto un tunnel salvato senza bisogno di un terminale. `attended`: c'è
/// qualcuno che può rispondere alle domande della prima connessione.
#[tauri::command]
async fn tunnel_keep(handle: AppHandle, app: State<'_, App>, session_id: String, id: String, attended: bool) -> Res<u16> {
    const GONE: &str = "La connessione salvata non esiste più";
    let saved = move |id: &str| store::load(&store::file()?)?.into_iter().find(|s| s.id == id).ok_or_else(|| GONE.to_string());
    let session = saved(&session_id)?;
    let spec = session.tunnels.iter().find(|t| t.id == id).cloned().ok_or(GONE)?;
    let route = past::address(&road(session)?);
    let (h, key, at) = (handle.clone(), session_id.clone(), route.clone());
    let dial: tunnel::DialFn = Arc::new(move |attended| {
        let (h, key, at) = (h.clone(), key.clone(), at.clone());
        Box::pin(async move {
            let mut env = env(&h, &format!("keep:{key}"));
            let asked = if attended { Arc::default() } else { tunnel::alone(&mut env) };
            // Riletta ogni volta: chiave e password possono essere cambiate. Il server no.
            let (hops, own) = owned_road(saved(&key)?)?;
            if past::address(&hops) != at {
                return Err(tunnel::MOVED.into());
            }
            own_secrets(own.clone(), &mut env);
            match ssh::connect(hops, env).await {
                Ok(conn) => save_secrets(&h, &conn, &own).await.map(|_| conn),
                Err(_) if asked.load(Ordering::Relaxed) => Err("Serve una tua risposta (password, codice o chiave del server): premi Avvia. \
                    Con la password salvata si riconnette da solo."
                    .into()),
                Err(e) => Err(e),
            }
        })
    });
    let changed: tunnel::ChangedFn = Arc::new(move |error| {
        let _ = handle.emit("tunnels", error);
    });
    app.keeper.start(&session_id, &route, spec, dial, changed, attended).await
}

#[tauri::command]
async fn tunnel_release(app: State<'_, App>, session_id: String, id: String) -> Res<()> {
    app.keeper.stop(&session_id, &id).await;
    Ok(())
}

#[tauri::command]
async fn port_free(port: u16) -> Res<u16> {
    tunnel::free_port(port).await
}

// ---- riga di comando e collegamenti ----

/// Consegna la richiesta alla pagina e porta avanti la finestra.
fn arrived(app: &AppHandle, request: Option<cli::Request>) {
    if let Some(r) = request {
        app.state::<App>().requests.lock().unwrap().push(r);
        let _ = app.emit("requests", ());
    }
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

/// La pagina le prende quando è pronta: all'avvio arrivano prima di lei.
#[tauri::command]
fn requests_take(app: State<App>) -> Vec<cli::Request> {
    std::mem::take(&mut *app.requests.lock().unwrap())
}

#[tauri::command(async)]
fn links_enable(on: bool) -> Res<()> {
    cli::register(on)
}

// ---- chiavi ----

#[tauri::command(async)]
fn keys_list() -> Res<Vec<keys::KeyInfo>> {
    keys::list()
}

#[tauri::command(async)]
fn key_generate(name: String, passphrase: String) -> Res<()> {
    keys::generate(&name, &passphrase)
}

#[tauri::command]
async fn key_install(app: State<'_, App>, conn_id: String, public: String) -> Res<()> {
    keys::install(&*app.conn(&conn_id)?, &public).await
}

// ---- flotta ----

#[tauri::command]
fn fleet_cancel(app: State<App>, run_id: String) {
    app.jobs.cancel(&run_id);
    if let Some(c) = app.searches.lock().unwrap().get(&run_id) {
        c.notify_one();
    }
}

// ---- dati dell'interfaccia ----

fn data_name(name: &str) -> Res<()> {
    let ok = matches!(name, "recipes" | "workspace" | "usage" | "recordings" | "settings" | "kept");
    if ok { Ok(()) } else { Err("Nome non valido".into()) }
}

#[tauri::command(async)]
fn data_load(name: String) -> Res<Option<serde_json::Value>> {
    data_name(&name)?;
    backup::load(&store::dir()?, &name)
}

/// Salva ciò che è cambiato rispetto a `base`, l'ultimo valore noto
/// all'interfaccia. Restituisce i dati uniti se un'altra copia li ha cambiati.
#[tauri::command(async)]
fn data_save(app: State<App>, name: String, base: serde_json::Value, value: serde_json::Value) -> Res<Option<serde_json::Value>> {
    data_name(&name)?;
    let _guard = app.lock()?;
    let all = backup::update(&store::dir()?, &name, &base, value)?;
    // I valori delle cartelle cambiano la strada dei tunnel.
    if name == "settings" {
        settle(&app);
    }
    Ok(all)
}

// ---- copie di sicurezza ----

fn kept(name: &str) -> Res<PathBuf> {
    if backup::KEPT.contains(&name) { store::dir() } else { Err("Nome non valido".into()) }
}

#[tauri::command(async)]
fn backup_check(app: State<App>) -> Res<Vec<backup::Damage>> {
    let _guard = app.lock()?;
    backup::check(&store::dir()?)
}

#[tauri::command(async)]
fn backup_list(name: String) -> Res<Vec<backup::Version>> {
    Ok(backup::versions(&kept(&name)?, &name))
}

#[tauri::command(async)]
fn backup_preview(name: String, at: u64) -> Res<backup::Diff> {
    backup::preview(&kept(&name)?, &name, at)
}

#[tauri::command(async)]
fn backup_restore(handle: AppHandle, app: State<App>, name: String, at: u64) -> Res<()> {
    let dir = kept(&name)?;
    if !backup::turned(&dir, &name, at)?.is_empty() {
        unlock::ready(&handle)?;
    }
    let _guard = app.lock()?;
    // Prima di scrivere: se non si riesce a toglierla, la password di adesso non va al server di prima.
    backup::turned(&dir, &name, at)?.iter().try_for_each(|id| secrets::all()?.delete(id))?;
    backup::restore(&dir, &name, at)?;
    settle(&app);
    Ok(())
}

#[tauri::command(async)]
fn export_all(app: State<App>, path: PathBuf) -> Res<()> {
    let _guard = app.lock()?;
    backup::export(&store::dir()?, &path)
}

#[tauri::command(async)]
fn import_preview(path: PathBuf) -> Res<std::collections::BTreeMap<&'static str, backup::Diff>> {
    backup::import_preview(&store::dir()?, &path)
}

#[tauri::command(async)]
fn import_all(handle: AppHandle, app: State<App>, path: PathBuf) -> Res<()> {
    let dir = store::dir()?;
    if !backup::moved(&dir, &path)?.is_empty() {
        unlock::ready(&handle)?;
    }
    let _guard = app.lock()?;
    // Prima di scrivere: la password vecchia non va al server nuovo. Anche dove il portachiavi non c'è, o non risponde.
    backup::moved(&dir, &path)?.iter().try_for_each(|id| secrets::all()?.void(id).map(drop))?;
    backup::import(&dir, &path)?;
    settle(&app);
    Ok(())
}

/// Esporta le sessioni. Password e passphrase restano nel portachiavi.
#[tauri::command(async)]
fn sessions_export(path: PathBuf) -> Res<usize> {
    let mut all = store::load(&store::file()?)?;
    Shared::load(&store::dir()?).alone(&mut all)?;
    disk::write(&path, &serde_json::to_vec_pretty(&all).map_err(err)?)?;
    Ok(all.len())
}

/// Licenze del software di terze parti incluso.
#[tauri::command(async)]
fn licenses(app: AppHandle) -> String {
    let engine = app.path().resource_dir().ok().and_then(|d| std::fs::read_to_string(d.join("engine/LICENZE-MOTORE.txt")).ok());
    [include_str!("../../LICENZE-TERZE-PARTI.txt"), &engine.unwrap_or_default()].join("\n")
}

// ---- registro dell'app e segnalazioni ----

/// L'ultima volta l'app si è chiusa all'improvviso; si dice una volta sola.
static CRASHED: AtomicBool = AtomicBool::new(false);

#[tauri::command]
fn diary_crashed() -> bool {
    CRASHED.swap(false, Ordering::SeqCst)
}

#[tauri::command(async)]
fn diary_add(text: String) {
    diary::add(&text);
}

#[tauri::command(async)]
fn diary_read() -> (String, Vec<String>) {
    (diary::system(), diary::last(200))
}

#[tauri::command(async)]
fn diary_clear() -> Res<()> {
    diary::clear()
}

// ---- AI sul computer ----

fn ai_engine(app: &AppHandle) -> PathBuf {
    app.path().resource_dir().unwrap_or_default().join("engine").join(format!("shellhen-ai{}", std::env::consts::EXE_SUFFIX))
}

#[tauri::command]
fn ai_status(handle: AppHandle, app: State<App>) -> Res<ai::Status> {
    Ok(app.ai.status(&ai::folder()?, ai_engine(&handle).exists(), ai::Machine::here()))
}

#[tauri::command]
async fn ai_download(app: State<'_, App>) -> Res<()> {
    ai::Machine::here().check()?;
    app.ai.download(&ai::folder()?, ai::URL, ai::SIZE, ai::SHA).await
}

#[tauri::command]
fn ai_pause(app: State<App>) {
    app.ai.pause();
}

#[tauri::command]
async fn ai_delete(app: State<'_, App>) -> Res<()> {
    app.ai.delete(&ai::folder()?).await
}

#[tauri::command]
async fn ai_ask(handle: AppHandle, app: State<'_, App>, body: serde_json::Value, on_text: Channel<String>) -> Res<String> {
    app.ai.ask(&ai_engine(&handle), &ai::folder()?, body, |t| { let _ = on_text.send(t.into()); }).await
}

#[tauri::command]
fn ai_stop(app: State<App>) {
    app.ai.stop.notify_waiters();
}

#[tauri::command]
async fn ai_close(app: State<'_, App>) -> Res<()> {
    app.ai.close().await;
    Ok(())
}

/// Salva un testo nel file scelto dall'utente.
#[tauri::command(async)]
fn text_export(path: PathBuf, text: String) -> Res<()> {
    disk::write(&path, text.as_bytes())
}

/// Versioni nuove, se la persona ha detto di sì; decide tutto il motore, una volta al giorno.
#[tauri::command]
async fn update_look() -> Res<Option<update::Seen>> {
    update::look(&store::dir()?, update::URL, env!("CARGO_PKG_VERSION")).await
}

// ---- server ----

#[tauri::command]
async fn server_read(app: State<'_, App>, conn_id: String, what: String, admin: bool) -> Res<server::Data> {
    server::read(&*app.conn(&conn_id)?, &what, admin).await
}

#[tauri::command]
async fn server_act(app: State<'_, App>, conn_id: String, kind: String, target: String, action: String, admin: bool) -> Res<()> {
    server::act(&*app.conn(&conn_id)?, &kind, &target, &action, admin).await
}

#[tauri::command]
async fn server_usage(app: State<'_, App>, conn_id: String, path: String) -> Res<String> {
    server::usage(&*app.conn(&conn_id)?, &path).await
}

#[tauri::command]
async fn server_find(app: State<'_, App>, conn_id: String, path: String, text: String) -> Res<Vec<String>> {
    server::find(&*app.conn(&conn_id)?, &path, &text).await
}

/// Cerca un testo nei file. Si ferma con `fleet_cancel`, usando lo stesso `run_id`.
#[tauri::command]
async fn server_grep(app: State<'_, App>, conn_id: String, run_id: String, path: String, text: String) -> Res<server::Found> {
    let conn = app.conn(&conn_id)?;
    let cancel = Arc::new(Notify::new());
    app.searches.lock().unwrap().insert(run_id.clone(), cancel.clone());
    let found = server::grep(&conn, &path, &text, cancel.notified()).await;
    app.searches.lock().unwrap().remove(&run_id);
    found
}

/// Apre nel browser un link del terminale. Solo pagine web: altri schemi
/// potrebbero avviare programmi.
#[tauri::command(async)]
fn open_link(app: AppHandle, url: String) -> Res<()> {
    use tauri_plugin_opener::OpenerExt;
    let url = tauri::Url::parse(&url).map_err(err)?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err("Si possono aprire solo pagine web".into());
    }
    app.opener().open_url(url.as_str(), None::<&str>).map_err(err)
}

/// Apre nel browser un tunnel locale; da qui non passano altri indirizzi.
#[tauri::command(async)]
fn open_local(app: AppHandle, port: u16, https: bool) -> Res<()> {
    use tauri_plugin_opener::OpenerExt;
    let scheme = if https { "https" } else { "http" };
    app.opener().open_url(format!("{scheme}://localhost:{port}"), None::<&str>).map_err(err)
}

// ---- finestre grafiche dei server ----

#[tauri::command]
async fn x11_status() -> x11::Status {
    x11::status().await
}

#[tauri::command]
async fn x11_start(dpi: u32) -> Res<()> {
    x11::start(dpi).await
}

#[tauri::command]
async fn x11_try(title: String, text: String) -> Res<()> {
    x11::try_window(title, text).await
}

// ---- monitor ----

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    load: f32,
    cpus: u32,
    mem_used: u64,
    mem_total: u64,
    disk: String,
}

/// Carico, memoria e disco del server; `None` se non è Linux.
#[tauri::command]
async fn stats(app: State<'_, App>, conn_id: String) -> Res<Option<Stats>> {
    let conn = app.conn(&conn_id)?;
    let out = conn
        .exec("cat /proc/loadavg /proc/meminfo 2>/dev/null; echo CPUS $(nproc 2>/dev/null); df -P / 2>/dev/null | tail -1")
        .await?;
    Ok(parse_stats(&out))
}

fn parse_stats(out: &str) -> Option<Stats> {
    let field = |name: &str| {
        out.lines()
            .find_map(|l| l.strip_prefix(name))
            .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
    };
    // I numeri li dice il server: uno enorme non deve far fallire il conto.
    let total = field("MemTotal:")?.min(u64::MAX / 1024);
    Some(Stats {
        load: out.split_whitespace().next()?.parse().ok()?,
        cpus: field("CPUS").unwrap_or(1) as u32,
        mem_used: (total - field("MemAvailable:")?.min(total)) * 1024,
        mem_total: total * 1024,
        disk: out.lines().last()?.split_whitespace().nth(4).unwrap_or("").into(),
    })
}

/// Menu macOS senza "Chiudi finestra", così ⌘W chiude il pannello.
#[cfg(target_os = "macos")]
fn mac_menu(app: &AppHandle, labels: &HashMap<String, String>) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{MenuBuilder, MenuItemBuilder, SubmenuBuilder};
    // Senza traduzione vale l'inglese; senza lingua, all'avvio, l'italiano.
    let t = |it: &str, en: &str| labels.get(it).cloned().unwrap_or_else(|| if labels.is_empty() { it } else { en }.into());
    // L'uscita di sistema salterebbe la conferma: questa chiude la finestra.
    let quit = MenuItemBuilder::with_id("quit", t("Esci da Shellhen", "Quit Shellhen")).accelerator("Cmd+Q").build(app)?;
    let main = SubmenuBuilder::new(app, "Shellhen")
        .about_with_text(t("Informazioni su Shellhen", "About Shellhen"), None)
        .separator()
        .hide_with_text(t("Nascondi Shellhen", "Hide Shellhen"))
        .hide_others_with_text(t("Nascondi altre", "Hide Others"))
        .show_all_with_text(t("Mostra tutte", "Show All"))
        .separator()
        .item(&quit)
        .build()?;
    let edit = SubmenuBuilder::new(app, t("Modifica", "Edit"))
        .undo_with_text(t("Annulla", "Undo"))
        .redo_with_text(t("Ripristina", "Redo"))
        .separator()
        .cut_with_text(t("Taglia", "Cut"))
        .copy_with_text(t("Copia", "Copy"))
        .paste_with_text(t("Incolla", "Paste"))
        .select_all_with_text(t("Seleziona tutto", "Select All"))
        .build()?;
    let window = SubmenuBuilder::new(app, t("Finestra", "Window"))
        .minimize_with_text(t("Contrai", "Minimize"))
        .fullscreen_with_text(t("Schermo intero", "Full Screen"))
        .build()?;
    MenuBuilder::new(app).items(&[&main, &edit, &window]).build()
}

/// Allinea alla lingua dell'interfaccia il menu di macOS; altrove non c'è.
#[tauri::command]
fn set_language(app: AppHandle, labels: HashMap<String, String>) -> Res<()> {
    #[cfg(target_os = "macos")]
    app.set_menu(mac_menu(&app, &labels).map_err(err)?).map_err(err)?;
    #[cfg(not(target_os = "macos"))]
    let _ = (app, labels);
    Ok(())
}

pub fn run() {
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    if let Err(code) = cli::start(&args) {
        std::process::exit(code);
    }
    if let Ok(root) = drag_root() {
        drag_clean(&root);
    }
    // Versioni e cronologia scadono anche se non si modifica più nulla.
    std::thread::spawn(|| store::dir().map(|d| (past::usage(&d), history::usage(&d), checkup::seal_old(&d, past::key))));
    let builder = tauri::Builder::default();
    #[cfg(target_os = "macos")]
    let builder = builder.menu(|app| mac_menu(app, &HashMap::new())).on_menu_event(|app, e| {
        if e.id() == "quit" {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.close();
            }
        }
    });
    #[cfg(feature = "webdriver")]
    let builder = {
        // Le prove non devono mai toccare il portachiavi vero.
        keyring::set_default_credential_builder(keyring::mock::default_credential_builder());
        builder.plugin(tauri_plugin_wdio_webdriver::init())
    };
    let net = Arc::<line::Net>::default();
    builder
        // Per primo: con l'app già aperta passa gli argomenti a quella e termina.
        .plugin(tauri_plugin_single_instance::init(|app, args, _| {
            arrived(app, cli::request(args.get(1..).unwrap_or_default()));
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .manage(App {
            requests: Mutex::new(cli::request(&args).into_iter().collect()),
            keeper: Arc::new(Keeper::new(net.clone())),
            net,
            ..Default::default()
        })
        .setup(|app| {
            // Da qui in poi è la sola copia aperta.
            diary::watch_panics();
            CRASHED.store(store::dir().is_ok_and(|d| diary::open(&d)), Ordering::SeqCst);
            unlock::start(app.handle());
            let handle = app.handle().clone();
            let net = app.state::<App>().net.clone();
            // L'ultima volta l'app può essersi chiusa prima di togliere ciò che resta delle connessioni eliminate.
            let gone = handle.clone();
            std::thread::spawn(move || {
                sweep(&gone);
                let _ = secrets::all().and_then(|s| s.sweep());
            });
            tauri::async_runtime::spawn(follow_ssh_config(handle.clone()));
            tauri::async_runtime::spawn(async move {
                net.run(|| {
                    let _ = handle.emit("network", ());
                })
                .await
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            unlock::vault_state, unlock::vault_unlock, unlock::vault_dismiss, unlock::vault_lock, unlock::vault_touch, unlock::vault_move,
            unlock::vault_password, unlock::vault_reset, unlock::vault_timing, unlock::managers_list, unlock::reference_get, unlock::reference_set,
            agents::agents_allow, agents::agents_deny, agents::agents_stop, agents::agents_say, agents::agents_cover, agents::agents_setup,
            sessions_list, session_save, sessions_delete, sessions_undo, link_ssh_config, agents_list, conn_info,
            connect, disconnect, prompt_reply,
            keep_list, keep_end, import_read, import_apply, import_undo,
            shell_open, local_open, term_write, term_resize, term_ack, term_close,
            sftp_list, place_info, sftp_mkdir, sftp_rename, sftp_chmod, sftp_delete,
            sftp_read_text, sftp_write_text, past_list, past_text, past_restore, past_usage, past_clear,
            history_add, history_find, history_forget, history_usage,
            checkup_commands, picture_save, picture_list, picture_load, picture_forget, many::checkup_look,
            sftp_transfer, transfer_cancel, transfer_pause, transfer_files, transfer_speed, transfer_end,
            tunnel_start, tunnel_stop, stats,
            tunnels_list, tunnel_keep, tunnel_release, port_free, requests_take, links_enable,
            net_open, vnc_secret, serial_ports, rdp_connect, rdp_do, rdp_close, rdp_open, pipe_write, record_start, record_stop,
            log_start, log_write, log_stop, log_folder,
            shells_list, serial_signal, serial_send,
            keys_list, key_generate, key_install, fleet_cancel,
            many::fleet_run, many::stream_ack, many::pool_close, many::fleet_save, many::fleet_saved, many::fleet_load, many::fleet_delete,
            many::log_sources, many::log_clock, many::log_follow, many::replay_step, safe::safe_check, safe::safe_files, safe::safe_run,
            identities_list, identity_save, identity_delete,
            devices::devices_status, devices::devices_find, devices::devices_start, devices::devices_stop, devices::devices_passwords, devices::devices_sync,
            team::team_list, team::team_save, team::team_remove, team::team_check, team::team_apply,
            admin::admin_forget, admin::admin_list, admin::admin_change, admin::admin_read_text, admin::admin_write_text, admin::admin_log,
            sessions_update, probe, local_list, server_read, server_act, open_local,
            sync_plan, sync_run, edit_external, edit_force, server_usage, server_find, server_grep, open_link,
            set_language, drag_dir, drag_out, data_load, data_save, sessions_export, licenses,
            backup_check, backup_list, backup_preview, backup_restore, export_all, import_preview, import_all,
            diary_crashed, diary_add, diary_read, diary_clear,
            ai_status, ai_download, ai_pause, ai_delete, ai_ask, ai_stop, ai_close, text_export, update_look,
            x11_status, x11_start, x11_try
        ])
        .build(tauri::generate_context!())
        .expect("avvio di Shellhen non riuscito")
        .run(|_app, _event| {
            if matches!(_event, tauri::RunEvent::Exit) {
                // In qualunque modo si esca, i comandi della Flotta e degli agenti non restano accesi sui server.
                let (app, limit) = (_app.state::<App>(), std::time::Duration::from_secs(3));
                // I luoghi di soli file tolgono ciò che un caricamento a metà ha lasciato.
                let places: Vec<_> = app.conns.lock().unwrap().values().map(|o| o.conn.clone()).filter(|c| c.place.is_some()).collect();
                tauri::async_runtime::block_on(async {
                    let close = tokio::time::timeout(limit, put::all(places.iter().map(|c| c.disconnect()).collect()));
                    let _ = tokio::join!(app.jobs.stop(None, limit), app.guests.stop(limit), close);
                });
                diary::close();
            }
            // macOS consegna i collegamenti così, non come argomenti.
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Opened { urls } = _event {
                urls.iter().for_each(|u| arrived(_app, Some(cli::link(u.as_str()))));
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn una_modifica_non_cancella_quella_di_un_altra_copia() {
        let base = Session { id: "1".into(), name: "web".into(), ..Default::default() };
        let new = Session { favorite: true, ..base.clone() };
        let disk = Session { notes: "scritte altrove".into(), ..base.clone() };
        let s = merge_session(Some(&base), new, &disk).unwrap();
        assert_eq!((s.favorite, s.notes.as_str()), (true, "scritte altrove"));
    }

    #[test]
    fn statistiche_linux() {
        let s = parse_stats(
            "0.50 0.1 0.2 1/2 3\nMemTotal:  1000 kB\nMemAvailable: 400 kB\nCPUS 4\n/dev/sda1 9 4 5 45% /\n",
        )
        .unwrap();
        assert_eq!((s.cpus, s.mem_used, s.mem_total, s.disk.as_str()), (4, 600 * 1024, 1000 * 1024, "45%"));
        assert!(parse_stats("CPUS\n/dev/disk 1 2 3 4% /\n").is_none());
    }
}
