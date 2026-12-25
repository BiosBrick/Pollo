//! Cassaforte e gestori di password, visti dall'app: chi ha bisogno di un segreto e la trova bloccata
//! fa comparire la domanda e aspetta. Le regole sono in `secrets.rs`.

use std::time::Duration;

use tokio::sync::watch;
use zeroize::Zeroizing;

use super::*;
use crate::managers::{self, Reference};
use crate::secrets::{self, Moved, Place, LOCKED};
use crate::ssh::Need;

/// Quante volte la persona ha detto "non ora". Cambia anche quando si sblocca, per svegliare chi aspetta.
#[derive(Default)]
pub struct Gate(watch::Sender<u64>);

fn tell(handle: &AppHandle) {
    if let Ok(s) = secrets::all().and_then(|s| s.state()) {
        let _ = handle.emit("vault", s);
    }
}

/// Aspetta che la cassaforte sia aperta, chiedendolo alla persona se serve.
pub async fn open(handle: &AppHandle) -> Res<()> {
    let app = handle.state::<App>();
    let mut news = app.gate.0.subscribe();
    let refused = *news.borrow_and_update();
    while secrets::all()?.locked()? {
        let _ = handle.emit("unlock", ());
        news.changed().await.map_err(err)?;
        if *news.borrow_and_update() != refused {
            return Err(LOCKED.into());
        }
    }
    Ok(())
}

/// Come [`open`], per i comandi che non sono asincroni. Va chiamata prima di cambiare qualcosa.
pub fn ready(handle: &AppHandle) -> Res<()> {
    if !secrets::all()?.locked()? {
        return Ok(());
    }
    tokio::task::block_in_place(|| tauri::async_runtime::block_on(open(handle)))
}

/// La chiave di versioni, cronologia e ritratti. Chi salva un file con un altro programma può non
/// vedere la domanda: dopo un minuto il file si salva lo stesso, senza versione e con un avviso.
pub fn key(handle: &AppHandle) -> Arc<dyn Fn() -> Res<past::Key> + Send + Sync> {
    let h = handle.clone();
    Arc::new(move || {
        if secrets::all()?.locked()? {
            let wait = async { tokio::time::timeout(Duration::from_secs(60), open(&h)).await.unwrap_or(Err(LOCKED.into())) };
            tokio::task::block_in_place(|| tauri::async_runtime::block_on(wait))?;
        }
        past::key()
    })
}

/// Legge un segreto nel momento in cui serve: dal gestore di password, dal portachiavi o dalla cassaforte.
pub fn reader(handle: &AppHandle) -> ssh::SecretFn {
    let h = handle.clone();
    Arc::new(move |id, need, alone| {
        let h = h.clone();
        Box::pin(async move {
            let s = secrets::all()?;
            match (s.reference(&id)?, need) {
                (Some(r), Need::Code) if !r.code.is_empty() => return managers::read(&r, true).await.map(Some),
                (_, Need::Code) => return Ok(None),
                (Some(r), Need::Secret) if !r.item.is_empty() => return managers::read(&r, false).await.map(Some),
                _ => {}
            }
            if !alone {
                match open(&h).await {
                    // Ha scelto di non sbloccarla: la password la può scrivere.
                    Err(e) if e == LOCKED => return Ok(None),
                    r => r?,
                }
            }
            // Il portachiavi può mostrare una finestra di sistema: fuori dal runtime.
            let found = tokio::task::spawn_blocking(move || s.get(&id)).await.map_err(err)?;
            // Dove il portachiavi non c'è si dice una volta, non a ogni connessione.
            static TOLD: AtomicBool = AtomicBool::new(false);
            match found {
                Err(e) if e != LOCKED && TOLD.swap(true, Ordering::Relaxed) => Ok(None),
                r => r,
            }
        })
    })
}

/// Il segreto di una voce, ovunque sia, per riconoscerlo e coprirlo. Non trovarlo va bene; non poterlo leggere è un errore.
pub(crate) async fn known(id: String) -> Res<Option<secrets::Secret>> {
    let s = secrets::all()?;
    match s.reference(&id)? {
        Some(r) if !r.item.is_empty() => managers::read(&r, false).await.map(Some),
        // Il portachiavi può mostrare una finestra di sistema: fuori dal runtime.
        _ => tokio::task::spawn_blocking(move || s.get(&id)).await.map_err(err)?,
    }
}

/// Tutto ciò che da bloccata non deve più essere utilizzabile, o leggibile in memoria.
fn wipe(handle: &AppHandle) {
    let app = handle.state::<App>();
    app.typed.lock();
    app.guests.forget();
    past::drop_key();
    app.deleted.lock().unwrap().iter_mut().for_each(|(_, k)| k.secret = None);
    app.moved.lock().unwrap().values_mut().for_each(|k| k.secret = None);
    app.conns.lock().unwrap().values().for_each(|c| c.conn.admin.forget());
    app.pool.all().iter().for_each(|c| c.admin.forget());
    app.history.close();
}

pub fn start(handle: &AppHandle) {
    let Ok(s) = secrets::all() else { return };
    let h = handle.clone();
    let _ = s.on_lock.set(Box::new(move || {
        let h = h.clone();
        // Chi ha fatto scattare il blocco può avere in mano proprio i dati da svuotare.
        tauri::async_runtime::spawn_blocking(move || {
            wipe(&h);
            tell(&h);
        });
    }));
    sleep::before(|| drop(secrets::all().map(|s| s.asleep())));
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(1));
        s.tick();
    });
}

/// Ciò che era rimasto indietro perché la cassaforte era bloccata.
fn resume(handle: &AppHandle) {
    super::sweep(handle);
    let _ = store::dir().and_then(|d| checkup::seal_old(&d, past::key));
    let _ = secrets::all().and_then(|s| s.sweep());
}

/// Dopo ogni cambiamento: lo dice alla pagina e sveglia chi aspetta.
fn changed(handle: &AppHandle) {
    tell(handle);
    handle.state::<App>().gate.0.send_modify(|_| {});
}

#[tauri::command(async)]
pub(crate) fn vault_state() -> Res<secrets::State> {
    secrets::all()?.state()
}

#[tauri::command(async)]
pub(crate) fn vault_unlock(handle: AppHandle, password: String) -> Res<()> {
    let password = Zeroizing::new(password);
    secrets::all()?.unlock(&password)?;
    changed(&handle);
    std::thread::spawn(move || resume(&handle));
    Ok(())
}

/// "Non ora": chi aspettava va avanti senza.
#[tauri::command]
pub(crate) fn vault_dismiss(app: State<App>) {
    app.gate.0.send_modify(|n| *n += 1);
}

#[tauri::command(async)]
pub(crate) fn vault_lock() -> Res<()> {
    secrets::all()?.lock();
    Ok(())
}

/// La persona sta usando l'app: il conto alla rovescia riparte.
#[tauri::command(async)]
pub(crate) fn vault_touch() -> Res<()> {
    secrets::all()?.touch()
}

/// `to`: "vault" con la password principale nuova, oppure "keychain".
#[tauri::command(async)]
pub(crate) fn vault_move(handle: AppHandle, to: Place, password: Option<String>, skip: bool) -> Res<Moved> {
    let password = Zeroizing::new(password.unwrap_or_default());
    ready(&handle)?;
    let moved = secrets::all()?.move_to(to, &password, &secrets::ids(&store::dir()?)?, skip)?;
    past::drop_key();
    changed(&handle);
    Ok(moved)
}

#[tauri::command(async)]
pub(crate) fn vault_password(handle: AppHandle, old: String, new: String) -> Res<()> {
    let (old, new) = (Zeroizing::new(old), Zeroizing::new(new));
    secrets::all()?.password(&old, &new)?;
    changed(&handle);
    Ok(())
}

/// Password principale dimenticata. Restituisce il nome con cui la vecchia cassaforte è stata messa da parte.
#[tauri::command(async)]
pub(crate) fn vault_reset(handle: AppHandle) -> Res<String> {
    let name = secrets::all()?.reset()?;
    past::drop_key();
    changed(&handle);
    Ok(name)
}

#[tauri::command(async)]
pub(crate) fn vault_timing(handle: AppHandle, minutes: u32, sleep: bool) -> Res<()> {
    ready(&handle)?;
    secrets::all()?.timing(minutes, sleep)?;
    tell(&handle);
    Ok(())
}

#[tauri::command(async)]
pub(crate) fn managers_list() -> Vec<managers::Found> {
    managers::list()
}

#[tauri::command(async)]
pub(crate) fn reference_get(id: String) -> Res<Option<Reference>> {
    secrets::all()?.reference(&id)
}

/// `false`: la password salvata prima non si è potuta togliere dal portachiavi.
#[tauri::command(async)]
pub(crate) fn reference_set(handle: AppHandle, app: State<App>, id: String, reference: Option<Reference>) -> Res<bool> {
    ready(&handle)?;
    // Quella scritta a mano non deve valere al posto della nuova.
    app.typed.clear();
    secrets::all()?.set_reference(&id, reference)
}
