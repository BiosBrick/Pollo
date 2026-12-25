//! Stato della linea: silenzi, rete che cambia, computer che si risveglia.

use std::collections::{BTreeMap, BTreeSet};
use std::io;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::pin::Pin;
use std::sync::{Arc, Mutex, Weak};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, SystemTime};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio::sync::watch;
use tokio::time::{sleep, timeout};

use crate::ssh::Conn;

/// Secondi tra un controllo e l'altro, se la connessione non dice altro.
pub const EVERY: u32 = 10;
/// Quanto si aspetta la risposta a un controllo prima di avvisare.
const GRACE: u64 = 3;

#[derive(Default)]
struct State {
    /// Quante volte è arrivato qualcosa.
    heard: u64,
    /// Si aspettano dati dalla rete. Falso anche quando è l'app a non leggere:
    /// quello non è un silenzio del server.
    waiting: bool,
    cut: bool,
    wakers: [Option<Waker>; 2],
}

/// Ciò che si sa del collegamento sotto una connessione SSH.
#[derive(Default)]
pub struct Line {
    state: Mutex<State>,
    /// Indirizzo di questo computer; assente se si passa da un jump host.
    local: Option<SocketAddr>,
}

impl Line {
    /// Chiude il collegamento anche se la rete non risponde più.
    pub fn cut(&self) {
        let mut s = self.state.lock().unwrap();
        s.cut = true;
        s.wakers.iter_mut().filter_map(Option::take).for_each(Waker::wake);
    }

    fn state(&self) -> (u64, bool) {
        let s = self.state.lock().unwrap();
        (s.heard, s.waiting)
    }

    /// L'indirizzo usato non è più di questo computer: nulla può più arrivare.
    pub fn gone(&self) -> bool {
        self.local.is_some_and(|mut a| {
            a.set_port(0);
            UdpSocket::bind(a).is_err_and(|e| e.kind() == io::ErrorKind::AddrNotAvailable)
        })
    }
}

/// Collegamento che tiene aggiornata la sua [`Line`].
pub struct Watched<S> {
    inner: S,
    line: Arc<Line>,
}

impl<S> Watched<S> {
    pub fn new(inner: S, local: Option<SocketAddr>) -> (Self, Arc<Line>) {
        let line = Arc::new(Line { local, ..Default::default() });
        (Self { inner, line: line.clone() }, line)
    }

    fn check(&self, side: usize, cx: &Context<'_>) -> io::Result<()> {
        let mut s = self.line.state.lock().unwrap();
        s.wakers[side] = Some(cx.waker().clone());
        if s.cut { Err(io::ErrorKind::ConnectionAborted.into()) } else { Ok(()) }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Watched<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        self.check(0, cx)?;
        let r = Pin::new(&mut self.inner).poll_read(cx, buf);
        let mut s = self.line.state.lock().unwrap();
        s.waiting = r.is_pending();
        s.heard += r.is_ready() as u64;
        r
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Watched<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        self.check(1, cx)?;
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.check(1, cx)?;
        Pin::new(&mut self.inner).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        self.check(1, cx)?;
        // Se l'altro ha già chiuso c'è un errore che nasconderebbe il suo saluto.
        Pin::new(&mut self.inner).poll_shutdown(cx).map(|_| Ok(()))
    }
}

/// Conta i secondi di silenzio, uno per giro: un orologio salterebbe in avanti
/// al risveglio e farebbe sembrare morta una connessione sana.
#[derive(Default)]
pub struct Quiet {
    heard: u64,
    pub secs: u64,
}

impl Quiet {
    pub fn tick(&mut self, line: &Line) -> u64 {
        let (heard, waiting) = line.state();
        self.secs = if waiting && heard == self.heard { self.secs + 1 } else { 0 };
        self.heard = heard;
        self.secs
    }
}

/// Avvisa quando la rete cambia o il computer si risveglia.
pub struct Net {
    changes: watch::Sender<u64>,
    /// Server già raggiunti: la strada verso di loro può cambiare da sola (VPN).
    peers: Mutex<BTreeSet<IpAddr>>,
}

impl Default for Net {
    fn default() -> Self {
        // Indirizzi riservati alla documentazione: rappresentano internet in generale.
        let any = ["192.0.2.1", "2001:db8::1"].map(|a| a.parse().unwrap());
        Net { changes: watch::Sender::new(0), peers: Mutex::new(any.into()) }
    }
}

type Routes = BTreeMap<IpAddr, Option<IpAddr>>;

/// Indirizzo con cui questo computer raggiungerebbe `to`. Non invia nulla:
/// "collegare" un socket UDP sceglie soltanto la strada.
fn route(to: IpAddr) -> Option<IpAddr> {
    let any: IpAddr = if to.is_ipv4() { [0, 0, 0, 0].into() } else { [0u16; 8].into() };
    let s = UdpSocket::bind((any, 0)).ok()?;
    s.connect((to, 9)).ok()?;
    s.local_addr().ok().map(|a| a.ip())
}

/// C'è una strada nuova, cioè diversa da prima e utilizzabile?
fn fresh(before: &Routes, now: &Routes) -> bool {
    now.iter().any(|(to, r)| r.is_some() && before.get(to).is_some_and(|b| b != r))
}

impl Net {
    pub fn changed(&self) {
        self.changes.send_modify(|n| *n += 1);
    }

    pub fn watch(&self) -> watch::Receiver<u64> {
        self.changes.subscribe()
    }

    /// Apre il collegamento TCP. Se intanto la rete cambia ricomincia: il
    /// tentativo già partito aspetterebbe secondi prima di riprovare da solo.
    pub async fn dial(&self, host: &str, port: u16) -> io::Result<TcpStream> {
        let mut news = self.watch();
        let tcp = loop {
            tokio::select! {
                r = TcpStream::connect((host, port)) => break r?,
                _ = news.changed() => {}
            }
        };
        if let Ok(a) = tcp.peer_addr() {
            self.peers.lock().unwrap().insert(a.ip());
        }
        Ok(tcp)
    }

    fn routes(&self) -> Routes {
        self.peers.lock().unwrap().iter().map(|ip| (*ip, route(*ip))).collect()
    }

    /// Controlla ogni secondo, per tutta la vita dell'app.
    pub async fn run(&self, tell: impl Fn()) {
        let (mut before, mut clock, mut woke) = (self.routes(), SystemTime::now(), false);
        loop {
            sleep(Duration::from_secs(1)).await;
            // Un secondo durato molto di più: il computer dormiva.
            let now = SystemTime::now();
            woke |= now.duration_since(clock).is_ok_and(|d| d > Duration::from_secs(15));
            clock = now;
            let routes = self.routes();
            // Al risveglio la rete può tornare qualche secondo dopo.
            let ready = woke && routes.values().any(Option::is_some);
            if ready || fresh(&before, &routes) {
                woke = false;
                self.changed();
                tell();
            }
            before = routes;
        }
    }
}

/// Sorveglia una connessione finché è aperta. `say` riceve i secondi passati
/// senza risposte, e 0 quando il server torna a farsi sentire.
pub async fn watch(conn: Weak<Conn>, net: Arc<Net>, say: impl Fn(u64)) {
    let mut news = net.watch();
    let mut quiet = Quiet::default();
    let mut told = false;
    loop {
        let changed = tokio::select! {
            _ = sleep(Duration::from_secs(1)) => false,
            _ = news.changed() => true,
        };
        let Some(conn) = conn.upgrade() else { return };
        if conn.handle.is_closed() {
            return;
        }
        // Un luogo di soli file non tiene una linea aperta: che è caduta lo dice la prossima richiesta.
        if conn.place.is_some() {
            continue;
        }
        let every = conn.every as u64;
        let dead = if changed {
            !answers(&conn).await
        } else {
            let secs = quiet.tick(&conn.line);
            let silent = secs >= every + GRACE;
            if silent || told {
                say(if silent { secs } else { 0 });
            }
            told = silent;
            // Di solito chiude già russh, dopo tre controlli senza risposta. Non
            // può farlo quando è fermo su una scrittura che la rete non accetta.
            secs > every * 4 + GRACE
        };
        if dead {
            conn.cut();
            while !conn.handle.is_closed() {
                sleep(Duration::from_millis(20)).await;
            }
            return;
        }
    }
}

/// Chiede subito al server se c'è ancora.
async fn answers(conn: &Conn) -> bool {
    if conn.gone() {
        return false;
    }
    let (before, waiting) = conn.line.state();
    if !waiting {
        return true;
    }
    timeout(Duration::from_secs(3), async {
        let _ = conn.handle.send_keepalive(true).await;
        while conn.line.state().0 == before && !conn.handle.is_closed() {
            sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strade_nuove() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        let one = |r: Option<&str>| Routes::from([(ip("192.0.2.1"), r.map(ip))]);
        let (none, home, office) = (one(None), one(Some("10.0.0.2")), one(Some("10.9.0.2")));
        assert!(fresh(&none, &home) && fresh(&home, &office));
        // Restare uguale o perdere la rete non è un motivo per riprovare.
        assert!(!fresh(&home, &home) && !fresh(&home, &none));
        // Nemmeno conoscere un server in più.
        assert!(!fresh(&Routes::new(), &home));
    }

    #[test]
    fn indirizzo_locale() {
        assert_eq!(route("127.0.0.1".parse().unwrap()), Some("127.0.0.1".parse().unwrap()));
        let line = |a: &str| Line { local: Some(a.parse().unwrap()), ..Default::default() };
        assert!(!line("127.0.0.1:5000").gone());
        assert!(line("192.0.2.77:5000").gone());
        assert!(!Line::default().gone());
    }
}
