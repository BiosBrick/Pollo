//! Lo sportello degli agenti AI: quali connessioni possono usare, che cosa hanno chiesto e che cosa
//! ricevono. Un comando parte solo dopo il sì della persona, o se è nell'elenco fisso che ha permesso.
//! Verso l'agente escono nomi e frasi fisse, mai un errore del motore: può contenere un indirizzo.
//! Il progetto e il modello delle minacce sono in docs/agenti-ai.md.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{sleep, timeout, Instant};

use crate::flow::{stopped, Lines};
use crate::gate;
use crate::jobs::{Jobs, Run};
use crate::secrets::Secret;
use crate::ssh::{BoxFut, Res};

/// Comandi che guardano soltanto, e che la persona può permettere per una sessione. Il confronto
/// è esatto: nessuno accetta altro, quindi un agente ingannato non può farne nulla di diverso.
pub const READS: [&str; 10] = [
    "uptime", "uname -sr", "nproc", "free -m", "df -h", "cat /etc/os-release", "ss -tln", "systemctl --failed --no-pager",
    r"systemctl list-units --type=service --state=running --no-pager", "ps -eo pid,ppid,pcpu,pmem,etime,comm --sort=-pcpu",
];

/// Byte di risposta che si tengono.
pub const ROOM: usize = 32 << 10;
const LONG: usize = 2000;
/// Richieste aperte per agente.
const OPEN: usize = 4;
const AGENTS: usize = 8;
/// Quanto dura il permesso di lettura, in tempo e in comandi.
const FREE: (Duration, u32) = (Duration::from_secs(3600), 200);
/// Tempo di un comando dell'elenco: per gli altri sceglie la persona.
const QUICK: u64 = 60;
const ANSWER: Duration = Duration::from_secs(600);
const COVER: Duration = Duration::from_secs(20);

/// Una connessione com'è adesso nel catalogo.
#[derive(Clone, Default, Debug)]
pub struct Place {
    pub env: String,
    /// Come in [`crate::past::address`].
    pub route: String,
    /// Da coprire nelle risposte, con ciò che ne prende il posto.
    pub hide: Vec<(String, &'static str)>,
}

#[derive(Debug, Default)]
pub struct Out {
    pub code: Option<u32>,
    /// Finito dal tempo: ciò che ha scritto vale lo stesso.
    pub late: bool,
}

/// Ciò che allo sportello serve dal resto dell'app. Nelle prove è finto.
pub trait House: Send + Sync + 'static {
    fn look(&self, id: &str) -> Res<Place>;
    /// Le password della connessione, solo per coprirle. Se non si possono leggere, anche perché la
    /// cassaforte resta bloccata, è un errore.
    fn secrets(&self, id: &str) -> BoxFut<Res<Vec<Secret>>>;
    /// Quelle scritte a mano finora, magari proprio per aprire questa connessione.
    fn typed(&self) -> Vec<Secret>;
    /// `route`: dove portava quando la persona ha detto sì. Se ora è altrove non parte.
    #[allow(clippy::too_many_arguments)]
    fn run(&self, id: &str, route: &str, command: String, seconds: u64, stop: watch::Receiver<bool>, out: Box<dyn Fn(&[u8]) + Send + Sync>) -> BoxFut<Res<Out>>;
    fn tell(&self, event: Event);
}

/// Che cosa succede, per la pagina.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Event {
    /// Aspetta un sì. `listed`: è nell'elenco che si può permettere.
    Ask { id: String, agent: String, session_id: String, command: String, listed: bool },
    /// `free`: era già permesso.
    Start { id: String, agent: String, session_id: String, command: String, free: bool },
    /// La risposta, da coprire e ridare con [`Hub::cover`].
    Raw { id: String, text: String, skipped: u64, code: Option<u32>, late: bool },
    /// "done", "refused", "expired", "stopped" oppure "failed"; `note`: il motivo, solo per la persona.
    End { id: String, state: &'static str, note: String },
    /// La connessione si è spenta da sola.
    Off { session_id: String, note: String },
    /// Agenti collegati.
    Agents { names: Vec<String> },
}

#[derive(Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Say {
    No,
    Once,
    /// Sì, e da ora anche agli altri comandi dell'elenco.
    Reads,
}

/// Tutto ciò che un agente può sapere di un comando non riuscito.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Why {
    Unknown,
    Shape,
    Covered,
    Busy,
    Refused,
    Expired,
    Stopped,
    Failed,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct Reply {
    pub text: String,
    pub code: Option<u32>,
    pub skipped: u64,
    pub late: bool,
}

#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct Named {
    pub name: String,
    pub production: bool,
}

/// Dal connettore. La prima riga dice chi è l'agente.
#[derive(Serialize, Deserialize, Debug)]
#[serde(tag = "do", rename_all = "lowercase")]
pub enum Request {
    Hello { name: String },
    List { id: u64 },
    Run { id: u64, connection: String, command: String },
    Cancel { id: u64 },
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Said {
    List(Vec<Named>),
    Done(Reply),
    Error(Why),
}

#[derive(Serialize, Deserialize, Debug)]
pub struct Response {
    pub id: u64,
    pub said: Said,
}

#[derive(Clone)]
struct Grant {
    name: String,
    prod: bool,
    route: String,
    /// Finché resta accesa, o finché si blocca la cassaforte.
    secrets: Option<Vec<Secret>>,
}

struct Call {
    guest: u64,
    session: String,
    say: Option<oneshot::Sender<(Say, u64)>>,
    cover: Option<oneshot::Sender<String>>,
}

struct Guest {
    name: String,
    /// Connessioni su cui può eseguire l'elenco: da quando, e quanti comandi.
    free: HashMap<String, (Instant, u32)>,
    /// Le richieste aperte: numero dell'agente e nostro.
    open: HashMap<u64, String>,
}

#[derive(Default)]
struct State {
    grants: HashMap<String, Grant>,
    calls: HashMap<String, Call>,
    guests: HashMap<u64, Guest>,
    count: u64,
    /// IP già visti: lo stesso ha sempre lo stesso numero.
    ips: Vec<String>,
    /// Quante volte si sono dimenticate le password: ciò che si leggeva intanto non va più tenuto.
    forgot: u64,
    gate: Option<JoinHandle<()>>,
}

#[derive(Default)]
pub struct Hub {
    jobs: Jobs,
    state: Mutex<State>,
}

/// Caratteri che non si vedono, che sembrano uno spazio o che cambiano l'ordine di lettura.
fn hidden(c: char) -> bool {
    c.is_control()
        || (c.is_whitespace() && c != ' ')
        || matches!(c, '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}' | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}' | '\u{ffa0}'
            | '\u{fff0}'..='\u{fffb}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}')
}

/// Il comando si può mostrare per intero, senza che nasconda nulla?
fn check(command: &str) -> Result<(), Why> {
    if command.trim().is_empty() || command.len() > LONG || command.chars().any(hidden) || command.contains(&" ".repeat(9)) {
        return Err(Why::Shape);
    }
    // Ha ricopiato un nostro segno: al posto suo non c'è nulla di valido.
    if command.contains(['‹', '›']) { Err(Why::Covered) } else { Ok(()) }
}

/// Il testo come si legge: senza colori, ordini al terminale e segni invisibili.
pub fn tidy(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        match c {
            // Nessuna sequenza va oltre la riga: una lasciata a metà non deve nascondere il resto.
            '\x1b' => match it.next_if(|c| *c != '\n') {
                Some('[') => {
                    while it.next_if(|c| *c != '\n' && !('@'..='~').contains(c)).is_some() {}
                    it.next_if(|c| *c != '\n');
                }
                // Titoli e simili: finiscono con BEL oppure ESC \.
                Some(']' | 'P' | '_' | '^' | 'X') => {
                    while it.next_if(|c| !matches!(c, '\n' | '\x07' | '\x1b')).is_some() {}
                    if it.next_if_eq(&'\x1b').is_some() {
                        it.next_if_eq(&'\\');
                    }
                }
                Some(' '..='/') => drop(it.next_if(|c| *c != '\n')),
                _ => {}
            },
            '\r' if it.peek() != Some(&'\n') => out.push('\n'),
            '\n' | '\t' => out.push(c),
            c if hidden(c) => {}
            c => out.push(c),
        }
    }
    out
}

fn wordy(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Sostituisce `what` senza badare alle maiuscole. `whole`: solo come parola intera, perché
/// un utente "web" non deve cancellare "webmail".
fn swap(text: &str, what: &str, by: &str, whole: bool) -> String {
    let (low, find) = (text.to_ascii_lowercase(), what.to_ascii_lowercase());
    let (mut out, mut at) = (String::with_capacity(text.len()), 0);
    for (i, _) in low.match_indices(&find) {
        let end = i + find.len();
        if whole && (text[end..].starts_with(wordy) || text[..i].ends_with(wordy)) {
            continue;
        }
        out += &text[at..i];
        out += by;
        at = end;
    }
    out + &text[at..]
}

/// Copre gli indirizzi IP, tranne quelli che non dicono nulla: questo computer, nessuno, le maschere.
fn cover_ips(text: &str, seen: &mut Vec<String>) -> String {
    let mut sign = |ip: std::net::IpAddr| {
        let plain = match ip {
            std::net::IpAddr::V4(v) => v.is_loopback() || matches!(v.octets()[0], 0 | 255),
            std::net::IpAddr::V6(v) => v.is_loopback() || v.is_unspecified(),
        };
        if plain {
            return None;
        }
        let key = ip.to_string();
        let n = seen.iter().position(|s| *s == key).unwrap_or_else(|| {
            // Oltre un certo numero condividono l'ultimo segno, invece di riempire la memoria.
            if seen.len() < 5000 { seen.push(key) }
            seen.len() - 1
        });
        Some(format!("‹ip-{}›", n + 1))
    };
    let part = |c: char| c.is_ascii_hexdigit() || c == ':' || c == '.';
    let (mut out, mut rest) = (String::with_capacity(text.len()), text);
    while let Some(i) = rest.find(part) {
        // Attaccato a una parola: "v1.2.3.4" è una versione, ma "addr:1.2.3.4" è un indirizzo.
        let inside = rest[..i].ends_with(char::is_alphanumeric);
        out += &rest[..i];
        rest = &rest[i..];
        let mut run = &rest[..rest.find(|c| !part(c)).unwrap_or(rest.len())];
        rest = &rest[run.len()..];
        if inside {
            let (word, more) = run.split_at(run.find(':').map_or(run.len(), |i| i + 1));
            out += word;
            run = more;
        }
        let core = run.trim_end_matches('.');
        let core = if core.ends_with("::") { core } else { core.trim_end_matches(':') };
        if let Ok(v) = core.parse::<std::net::Ipv6Addr>() {
            out += &sign(v.into()).unwrap_or_else(|| core.into());
            out += &run[core.len()..];
            continue;
        }
        for piece in run.split_inclusive(':') {
            // Alcuni programmi scrivono la porta come quinto numero.
            let core = piece.trim_start_matches('.');
            let end = core.match_indices(['.', ':']).nth(3).map_or(core.len(), |(i, _)| i);
            match core[..end].parse::<std::net::Ipv4Addr>().ok().and_then(|v| sign(v.into())) {
                Some(s) => {
                    out += &piece[..piece.len() - core.len()];
                    out += &s;
                    out += &core[end..];
                }
                None => out += piece,
            }
        }
    }
    out + rest
}

/// Copre ciò che indica il server e chi ci entra.
fn blur(text: &str, place: &Place, secrets: &[Secret], ips: &mut Vec<String>) -> String {
    let mut all: Vec<(&str, &str)> = secrets.iter().map(|s| (s.as_str(), "‹secret›")).chain(place.hide.iter().map(|(s, by)| (s.as_str(), *by))).collect();
    // I più lunghi per primi: uno può contenerne un altro.
    all.sort_by_key(|(s, _)| std::cmp::Reverse(s.len()));
    let mut out = text.to_string();
    for (what, by) in all {
        let secret = by == "‹secret›";
        // Una password di tre lettere cancellerebbe mezzo testo e si indovinerebbe lo stesso.
        if what.is_empty() || (secret && what.len() < 4) {
            continue;
        }
        out = swap(&out, what, by, !secret);
    }
    cover_ips(&out, ips)
}

/// Solo l'inizio: di un segreto spezzato dal taglio non si riconoscerebbe la parte rimasta.
fn trim_cut(data: &[u8], skipped: &mut u64) -> usize {
    if *skipped == 0 {
        return data.len();
    }
    let end = data.iter().rposition(|b| *b == b'\n').map_or(data.len().saturating_sub(256), |i| i + 1);
    *skipped += (data.len() - end) as u64;
    end
}

/// Il nome con cui un agente si presenta. Non è verificato.
fn plain(name: &str, max: usize) -> String {
    let n: String = name.chars().filter(|c| !hidden(*c)).take(max).collect();
    n.split_whitespace().collect::<Vec<_>>().join(" ")
}

impl Hub {
    /// Accende una connessione. `prod`: la persona sa che è di produzione.
    pub fn allow(self: &Arc<Self>, house: &Arc<dyn House>, dir: &Path, id: &str, name: &str, prod: bool) -> Res<()> {
        let place = house.look(id)?;
        if place.env == "prod" && !prod {
            return Err("Questa connessione è di produzione: va accesa a parte".into());
        }
        if name.is_empty() || name != plain(name, 60) || name.contains(['‹', '›']) {
            return Err("Serve un nome breve, su una riga sola".into());
        }
        if blur(name, &Place { hide: place.hide.iter().filter(|(h, _)| h.contains(['.', ':', '/'])).cloned().collect(), ..Default::default() }, &[], &mut vec![]) != name {
            return Err("Questo nome contiene l'indirizzo del server: scegline un altro".into());
        }
        let mut s = self.state.lock().unwrap();
        if s.grants.iter().any(|(i, g)| i != id && g.name.eq_ignore_ascii_case(name)) {
            return Err("Un'altra connessione accesa ha già questo nome".into());
        }
        if s.gate.as_ref().is_none_or(|g| g.is_finished()) {
            // Il runtime è quello di chi chiama.
            let gate = gate::open(dir)?;
            s.gate = Some(tokio::spawn(self.clone().serve(house.clone(), gate)));
        }
        for g in s.guests.values_mut() {
            g.free.remove(id);
        }
        s.grants.insert(id.into(), Grant { name: name.into(), prod: place.env == "prod", route: place.route, secrets: None });
        Ok(())
    }

    /// Spegne una connessione e aspetta che i suoi comandi si siano fermati: chi chiama poi la chiude,
    /// e il segnale non arriverebbe più. Con l'ultima si chiude il passaggio.
    pub async fn deny(&self, id: &str) {
        let limit = Duration::from_secs(3);
        let (calls, last) = {
            let mut s = self.state.lock().unwrap();
            s.grants.remove(id);
            for g in s.guests.values_mut() {
                g.free.remove(id);
            }
            let calls: Vec<String> = s.calls.iter().filter(|(_, c)| c.session == id).map(|(k, _)| k.clone()).collect();
            (calls, s.grants.is_empty())
        };
        if last {
            self.stop(limit).await;
        } else {
            self.jobs.halt(|k, _| calls.iter().any(|c| c == k), limit).await;
        }
    }

    /// Spegne tutto e aspetta, al massimo `limit`, che i comandi sui server si siano fermati.
    pub async fn stop(&self, limit: Duration) {
        let gate = {
            let mut s = self.state.lock().unwrap();
            s.grants.clear();
            s.guests.values_mut().for_each(|g| g.free.clear());
            s.gate.take()
        };
        self.jobs.stop(None, limit).await;
        if let Some(g) = gate {
            // Prima gli agenti ricevono la risposta, poi si chiude.
            sleep(Duration::from_millis(50)).await;
            g.abort();
            let _ = g.await;
        }
    }

    /// La cassaforte si è bloccata: le password si rileggono, e quindi si sblocca, prima del prossimo comando.
    pub fn forget(&self) {
        let mut s = self.state.lock().unwrap();
        s.forgot += 1;
        s.grants.values_mut().for_each(|g| g.secrets = None);
    }

    /// La risposta della persona.
    pub fn say(&self, call: &str, say: Say, seconds: u64) {
        if let Some(tx) = self.state.lock().unwrap().calls.get_mut(call).and_then(|c| c.say.take()) {
            let _ = tx.send((say, seconds));
        }
    }

    /// Il testo con i segreti coperti dalla pagina: è ciò che riceve l'agente.
    pub fn cover(&self, call: &str, text: String) {
        if let Some(tx) = self.state.lock().unwrap().calls.get_mut(call).and_then(|c| c.cover.take()) {
            let _ = tx.send(text);
        }
    }

    /// La connessione con questo nome, se si può ancora usare. Se è cambiata si spegne, e i suoi comandi si fermano.
    fn find(&self, house: &Arc<dyn House>, name: &str) -> Result<(String, Place), Why> {
        let found = self.state.lock().unwrap().grants.iter().find(|(_, g)| g.name == name).map(|(i, g)| (i.clone(), g.clone()));
        let (id, g) = found.ok_or(Why::Unknown)?;
        let ok = house.look(&id).and_then(|p| {
            if p.route != g.route {
                Err("La connessione ora porta altrove: riaccendila se va ancora bene".into())
            } else if p.env == "prod" && !g.prod {
                Err("La connessione ora è di produzione: va accesa a parte".into())
            } else {
                Ok(p)
            }
        });
        ok.map(|p| (id.clone(), p)).map_err(|note| {
            let mut s = self.state.lock().unwrap();
            s.grants.remove(&id);
            for g in s.guests.values_mut() {
                g.free.remove(&id);
            }
            s.calls.iter().filter(|(_, c)| c.session == id).for_each(|(k, _)| self.jobs.cancel(k));
            drop(s);
            house.tell(Event::Off { session_id: id, note });
            Why::Unknown
        })
    }

    fn list(&self, house: &Arc<dyn House>) -> Vec<Named> {
        let mut names: Vec<String> = self.state.lock().unwrap().grants.values().map(|g| g.name.clone()).collect();
        names.sort();
        names.into_iter().filter_map(|name| self.find(house, &name).ok().map(|(_, p)| Named { production: p.env == "prod", name })).collect()
    }

    /// Un comando, dalla richiesta alla risposta. `call` è già tra quelli aperti dell'agente, e `run` tra i lavori.
    #[allow(clippy::too_many_arguments)]
    async fn call(&self, mut run: Run, house: &Arc<dyn House>, guest: u64, call: &str, name: &str, command: &str, note: &mut String) -> Result<Reply, Why> {
        let busy = run.busy.take();
        let mut stop = run.stop.clone();
        // Ritirata prima ancora di cominciare: la persona non deve vederla.
        if *stop.borrow() {
            return Err(Why::Stopped);
        }
        check(command)?;
        let (session, place) = self.find(house, name)?;
        let listed = READS.contains(&command) && place.env != "prod";
        let (agent, free) = {
            let mut s = self.state.lock().unwrap();
            let g = s.guests.get_mut(&guest).ok_or(Why::Stopped)?;
            let left = g.free.get_mut(&session).filter(|f| listed && f.0.elapsed() < FREE.0 && f.1 < FREE.1);
            let free = left.map(|f| f.1 += 1).is_some();
            (g.name.clone(), free)
        };
        let (say, said) = oneshot::channel();
        let (cover, covered) = oneshot::channel();
        self.state.lock().unwrap().calls.insert(call.into(), Call { guest, session: session.clone(), say: Some(say), cover: Some(cover) });
        let mut seconds = QUICK;
        if !free {
            house.tell(Event::Ask { id: call.into(), agent: agent.clone(), session_id: session.clone(), command: command.into(), listed });
            let (say, time) = tokio::select! {
                r = said => r.map_err(|_| Why::Stopped)?,
                _ = stopped(&mut stop) => return Err(Why::Stopped),
                _ = sleep(ANSWER) => return Err(Why::Expired),
            };
            if say == Say::No {
                return Err(Why::Refused);
            }
            // Mentre aspettava, la connessione può essersi spenta o avere cambiato server.
            let (now, fresh) = self.find(house, name)?;
            if now != session || fresh.route != place.route || (fresh.env == "prod") != (place.env == "prod") {
                return Err(Why::Unknown);
            }
            if say == Say::Reads && listed {
                if let Some(g) = self.state.lock().unwrap().guests.get_mut(&guest) {
                    g.free.insert(session.clone(), (Instant::now(), 1));
                }
            }
            seconds = time.clamp(1, 3600);
        }
        if *stop.borrow() {
            return Err(Why::Stopped);
        }
        // Prima del comando: senza sapere che cosa coprire non si parte.
        let (known, times) = {
            let s = self.state.lock().unwrap();
            (s.grants.get(&session).ok_or(Why::Stopped)?.secrets.clone(), s.forgot)
        };
        let mut secrets = match known {
            Some(s) => s,
            None => {
                let s = tokio::select! {
                    s = house.secrets(&session) => s.map_err(|e| {
                        *note = e;
                        Why::Failed
                    })?,
                    _ = stopped(&mut stop) => return Err(Why::Stopped),
                };
                let mut now = self.state.lock().unwrap();
                if now.forgot == times {
                    if let Some(g) = now.grants.get_mut(&session) {
                        g.secrets = Some(s.clone());
                    }
                }
                drop(now);
                s
            }
        };
        house.tell(Event::Start { id: call.into(), agent, session_id: session.clone(), command: command.into(), free });
        let got = Arc::new(Mutex::new((Vec::<u8>::new(), 0u64)));
        let g = got.clone();
        let out = Box::new(move |d: &[u8]| {
            let mut g = g.lock().unwrap();
            let n = d.len().min(ROOM - g.0.len());
            g.0.extend_from_slice(&d[..n]);
            g.1 += (d.len() - n) as u64;
        });
        let mut work = std::pin::pin!(house.run(&session, &place.route, command.into(), seconds, stop.clone(), out));
        // Intanto la connessione può diventare di produzione o portare altrove: `find` se ne accorge e ferma il comando.
        let end = loop {
            tokio::select! {
                end = &mut work => break end,
                _ = sleep(Duration::from_secs(1)) => drop(self.find(house, name)),
            }
        };
        // Sul server non c'è più nulla da fermare.
        drop(busy);
        if *stop.borrow() || self.find(house, name).is_err() {
            return Err(Why::Stopped);
        }
        let end = end.map_err(|e| {
            *note = e;
            Why::Failed
        })?;
        let (data, mut skipped) = std::mem::take(&mut *got.lock().unwrap());
        let text = tidy(&String::from_utf8_lossy(&data[..trim_cut(&data, &mut skipped)]));
        secrets.extend(house.typed());
        let text = blur(&text, &place, &secrets, &mut self.state.lock().unwrap().ips);
        house.tell(Event::Raw { id: call.into(), text, skipped, code: end.code, late: end.late });
        // Senza la pagina nessuno ha coperto i segreti: all'agente non arriva nulla.
        let text = tokio::select! {
            t = timeout(COVER, covered) => t.ok().and_then(Result::ok).ok_or(Why::Failed)?,
            _ = stopped(&mut stop) => return Err(Why::Stopped),
        };
        Ok(Reply { text, code: end.code, skipped, late: end.late })
    }

    async fn answer(self: Arc<Self>, run: Run, house: Arc<dyn House>, guest: u64, call: String, name: String, command: String) -> Said {
        let mut note = String::new();
        let r = self.call(run, &house, guest, &call, &name, &command, &mut note).await;
        let known = self.state.lock().unwrap().calls.remove(&call).is_some();
        let state = match &r {
            Ok(_) => "done",
            Err(Why::Refused) => "refused",
            Err(Why::Expired) => "expired",
            Err(Why::Stopped | Why::Unknown) => "stopped",
            Err(_) => "failed",
        };
        // Ciò che la pagina non ha mai visto non ha una fine da raccontare.
        if known {
            house.tell(Event::End { id: call, state, note });
        }
        r.map_or_else(Said::Error, Said::Done)
    }

    async fn serve(self: Arc<Self>, house: Arc<dyn House>, mut gate: gate::Gate) {
        let mut guests = JoinSet::new();
        loop {
            tokio::select! {
                c = gate.next() => match c {
                    Ok(c) if guests.len() < AGENTS => drop(guests.spawn(self.clone().guest(house.clone(), c))),
                    Ok(_) => {}
                    Err(_) => sleep(Duration::from_millis(200)).await,
                },
                Some(_) = guests.join_next() => {}
            }
        }
    }

    /// Un agente, finché resta collegato.
    async fn guest(self: Arc<Self>, house: Arc<dyn House>, line: gate::Caller) {
        let me = {
            let mut s = self.state.lock().unwrap();
            s.count += 1;
            let n = s.count;
            s.guests.insert(n, Guest { name: String::new(), free: HashMap::new(), open: HashMap::new() });
            n
        };
        // Anche se si interrompe a metà, l'agente se ne va con i suoi permessi e le sue richieste.
        let _leave = Leave { hub: self.clone(), house: house.clone(), me };
        let (mut read, mut write) = tokio::io::split(line);
        let (tx, mut rx) = mpsc::unbounded_channel::<Response>();
        let send = async {
            while let Some(r) = rx.recv().await {
                let line = serde_json::to_string(&r).unwrap_or_default() + "\n";
                if write.write_all(line.as_bytes()).await.is_err() || write.flush().await.is_err() {
                    break;
                }
            }
        };
        let hear = async {
            let (mut lines, mut buf) = (Lines::new(64 << 10), vec![0; 8 << 10]);
            while let Ok(n @ 1..) = read.read(&mut buf).await {
                let mut asked = vec![];
                lines.feed(&buf[..n], |l, cut| asked.push(if cut { None } else { serde_json::from_slice::<Request>(l).ok() }));
                for r in asked {
                    // Chi non parla la nostra lingua non è il connettore.
                    let Some(r) = r else { return };
                    self.hear(&house, me, r, &tx);
                }
            }
        };
        tokio::select! { _ = send => {} _ = hear => {} }
    }

    fn hear(self: &Arc<Self>, house: &Arc<dyn House>, me: u64, r: Request, tx: &mpsc::UnboundedSender<Response>) {
        match r {
            Request::Hello { name } => {
                if let Some(g) = self.state.lock().unwrap().guests.get_mut(&me) {
                    g.name = Some(plain(&name, 40)).filter(|n| !n.is_empty()).unwrap_or("MCP".into());
                }
                self.tell_names(house);
            }
            Request::List { id } => drop(tx.send(Response { id, said: Said::List(self.list(house)) })),
            Request::Cancel { id } => {
                if let Some(call) = self.state.lock().unwrap().guests.get(&me).and_then(|g| g.open.get(&id)) {
                    self.jobs.cancel(call);
                }
            }
            Request::Run { id, connection, command } => {
                let call = uuid::Uuid::new_v4().to_string();
                {
                    let mut s = self.state.lock().unwrap();
                    let Some(g) = s.guests.get_mut(&me) else { return };
                    if g.open.len() >= OPEN || g.open.contains_key(&id) {
                        let _ = tx.send(Response { id, said: Said::Error(Why::Busy) });
                        return;
                    }
                    g.open.insert(id, call.clone());
                }
                // Prima di lasciarlo andare: da qui in poi l'agente può annullarlo, e Ferma lo vede.
                let run = self.jobs.start("", &call);
                let (hub, house, tx) = (self.clone(), house.clone(), tx.clone());
                // Da solo: se l'agente sparisce, il comando sul server va fermato e non solo dimenticato.
                tokio::spawn(async move {
                    let said = hub.clone().answer(run, house, me, call, connection, command).await;
                    if let Some(g) = hub.state.lock().unwrap().guests.get_mut(&me) {
                        g.open.remove(&id);
                    }
                    let _ = tx.send(Response { id, said });
                });
            }
        }
    }

    fn tell_names(&self, house: &Arc<dyn House>) {
        let mut all: Vec<(u64, String)> = self.state.lock().unwrap().guests.iter().filter(|(_, g)| !g.name.is_empty()).map(|(n, g)| (*n, g.name.clone())).collect();
        all.sort();
        house.tell(Event::Agents { names: all.into_iter().map(|x| x.1).collect() });
    }
}

struct Leave {
    hub: Arc<Hub>,
    house: Arc<dyn House>,
    me: u64,
}

impl Drop for Leave {
    fn drop(&mut self) {
        {
            let mut s = self.hub.state.lock().unwrap();
            if let Some(g) = s.guests.remove(&self.me) {
                g.open.values().for_each(|c| self.hub.jobs.cancel(c));
            }
            s.calls.iter().filter(|(_, c)| c.guest == self.me).for_each(|(k, _)| self.hub.jobs.cancel(k));
        }
        self.hub.tell_names(&self.house);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn un_comando_non_nasconde_nulla() {
        for ok in ["df -h", "grep -c 'è' /tmp/a | sort", &"a".repeat(LONG)] {
            assert_eq!(check(ok), Ok(()), "{ok}");
        }
        for bad in ["", "  ", "ls\nrm -rf /", "ls\r", "ls\tx", "ls\u{a0}x", "ls \u{202e}fr", "l\u{200b}s", "ls\u{e0041}", "ls\u{3000}", "ls\0", "\x1b[8mls", "ls         ; id", &"a".repeat(LONG + 1)] {
            assert_eq!(check(bad), Err(Why::Shape), "{bad:?}");
        }
        assert_eq!(check("ping ‹ip-1›"), Err(Why::Covered));
        READS.iter().for_each(|r| assert_eq!(check(r), Ok(())));
    }

    #[test]
    fn il_testo_resta_leggibile_senza_ordini_al_terminale() {
        assert_eq!(tidy("\x1b[1;31mrosso\x1b[0m\r\nb\rc\td"), "rosso\nb\nc\td");
        assert_eq!(tidy("\x1b]0;titolo\x07a\x1b]8;;http://x\x1b\\b\x1b(Bc"), "abc");
        assert_eq!(tidy("a\u{200b}b\u{e0049}\u{e0067}\u{202e}c\u{feff}"), "abc");
        // Una sequenza mai chiusa non fa sparire le righe dopo.
        assert_eq!(tidy("\x1b]0;aperto\nresta\x1b[12\nanche"), "\nresta\nanche");
        assert_eq!(tidy("fine\x1b"), "fine");
    }

    #[test]
    fn indirizzi_coperti_sempre_con_lo_stesso_segno() {
        let mut seen = vec![];
        let mut c = |t: &str| cover_ips(t, &mut seen);
        assert_eq!(c("10.0.0.1 10.0.0.2:22 10.0.0.1."), "‹ip-1› ‹ip-2›:22 ‹ip-1›.");
        assert_eq!(c("inet addr:10.0.0.1 node:10.0.0.2 x_10.0.0.1-"), "inet addr:‹ip-1› node:‹ip-2› x_‹ip-1›-");
        assert_eq!(c("IP 10.0.0.1.443 > 10.0.0.2.5: ok"), "IP ‹ip-1›.443 > ‹ip-2›.5: ok");
        assert_eq!(c("[2001:db8::1]:443 fe80::1%en0 ::ffff:10.0.0.9 addr:2001:db8::1"), "[‹ip-3›]:443 ‹ip-4›%en0 ‹ip-5› addr:‹ip-3›");
        for same in ["127.0.0.1:22", "0.0.0.0:* [::]:22 ::1", "255.255.255.0", "v1.2.3.4", "12:34:56", "aa:bb:cc:dd:ee:ff", "std::fmt a.b", "1.2.3", "è…10:20"] {
            assert_eq!(c(same), same);
        }
    }

    #[test]
    fn coperto_chi_e_il_server() {
        let hide = vec![("nas.example.com".to_string(), "‹server›"), ("mario".into(), "‹user›"), ("/home/x/.ssh/id".into(), "‹key›")];
        let place = Place { hide, ..Default::default() };
        let c = |t: &str| blur(t, &place, &["s3gret.o".to_string().into(), "abc".to_string().into()], &mut vec![]);
        assert_eq!(c("mario@NAS.example.com mariolino /home/mario/a"), "‹user›@‹server› mariolino /home/‹user›/a");
        // Una password si copre anche dentro una parola; una di tre lettere no.
        assert_eq!(c("xs3gret.ox abc /home/x/.ssh/id"), "x‹secret›x abc ‹key›");
    }

    #[test]
    fn il_taglio_non_lascia_un_segreto_a_meta() {
        let mut n = 10;
        assert_eq!((trim_cut(b"uno\ndue=segr", &mut n), n), (4, 18));
        let mut n = 0;
        assert_eq!((trim_cut(b"uno\ndue", &mut n), n), (7, 0));
        let mut n = 1;
        assert_eq!(trim_cut(&[b'a'; 300], &mut n), 44);
    }
}
