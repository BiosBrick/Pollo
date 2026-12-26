//! Ciò che lo sportello degli agenti AI ([`guests`]) trova nell'app: catalogo, segreti e connessioni.

use std::time::Duration;

use tokio::sync::watch;

use super::guests::{Event, House, Out, Place, Say, READS};
use super::many::{dial, For};
use super::secrets::Secret;
use super::*;

/// Di chi sono le connessioni e a chi vanno le domande: la pagina, che è una sola.
const OWNER: &str = "agents";

struct Home(AppHandle);

fn session(id: &str) -> Res<Session> {
    let found = store::load(&store::file()?)?.into_iter().find(|s| s.id == id && s.is_ssh());
    let mut s = found.ok_or("La connessione non c'è più")?;
    // Un agente non prende in prestito altro: né l'agent SSH, né lo schermo, né i tunnel.
    (s.agent_forward, s.x11) = (false, false);
    s.tunnels.clear();
    Ok(s)
}

/// Ciò che indica i server della strada e chi ci entra.
fn hide(hops: &[Hop]) -> Vec<(String, &'static str)> {
    let mut out = vec![];
    for s in hops.iter().map(|h| &h.session) {
        for host in [&s.host, &s.proxy.host] {
            out.push((host.clone(), "‹server›"));
            // Il nome che molti fornitori danno a un indirizzo.
            out.push((host.replace('.', "-"), "‹server›"));
        }
        out.extend([&s.key_path, &s.certificate, &s.agent].map(|p| (p.clone(), "‹key›")));
        out.extend([&s.key_path, &s.certificate].map(|p| (ssh::expand_home(p).to_string_lossy().into_owned(), "‹key›")));
        // "root" non dice nulla, e coprirlo renderebbe illeggibile metà delle risposte.
        out.extend([&s.user, &s.proxy.user].into_iter().filter(|u| *u != "root").map(|u| (u.clone(), "‹user›")));
    }
    out.retain(|(t, _)| !t.is_empty());
    out
}

async fn open(h: AppHandle, session: Session, spare: usize) -> Res<Arc<Conn>> {
    let route = past::address(&road(session.clone())?);
    // Una chiave tutta sua: quelle di Flotta possono avere l'inoltro dell'agent SSH.
    let key = format!("{}\nagent{spare} {route}", session.id);
    let who = For { owner: OWNER.into(), ask: OWNER.into(), attended: true };
    h.state::<App>().pool.get(OWNER, &key, dial(h.clone(), who, session, route)).await
}

impl House for Home {
    fn look(&self, id: &str) -> Res<Place> {
        let s = session(id)?;
        let hops = road(s.clone())?;
        Ok(Place { env: Shared::load(&store::dir()?).env(&s), route: past::address(&hops), hide: hide(&hops) })
    }

    fn secrets(&self, id: &str) -> ssh::BoxFut<Res<Vec<Secret>>> {
        let (h, id) = (self.0.clone(), id.to_string());
        Box::pin(async move {
            // Bloccata non si sa che cosa coprire: chi non la sblocca ferma il comando.
            unlock::open(&h).await?;
            let mut all = h.state::<App>().typed.all();
            for hop in road(session(&id)?)? {
                let proxy = Some(hop.session.proxy.secret_id()).filter(|_| !hop.session.proxy.host.is_empty());
                for id in [Some(hop.session.secret_id()), proxy].into_iter().flatten() {
                    all.extend(unlock::known(id).await?);
                }
            }
            Ok(all)
        })
    }

    fn typed(&self) -> Vec<Secret> {
        self.0.state::<App>().typed.all()
    }

    fn run(&self, id: &str, route: &str, command: String, seconds: u64, mut stop: watch::Receiver<bool>, out: Box<dyn Fn(&[u8]) + Send + Sync>) -> ssh::BoxFut<Res<Out>> {
        let (h, id, route) = (self.0.clone(), id.to_string(), route.to_string());
        Box::pin(async move {
            // Può essersi bloccata dopo il sì. Vale anche se la connessione è già aperta.
            tokio::select! {
                r = unlock::open(&h) => r?,
                _ = flow::stopped(&mut stop) => return Err(fleet::STOPPED.into()),
            }
            let session = session(&id)?;
            if past::address(&road(session.clone())?) != route {
                return Err("La connessione ora porta altrove: riaccendila se va ancora bene".into());
            }
            let open: fleet::OpenFn = Box::new(move |spare| Box::pin(open(h.clone(), session.clone(), spare)));
            let ch = tokio::select! {
                c = pool::roomy(&open, |c| async move { c.channel().await }) => c?,
                _ = flow::stopped(&mut stop) => return Err(fleet::STOPPED.into()),
            };
            match fleet::command(ch, &command, seconds, &mut stop, out).await {
                Ok(o) => Ok(Out { code: o.code, late: false }),
                Err(e) if e.starts_with("Tempo scaduto") => Ok(Out { code: None, late: true }),
                Err(e) => Err(e),
            }
        })
    }

    fn tell(&self, event: Event) {
        let _ = self.0.emit("agents", event);
    }
}

/// Accende una connessione per gli agenti, con il nome che vedranno.
#[tauri::command]
pub async fn agents_allow(handle: AppHandle, app: State<'_, App>, id: String, name: String, prod: bool) -> Res<()> {
    // La pipe di gate.rs è scritta ma mai provata su Windows: finché non lo è resta spenta.
    if cfg!(windows) {
        return Err("Su Windows gli agenti AI non sono ancora disponibili".into());
    }
    let house: Arc<dyn House> = Arc::new(Home(handle.clone()));
    app.guests.allow(&house, &store::dir()?, &id, &name, prod)
}

#[tauri::command]
pub async fn agents_deny(app: State<'_, App>, id: String) -> Res<()> {
    app.guests.deny(&id).await;
    app.pool.release_agents(Some(&id)).await;
    Ok(())
}

/// Ferma tutto e chiude le connessioni.
#[tauri::command]
pub async fn agents_stop(app: State<'_, App>) -> Res<()> {
    app.guests.stop(Duration::from_secs(10)).await;
    app.pool.release_agents(None).await;
    Ok(())
}

#[tauri::command]
pub fn agents_say(app: State<App>, call: String, say: Say, seconds: u64) {
    app.guests.say(&call, say, seconds);
}

/// La risposta con i segreti coperti: è ciò che riceve l'agente.
#[tauri::command]
pub fn agents_cover(app: State<App>, call: String, text: String) {
    app.guests.cover(&call, text);
}

#[derive(Serialize)]
pub struct Setup {
    /// Il programma da scrivere nella configurazione dell'agente.
    program: String,
    reads: [&'static str; READS.len()],
}

#[tauri::command]
pub fn agents_setup() -> Res<Setup> {
    let own = std::env::var_os("APPIMAGE").map(std::path::PathBuf::from);
    let program = own.map_or_else(std::env::current_exe, Ok).map_err(err)?;
    Ok(Setup { program: program.to_string_lossy().into_owned(), reads: READS })
}
