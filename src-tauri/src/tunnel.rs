//! Tunnel SSH: locale (-L), remoto (-R) e SOCKS5 dinamico (-D).
//! I tunnel di un terminale finiscono con lui; quelli del [`Keeper`] hanno una
//! connessione propria, che si riapre da sola.

use std::collections::HashMap;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, Notify};
use tokio::task::JoinSet;

use crate::line::{self, Net};
use crate::ssh::{err, BoxFut, Conn, Env, Res};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelSpec {
    pub id: String,
    /// "local", "remote" oppure "dynamic"
    pub kind: String,
    pub listen_port: u16,
    /// Nei tunnel locali può essere il percorso di un socket Unix del server.
    #[serde(default)]
    pub target_host: String,
    #[serde(default)]
    pub target_port: u16,
    /// Si apre insieme all'app, senza terminale.
    #[serde(default)]
    pub auto_start: bool,
}

#[derive(Default)]
pub struct Traffic {
    pub up: AtomicU64,
    pub down: AtomicU64,
}

/// Lato locale di una connessione: conta i byte mentre passano.
pub struct Counted<S> {
    io: S,
    traffic: Arc<Traffic>,
}

impl<S> Counted<S> {
    pub fn new(io: S, traffic: Arc<Traffic>) -> Self {
        Counted { io, traffic }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for Counted<S> {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<std::io::Result<()>> {
        let before = buf.filled().len();
        let r = Pin::new(&mut self.io).poll_read(cx, buf);
        self.traffic.up.fetch_add((buf.filled().len() - before) as u64, Relaxed);
        r
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for Counted<S> {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, data: &[u8]) -> Poll<std::io::Result<usize>> {
        let r = Pin::new(&mut self.io).poll_write(cx, data);
        if let Poll::Ready(Ok(n)) = r {
            self.traffic.down.fetch_add(n as u64, Relaxed);
        }
        r
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.io).poll_shutdown(cx)
    }
}

/// La connessione da usare adesso; `None` mentre si sta riaprendo.
type Line = watch::Receiver<Option<Arc<Conn>>>;

pub struct Tunnel {
    task: Option<tokio::task::JoinHandle<()>>,
    remote_port: Option<u32>,
    pub port: u16,
    pub spec: TunnelSpec,
    pub traffic: Arc<Traffic>,
}

impl Drop for Tunnel {
    fn drop(&mut self) {
        if let Some(task) = &self.task {
            task.abort();
        }
    }
}

/// Avvia il tunnel. In ascolto solo su loopback, mai sulla rete.
pub async fn start(conn: Arc<Conn>, spec: &TunnelSpec) -> Res<Tunnel> {
    check(spec)?;
    if spec.kind == "remote" {
        return remote(&conn, spec, spec.listen_port, Arc::default()).await;
    }
    listen(watch::channel(Some(conn)).1, spec, Arc::default()).await
}

fn check(spec: &TunnelSpec) -> Res<()> {
    if spec.kind == "remote" && spec.target_host.starts_with('/') {
        return Err("I socket Unix funzionano solo nei tunnel verso il server".into());
    }
    Ok(())
}

async fn remote(conn: &Conn, spec: &TunnelSpec, port: u16, traffic: Arc<Traffic>) -> Res<Tunnel> {
    let target = (spec.target_host.clone(), spec.target_port, traffic.clone());
    let requested = port as u32;
    if requested != 0 {
        let mut ports = conn.forwards.lock().unwrap();
        // Il server rifiuterebbe, e la voce da togliere sarebbe quella dell'altro.
        if ports.contains_key(&requested) {
            return Err(format!("La porta {requested} del server è già usata da un altro tunnel"));
        }
        ports.insert(requested, target.clone());
    }
    let port = match conn.handle.tcpip_forward("localhost", requested).await {
        Ok(0) => requested,
        Ok(p) => p,
        Err(e) => {
            conn.forwards.lock().unwrap().remove(&requested);
            return Err(format!("Il server ha rifiutato la porta {requested}: {e}"));
        }
    };
    conn.forwards.lock().unwrap().insert(port, target);
    Ok(Tunnel { task: None, remote_port: Some(port), port: port as u16, spec: spec.clone(), traffic })
}

async fn listen(line: Line, spec: &TunnelSpec, traffic: Arc<Traffic>) -> Res<Tunnel> {
    let listener = bind(spec.listen_port).await?;
    let port = listener.local_addr().map_err(err)?.port();
    let target = (spec.kind != "dynamic").then(|| (spec.target_host.clone(), spec.target_port));
    let count = traffic.clone();
    let task = tokio::spawn(async move {
        // Le connessioni aperte finiscono insieme al tunnel.
        let mut open = JoinSet::new();
        loop {
            while open.try_join_next().is_some() {}
            match listener.accept().await {
                Ok((tcp, _)) => {
                    open.spawn(serve(line.clone(), Counted::new(tcp, count.clone()), target.clone()));
                }
                // Es. troppi file aperti: aspetta invece di girare a vuoto.
                Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
            }
        }
    });
    Ok(Tunnel { task: Some(task), remote_port: None, port, spec: spec.clone(), traffic })
}

pub async fn stop(conn: &Conn, t: Tunnel) {
    if let Some(p) = t.remote_port {
        conn.forwards.lock().unwrap().remove(&p);
        let _ = conn.handle.cancel_tcpip_forward("localhost", p).await;
    }
}

async fn serve(mut line: Line, mut tcp: Counted<TcpStream>, target: Option<(String, u16)>) {
    let socks = target.is_none();
    let (host, port) = match target {
        Some(t) => t,
        None => match socks_request(&mut tcp).await {
            Ok(t) => t,
            Err(_) => return,
        },
    };
    let opened = loop {
        // Mentre la connessione si riapre, il programma aspetta invece di ricevere un errore.
        let ready = line.wait_for(|c| c.as_ref().is_some_and(|c| !c.handle.is_closed()));
        let conn = match tokio::time::timeout(Duration::from_secs(30), ready).await {
            Ok(Ok(c)) => c.clone(),
            _ => None,
        };
        let Some(conn) = conn else { break None };
        let opened = if !socks && host.starts_with('/') {
            conn.handle.channel_open_direct_streamlocal(host.clone()).await
        } else {
            conn.handle.channel_open_direct_tcpip(host.clone(), port as u32, "127.0.0.1", 0).await
        };
        match opened {
            Ok(ch) => break Some(ch),
            Err(_) if conn.handle.is_closed() => {}
            Err(_) => break None,
        }
    };
    if socks {
        let code = if opened.is_some() { 0 } else { 5 };
        if tcp.write_all(&[5, code, 0, 1, 0, 0, 0, 0, 0, 0]).await.is_err() {
            return;
        }
    }
    if let Some(ch) = opened {
        let _ = tokio::io::copy_bidirectional(&mut tcp, &mut ch.into_stream()).await;
    }
}

/// Handshake SOCKS5 senza autenticazione, solo CONNECT.
async fn socks_request(s: &mut Counted<TcpStream>) -> std::io::Result<(String, u16)> {
    let bad = || std::io::Error::from(std::io::ErrorKind::InvalidData);
    if s.read_u8().await? != 5 {
        return Err(bad());
    }
    let mut methods = vec![0; s.read_u8().await? as usize];
    s.read_exact(&mut methods).await?;
    if !methods.contains(&0) {
        s.write_all(&[5, 0xff]).await?;
        return Err(bad());
    }
    s.write_all(&[5, 0]).await?;
    let mut head = [0; 4];
    s.read_exact(&mut head).await?;
    if head[0] != 5 || head[1] != 1 {
        s.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
        return Err(bad());
    }
    let host = match head[3] {
        1 => {
            let mut b = [0; 4];
            s.read_exact(&mut b).await?;
            std::net::Ipv4Addr::from(b).to_string()
        }
        3 => {
            let mut b = vec![0; s.read_u8().await? as usize];
            s.read_exact(&mut b).await?;
            String::from_utf8(b).map_err(|_| bad())?
        }
        4 => {
            let mut b = [0; 16];
            s.read_exact(&mut b).await?;
            std::net::Ipv6Addr::from(b).to_string()
        }
        _ => return Err(bad()),
    };
    Ok((host, s.read_u16().await?))
}

// ---- porte occupate ----

/// Un programma in ascolto su tutte le interfacce non impedisce a macOS e
/// Windows di aprire la stessa porta su loopback: per questo si prova anche a chiamarla.
async fn answers(port: u16) -> bool {
    let call = TcpStream::connect(("127.0.0.1", port));
    matches!(tokio::time::timeout(Duration::from_millis(300), call).await, Ok(Ok(_)))
}

async fn bind(port: u16) -> Res<TcpListener> {
    let busy = port != 0 && answers(port).await;
    if !busy {
        match TcpListener::bind(("127.0.0.1", port)).await {
            Ok(l) => return Ok(l),
            Err(e) if e.kind() == std::io::ErrorKind::AddrInUse => {}
            Err(e) => return Err(format!("Porta locale {port}: {e}")),
        }
    }
    let who = tokio::task::spawn_blocking(move || owner(port)).await.ok().flatten();
    let who = match who {
        Some((_, pid)) if pid == std::process::id() => "un altro tunnel di Shellhen".into(),
        Some((name, _)) => name,
        None => "un altro programma".into(),
    };
    Err(format!("La porta {port} è già usata da {who}. Puoi usare la {}, che è libera.", free_port(port).await?))
}

/// La stessa porta se è libera, altrimenti la prima libera dopo.
pub async fn free_port(port: u16) -> Res<u16> {
    for p in port..=port.saturating_add(50) {
        if p != 0 && !answers(p).await && TcpListener::bind(("127.0.0.1", p)).await.is_ok() {
            return Ok(p);
        }
    }
    TcpListener::bind(("127.0.0.1", 0)).await.and_then(|l| l.local_addr()).map(|a| a.port()).map_err(err)
}

/// Nome e numero del processo in ascolto sulla porta, se il sistema lo dice.
#[cfg(target_os = "macos")]
fn owner(port: u16) -> Option<(String, u32)> {
    let out = std::process::Command::new("/usr/sbin/lsof")
        .args(["-nP", &format!("-iTCP:{port}"), "-sTCP:LISTEN", "-Fpc"])
        .output()
        .ok()?;
    parse_lsof(&String::from_utf8_lossy(&out.stdout))
}

#[cfg(any(target_os = "macos", test))]
fn parse_lsof(out: &str) -> Option<(String, u32)> {
    let field = |c| out.lines().find_map(|l| l.strip_prefix(c));
    Some((field('c')?.to_string(), field('p')?.parse().ok()?))
}

#[cfg(target_os = "linux")]
fn owner(port: u16) -> Option<(String, u32)> {
    let inode = ["/proc/net/tcp", "/proc/net/tcp6"]
        .iter()
        .find_map(|f| parse_proc(&std::fs::read_to_string(f).ok()?, port))?;
    let link = format!("socket:[{inode}]");
    // I processi degli altri utenti non si possono leggere: restano senza nome.
    for p in std::fs::read_dir("/proc").ok()?.flatten() {
        let Some(pid) = p.file_name().to_str().and_then(|n| n.parse().ok()) else { continue };
        let Ok(fds) = std::fs::read_dir(p.path().join("fd")) else { continue };
        if fds.flatten().any(|f| std::fs::read_link(f.path()).is_ok_and(|l| l.as_os_str() == link.as_str())) {
            return Some((std::fs::read_to_string(p.path().join("comm")).ok()?.trim().into(), pid));
        }
    }
    None
}

/// Inode del socket in ascolto (stato 0A) in `/proc/net/tcp`.
#[cfg(any(target_os = "linux", test))]
fn parse_proc(table: &str, port: u16) -> Option<String> {
    let end = format!(":{port:04X}");
    table.lines().skip(1).find_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        (f.get(1)?.ends_with(&end) && *f.get(3)? == "0A").then(|| f.get(9).map(|i| i.to_string()))?
    })
}

#[cfg(windows)]
fn owner(port: u16) -> Option<(String, u32)> {
    use std::os::windows::process::CommandExt;
    // Senza questa opzione lampeggerebbe una finestra nera.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let run = |cmd: &str, args: &[&str]| {
        let out = std::process::Command::new(cmd).args(args).creation_flags(CREATE_NO_WINDOW).output().ok()?;
        Some(String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let pid = parse_netstat(&run("netstat", &["-ano", "-p", "TCP"])?, port)?;
    let list = run("tasklist", &["/FI", &format!(r"PID eq {pid}"), "/FO", "CSV", "/NH"])?;
    Some((list.trim().strip_prefix('"')?.split('"').next()?.into(), pid))
}

/// Lo stato è tradotto da Windows: chi ascolta si riconosce dall'indirizzo remoto vuoto.
#[cfg(any(windows, test))]
fn parse_netstat(out: &str, port: u16) -> Option<u32> {
    let end = format!(":{port}");
    out.lines().find_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        (f.get(1)?.ends_with(&end) && *f.get(2)? == "0.0.0.0:0").then(|| f.last()?.parse().ok())?
    })
}

// ---- tunnel senza terminale ----

/// Apre la connessione; `false` = nessuno davanti allo schermo, non fare domande.
pub type DialFn = Arc<dyn Fn(bool) -> BoxFut<Res<Arc<Conn>>> + Send + Sync>;
/// Avvisa che lo stato è cambiato; il testo c'è solo quando il tunnel si arrende.
pub type ChangedFn = Arc<dyn Fn(Option<String>) + Send + Sync>;

/// La connessione salvata non porta più dove portava all'avvio del tunnel.
pub const MOVED: &str = "La connessione è stata modificata e ora porta altrove: premi Avvia per riaprire il tunnel";

/// Nessuno davanti allo schermo: vale ciò che è già stato scritto e non si fanno
/// domande. Il valore restituito dice se ne serviva una.
pub fn alone(env: &mut Env) -> Arc<AtomicBool> {
    let asked = Arc::new(AtomicBool::new(false));
    (env.mode.automatic, env.mode.again, env.mode.alone) = (true, true, true);
    let a = asked.clone();
    env.ask = Arc::new(move |_| {
        a.store(true, Relaxed);
        Box::pin(async { None })
    });
    asked
}

struct Kept {
    spec: TunnelSpec,
    /// Assente finché il server non ha aperto la sua porta (tunnel remoti).
    tunnel: Option<Tunnel>,
    traffic: Arc<Traffic>,
    port: u16,
    error: String,
}

struct State {
    /// "wait", "on" oppure "off" se si è arreso
    phase: &'static str,
    error: String,
    kept: HashMap<String, Kept>,
}

/// Connessione verso un server, condivisa dai suoi tunnel senza terminale.
struct Link {
    /// Strada fino al server quando è stato avviato.
    route: String,
    net: Arc<Net>,
    line: watch::Sender<Option<Arc<Conn>>>,
    poke: Notify,
    state: Mutex<State>,
    changed: ChangedFn,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// Sessione salvata a cui appartiene; vuota per le connessioni rapide.
    pub session_id: String,
    /// Connessione del terminale che lo tiene aperto; vuota se non dipende da nessuno.
    pub conn_id: String,
    pub spec: TunnelSpec,
    pub port: u16,
    pub state: &'static str,
    pub error: String,
    pub up: u64,
    pub down: u64,
}

impl Status {
    pub fn of(t: &Tunnel, session_id: &str, conn_id: &str) -> Status {
        Status {
            session_id: session_id.into(),
            conn_id: conn_id.into(),
            spec: t.spec.clone(),
            port: t.port,
            state: "on",
            error: String::new(),
            up: t.traffic.up.load(Relaxed),
            down: t.traffic.down.load(Relaxed),
        }
    }
}

/// Riprovare da soli non servirebbe, e troppi accessi sbagliati bloccano l'utente.
fn hopeless(e: &str) -> bool {
    [
        "Accesso negato", "Accesso annullato", "è cambiata", "non accettata", "troppe chiavi", "passphrase", "non leggibile",
        "known_hosts", "jump host non esiste", "formano un ciclo", "deve essere una sessione SSH", "Serve una tua risposta",
        "La connessione salvata non esiste", "ora porta altrove",
    ]
    .iter()
    .any(|t| e.contains(t))
}

impl Link {
    fn set(&self, phase: &'static str, error: String) {
        let mut s = self.state.lock().unwrap();
        s.phase = phase;
        s.error = error;
    }

    /// Cambia stato e chiude i tunnel che senza connessione non valgono più.
    fn lose(&self, phase: &'static str, error: &str, gone: fn(&Kept) -> bool) {
        let mut s = self.state.lock().unwrap();
        (s.phase, s.error) = (phase, error.into());
        s.kept.values_mut().filter(|k| gone(k)).for_each(|k| k.tunnel = None);
    }

    /// Tiene aperta la connessione; termina solo quando insistere è inutile.
    async fn keep(self: Arc<Self>, dial: DialFn, mut attended: bool) {
        let mut wait = 1;
        loop {
            let opened = if attended {
                dial(true).await
            } else {
                let slow = |_| Err("Tempo scaduto: il server non risponde".to_string());
                tokio::time::timeout(Duration::from_secs(60), dial(false)).await.unwrap_or_else(slow)
            };
            match opened {
                Ok(conn) => {
                    attended = false;
                    let since = Instant::now();
                    self.line.send_replace(Some(conn.clone()));
                    self.set("on", String::new());
                    (self.changed)(None);
                    // Senza terminale nessun altro si accorgerebbe che la linea è morta.
                    let guard = tokio::spawn(line::watch(Arc::downgrade(&conn), self.net.clone(), |_| {}));
                    self.hold(&conn).await;
                    guard.abort();
                    self.line.send_replace(None);
                    self.lose("wait", "Connessione interrotta", |k| k.spec.kind == "remote");
                    // La linea può essere morta: il saluto non deve bloccare la nuova connessione.
                    let _ = tokio::time::timeout(Duration::from_secs(2), conn.disconnect()).await;
                    if since.elapsed() > Duration::from_secs(60) {
                        wait = 1;
                    }
                }
                Err(e) if hopeless(&e) => {
                    // Senza connessione anche le porte locali devono tornare libere.
                    self.lose("off", &e, |_| true);
                    return (self.changed)(Some(e));
                }
                Err(e) => self.set("wait", e),
            }
            (self.changed)(None);
            tokio::time::sleep(Duration::from_secs(wait)).await;
            wait = (wait * 2).min(30);
        }
    }

    /// Ritorna quando la connessione è caduta.
    async fn hold(&self, conn: &Conn) {
        let mut tick = 0;
        while !conn.handle.is_closed() {
            // Dopo una caduta il server può tenere occupata la porta per un po': si riprova.
            if tick % 5 == 0 {
                self.open_remote(conn).await;
            }
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(2)) => tick += 1,
                _ = self.poke.notified() => tick = 0,
            }
        }
    }

    async fn open_remote(&self, conn: &Conn) {
        let todo: Vec<_> = {
            let s = self.state.lock().unwrap();
            let missing = s.kept.values().filter(|k| k.spec.kind == "remote" && k.tunnel.is_none());
            missing.map(|k| (k.spec.clone(), k.port, k.traffic.clone())).collect()
        };
        for (spec, port, traffic) in todo {
            let opened = remote(conn, &spec, port, traffic).await;
            let mut orphan = None;
            if let Some(k) = self.state.lock().unwrap().kept.get_mut(&spec.id) {
                match opened {
                    Ok(t) => {
                        k.port = t.port;
                        k.error.clear();
                        k.tunnel = Some(t);
                    }
                    Err(e) => k.error = e,
                }
            } else {
                orphan = opened.ok();
            }
            if let Some(t) = orphan {
                stop(conn, t).await;
            }
            (self.changed)(None);
        }
    }
}

#[derive(Default)]
pub struct Keeper {
    links: Mutex<HashMap<String, (Arc<Link>, tokio::task::AbortHandle)>>,
    /// Un avvio alla volta: due insieme aprirebbero due connessioni.
    gate: tokio::sync::Mutex<()>,
    net: Arc<Net>,
}

impl Keeper {
    pub fn new(net: Arc<Net>) -> Self {
        Keeper { net, ..Default::default() }
    }

    fn alive(&self, key: &str) -> Option<Arc<Link>> {
        let links = self.links.lock().unwrap();
        links.get(key).map(|(l, _)| l.clone()).filter(|l| l.state.lock().unwrap().phase != "off")
    }

    /// Porta del tunnel, se è già tenuto aperto verso lo stesso server.
    pub fn port(&self, key: &str, route: &str, id: &str) -> Option<u16> {
        self.alive(key).filter(|l| l.route == route)?.state.lock().unwrap().kept.get(id).map(|k| k.port)
    }

    /// Mette in ascolto la porta e si collega in secondo piano. `route`: la strada
    /// fino al server; con una diversa i tunnel di prima si fermano.
    pub async fn start(&self, key: &str, route: &str, spec: TunnelSpec, dial: DialFn, changed: ChangedFn, attended: bool) -> Res<u16> {
        check(&spec)?;
        let _one = self.gate.lock().await;
        if let Some(port) = self.port(key, route, &spec.id) {
            return Ok(port);
        }
        if self.alive(key).is_some_and(|l| l.route != route) {
            self.leave(key, false).await;
        }
        let old = self.alive(key);
        let link = old.clone().unwrap_or_else(|| {
            let state = State { phase: "wait", error: String::new(), kept: HashMap::new() };
            Arc::new(Link { route: route.into(), net: self.net.clone(), line: watch::channel(None).0, poke: Notify::new(), state: Mutex::new(state), changed })
        });
        let traffic = Arc::<Traffic>::default();
        let tunnel = match spec.kind.as_str() {
            "remote" => None,
            _ => Some(listen(link.line.subscribe(), &spec, traffic.clone()).await?),
        };
        let port = tunnel.as_ref().map_or(spec.listen_port, |t| t.port);
        {
            let mut s = link.state.lock().unwrap();
            if s.phase == "off" {
                return Err(s.error.clone());
            }
            s.kept.insert(spec.id.clone(), Kept { spec, tunnel, traffic, port, error: String::new() });
        }
        if old.is_some() {
            link.poke.notify_one();
        } else {
            let task = tokio::spawn(link.clone().keep(dial, attended)).abort_handle();
            self.links.lock().unwrap().insert(key.into(), (link.clone(), task));
        }
        (link.changed)(None);
        Ok(port)
    }

    pub async fn stop(&self, key: &str, id: &str) {
        let _one = self.gate.lock().await;
        let Some((link, task)) = self.links.lock().unwrap().get(key).cloned() else { return };
        let (gone, empty) = {
            let mut s = link.state.lock().unwrap();
            (s.kept.remove(id), s.kept.is_empty())
        };
        let conn = link.line.borrow().clone();
        if empty {
            task.abort();
            self.links.lock().unwrap().remove(key);
            link.line.send_replace(None);
        }
        // La linea può essere morta: chi ha premuto Ferma non deve aspettare.
        let _ = tokio::time::timeout(Duration::from_secs(3), async {
            let Some(conn) = conn else { return };
            if let Some(t) = gone.and_then(|k| k.tunnel) {
                stop(&conn, t).await;
            }
            if empty {
                conn.disconnect().await;
            }
        })
        .await;
        (link.changed)(None);
    }

    /// Ferma tutti i tunnel di una connessione. Se è stata modificata restano
    /// elencati con il motivo; se è stata eliminata non resta nulla.
    async fn leave(&self, key: &str, deleted: bool) {
        let Some((link, task)) = self.links.lock().unwrap().get(key).cloned() else { return };
        task.abort();
        // Finché non è finito potrebbe ancora cambiare lo stato.
        while !task.is_finished() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        let conn = link.line.send_replace(None);
        link.lose("off", MOVED, |_| true);
        if deleted {
            self.links.lock().unwrap().remove(key);
        }
        if let Some(conn) = conn {
            let _ = tokio::time::timeout(Duration::from_secs(3), conn.disconnect()).await;
        }
        (link.changed)((!deleted).then(|| MOVED.into()));
    }

    /// Ferma i tunnel delle connessioni che ora portano altrove o non ci sono più.
    /// `route`: la strada di oggi, assente per una connessione eliminata.
    pub async fn settle(&self, route: impl Fn(&str) -> Res<Option<String>>) {
        let _one = self.gate.lock().await;
        let all: Vec<_> = self.links.lock().unwrap().iter().map(|(k, (l, _))| (k.clone(), l.clone())).collect();
        for (key, link) in all {
            // Se il catalogo non si legge non si sa nulla: meglio non toccare.
            let Ok(now) = route(&key) else { continue };
            if now.as_ref() == Some(&link.route) {
                continue;
            }
            if now.is_none() || self.alive(&key).is_some() {
                self.leave(&key, now.is_none()).await;
            }
        }
    }

    pub fn list(&self) -> Vec<Status> {
        let mut out = vec![];
        for (key, (link, _)) in self.links.lock().unwrap().iter() {
            let s = link.state.lock().unwrap();
            for k in s.kept.values() {
                let pending = s.phase == "on" && k.tunnel.is_none();
                out.push(Status {
                    session_id: key.clone(),
                    conn_id: String::new(),
                    spec: k.spec.clone(),
                    port: k.port,
                    state: if pending { "wait" } else { s.phase },
                    error: if s.phase == "on" { k.error.clone() } else { s.error.clone() },
                    up: k.traffic.up.load(Relaxed),
                    down: k.traffic.down.load(Relaxed),
                });
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chi_usa_la_porta() {
        assert_eq!(parse_lsof("p812\ncpostgres\nf7\n"), Some(("postgres".into(), 812)));
        assert_eq!(parse_lsof(""), None);
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
             0: 0100007F:1538 0100007F:9C40 01 0:0 00:0 0 0 0 11 1\n   1: 00000000:1538 00000000:0000 0A 0:0 00:0 0 70 0 4242 1\n";
        assert_eq!(parse_proc(table, 5432).as_deref(), Some("4242"));
        assert_eq!(parse_proc(table, 5433), None);
        let net = "  Proto  Indirizzo locale  Indirizzo esterno  Stato  PID\r\n  TCP    127.0.0.1:5432  127.0.0.1:50000  ESTABLISHED  9\r\n\
             \x20 TCP    0.0.0.0:5432   0.0.0.0:0   ABHÖREN   1234\r\n";
        assert_eq!(parse_netstat(net, 5432), Some(1234));
        assert_eq!(parse_netstat(net, 432), None);
    }

    #[test]
    fn quando_non_insistere() {
        assert!(hopeless("db:22: Accesso negato per anna"));
        assert!(!hopeless("db:22: Connection refused (os error 61)"));
        assert!(!hopeless("Tempo scaduto: il server non risponde"));
    }

    #[test]
    fn tunnel_salvati_prima_di_questa_versione() {
        let t: TunnelSpec = serde_json::from_str(r#"{"id":"a","kind":"local","listenPort":0,"targetHost":"h","targetPort":1}"#).unwrap();
        assert!(!t.auto_start);
    }
}
