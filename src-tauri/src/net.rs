//! Protocolli diversi da SSH: Telnet, VNC (solo trasporto), seriale e RDP.

use std::io::ErrorKind;
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::mpsc;

use crate::ssh::{err, Conn, Res};
use crate::store::Session;
use crate::term::{Flow, Term, TermCmd, TermOut};

pub trait Stream: AsyncRead + AsyncWrite + Send + Unpin {}
impl<T: AsyncRead + AsyncWrite + Send + Unpin> Stream for T {}

/// Connessione TCP diretta, oppure attraverso un jump host SSH.
pub async fn dial(via: Option<Arc<Conn>>, host: &str, port: u16) -> Res<Box<dyn Stream>> {
    if let Some(conn) = via {
        let ch = conn
            .handle
            .channel_open_direct_tcpip(host, port as u32, "127.0.0.1", 0)
            .await
            .map_err(|e| format!("Il jump host non riesce a raggiungere {host}:{port}: {e}"))?;
        return Ok(Box::new(ch.into_stream()));
    }
    let tcp = tokio::time::timeout(Duration::from_secs(15), TcpStream::connect((host, port)))
        .await
        .map_err(|_| format!("{host}:{port} non risponde"))?
        .map_err(|e| format!("{host}:{port}: {e}"))?;
    let _ = tcp.set_nodelay(true);
    Ok(Box::new(tcp))
}

/// Collega un flusso di byte all'interfaccia senza interpretarlo.
pub fn raw(stream: Box<dyn Stream>, out: impl Fn(TermOut) + Send + 'static) -> Term {
    run(stream, None, out)
}

pub fn telnet(stream: Box<dyn Stream>, cols: u32, rows: u32, out: impl Fn(TermOut) + Send + 'static) -> Term {
    run(stream, Some(Telnet::new(cols, rows)), out)
}

fn run(stream: Box<dyn Stream>, mut telnet: Option<Telnet>, out: impl Fn(TermOut) + Send + 'static) -> Term {
    let (mut r, mut w) = tokio::io::split(stream);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let flow = Arc::new(Flow::default());
    let f = flow.clone();
    tokio::spawn(async move {
        let mut buf = vec![0u8; 32 * 1024];
        let reason = loop {
            tokio::select! {
                cmd = rx.recv() => {
                    let bytes = match cmd {
                        Some(TermCmd::Data(d)) => match &telnet {
                            Some(_) => Telnet::escape(&d),
                            None => d,
                        },
                        Some(TermCmd::Resize(c, r)) => match &mut telnet {
                            Some(t) => t.resize(c, r),
                            None => continue,
                        },
                        Some(TermCmd::Close) | None => break "Connessione chiusa".to_string(),
                    };
                    if let Err(e) = w.write_all(&bytes).await { break e.to_string() }
                    let _ = w.flush().await;
                }
                n = async { f.ready().await; r.read(&mut buf).await } => {
                    let n = match n {
                        Ok(0) => break "Connessione chiusa dal server".to_string(),
                        Ok(n) => n,
                        Err(e) => break e.to_string(),
                    };
                    let data = match &mut telnet {
                        Some(t) => {
                            let (data, reply) = t.feed(&buf[..n]);
                            if !reply.is_empty() {
                                if let Err(e) = w.write_all(&reply).await { break e.to_string() }
                                let _ = w.flush().await;
                            }
                            data
                        }
                        None => buf[..n].to_vec(),
                    };
                    if !data.is_empty() {
                        f.sent(data.len());
                        out(TermOut::Data(data));
                    }
                }
            }
        };
        let _ = w.shutdown().await;
        out(TermOut::Exit(reason));
    });
    Term { tx, flow }
}

const IAC: u8 = 255;
const DONT: u8 = 254;
const DO: u8 = 253;
const WONT: u8 = 252;
const WILL: u8 = 251;
const SB: u8 = 250;
const SE: u8 = 240;
const BINARY: u8 = 0;
const ECHO: u8 = 1;
const SGA: u8 = 3;
const TTYPE: u8 = 24;
const NAWS: u8 = 31;

enum State {
    Data,
    Cr,
    Iac,
    Verb(u8),
    Sub(Vec<u8>),
    SubIac(Vec<u8>),
}

/// Negoziazione Telnet (RFC 854, 855, 1073, 1091).
struct Telnet {
    state: State,
    size: (u32, u32),
    naws: bool,
    /// Opzioni già attive lato nostro e lato server: evitano cicli di risposte.
    ours: [bool; 256],
    theirs: [bool; 256],
}

impl Telnet {
    fn new(cols: u32, rows: u32) -> Self {
        Self { state: State::Data, size: (cols, rows), naws: false, ours: [false; 256], theirs: [false; 256] }
    }

    fn escape(data: &[u8]) -> Vec<u8> {
        let mut v = Vec::with_capacity(data.len());
        for &b in data {
            match b {
                IAC => v.extend([IAC, IAC]),
                // A fine riga il protocollo vuole CR LF oppure CR NUL.
                b'\r' => v.extend([b'\r', 0]),
                _ => v.push(b),
            }
        }
        v
    }

    fn window(&self) -> Vec<u8> {
        let mut v = vec![IAC, SB, NAWS];
        for n in [self.size.0, self.size.1] {
            for b in (n.min(u16::MAX as u32) as u16).to_be_bytes() {
                v.push(b);
                if b == IAC {
                    v.push(IAC);
                }
            }
        }
        v.extend([IAC, SE]);
        v
    }

    fn resize(&mut self, cols: u32, rows: u32) -> Vec<u8> {
        self.size = (cols, rows);
        if self.naws { self.window() } else { vec![] }
    }

    fn option(&mut self, verb: u8, opt: u8, reply: &mut Vec<u8>) {
        let i = opt as usize;
        match verb {
            WILL if matches!(opt, ECHO | SGA | BINARY) => {
                if !self.theirs[i] {
                    self.theirs[i] = true;
                    reply.extend([IAC, DO, opt]);
                }
            }
            WILL => reply.extend([IAC, DONT, opt]),
            WONT => {
                if self.theirs[i] {
                    self.theirs[i] = false;
                    reply.extend([IAC, DONT, opt]);
                }
            }
            DO if matches!(opt, SGA | TTYPE | NAWS | BINARY) => {
                if !self.ours[i] {
                    self.ours[i] = true;
                    reply.extend([IAC, WILL, opt]);
                    if opt == NAWS {
                        self.naws = true;
                        reply.extend(self.window());
                    }
                }
            }
            DO => reply.extend([IAC, WONT, opt]),
            DONT => {
                if self.ours[i] {
                    self.ours[i] = false;
                    self.naws &= opt != NAWS;
                    reply.extend([IAC, WONT, opt]);
                }
            }
            _ => {}
        }
    }

    /// Separa il testo dai comandi; restituisce `(testo, risposta)`.
    fn feed(&mut self, input: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let (mut data, mut reply) = (Vec::with_capacity(input.len()), vec![]);
        for &b in input {
            self.state = match std::mem::replace(&mut self.state, State::Data) {
                State::Cr if b == 0 => State::Data,
                State::Data | State::Cr => match b {
                    IAC => State::Iac,
                    b'\r' => {
                        data.push(b);
                        State::Cr
                    }
                    _ => {
                        data.push(b);
                        State::Data
                    }
                },
                State::Iac => match b {
                    IAC => {
                        data.push(IAC);
                        State::Data
                    }
                    WILL | WONT | DO | DONT => State::Verb(b),
                    SB => State::Sub(vec![]),
                    _ => State::Data,
                },
                State::Verb(v) => {
                    self.option(v, b, &mut reply);
                    State::Data
                }
                State::Sub(s) if b == IAC => State::SubIac(s),
                State::Sub(mut s) => {
                    // Un server ostile non deve poter riempire la memoria.
                    if s.len() < 1024 {
                        s.push(b);
                    }
                    State::Sub(s)
                }
                State::SubIac(s) if b == SE => {
                    if s.starts_with(&[TTYPE, 1]) {
                        reply.extend([IAC, SB, TTYPE, 0]);
                        reply.extend(b"xterm-256color");
                        reply.extend([IAC, SE]);
                    }
                    State::Data
                }
                State::SubIac(mut s) => {
                    s.push(b);
                    State::Sub(s)
                }
            };
        }
        (data, reply)
    }
}

pub fn serial_ports() -> Res<Vec<String>> {
    let mut v: Vec<String> = serial2::SerialPort::available_ports()
        .map_err(err)?
        .into_iter()
        .map(|p| p.display().to_string())
        .collect();
    v.sort();
    Ok(v)
}

/// Porta seriale 8N1 senza controllo di flusso.
pub fn serial(path: &str, baud: u32, out: impl Fn(TermOut) + Send + 'static) -> Res<Term> {
    let mut port = serial2::SerialPort::open(path, baud).map_err(|e| format!("{path}: {e}"))?;
    port.set_read_timeout(Duration::from_millis(100)).map_err(err)?;
    let port = Arc::new(port);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let flow = Arc::new(Flow::default());
    let done = Arc::new(std::sync::atomic::AtomicBool::new(false));

    let (p, d) = (port.clone(), done.clone());
    std::thread::spawn(move || {
        while let Some(cmd) = rx.blocking_recv() {
            match cmd {
                TermCmd::Data(b) if p.write_all(&b).is_err() => break,
                TermCmd::Close => break,
                _ => {}
            }
        }
        d.store(true, std::sync::atomic::Ordering::SeqCst);
    });

    let f = flow.clone();
    let rt = tokio::runtime::Handle::current();
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 4096];
        let reason = loop {
            if done.load(std::sync::atomic::Ordering::SeqCst) {
                break "Porta chiusa".to_string();
            }
            rt.block_on(f.ready());
            match port.read(&mut buf) {
                Ok(0) => break "Dispositivo scollegato".into(),
                Ok(n) => {
                    f.sent(n);
                    out(TermOut::Data(buf[..n].to_vec()));
                }
                Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::Interrupted | ErrorKind::WouldBlock) => {}
                Err(e) => break format!("Dispositivo scollegato: {e}"),
            }
        };
        out(TermOut::Exit(reason));
    });
    Ok(Term { tx, flow })
}

/// Apre il client Desktop remoto già installato nel sistema.
pub fn rdp(s: &Session, host: &str, port: u16) -> Res<()> {
    if [host, &s.user].iter().any(|v| v.chars().any(char::is_control)) {
        return Err("Host o utente non validi".into());
    }
    let address = if host.contains(':') { format!("[{host}]:{port}") } else { format!("{host}:{port}") };

    #[cfg(target_os = "linux")]
    {
        let mut args = vec![format!("/v:{address}"), "/dynamic-resolution".into(), "+clipboard".into()];
        if !s.user.is_empty() {
            args.push(format!("/u:{}", s.user));
        }
        for bin in ["xfreerdp3", "xfreerdp", "wlfreerdp"] {
            match std::process::Command::new(bin).args(&args).spawn() {
                Ok(mut child) => {
                    std::thread::spawn(move || child.wait());
                    return Ok(());
                }
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(err(e)),
            }
        }
        Err("Per il Desktop remoto installa FreeRDP (pacchetto freerdp)".into())
    }

    #[cfg(not(target_os = "linux"))]
    {
        let dir = crate::store::dir()?.join("rdp");
        std::fs::create_dir_all(&dir).map_err(err)?;
        let name = if s.id.is_empty() { "rapida" } else { &s.id };
        let file = dir.join(format!("{name}.rdp"));
        let mut text = format!(
            "full address:s:{address}\r\nprompt for credentials:i:1\r\nauthentication level:i:2\r\n\
             redirectclipboard:i:1\r\ndynamic resolution:i:1\r\n"
        );
        if !s.user.is_empty() {
            text += &format!("username:s:{}\r\n", s.user);
        }
        std::fs::write(&file, text).map_err(err)?;
        let program = if cfg!(windows) { "mstsc.exe" } else { "/usr/bin/open" };
        let mut child = std::process::Command::new(program).arg(&file).spawn().map_err(err)?;
        if cfg!(windows) {
            std::thread::spawn(move || child.wait());
        } else if !child.wait().map_err(err)?.success() {
            return Err("Nessuna app per il Desktop remoto: installa Windows App di Microsoft".into());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn telnet_negozia_e_separa() {
        let mut t = Telnet::new(80, 24);
        let (d, r) = t.feed(&[b'a', IAC, WILL, ECHO, b'b', IAC, IAC, b'\r', 0, b'\n', IAC, DO, NAWS]);
        assert_eq!(d, [b'a', b'b', IAC, b'\r', b'\n']);
        assert_eq!(r, [IAC, DO, ECHO, IAC, WILL, NAWS, IAC, SB, NAWS, 0, 80, 0, 24, IAC, SE]);
        // Ripetere la richiesta non genera un'altra risposta.
        assert!(t.feed(&[IAC, WILL, ECHO]).1.is_empty());
        // Comando spezzato tra due letture.
        assert!(t.feed(&[IAC]).1.is_empty());
        assert_eq!(t.feed(&[DO, 99]).1, [IAC, WONT, 99]);
        assert_eq!(Telnet::escape(&[IAC, b'\r']), [IAC, IAC, b'\r', 0]);
    }
}
