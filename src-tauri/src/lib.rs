//! Comandi esposti all'interfaccia.

pub mod files;
pub mod ssh;
pub mod store;
pub mod term;
pub mod tunnel;

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::{oneshot, Notify};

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

#[derive(Default)]
struct App {
    conns: Map<OpenConn>,
    connecting: Map<Arc<Notify>>,
    terms: Map<Term>,
    prompts: Map<oneshot::Sender<Option<Answer>>>,
    transfers: Map<Arc<AtomicBool>>,
    store: Mutex<()>,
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

#[tauri::command]
fn prompt_reply(app: State<App>, id: String, answer: Option<Answer>) {
    if let Some(tx) = app.prompts.lock().unwrap().remove(&id) {
        let _ = tx.send(answer);
    }
}

#[tauri::command]
async fn connect(handle: AppHandle, app: State<'_, App>, conn_id: String, session: Session) -> Res<()> {
    let all = store::load(&store::file()?)?;
    let sessions = store::chain(session, &all)?;
    // Il portachiavi può mostrare una finestra di sistema: fuori dal runtime.
    let hops = tokio::task::spawn_blocking(move || {
        sessions
            .into_iter()
            .map(|session| Hop { secret: store::secret(&session.id), session })
            .collect()
    })
    .await
    .map_err(err)?;
    let env = Env {
        ask: asker(handle.clone(), conn_id.clone()),
        known_hosts: ssh::expand_home("~/.ssh/known_hosts"),
        use_agent: true,
    };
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
    app.conns
        .lock()
        .unwrap()
        .insert(conn_id, OpenConn { conn, tunnels: HashMap::new() });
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

fn output(ch: Channel<InvokeResponseBody>) -> impl Fn(TermOut) + Send + 'static {
    move |o| {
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
    let term = app.conn(&conn_id)?.shell(cols, rows, output(on_output)).await?;
    app.terms.lock().unwrap().insert(term_id, term);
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
    let term = term::local(cols, rows, output(on_output))?;
    app.terms.lock().unwrap().insert(term_id, term);
    Ok(())
}

#[tauri::command]
fn term_write(app: State<App>, ids: Vec<String>, data: String) {
    let terms = app.terms.lock().unwrap();
    for t in ids.iter().filter_map(|id| terms.get(id)) {
        let _ = t.tx.send(TermCmd::Data(data.clone().into_bytes()));
    }
}

#[tauri::command]
fn term_resize(app: State<App>, id: String, cols: u32, rows: u32) {
    if let Some(t) = app.terms.lock().unwrap().get(&id) {
        let _ = t.tx.send(TermCmd::Resize(cols, rows));
    }
}

#[tauri::command]
fn term_ack(app: State<App>, id: String, bytes: usize) {
    if let Some(t) = app.terms.lock().unwrap().get(&id) {
        t.flow.ack(bytes);
    }
}

#[tauri::command]
fn term_close(app: State<App>, id: String) {
    if let Some(t) = app.terms.lock().unwrap().remove(&id) {
        t.close();
    }
}

// ---- file ----

#[tauri::command]
async fn sftp_list(app: State<'_, App>, conn_id: String, path: String) -> Res<files::Listing> {
    files::list(&*app.conn(&conn_id)?, &path).await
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

#[tauri::command]
fn transfer_cancel(app: State<App>, id: String) {
    if let Some(c) = app.transfers.lock().unwrap().get(&id) {
        c.store(true, Ordering::Relaxed);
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
fn mac_menu(app: &AppHandle) -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
    use tauri::menu::{MenuBuilder, SubmenuBuilder};
    let main = SubmenuBuilder::new(app, "PolloSsh")
        .about(None)
        .separator()
        .hide()
        .hide_others()
        .show_all()
        .separator()
        .quit()
        .build()?;
    let edit = SubmenuBuilder::new(app, "Modifica")
        .undo()
        .redo()
        .separator()
        .cut()
        .copy()
        .paste()
        .select_all()
        .build()?;
    let window = SubmenuBuilder::new(app, "Finestra").minimize().fullscreen().build()?;
    MenuBuilder::new(app).items(&[&main, &edit, &window]).build()
}

pub fn run() {
    let builder = tauri::Builder::default();
    #[cfg(target_os = "macos")]
    let builder = builder.menu(mac_menu);
    builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_clipboard_manager::init())
        .manage(App::default())
        .invoke_handler(tauri::generate_handler![
            sessions_list, session_save, session_delete, import_ssh_config,
            connect, disconnect, prompt_reply,
            shell_open, local_open, term_write, term_resize, term_ack, term_close,
            sftp_list, sftp_mkdir, sftp_rename, sftp_chmod, sftp_delete,
            sftp_read_text, sftp_write_text, sftp_transfer, transfer_cancel,
            tunnel_start, tunnel_stop, stats
        ])
        .run(tauri::generate_context!())
        .expect("avvio di PolloSsh non riuscito");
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
