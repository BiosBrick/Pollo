//! Comandi esposti all'interfaccia.

#[cfg_attr(not(unix), allow(dead_code, unused_imports))]
pub mod ai;
pub mod files;
pub mod keys;
pub mod net;
pub mod record;
pub mod server;
pub mod ssh;
pub mod store;
pub mod sync;
pub mod term;
pub mod tunnel;
pub mod x11;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::ipc::{Channel, InvokeBody, InvokeResponseBody, Request};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::{oneshot, Notify, Semaphore};

use files::Progress;
use ssh::{err, Answer, Ask, Conn, Env, Hop, Res};
use store::Session;
use term::{Term, TermCmd, TermOut};
use tunnel::{Tunnel, TunnelSpec};

type Map<T> = Mutex<HashMap<String, T>>;

struct OpenConn {
    conn: Arc<Conn>,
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
    fleets: Map<Arc<Notify>>,
    prompts: Map<oneshot::Sender<Option<Answer>>>,
    transfers: Map<Arc<AtomicBool>>,
    /// Modifiche esterne in conflitto che l'utente ha scelto di forzare.
    forced: Map<Arc<AtomicBool>>,
    store: Mutex<()>,
    ai: ai::Ai,
}

impl App {
    fn conn(&self, id: &str) -> Res<Arc<Conn>> {
        let conns = self.conns.lock().unwrap();
        conns.get(id).map(|c| c.conn.clone()).ok_or_else(|| "Connessione chiusa".into())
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

/// `secret`: assente = invariato, vuoto = elimina, altrimenti salva.
#[tauri::command(async)]
fn session_save(app: State<App>, mut session: Session, secret: Option<String>) -> Res<Session> {
    let _guard = app.store.lock().unwrap();
    let path = store::file()?;
    let mut all = store::load(&path)?;
    if session.id.is_empty() {
        session.id = new_id();
    }
    match all.iter_mut().find(|s| s.id == session.id) {
        Some(s) => *s = session.clone(),
        None => all.push(session.clone()),
    }
    store::save(&path, &all)?;
    match secret.as_deref() {
        None => {}
        Some("") => store::delete_secret(&session.id)?,
        Some(s) => store::set_secret(&session.id, s)?,
    }
    Ok(session)
}

#[tauri::command(async)]
fn session_delete(app: State<App>, id: String) -> Res<()> {
    let _guard = app.store.lock().unwrap();
    let path = store::file()?;
    let mut all = store::load(&path)?;
    all.retain(|s| s.id != id);
    store::save(&path, &all)?;
    store::delete_secret(&id)
}

/// Aggiorna più sessioni in una volta sola (tag, cartelle, preferiti…).
#[tauri::command(async)]
fn sessions_update(app: State<App>, sessions: Vec<Session>) -> Res<()> {
    let _guard = app.store.lock().unwrap();
    let path = store::file()?;
    let mut all = store::load(&path)?;
    for s in sessions {
        if let Some(old) = all.iter_mut().find(|o| o.id == s.id) {
            *old = s;
        }
    }
    store::save(&path, &all)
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

/// Importa da ~/.ssh/config gli host non ancora presenti.
#[tauri::command(async)]
fn import_ssh_config(app: State<App>) -> Res<usize> {
    let _guard = app.store.lock().unwrap();
    let text = std::fs::read_to_string(ssh::expand_home("~/.ssh/config"))
        .map_err(|e| format!("~/.ssh/config: {e}"))?;
    let user = std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_default();
    let path = store::file()?;
    let mut all = store::load(&path)?;
    let mut found = store::parse_ssh_config(&text, &user);
    // Un host già importato mantiene il suo id: i nuovi jump devono puntare lì.
    let mut renamed = HashMap::new();
    found.retain(|s| match all.iter().find(|a| a.name == s.name && a.folder == s.folder) {
        Some(a) => {
            renamed.insert(s.id.clone(), a.id.clone());
            false
        }
        None => true,
    });
    for s in &mut found {
        if let Some(id) = renamed.get(&s.jump) {
            s.jump = id.clone();
        }
    }
    let n = found.len();
    all.extend(found);
    store::save(&path, &all)?;
    Ok(n)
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
    Env {
        ask: asker(handle.clone(), conn_id.into()),
        known_hosts: ssh::expand_home("~/.ssh/known_hosts"),
        use_agent: true,
        notice: Arc::new(move |m| {
            let _ = app.emit("notice", m);
        }),
    }
}

/// Salti SSH da percorrere, con i segreti salvati. Per gli altri protocolli
/// solo i jump host: può essere vuoto.
async fn hops(session: Session) -> Res<Vec<Hop>> {
    let ssh = session.is_ssh();
    let mut chain = store::chain(session, &store::load(&store::file()?)?)?;
    if !ssh {
        chain.pop();
    }
    // Il portachiavi può mostrare una finestra di sistema: fuori dal runtime.
    tokio::task::spawn_blocking(move || {
        chain
            .into_iter()
            .map(|session| Hop { secret: store::secret(&session.id), session })
            .collect()
    })
    .await
    .map_err(err)
}

#[tauri::command]
fn prompt_reply(app: State<App>, id: String, answer: Option<Answer>) {
    if let Some(tx) = app.prompts.lock().unwrap().remove(&id) {
        let _ = tx.send(answer);
    }
}

#[tauri::command]
async fn connect(handle: AppHandle, app: State<'_, App>, conn_id: String, session: Session) -> Res<()> {
    let hops = hops(session).await?;
    if hops.is_empty() {
        return Ok(());
    }
    let env = env(&handle, &conn_id);
    let cancel = Arc::new(Notify::new());
    app.connecting.lock().unwrap().insert(conn_id.clone(), cancel.clone());
    let result = tokio::select! {
        r = ssh::connect(hops, env) => r,
        _ = cancel.notified() => Err("Connessione annullata".into()),
    };
    app.connecting.lock().unwrap().remove(&conn_id);
    let conn = result?;
    let remember = std::mem::take(&mut *conn.remember.lock().unwrap());
    if !remember.is_empty() {
        let saved = tokio::task::spawn_blocking(move || {
            remember.iter().try_for_each(|(id, s)| store::set_secret(id, s))
        })
        .await
        .map_err(err)?;
        if let Err(e) = saved {
            let _ = handle.emit("notice", format!("Password non salvata. {e}"));
        }
    }
    let weak = Arc::downgrade(&conn);
    app.conns
        .lock()
        .unwrap()
        .insert(conn_id.clone(), OpenConn { conn, tunnels: HashMap::new() });
    // Chi non ha un terminale aperto non si accorgerebbe della caduta.
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            let Some(conn) = weak.upgrade() else { return };
            if conn.handle.is_closed() {
                // Se l'ha chiusa l'utente non c'è più nulla da avvisare.
                if handle.state::<App>().conns.lock().unwrap().contains_key(&conn_id) {
                    let _ = handle.emit("closed", &conn_id);
                }
                return;
            }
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
            TermOut::Exit(r) => InvokeResponseBody::Json(serde_json::json!({ "exit": r }).to_string()),
        });
    }
}

#[tauri::command]
async fn shell_open(
    app: State<'_, App>,
    conn_id: String,
    term_id: String,
    cols: u32,
    rows: u32,
    on_output: Channel<InvokeResponseBody>,
) -> Res<()> {
    let rec = record::Slot::default();
    let term = app.conn(&conn_id)?.shell(cols, rows, output(on_output, rec.clone())).await?;
    app.terms.lock().unwrap().insert(term_id, OpenTerm { term, rec });
    Ok(())
}

#[tauri::command]
async fn local_open(
    app: State<'_, App>,
    term_id: String,
    cols: u32,
    rows: u32,
    on_output: Channel<InvokeResponseBody>,
) -> Res<()> {
    let rec = record::Slot::default();
    let term = term::local(cols, rows, output(on_output, rec.clone()))?;
    app.terms.lock().unwrap().insert(term_id, OpenTerm { term, rec });
    Ok(())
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
        net::serial(&session.host, session.baud, out)?
    } else {
        let via = if session.jump.is_empty() { None } else { Some(app.conn(&conn_id)?) };
        let stream = net::dial(via, &session.host, session.port).await?;
        match session.protocol.as_str() {
            "telnet" => net::telnet(stream, cols, rows, out),
            "vnc" => net::raw(stream, out),
            p => return Err(format!("Protocollo sconosciuto: {p}")),
        }
    };
    app.terms.lock().unwrap().insert(term_id, OpenTerm { term, rec });
    Ok(())
}

#[tauri::command(async)]
fn serial_ports() -> Res<Vec<String>> {
    net::serial_ports()
}

/// Password VNC salvata: solo VNC la verifica nell'interfaccia, i segreti SSH
/// non escono mai dal motore.
#[tauri::command(async)]
fn vnc_secret(id: String) -> Res<Option<String>> {
    let all = store::load(&store::file()?)?;
    let vnc = all.iter().any(|s| s.id == id && s.protocol == "vnc");
    Ok(if vnc { store::secret(&id) } else { None })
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
async fn sftp_read_text(app: State<'_, App>, conn_id: String, path: String) -> Res<String> {
    files::read_text(&*app.conn(&conn_id)?, &path).await
}

#[tauri::command]
async fn sftp_write_text(app: State<'_, App>, conn_id: String, path: String, text: String) -> Res<()> {
    files::write_text(&*app.conn(&conn_id)?, &path, &text).await
}

#[tauri::command]
async fn sftp_transfer(
    app: State<'_, App>,
    conn_id: String,
    id: String,
    upload: bool,
    paths: Vec<String>,
    dest: String,
    on_progress: Channel<Progress>,
) -> Res<Progress> {
    let conn = app.conn(&conn_id)?;
    let cancel = Arc::new(AtomicBool::new(false));
    app.transfers.lock().unwrap().insert(id.clone(), cancel.clone());
    let report = move |p: Progress| {
        let _ = on_progress.send(p);
    };
    let result = if upload {
        let paths: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
        files::upload(&conn, &paths, &dest, &cancel, &report).await
    } else {
        files::download(&conn, &paths, &PathBuf::from(dest), &cancel, &report).await
    };
    app.transfers.lock().unwrap().remove(&id);
    result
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

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn sync_run(
    app: State<'_, App>,
    conn_id: String,
    id: String,
    local: String,
    remote: String,
    upload: bool,
    paths: Vec<String>,
    on_progress: Channel<Progress>,
) -> Res<Progress> {
    let conn = app.conn(&conn_id)?;
    let cancel = Arc::new(AtomicBool::new(false));
    app.transfers.lock().unwrap().insert(id.clone(), cancel.clone());
    let report = move |p: Progress| {
        let _ = on_progress.send(p);
    };
    let result = sync::run(&conn, &local, &remote, upload, &paths, &cancel, &report).await;
    app.transfers.lock().unwrap().remove(&id);
    result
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
    if let Some(t) = t {
        tunnel::stop(&conn, t).await;
    }
    Ok(())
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

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct FleetEvent {
    session_id: String,
    /// "connecting", "running", "done" oppure "error"
    state: &'static str,
    code: Option<u32>,
    output: String,
}

/// Esegue un comando su più server, al massimo 8 alla volta.
#[tauri::command]
async fn fleet_run(
    handle: AppHandle,
    app: State<'_, App>,
    run_id: String,
    sessions: Vec<Session>,
    command: String,
    timeout_secs: u64,
    on_event: Channel<FleetEvent>,
) -> Res<()> {
    let cancel = Arc::new(Notify::new());
    app.fleets.lock().unwrap().insert(run_id.clone(), cancel.clone());
    let slots = Arc::new(Semaphore::new(8));
    let mut tasks = tokio::task::JoinSet::new();
    for session in sessions {
        let (slots, command, ch) = (slots.clone(), command.clone(), on_event.clone());
        let env = env(&handle, &run_id);
        tasks.spawn(async move {
            let id = session.id.clone();
            let send = |state, code, output| {
                let _ = ch.send(FleetEvent { session_id: id.clone(), state, code, output });
            };
            let Ok(_slot) = slots.acquire_owned().await else { return };
            send("connecting", None, String::new());
            let result = async {
                let conn = ssh::connect(hops(session).await?, env).await?;
                send("running", None, String::new());
                let limit = std::time::Duration::from_secs(timeout_secs.clamp(1, 3600));
                let r = tokio::time::timeout(limit, conn.exec_full(&command)).await;
                conn.disconnect().await;
                r.map_err(|_| format!("Tempo scaduto dopo {timeout_secs} secondi"))?
            }
            .await;
            match result {
                Ok((out, code)) => send("done", code, out),
                Err(e) => send("error", None, e),
            }
        });
    }
    tokio::select! {
        _ = async { while tasks.join_next().await.is_some() {} } => {}
        _ = cancel.notified() => tasks.shutdown().await,
    }
    app.fleets.lock().unwrap().remove(&run_id);
    Ok(())
}

#[tauri::command]
fn fleet_cancel(app: State<App>, run_id: String) {
    if let Some(c) = app.fleets.lock().unwrap().get(&run_id) {
        c.notify_one();
    }
}

// ---- dati dell'interfaccia ----

fn data_file(name: &str) -> Res<PathBuf> {
    match name {
        "recipes" | "workspace" | "usage" | "recordings" => Ok(store::dir()?.join(format!("{name}.json"))),
        _ => Err("Nome non valido".into()),
    }
}

#[tauri::command(async)]
fn data_load(name: String) -> Res<Option<serde_json::Value>> {
    match std::fs::read(data_file(&name)?) {
        Ok(b) => serde_json::from_slice(&b).map(Some).map_err(|e| format!("{name}: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(err(e)),
    }
}

#[tauri::command(async)]
fn data_save(app: State<App>, name: String, value: serde_json::Value) -> Res<()> {
    let _guard = app.store.lock().unwrap();
    store::write(&data_file(&name)?, &serde_json::to_vec_pretty(&value).map_err(err)?)
}

/// Esporta le sessioni. Password e passphrase restano nel portachiavi.
#[tauri::command(async)]
fn sessions_export(path: PathBuf) -> Res<usize> {
    let all = store::load(&store::file()?)?;
    store::write(&path, &serde_json::to_vec_pretty(&all).map_err(err)?)?;
    Ok(all.len())
}

#[tauri::command(async)]
fn sessions_import(app: State<App>, path: PathBuf) -> Res<usize> {
    let _guard = app.store.lock().unwrap();
    let new = store::load(&path)?;
    let file = store::file()?;
    let mut all = store::load(&file)?;
    let n = store::merge(&mut all, new);
    store::save(&file, &all)?;
    Ok(n)
}

/// Licenze del software di terze parti incluso.
#[tauri::command(async)]
fn licenses(app: AppHandle) -> String {
    let engine = app.path().resource_dir().ok().and_then(|d| std::fs::read_to_string(d.join("engine/LICENZE-MOTORE.txt")).ok());
    [include_str!("../../LICENZE-TERZE-PARTI.txt"), &engine.unwrap_or_default()].join("\n")
}

// ---- AI sul computer ----

fn ai_engine(app: &AppHandle) -> PathBuf {
    app.path().resource_dir().unwrap_or_default().join("engine/shellhen-ai")
}

#[tauri::command]
fn ai_status(handle: AppHandle, app: State<App>) -> Res<ai::Status> {
    Ok(app.ai.status(&ai::folder()?, ai_engine(&handle).exists()))
}

#[tauri::command]
async fn ai_download(app: State<'_, App>) -> Res<()> {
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
    store::write(&path, text.as_bytes())
}

// ---- server ----

#[tauri::command]
async fn server_read(app: State<'_, App>, conn_id: String, what: String) -> Res<String> {
    server::read(&*app.conn(&conn_id)?, &what).await
}

#[tauri::command]
async fn server_act(app: State<'_, App>, conn_id: String, kind: String, target: String, action: String) -> Res<()> {
    server::act(&*app.conn(&conn_id)?, &kind, &target, &action).await
}

#[tauri::command]
async fn server_usage(app: State<'_, App>, conn_id: String, path: String) -> Res<String> {
    server::usage(&*app.conn(&conn_id)?, &path).await
}

#[tauri::command]
async fn server_find(app: State<'_, App>, conn_id: String, path: String, text: String) -> Res<Vec<String>> {
    server::find(&*app.conn(&conn_id)?, &path, &text).await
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
    let total = field("MemTotal:")?;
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
fn mac_menu(app: &AppHandle, english: bool) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{MenuBuilder, MenuItemBuilder, SubmenuBuilder};
    let t = |it: &'static str, en: &'static str| if english { en } else { it };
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
fn set_language(app: AppHandle, english: bool) -> Res<()> {
    #[cfg(target_os = "macos")]
    app.set_menu(mac_menu(&app, english).map_err(err)?).map_err(err)?;
    #[cfg(not(target_os = "macos"))]
    let _ = (app, english);
    Ok(())
}

pub fn run() {
    if let Ok(root) = drag_root() {
        drag_clean(&root);
    }
    let builder = tauri::Builder::default();
    #[cfg(target_os = "macos")]
    let builder = builder.menu(|app| mac_menu(app, false)).on_menu_event(|app, e| {
        if e.id() == "quit" {
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.close();
            }
        }
    });
    builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .manage(App::default())
        .invoke_handler(tauri::generate_handler![
            sessions_list, session_save, session_delete, import_ssh_config,
            connect, disconnect, prompt_reply,
            shell_open, local_open, term_write, term_resize, term_ack, term_close,
            sftp_list, sftp_mkdir, sftp_rename, sftp_chmod, sftp_delete,
            sftp_read_text, sftp_write_text, sftp_transfer, transfer_cancel,
            tunnel_start, tunnel_stop, stats,
            net_open, vnc_secret, serial_ports, rdp_open, pipe_write, record_start, record_stop,
            keys_list, key_generate, key_install, fleet_run, fleet_cancel,
            sessions_update, probe, local_list, server_read, server_act, open_local,
            sync_plan, sync_run, edit_external, edit_force, server_usage, server_find, open_link,
            set_language, drag_dir, drag_out, data_load, data_save, sessions_export, sessions_import, licenses,
            ai_status, ai_download, ai_pause, ai_delete, ai_ask, ai_stop, ai_close, text_export
        ])
        .run(tauri::generate_context!())
        .expect("avvio di Shellhen non riuscito");
}

#[cfg(test)]
mod tests {
    use super::*;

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
