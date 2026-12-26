//! Connessioni che Flotta e log tengono aperte finché serve la loro scheda: chi ha
//! già scritto un codice a due fattori non deve scriverlo di nuovo a ogni comando.

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::sync::{Arc, Mutex, Weak};

use tokio::task::JoinSet;

use crate::fleet::LOST;
use crate::ssh::{BoxFut, Conn, Res, FULL};

type Slot = Arc<tokio::sync::Mutex<Option<Arc<Conn>>>>;

#[derive(Default)]
struct Entry {
    slot: Slot,
    /// Schede che la usano: con l'ultima si chiude.
    owners: HashSet<String>,
}

/// La chiave è la sessione con la sua strada: se cambia il server cambia la connessione.
/// Prima della strada c'è quale connessione è, tra quelle dello stesso server.
#[derive(Default)]
pub struct Pool {
    all: Mutex<HashMap<String, Entry>>,
    /// Non servono più, ma stanno finendo un lavoro: con la loro sessione.
    leaving: Mutex<Vec<(String, Weak<Conn>)>>,
}

pub fn key(session: &str, route: &str, spare: usize) -> String {
    if spare == 0 { format!("{session} {route}") } else { format!("{session}\n{spare} {route}") }
}

/// La sessione di una chiave.
fn session_of(key: &str) -> &str {
    key.split([' ', '\n']).next().unwrap_or(key)
}

pub fn alive(c: &Conn) -> bool {
    !c.handle.is_closed() && !c.gone() && !c.retired()
}

/// Esegue `act` sulla prima connessione che accetta un altro canale: il server ne limita il
/// numero (MaxSessions), e chi non ci sta ne apre una nuova.
pub async fn roomy<T, F: Future<Output = Res<T>>>(open: &(dyn Fn(usize) -> BoxFut<Res<Arc<Conn>>> + Send + Sync), act: impl Fn(Arc<Conn>) -> F) -> Res<T> {
    let (mut spare, mut again) = (0, true);
    loop {
        let conn = open(spare).await?;
        match act(conn.clone()).await {
            // Se non ne accetta nemmeno uno, un'altra connessione sarebbe uguale.
            Err(e) if e.starts_with(FULL) && conn.used() => spare += 1,
            // Caduta senza che si sapesse: la prossima richiesta la riapre.
            Err(e) if e == LOST && !alive(&conn) && std::mem::take(&mut again) => {}
            r => return r,
        }
    }
}

/// Ciò che c'è da chiudere. Se è occupata si sta ancora aprendo: se ne accorge chi la apre.
fn take(slot: &Slot) -> Option<Arc<Conn>> {
    slot.try_lock().ok()?.take()
}

impl Pool {
    /// La connessione già aperta, oppure una nuova. Chi arriva mentre si apre aspetta
    /// quella, così la persona risponde a una domanda sola.
    pub async fn get(&self, owner: &str, key: &str, dial: impl Future<Output = Res<Arc<Conn>>>) -> Res<Arc<Conn>> {
        let slot = {
            let mut all = self.all.lock().unwrap();
            let e = all.entry(key.into()).or_default();
            e.owners.insert(owner.into());
            e.slot.clone()
        };
        let mut open = slot.lock().await;
        if let Some(c) = open.as_ref().filter(|c| alive(c)) {
            return Ok(c.clone());
        }
        let conn = dial.await?;
        *open = Some(conn.clone());
        let wanted = self.all.lock().unwrap().get(key).is_some_and(|e| Arc::ptr_eq(&e.slot, &slot));
        if !wanted {
            *open = None;
            conn.disconnect().await;
            return Err("Connessione annullata".into());
        }
        Ok(conn)
    }

    /// Le connessioni aperte di una sessione, anche quelle che stanno finendo.
    pub fn of(&self, session: &str) -> Vec<Arc<Conn>> {
        let mut found: Vec<_> = self.leaving.lock().unwrap().iter().filter(|(s, _)| s == session).filter_map(|(_, c)| c.upgrade()).collect();
        let all = self.all.lock().unwrap();
        found.extend(all.iter().filter(|(k, _)| session_of(k) == session).filter_map(|(_, e)| e.slot.try_lock().ok()?.clone()));
        found
    }

    /// Tutte quelle aperte, anche quelle che stanno finendo.
    pub fn all(&self) -> Vec<Arc<Conn>> {
        let mut found: Vec<_> = self.leaving.lock().unwrap().iter().filter_map(|(_, c)| c.upgrade()).collect();
        found.extend(self.all.lock().unwrap().values().filter_map(|e| e.slot.try_lock().ok()?.clone()));
        found
    }

    fn remove(&self, gone: impl Fn(&str, &mut Entry) -> bool) -> Vec<Arc<Conn>> {
        let mut out = vec![];
        let mut leaving = self.leaving.lock().unwrap();
        leaving.retain(|(_, c)| c.strong_count() > 0);
        self.all.lock().unwrap().retain(|k, e| {
            let end = gone(k, e);
            if let Some(c) = end.then(|| take(&e.slot)).flatten() {
                leaving.push((session_of(k).into(), Arc::downgrade(&c)));
                out.push(c);
            }
            !end
        });
        out
    }

    /// La scheda si è chiusa.
    pub async fn release(&self, owner: &str) {
        for c in self.remove(|_, e| e.owners.remove(owner) && e.owners.is_empty()) {
            c.disconnect().await;
        }
    }

    /// Chiude le connessioni aperte per gli agenti AI: di una sessione, o tutte.
    pub async fn release_agents(&self, session: Option<&str>) {
        for c in self.remove(|k, _| k.contains("\nagent") && session.is_none_or(|s| s == session_of(k))) {
            c.disconnect().await;
        }
    }

    /// Dopo un cambiamento del catalogo restano solo quelle che portano ancora dove portavano.
    /// Le altre finiscono prima ciò che stanno facendo: chiudendole a metà il comando
    /// proseguirebbe sul server senza che nessuno ne veda la fine.
    pub async fn settle(&self, route: impl Fn(&str) -> Option<String>) {
        let mut ends = JoinSet::new();
        for c in self.remove(|k, _| {
            let at = k.split_once(' ').map_or("", |x| x.1);
            route(session_of(k)).is_some_and(|now| now != at)
        }) {
            ends.spawn(async move { c.retire().await });
        }
        ends.join_all().await;
    }
}
