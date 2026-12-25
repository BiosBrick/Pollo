//! Strade verso il primo server: proxy SOCKS5 e HTTP, oppure un programma di
//! questo computer (`ProxyCommand`). Ogni errore dice chi non ha risposto.

use std::io;
use std::path::Path;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::{Arc, LazyLock, Mutex};
use std::task::{Context, Poll};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpStream;
use tokio::process::{Child, ChildStdin, ChildStdout, Command};

use crate::backup::clean;
use crate::disk;
use crate::ssh::{err, Answer, Ask, Env, Field, Res};
use crate::store::Session;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Proxy {
    /// "" segue la cartella, poi "none", "socks5", "http" oppure "command"
    pub kind: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub command: String,
}

impl Proxy {
    /// Voce del portachiavi con la password: vale per tutti i server dietro lo stesso proxy.
    pub(crate) fn secret_id(&self) -> String {
        format!("proxy:{}@{}:{}", self.user, self.host, self.port)
    }
}

// ---- SOCKS5 e HTTP ----

async fn reach(p: &Proxy, env: &Env) -> Res<TcpStream> {
    let at = format!("{}:{}", p.host, p.port);
    let tcp = tokio::time::timeout(Duration::from_secs(15), env.mode.net.dial(&p.host, p.port))
        .await
        .map_err(|_| format!("Il proxy {at} non risponde"))?
        .map_err(|e| format!("Il proxy {at} non risponde: {e}"))?;
    let _ = tcp.set_nodelay(true);
    Ok(tcp)
}

/// Com'è andata la richiesta al proxy.
enum Reply {
    Open,
    /// Serve la password, oppure quella data è sbagliata.
    Password,
}

async fn socks5(tcp: &mut TcpStream, p: &Proxy, password: Option<&str>, host: &str, port: u16) -> Res<Reply> {
    let odd = |e: io::Error| format!("Il proxy non parla SOCKS5: {e}");
    let hello: &[u8] = if p.user.is_empty() { &[5, 1, 0] } else { &[5, 2, 0, 2] };
    tcp.write_all(hello).await.map_err(odd)?;
    let mut r = [0; 2];
    tcp.read_exact(&mut r).await.map_err(odd)?;
    match r {
        [5, 0] => {}
        [5, 2] if !p.user.is_empty() => {
            let Some(password) = password else { return Ok(Reply::Password) };
            if p.user.len() > 255 || password.len() > 255 {
                return Err("Nome utente o password troppo lunghi per il proxy".into());
            }
            let mut m = vec![1, p.user.len() as u8];
            m.extend(p.user.as_bytes());
            m.push(password.len() as u8);
            m.extend(password.as_bytes());
            tcp.write_all(&m).await.map_err(odd)?;
            tcp.read_exact(&mut r).await.map_err(odd)?;
            if r[1] != 0 {
                return Ok(Reply::Password);
            }
        }
        [5, _] => return Err("Il proxy chiede un nome utente: scrivilo nella connessione".into()),
        _ => return Err("Il proxy non parla SOCKS5".into()),
    }
    // Il nome lo risolve il proxy: spesso qui non esiste.
    let mut m = vec![5, 1, 0];
    match host.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(a)) => { m.push(1); m.extend(a.octets()) }
        Ok(std::net::IpAddr::V6(a)) => { m.push(4); m.extend(a.octets()) }
        Err(_) if host.len() > 255 => return Err("Indirizzo non valido".into()),
        Err(_) => { m.extend([3, host.len() as u8]); m.extend(host.as_bytes()) }
    }
    m.extend(port.to_be_bytes());
    tcp.write_all(&m).await.map_err(odd)?;
    let mut r = [0; 4];
    tcp.read_exact(&mut r).await.map_err(odd)?;
    if r[1] != 0 {
        let why = match r[1] {
            2 => "non è permesso dalle regole del proxy",
            3 => "rete non raggiungibile",
            4 => "server non raggiungibile",
            5 => "il server rifiuta la connessione",
            6 => "tempo scaduto",
            _ => "errore del proxy",
        };
        return Err(format!("Il proxy risponde, ma non raggiunge il server: {why}"));
    }
    let left = match r[3] {
        1 => 4,
        4 => 16,
        3 => tcp.read_u8().await.map_err(odd)? as usize,
        _ => return Err("Il proxy non parla SOCKS5".into()),
    };
    tcp.read_exact(&mut vec![0; left + 2]).await.map_err(odd)?;
    Ok(Reply::Open)
}

async fn http(tcp: &mut TcpStream, p: &Proxy, password: Option<&str>, host: &str, port: u16) -> Res<Reply> {
    let odd = |e: io::Error| format!("Il proxy non parla HTTP: {e}");
    if host.chars().chain(p.user.chars()).any(|c| c.is_control() || c.is_whitespace()) {
        return Err("Indirizzo non valido".into());
    }
    let to = if host.contains(':') { format!("[{host}]:{port}") } else { format!("{host}:{port}") };
    let auth = password.map_or(String::new(), |pw| format!("Proxy-Authorization: Basic {}\r\n", base64(format!("{}:{pw}", p.user).as_bytes())));
    tcp.write_all(format!("CONNECT {to} HTTP/1.1\r\nHost: {to}\r\n{auth}\r\n").as_bytes()).await.map_err(odd)?;
    // Un byte alla volta: dopo la riga vuota parla già il server SSH.
    let mut head = vec![];
    while !head.ends_with(b"\r\n\r\n") {
        if head.len() > 16 * 1024 {
            return Err("Il proxy non parla HTTP".into());
        }
        head.push(tcp.read_u8().await.map_err(odd)?);
    }
    let head = String::from_utf8_lossy(&head);
    let first = head.lines().next().unwrap_or_default();
    let mut words = first.split_whitespace();
    if !words.next().is_some_and(|w| w.starts_with("HTTP/1.")) {
        return Err("Il proxy non parla HTTP".into());
    }
    match words.next().and_then(|c| c.parse::<u16>().ok()) {
        Some(200..=299) => Ok(Reply::Open),
        Some(407) if p.user.is_empty() => Err("Il proxy chiede un nome utente: scrivilo nella connessione".into()),
        Some(407) => Ok(Reply::Password),
        Some(403) => Err("Il proxy risponde, ma non raggiunge il server: non è permesso dalle regole del proxy".into()),
        _ => Err(format!("Il proxy risponde, ma non raggiunge il server: {first}")),
    }
}

pub(crate) fn base64(data: &[u8]) -> String {
    const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    data.chunks(3)
        .flat_map(|c| {
            let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
            [0, 1, 2, 3].map(|i| if i > c.len() { '=' } else { ABC[(n >> (18 - 6 * i) & 63) as usize] as char })
        })
        .collect()
}

/// Password da ricordare nel portachiavi, se l'utente lo ha chiesto.
pub type Keep = Option<(String, String)>;

/// Collegamento verso `host:port` attraverso un proxy SOCKS5 o HTTP.
pub async fn dial(p: &Proxy, host: &str, port: u16, env: &Env) -> Res<(TcpStream, Keep)> {
    if p.host.is_empty() || p.port == 0 {
        return Err("Indirizzo del proxy mancante".into());
    }
    let id = p.secret_id();
    let mut recall = env.recall(id.clone());
    let mut password: Option<String> = None;
    let (mut keep, mut typed) = (false, false);
    // La password si chiede solo se il proxy la vuole davvero.
    for attempt in 0..5 {
        let mut tcp = reach(p, env).await?;
        let talk = async {
            if p.kind == "http" { http(&mut tcp, p, password.as_deref(), host, port).await } else { socks5(&mut tcp, p, password.as_deref(), host, port).await }
        };
        let reply = tokio::time::timeout(Duration::from_secs(30), talk)
            .await
            .map_err(|_| format!("Il proxy {}:{} non risponde", p.host, p.port))??;
        if let Reply::Open = reply {
            // Quella salvata si rilegge ogni volta: non resta in memoria.
            if let Some(pw) = password.as_ref().filter(|_| typed) {
                recall.accepted(pw);
            }
            return Ok((tcp, password.filter(|_| keep).map(|pw| (id, pw))));
        }
        if attempt == 0 {
            password = env.saved(&id).await;
        } else {
            password = None;
        }
        if password.is_none() {
            password = recall.next().await;
        }
        if password.is_none() {
            let a: Answer = env
                .ask(Ask {
                    kind: "secret",
                    title: format!("Proxy {}@{}:{}", p.user, p.host, p.port),
                    message: if attempt == 0 { String::new() } else { "Password non accettata, riprova.".into() },
                    fields: vec![Field { label: "Password".into(), echo: false }],
                    can_remember: true,
                    change: None,
                })
                .await
                .ok_or("Accesso annullato")?;
            (keep, typed) = (a.remember, true);
            password = Some(a.values.into_iter().next().unwrap_or_default());
        }
    }
    Err("Accesso negato dal proxy".into())
}

// ---- programma di questo computer ----

/// Sostituisce %h, %p, %r, %n e %u. Indirizzo e utente possono venire da un
/// catalogo altrui: niente che la shell possa leggere come un altro comando.
pub fn expand(command: &str, s: &Session) -> Res<String> {
    let safe = |v: &str| -> Res<String> {
        let ok = !v.is_empty() && !v.starts_with('-') && v.chars().all(|c| c.is_alphanumeric() || "._-:@+/%".contains(c));
        // Su Windows cmd espande %NOME%.
        if ok && !(cfg!(windows) && v.contains('%')) { Ok(v.into()) } else { Err(format!("Nel comando del proxy non si può usare questo valore: {v}")) }
    };
    let mut out = String::new();
    let mut it = command.chars();
    while let Some(c) = it.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('%') => out.push('%'),
            Some('h') => out += &safe(&s.host)?,
            Some('p') => out += &s.port.to_string(),
            Some('r') => out += &safe(&s.user)?,
            Some('n') => out += &safe(if s.name.is_empty() { &s.host } else { &s.name })?,
            Some('u') => out += &safe(&crate::config::local_user())?,
            c => return Err(format!("Il comando del proxy contiene una sigla sconosciuta: %{}", c.map(String::from).unwrap_or_default())),
        }
    }
    Ok(out)
}

/// Un elenco che non si legge è un errore: trattarlo come vuoto farebbe cancellare gli altri sì al prossimo.
fn trusted(file: &Path) -> Res<Vec<String>> {
    match std::fs::read(file) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("{} è danneggiato: {e}", file.display())),
        Err(_) if file.as_os_str().is_empty() => Ok(vec![]),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(format!("{}: {e}", file.display())),
    }
}

/// Un comando mai approvato su questo computer si mostra per intero e parte
/// solo con un sì. Cambiarne una lettera lo rende un comando nuovo. L'elenco
/// degli approvati non entra nelle esportazioni e non si può importare.
async fn approve(command: &str, full: &str, env: &Env) -> Res<()> {
    // Con molti server insieme la stessa domanda si fa una volta sola.
    static TURN: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(Default::default);
    let file = &env.mode.trusted;
    let known = || trusted(file).map(|all| all.iter().any(|c| c == command));
    // Prima del turno: una domanda senza risposta non deve fermare chi non ne ha.
    if known()? {
        return Ok(());
    }
    let _turn = {
        let _pause = env.mode.pause();
        TURN.lock().await
    };
    if known()? {
        return Ok(());
    }
    env.ask(Ask {
        kind: "command",
        title: "Eseguire un programma su questo computer?".into(),
        message: full.into(),
        fields: vec![],
        can_remember: false,
        change: None,
    })
    .await
    .ok_or("Comando del proxy non approvato")?;
    if file.as_os_str().is_empty() {
        return Ok(());
    }
    let mut all = trusted(file)?;
    all.push(command.into());
    disk::write(file, &serde_json::to_vec_pretty(&all).map_err(err)?)
}

/// Ciò che il programma ha scritto tra gli errori: spiega perché non funziona.
pub struct Said {
    text: Arc<Mutex<Vec<u8>>>,
    read: tokio::task::JoinHandle<()>,
}

pub struct Piped {
    child: Option<Child>,
    input: ChildStdin,
    output: ChildStdout,
}

/// Chiuso il canale il programma ha un secondo per finire da solo, e per
/// scrivere che cosa non andava; poi viene fermato.
impl Drop for Piped {
    fn drop(&mut self) {
        if let (Some(mut child), Ok(now)) = (self.child.take(), tokio::runtime::Handle::try_current()) {
            now.spawn(async move { drop(tokio::time::timeout(Duration::from_secs(1), child.wait()).await) });
        }
    }
}

pub async fn command(s: &Session, env: &Env) -> Res<(Piped, Said)> {
    let command = s.proxy.command.trim();
    if command.is_empty() {
        return Err("Comando del proxy mancante".into());
    }
    // La domanda deve mostrare proprio ciò che parte.
    if clean(command) != command || command.contains('\n') {
        return Err("Il comando del proxy contiene caratteri non ammessi".into());
    }
    let full = expand(command, s)?;
    approve(command, &full, env).await?;
    #[cfg(unix)]
    let mut c = {
        let mut c = Command::new("/bin/sh");
        c.arg("-c").arg(format!("exec {full}"));
        // Aperta dal desktop l'app non conosce le cartelle aggiunte dalla shell.
        let path = std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".into());
        c.env("PATH", format!("{path}:/opt/homebrew/bin:/usr/local/bin"));
        c
    };
    #[cfg(windows)]
    let mut c = {
        let mut c = Command::new("cmd");
        c.raw_arg(format!("/D /S /C \"{full}\""));
        c.creation_flags(0x0800_0000); // senza finestra
        c
    };
    let mut child = c
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("Il comando del proxy non parte: {e}"))?;
    let (input, output, mut errors) = (child.stdin.take().unwrap(), child.stdout.take().unwrap(), child.stderr.take().unwrap());
    let text = Arc::new(Mutex::new(vec![]));
    let into = text.clone();
    let read = tokio::spawn(async move {
        let mut buf = [0; 1024];
        // Si legge fino alla fine: con il canale pieno il programma si fermerebbe.
        while let Ok(n @ 1..) = errors.read(&mut buf).await {
            let mut v = into.lock().unwrap();
            v.extend_from_slice(&buf[..n]);
            let extra = v.len().saturating_sub(2000);
            v.drain(..extra);
        }
    });
    Ok((Piped { child: Some(child), input, output }, Said { text, read }))
}

/// Il messaggio quando la connessione cade prima ancora di cominciare.
pub async fn blame(said: &mut Said) -> String {
    // Le ultime parole possono arrivare dopo la caduta.
    let _ = tokio::time::timeout(Duration::from_secs(2), &mut said.read).await;
    let text = String::from_utf8_lossy(&said.text.lock().unwrap()).trim().to_string();
    if text.is_empty() {
        "Il comando del proxy è terminato senza raggiungere il server".into()
    } else {
        format!("Il comando del proxy non raggiunge il server: {text}")
    }
}

impl AsyncRead for Piped {
    fn poll_read(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &mut ReadBuf<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.output).poll_read(cx, buf)
    }
}

impl AsyncWrite for Piped {
    fn poll_write(mut self: Pin<&mut Self>, cx: &mut Context<'_>, buf: &[u8]) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.input).poll_write(cx, buf)
    }
    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.input).poll_flush(cx)
    }
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.input).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sigle_del_comando() {
        let s = Session { host: "db.x".into(), port: 2222, user: "io".into(), name: "db".into(), ..Default::default() };
        assert_eq!(expand("nc -X 5 %h %p # %r %n 100%%", &s).unwrap(), "nc -X 5 db.x 2222 # io db 100%");
        assert!(expand("nc %z", &s).is_err() && expand("nc %", &s).is_err());
        for host in ["a;rm -rf ~", "$(id)", "`id`", "-oProxyCommand=x", "a b", "a\nb", "a'b", ""] {
            assert!(expand("nc %h", &Session { host: host.into(), ..s.clone() }).is_err(), "{host}");
        }
    }

    #[test]
    fn base64_con_riempimento() {
        assert_eq!(["", "a", "ab", "abc", "io:pw"].map(|t| base64(t.as_bytes())), ["", "YQ==", "YWI=", "YWJj", "aW86cHc="]);
    }
}
