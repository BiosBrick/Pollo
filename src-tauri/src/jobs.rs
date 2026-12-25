//! Lavori di Flotta e log in corso: chi li ha chiesti può fermarli e aspettare che siano davvero finiti.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::watch;

use crate::flow::Pace;

struct Job {
    owner: String,
    stop: watch::Sender<bool>,
    pace: Pace,
    /// Si chiude quando sui server non c'è più nulla da fare.
    done: watch::Receiver<()>,
}

#[derive(Default)]
struct All {
    jobs: HashMap<String, Job>,
    /// Schede chiuse: una richiesta arrivata tardi non deve riaprire connessioni per loro.
    closed: HashSet<String>,
}

#[derive(Default)]
pub struct Jobs(Arc<Mutex<All>>);

/// Un lavoro in corso, il cui ritmo lo dà la pagina.
pub struct Run {
    all: Arc<Mutex<All>>,
    id: String,
    pub stop: watch::Receiver<bool>,
    pub pace: Pace,
    /// Lasciarlo andare dice che il lavoro sui server è finito.
    pub busy: Option<watch::Sender<()>>,
}

impl Drop for Run {
    fn drop(&mut self) {
        self.all.lock().unwrap().jobs.remove(&self.id);
    }
}

impl Jobs {
    pub fn start(&self, owner: &str, id: &str) -> Run {
        let mut all = self.0.lock().unwrap();
        let (tx, stop) = watch::channel(all.closed.contains(owner));
        let (busy, done) = watch::channel(());
        let pace = Pace::default();
        all.jobs.insert(id.into(), Job { owner: owner.into(), stop: tx, pace: pace.clone(), done });
        Run { all: self.0.clone(), id: id.into(), stop, pace, busy: Some(busy) }
    }

    pub fn closed(&self, owner: &str) -> bool {
        self.0.lock().unwrap().closed.contains(owner)
    }

    /// La pagina ha finito con l'ultimo invio.
    pub fn ack(&self, id: &str) {
        if let Some(j) = self.0.lock().unwrap().jobs.get(id) {
            j.pace.ack();
        }
    }

    pub fn cancel(&self, id: &str) {
        if let Some(j) = self.0.lock().unwrap().jobs.get(id) {
            j.stop.send_replace(true);
        }
    }

    /// Ferma i lavori di una scheda che si chiude, o tutti, e aspetta al massimo `limit`:
    /// chiudendo subito la connessione il segnale non arriverebbe ai programmi.
    pub async fn stop(&self, owner: Option<&str>, limit: Duration) {
        if let Some(o) = owner {
            self.0.lock().unwrap().closed.insert(o.into());
        }
        self.halt(|_, o| owner.is_none_or(|w| w == o), limit).await;
    }

    /// Ferma i lavori scelti da `pick`, che ne vede nome e proprietario, e li aspetta come [`stop`](Self::stop).
    pub async fn halt(&self, pick: impl Fn(&str, &str) -> bool, limit: Duration) {
        let mut left = vec![];
        for (_, j) in self.0.lock().unwrap().jobs.iter().filter(|(id, j)| pick(id, &j.owner)) {
            j.stop.send_replace(true);
            left.push(j.done.clone());
        }
        let _ = tokio::time::timeout(limit, async {
            for mut d in left {
                while d.changed().await.is_ok() {}
            }
        })
        .await;
    }
}
