//! Comandi di Flotta e log: lavorano su molti server con connessioni condivise.

use std::time::Duration;

use super::*;

/// Per chi è una connessione.
#[derive(Clone)]
pub(crate) struct For {
    /// La scheda finché la quale resta aperta.
    pub owner: String,
    /// A chi vanno le domande.
    pub ask: String,
    /// C'è qualcuno che può rispondere?
    pub attended: bool,
}

/// La connessione a una sessione salvata, tenuta da parte per Flotta e log. Mai quella di una
/// scheda: chiudendola si interromperebbe il lavoro. `spare`: la prima o una delle successive,
/// quando le precedenti non accettano altri canali.
async fn shared(handle: AppHandle, who: For, session: Session, spare: usize) -> Res<Arc<Conn>> {
    let app = handle.state::<App>();
    let id = session.id.clone();
    let route = past::address(&road(session.clone())?);
    let key = pool::key(&id, &route, spare);
    let h = handle.clone();
    if app.jobs.closed(&who.owner) {
        return Err("Connessione annullata".into());
    }
    app.pool.get(&who.owner, &key, dial(h, who.clone(), session, route)).await
}

pub(crate) async fn dial(h: AppHandle, who: For, session: Session, route: String) -> Res<Arc<Conn>> {
    let id = session.id.clone();
    let mut env = env(&h, &who.ask);
    // Nessuno guarda ogni singola connessione: una chiave cambiata si rifiuta e basta.
    // Una password già scritta e accettata vale ancora.
    (env.mode.automatic, env.mode.again) = (true, true);
    let asked = if who.attended { Arc::default() } else { tunnel::alone(&mut env) };
    let (hops, own) = owned_road(session)?;
    own_secrets(own.clone(), &mut env);
    let conn = ssh::connect(hops, env)
        .await
        .map_err(|e| if asked.load(Ordering::Relaxed) { "Serve una tua risposta: password, codice o chiave del server".into() } else { e })?;
    save_secrets(&h, &conn, &own).await?;
    let _ = conn.past.set(past::Past { dir: store::dir()?, id, address: route, key: unlock::key(&h) });
    // Chiude la connessione se il server non risponde più: chi la usa se ne accorge.
    tauri::async_runtime::spawn(line::watch(Arc::downgrade(&conn), h.state::<App>().net.clone(), |_| {}));
    Ok(conn)
}

/// Una connessione tutta nuova, che nessun altro usa: dimostra che si riesce ancora a entrare.
pub(crate) async fn fresh(handle: AppHandle, ask: String, session: Session) -> Res<Arc<Conn>> {
    let route = past::address(&road(session.clone())?);
    dial(handle, For { owner: String::new(), ask, attended: true }, session, route).await
}

/// Una connessione che resta aperta finché `owner` non chiude, per leggere e scrivere più volte.
pub(crate) async fn held(handle: AppHandle, owner: String, session: Session) -> Res<Arc<Conn>> {
    shared(handle, For { ask: owner.clone(), owner, attended: true }, session, 0).await
}

/// Come aprire le connessioni di una sessione, dalla prima in poi.
fn opener(handle: AppHandle, who: For, session: Session) -> fleet::OpenFn {
    Box::new(move |spare| Box::pin(shared(handle.clone(), who.clone(), session.clone(), spare)))
}

/// La pagina ha finito con l'ultimo invio.
#[tauri::command]
pub fn stream_ack(app: State<App>, run_id: String) {
    app.jobs.ack(&run_id);
}

/// La scheda si è chiusa: i suoi lavori si fermano, poi le connessioni non servono più.
#[tauri::command]
pub async fn pool_close(app: State<'_, App>, owner: String) -> Res<()> {
    app.jobs.stop(Some(&owner), Duration::from_secs(10)).await;
    let mine = format!("{owner} ");
    app.replays.lock().unwrap().retain(|k, _| !k.starts_with(&mine));
    app.pool.release(&owner).await;
    Ok(())
}

/// Esegue un lavoro su più server, un'ondata dopo l'altra. `spare`: errori accettati
/// dopo la prima ondata; assente = non fermarsi mai.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn fleet_run(
    handle: AppHandle,
    app: State<'_, App>,
    run_id: String,
    owner: String,
    waves: Vec<Vec<Session>>,
    job: fleet::Job,
    timeout_secs: u64,
    spare: Option<usize>,
    on_event: Channel<Vec<fleet::Event>>,
) -> Res<()> {
    let mut run = app.jobs.start(&owner, &run_id);
    let busy = run.busy.take();
    let ids: Vec<Vec<String>> = waves.iter().map(|w| w.iter().map(|s| s.id.clone()).collect()).collect();
    let sessions: HashMap<String, Session> = waves.into_iter().flatten().map(|s| (s.id.clone(), s)).collect();
    let board = Arc::new(fleet::Board::new(ids.concat()));
    let who = For { owner, ask: run_id, attended: true };
    let seconds = timeout_secs.clamp(1, 3600);
    let each = |id: String| -> ssh::BoxFut<bool> {
        let (handle, who, board, job, stop, speed) = (handle.clone(), who.clone(), board.clone(), job.clone(), run.stop.clone(), app.speed.clone());
        let session = sessions[&id].clone();
        Box::pin(async move {
            board.state(&id, "connecting");
            let label = if session.name.is_empty() { session.host.clone() } else { session.name.clone() };
            let r = fleet::work(opener(handle, who, session), job, &label, speed, seconds, stop, || board.state(&id, "running"), |d| board.push(&id, d)).await;
            board.end(&id, r)
        })
    };
    let work = async {
        fleet::waves(ids, spare, &board, &run.stop, each).await;
        // Una pagina che non risponde più può ritardare la consegna, ma sui server è finita.
        drop(busy);
    };
    board.deliver(&run.pace, |e| drop(on_event.send(e)), work).await;
    Ok(())
}

#[tauri::command(async)]
pub fn fleet_save(summary: serde_json::Value, run: serde_json::Value) -> Res<String> {
    fleet::save(&store::dir()?, &summary, &run)
}

#[tauri::command(async)]
pub fn fleet_saved() -> Res<HashMap<String, serde_json::Value>> {
    Ok(fleet::saved(&store::dir()?))
}

#[tauri::command(async)]
pub fn fleet_load(id: String) -> Res<serde_json::Value> {
    fleet::load(&store::dir()?, &id)
}

#[tauri::command(async)]
pub fn fleet_delete(id: String) -> Res<()> {
    fleet::delete(&store::dir()?, &id)
}

/// Guarda lo stato di un server, senza cambiare nulla. Si ferma con `fleet_cancel`.
/// `raised`: come amministratore, per vedere anche ciò che il proprio utente non può leggere.
#[tauri::command]
pub async fn checkup_look(handle: AppHandle, app: State<'_, App>, run_id: String, owner: String, session: Session, raised: bool) -> Res<Vec<checkup::Answer>> {
    let run = app.jobs.start(&owner, &run_id);
    let (open, halt) = (opener(handle, For { ask: owner.clone(), owner, attended: true }, session), run.stop.clone());
    // Ci si può fermare anche mentre si apre la connessione. Dopo ci pensa `look`, che ferma il comando sul server.
    let open: fleet::OpenFn = Box::new(move |spare| {
        let (conn, mut halt) = (open(spare), halt.clone());
        Box::pin(async move { tokio::select! { c = conn => c, _ = flow::stopped(&mut halt) => Err(fleet::STOPPED.into()) } })
    });
    pool::roomy(&open, |c| {
        let mut stop = run.stop.clone();
        async move { checkup::look(&c, raised, &mut stop).await }
    })
    .await
}

/// Che cosa si può seguire su un server.
#[derive(Serialize)]
pub struct Sources {
    services: Option<server::Data>,
    containers: Option<server::Data>,
    files: Vec<String>,
}

#[tauri::command]
pub async fn log_sources(handle: AppHandle, owner: String, session: Session) -> Res<Sources> {
    let open = opener(handle, For { ask: owner.clone(), owner, attended: true }, session);
    let services = pool::roomy(&open, |c| async move { server::read(&c, "services", false).await }).await;
    let containers = pool::roomy(&open, |c| async move { server::read(&c, "containers", false).await }).await;
    let files = pool::roomy(&open, |c| async move { logs::files(&c).await }).await;
    // Un elenco vuoto senza spiegazioni farebbe credere che non ci siano log.
    let files = if services.is_err() && containers.is_err() { files? } else { files.unwrap_or_default() };
    Ok(Sources { services: services.ok(), containers: containers.ok(), files })
}

#[tauri::command]
pub async fn log_clock(handle: AppHandle, owner: String, session: Session, attended: bool) -> Res<logs::Clock> {
    let open = opener(handle, For { ask: owner.clone(), owner, attended }, session);
    pool::roomy(&open, |c| async move { logs::clock(&c).await }).await
}

/// Segue un log finché non finisce o si chiama `fleet_cancel`.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn log_follow(
    handle: AppHandle,
    app: State<'_, App>,
    run_id: String,
    owner: String,
    session: Session,
    kind: logs::Kind,
    name: String,
    lines: u32,
    since: Option<f64>,
    attended: bool,
    on_batch: Channel<logs::Batch>,
) -> Res<logs::End> {
    let run = app.jobs.start(&owner, &run_id);
    let who = For { ask: owner.clone(), owner, attended };
    let mut stop = run.stop.clone();
    let open = opener(handle, who, session);
    let ch = tokio::select! {
        c = pool::roomy(&open, |c| async move { c.channel().await }) => c?,
        _ = flow::stopped(&mut stop) => return Ok(logs::End { why: "stopped", text: String::new() }),
    };
    logs::follow(ch, kind, &name, lines, since, &run.pace, run.stop.clone(), |b| drop(on_batch.send(b))).await
}

/// Un passo di una guida su un server, nella shell dei passi precedenti.
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn replay_step(handle: AppHandle, app: State<'_, App>, run_id: String, owner: String, session: Session, command: String, timeout_secs: u64, on_event: Channel<Vec<fleet::Event>>) -> Res<()> {
    let mut run = app.jobs.start(&owner, &run_id);
    let busy = run.busy.take();
    let id = session.id.clone();
    let board = fleet::Board::new([id.clone()]);
    let slot = app.replays.lock().unwrap().entry(format!("{owner} {id}")).or_default().clone();
    let open = opener(handle, For { owner, ask: run_id, attended: true }, session);
    let pace = run.pace.clone();
    let work = async {
        board.state(&id, "connecting");
        let start = || board.state(&id, "running");
        let asking = |yes| board.state(&id, if yes { "asking" } else { "running" });
        let r = replay::step(&mut *slot.lock().await, &open, &command, timeout_secs.clamp(1, 86400), &mut run.stop, start, asking, |d| board.push(&id, d)).await;
        board.end(&id, r);
        // Una pagina che non risponde più può ritardare la consegna, ma sul server è finita.
        drop(busy);
    };
    board.deliver(&pace, |e| drop(on_event.send(e)), work).await;
    Ok(())
}
