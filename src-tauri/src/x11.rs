//! X11 forwarding verso il server grafico già presente sul computer.
//!
//! Al server SSH si dà un cookie usa e getta: solo chi lo presenta può
//! aprire finestre, e il cookie vero non lascia mai questo computer.

use std::future::Future;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::Serialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

use crate::net::Stream;
use crate::ssh::{err, Res};

pub const PROTOCOL: &str = "MIT-MAGIC-COOKIE-1";

pub fn new_cookie() -> String {
    hex(&rand::random::<[u8; 16]>())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 || !s.is_ascii() {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

/// Schermi da provare, dal più probabile.
fn displays() -> Vec<String> {
    let mut all: Vec<String> = std::env::var("DISPLAY").into_iter().filter(|d| !d.is_empty()).collect();
    // Su macOS DISPLAY può essere rimasto quello di un XQuartz che non c'è più, o è stato reinstallato.
    if all.is_empty() || cfg!(target_os = "macos") {
        all.push(if cfg!(windows) { "127.0.0.1:0" } else { ":0" }.into());
    }
    all
}

/// Dove risponde uno schermo: un socket di questo computer o una porta.
#[derive(Debug, PartialEq)]
enum Place {
    #[cfg_attr(windows, allow(dead_code))]
    Socket(String),
    Port(String, u16),
}

fn place(display: &str) -> Option<Place> {
    let (host, rest) = display.rsplit_once(':')?;
    let number: u16 = rest.split('.').next()?.parse().ok()?;
    if cfg!(unix) {
        // Su macOS DISPLAY è il percorso di un socket che termina in ":0".
        if display.starts_with('/') {
            let whole = std::path::Path::new(display);
            return Some(Place::Socket(match display.rsplit_once('.') {
                Some((p, _)) if !whole.exists() && std::path::Path::new(p).exists() => p.into(),
                _ => display.into(),
            }));
        }
        if host.is_empty() || host == "unix" {
            return Some(Place::Socket(format!("/tmp/.X11-unix/X{number}")));
        }
    }
    Some(Place::Port(if host.is_empty() { "127.0.0.1" } else { host }.into(), 6000u16.checked_add(number)?))
}

/// Il primo schermo che risponde, con il suo nome.
async fn open_display() -> Res<(Box<dyn Stream>, String)> {
    let all = displays();
    for d in &all {
        let open = async {
            Some(match place(d)? {
                #[cfg(unix)]
                Place::Socket(path) => Box::new(tokio::net::UnixStream::connect(path).await.ok()?),
                #[cfg(not(unix))]
                Place::Socket(_) => return None,
                Place::Port(host, port) => Box::new(tokio::net::TcpStream::connect((host, port)).await.ok()?) as Box<dyn Stream>,
            })
        };
        if let Ok(Some(s)) = tokio::time::timeout(Duration::from_secs(4), open).await {
            return Ok((s, d.clone()));
        }
    }
    let hint = if cfg!(target_os = "macos") {
        "avvia XQuartz"
    } else if cfg!(windows) {
        "avvia un server X, ad esempio VcXsrv"
    } else {
        "serve una sessione grafica X11 o XWayland"
    };
    Err(format!("Nessun server X su {}: {hint}", all[0]))
}

/// Cookie vero del server X locale, se `xauth` lo conosce.
async fn real_cookie(display: &str) -> Option<Vec<u8>> {
    for bin in ["xauth", "/opt/X11/bin/xauth"] {
        let Ok(out) = Command::new(bin).args(["list", display]).output().await else { continue };
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let found = text.lines().find_map(|l| {
            let mut f = l.split_whitespace().skip(1);
            (f.next()? == PROTOCOL).then(|| f.next().and_then(unhex)).flatten()
        });
        if found.is_some() {
            return found;
        }
    }
    None
}

fn pad(n: usize) -> usize {
    n.next_multiple_of(4)
}

/// Verifica il cookie presentato, lo sostituisce con quello vero e collega.
pub async fn serve(remote: impl Stream, expected: String) -> Res<()> {
    serve_on(remote, expected, async {
        let (local, display) = open_display().await?;
        Ok((local, real_cookie(&display).await))
    })
    .await
}

/// `open` parte solo dopo che il cookie si è dimostrato giusto.
async fn serve_on<L: Stream>(mut remote: impl Stream, expected: String, open: impl Future<Output = Res<(L, Option<Vec<u8>>)>>) -> Res<()> {
    let mut head = [0u8; 12];
    remote.read_exact(&mut head).await.map_err(err)?;
    let big = match head[0] {
        b'B' => true,
        b'l' => false,
        _ => return Err("Richiesta X11 non valida".into()),
    };
    let get = |b: [u8; 2]| if big { u16::from_be_bytes(b) } else { u16::from_le_bytes(b) } as usize;
    let put = |n: usize| if big { (n as u16).to_be_bytes() } else { (n as u16).to_le_bytes() };
    let (name_len, data_len) = (get([head[6], head[7]]), get([head[8], head[9]]));
    if name_len > 256 || data_len > 256 {
        return Err("Richiesta X11 non valida".into());
    }
    let mut auth = vec![0u8; pad(name_len) + pad(data_len)];
    remote.read_exact(&mut auth).await.map_err(err)?;
    let data = &auth[pad(name_len)..pad(name_len) + data_len];
    if &auth[..name_len] != PROTOCOL.as_bytes() || hex(data) != expected {
        return Err("Applicazione X11 non autorizzata".into());
    }

    let (mut local, cookie) = open.await?;
    let name = if cookie.is_some() { PROTOCOL.as_bytes() } else { b"" };
    let cookie = cookie.unwrap_or_default();
    head[6..8].copy_from_slice(&put(name.len()));
    head[8..10].copy_from_slice(&put(cookie.len()));
    let mut out = head.to_vec();
    out.extend(name);
    out.resize(12 + pad(name.len()), 0);
    out.extend(&cookie);
    out.resize(12 + pad(name.len()) + pad(cookie.len()), 0);
    local.write_all(&out).await.map_err(err)?;
    let _ = tokio::io::copy_bidirectional(&mut remote, &mut local).await;
    Ok(())
}

// ---- il programma che mostra le finestre ----

/// Che cosa c'è su questo computer.
#[derive(Debug, PartialEq, Serialize)]
pub struct Status {
    /// "ready", "installed" (va avviato) o "missing".
    state: &'static str,
    /// Il programma da installare; vuoto su Linux, dove è parte del sistema.
    program: &'static str,
    /// La sua pagina ufficiale.
    page: &'static str,
}

const PROGRAM: (&str, &str) = if cfg!(target_os = "macos") {
    ("XQuartz", "https://www.xquartz.org")
} else if cfg!(windows) {
    ("VcXsrv", "https://github.com/marchaesen/vcxsrv/releases/latest")
} else {
    ("", "")
};

/// Solo cartelle in cui serve un amministratore per scrivere: altrove un altro utente
/// del computer potrebbe averci messo un programma suo.
fn installed() -> Option<PathBuf> {
    let all: Vec<PathBuf> = if cfg!(target_os = "macos") {
        vec!["/Applications/Utilities/XQuartz.app".into()]
    } else if cfg!(windows) {
        let roots = ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"].into_iter().filter_map(std::env::var_os);
        roots.map(|r| PathBuf::from(r).join("VcXsrv").join("vcxsrv.exe")).collect()
    } else {
        vec![]
    };
    all.into_iter().find(|p| p.exists())
}

/// Vero se una finestra può aprirsi subito.
async fn ready() -> bool {
    // Su macOS quel socket è del sistema: basta collegarsi perché XQuartz parta. Per sapere se c'è non lo si tocca.
    if cfg!(target_os = "macos") && installed().is_some() {
        if let Some(Place::Socket(p)) = displays().first().filter(|d| d.starts_with('/')).and_then(|d| place(d)) {
            if std::path::Path::new(&p).exists() {
                return true;
            }
        }
    }
    open_display().await.is_ok()
}

pub async fn status() -> Status {
    let state = if ready().await {
        "ready"
    } else if installed().is_some() {
        "installed"
    } else {
        "missing"
    };
    Status { state, program: PROGRAM.0, page: PROGRAM.1 }
}

/// Avvia il programma installato e aspetta che risponda. `dpi`: punti per pollice dello schermo.
pub async fn start(dpi: u32) -> Res<()> {
    // Due connessioni aperte insieme non devono avviarne due.
    static ONE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let _one = ONE.lock().await;
    if ready().await {
        return Ok(());
    }
    let program = installed().ok_or("Il programma per le finestre grafiche non è installato")?;
    let mut c = if cfg!(target_os = "macos") {
        let mut c = Command::new("/usr/bin/open");
        c.arg("-g").arg(program);
        c
    } else {
        let mut c = Command::new(program);
        c.args(options(&displays()[0], dpi));
        // Senza, Windows ingrandisce le finestre come immagini e i testi vengono sfocati.
        c.env("__COMPAT_LAYER", "HighDpiAware");
        c
    };
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    c.spawn().map_err(|e| format!("Il programma per le finestre grafiche non è partito: {e}"))?;
    let start = Instant::now();
    while open_display().await.is_err() {
        if start.elapsed() > Duration::from_secs(30) {
            return Err("Il programma per le finestre grafiche è partito ma non risponde".into());
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
    if cfg!(windows) && dpi > 96 {
        // Se non riesce le finestre si aprono lo stesso, con i testi più piccoli.
        let _ = Client::open().await?.scale(dpi).await;
    }
    Ok(())
}

/// Mai `-ac`: aprirebbe lo schermo a tutta la rete. Senza, VcXsrv accetta solo questo computer.
fn options(display: &str, dpi: u32) -> Vec<String> {
    let number = display.rsplit_once(':').and_then(|(_, n)| n.split('.').next()?.parse::<u16>().ok()).unwrap_or(0);
    let mut all: Vec<String> = [&format!(":{number}"), "-multiwindow", "-clipboard", "-noreset"].map(String::from).into();
    if dpi > 96 {
        all.extend(["-dpi".into(), dpi.min(960).to_string()]);
    }
    all
}

// ---- finestra di prova ----

/// Quanto basta del protocollo X11 per aprire una finestra. Passa da [`serve`], cookie compreso:
/// se si vede questa si vedranno anche quelle dei server.
struct Client<S> {
    io: S,
    root: u32,
    base: u32,
    white: u32,
    black: u32,
    /// Quanto ingrandire: 1 su uno schermo normale.
    zoom: i16,
}

const RESOURCE_MANAGER: u32 = 23;
const STRING: u32 = 31;
const WM_NAME: u32 = 39;

fn words(b: &[u8], at: usize) -> Res<u32> {
    b.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).ok_or_else(|| "Risposta X11 non valida".into())
}

fn short(b: &[u8], at: usize) -> Res<u16> {
    b.get(at..at + 2).map(|b| u16::from_le_bytes(b.try_into().unwrap())).ok_or_else(|| "Risposta X11 non valida".into())
}

/// Una richiesta: codice, un dato, poi il resto, con la lunghezza calcolata.
fn request(code: u8, data: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![code, data, 0, 0];
    out.extend(body);
    out.resize(pad(out.len()), 0);
    let len = (out.len() / 4) as u16;
    out[2..4].copy_from_slice(&len.to_le_bytes());
    out
}

fn numbers(all: &[u32]) -> Vec<u8> {
    all.iter().flat_map(|n| n.to_le_bytes()).collect()
}

fn property(window: u32, name: u32, kind: u32, format: u8, value: &[u8]) -> Vec<u8> {
    let mut body = numbers(&[window, name, kind, format.into(), (value.len() / (format as usize / 8)) as u32]);
    body.extend(value);
    request(18, 0, &body)
}

impl Client<tokio::io::DuplexStream> {
    async fn open() -> Res<Self> {
        let cookie = new_cookie();
        let (mine, theirs) = tokio::io::duplex(1 << 16);
        let served = tokio::spawn(serve(theirs, cookie.clone()));
        match Self::greet(mine, &cookie).await {
            Ok(c) => Ok(c),
            // Il motivo vero lo sa chi ha provato a collegarsi allo schermo.
            Err(e) => Err(served.await.ok().and_then(|r| r.err()).unwrap_or(e)),
        }
    }
}

impl<S: Stream> Client<S> {
    async fn greet(mut io: S, cookie: &str) -> Res<Self> {
        let mut hello = vec![b'l', 0, 11, 0, 0, 0, PROTOCOL.len() as u8, 0, 16, 0, 0, 0];
        hello.extend(PROTOCOL.as_bytes());
        hello.resize(12 + pad(PROTOCOL.len()), 0);
        hello.extend(unhex(cookie).unwrap_or_default());
        io.write_all(&hello).await.map_err(err)?;
        let mut head = [0u8; 8];
        io.read_exact(&mut head).await.map_err(err)?;
        let mut b = vec![0u8; short(&head, 6)? as usize * 4];
        io.read_exact(&mut b).await.map_err(err)?;
        if head[0] != 1 {
            let why = String::from_utf8_lossy(&b[..b.len().min(head[1] as usize)]).trim().to_string();
            return Err(format!("Il server X non ha accettato la connessione: {why}"));
        }
        let formats = *b.get(21).ok_or("Risposta X11 non valida")? as usize;
        let screen = 32 + pad(short(&b, 16)? as usize) + formats * 8;
        let (wide, mm) = (short(&b, screen + 20)? as u32, short(&b, screen + 24)? as u32);
        // Pixel per pollice dichiarati: 96 è uno schermo normale.
        let zoom = if mm == 0 { 1 } else { ((wide * 254 / mm / 10 + 48) / 96).clamp(1, 4) as i16 };
        Ok(Client { io, root: words(&b, screen)?, base: words(&b, 4)?, white: words(&b, screen + 8)?, black: words(&b, screen + 12)?, zoom })
    }

    async fn send(&mut self, all: &[Vec<u8>]) -> Res<()> {
        self.io.write_all(&all.concat()).await.map_err(err)
    }

    /// Il prossimo messaggio: risposta, evento o errore.
    async fn next(&mut self) -> Res<Vec<u8>> {
        let mut b = vec![0u8; 32];
        self.io.read_exact(&mut b).await.map_err(err)?;
        // Risposte ed eventi generici possono avere un seguito.
        if matches!(b[0] & 0x7f, 1 | 35) {
            let more = words(&b, 4)? as usize * 4;
            if more > 1 << 20 {
                return Err("Risposta X11 non valida".into());
            }
            b.resize(32 + more, 0);
            self.io.read_exact(&mut b[32..]).await.map_err(err)?;
        }
        Ok(b)
    }

    async fn reply(&mut self) -> Res<Vec<u8>> {
        loop {
            let b = self.next().await?;
            match b[0] {
                0 => return Err(format!("Il server X ha rifiutato una richiesta (errore {})", b[1])),
                1 => return Ok(b),
                _ => {}
            }
        }
    }

    async fn atom(&mut self, name: &str) -> Res<u32> {
        let mut body = (name.len() as u32).to_le_bytes().to_vec();
        body.extend(name.as_bytes());
        self.send(&[request(16, 0, &body)]).await?;
        words(&self.reply().await?, 8)
    }

    /// Dice ai programmi quanto ingrandire i testi; se qualcuno l'ha già scelto non si tocca.
    async fn scale(&mut self, dpi: u32) -> Res<()> {
        self.send(&[request(20, 0, &numbers(&[self.root, RESOURCE_MANAGER, 0, 0, 1 << 16]))]).await?;
        let old = self.reply().await?;
        if words(&old, 8)? != 0 {
            return Ok(());
        }
        let text = format!("Xft.dpi:\t{dpi}\n");
        let set = property(self.root, RESOURCE_MANAGER, STRING, 8, text.as_bytes());
        self.send(&[set]).await?;
        // Una risposta qualunque: dice che il server ha letto fin qui.
        self.atom("STRING").await.map(drop)
    }

    /// Apre la finestra e torna quando il server chiede di disegnarla, cioè quando si vede.
    async fn show(&mut self, title: &str, text: &str) -> Res<u32> {
        let (window, gc, z) = (self.base, self.base + 1, self.zoom as u32);
        let latin = |t: &str| t.chars().map(|c| u8::try_from(c as u32).unwrap_or(b'?')).collect::<Vec<u8>>();
        let (protocols, close) = (self.atom("WM_PROTOCOLS").await?, self.atom("WM_DELETE_WINDOW").await?);
        let place = [100u16, 100, 420 * z as u16, 150 * z as u16, 0, 1].iter().flat_map(|n| n.to_le_bytes()).collect::<Vec<_>>();
        // Eventi: da ridisegnare, tasto, clic, finestra chiusa.
        let create = [numbers(&[window, self.root]), place, numbers(&[0, 0x802, self.white, 0x8000 | 1 | 4 | 0x20000])].concat();
        self.send(&[
            request(1, 0, &create),
            property(window, WM_NAME, STRING, 8, &latin(title)),
            property(window, protocols, 4, 32, &close.to_le_bytes()),
            request(55, 0, &numbers(&[gc, window, 0x1c, self.black, self.white, 6 * z])),
            request(8, 0, &numbers(&[window])),
        ])
        .await?;
        loop {
            let b = self.next().await?;
            match b[0] & 0x7f {
                0 => return Err(format!("Il server X ha rifiutato una richiesta (errore {})", b[1])),
                12 => break,
                _ => {}
            }
        }
        self.draw(&latin(text)).await?;
        Ok(close)
    }

    /// Un segno di spunta e una riga di testo.
    async fn draw(&mut self, text: &[u8]) -> Res<()> {
        let (window, gc, z) = (self.base, self.base + 1, self.zoom);
        let mut line = numbers(&[window, gc]);
        line.extend([184, 52, 204, 72, 240, 30].iter().flat_map(|n: &i16| (n * z).to_le_bytes()));
        let text = &text[..text.len().min(60)];
        let mut write = numbers(&[window, gc]);
        // I caratteri di base del server sono larghi circa 6 pixel, qualunque sia lo schermo.
        write.extend([(210 * z - text.len() as i16 * 3).max(4), 110 * z].iter().flat_map(|n| n.to_le_bytes()));
        write.extend(text);
        // Se manca il carattere di base resta il segno di spunta.
        self.send(&[request(65, 0, &line), request(76, text.len() as u8, &write)]).await
    }

    /// Tiene la finestra finché la si chiude, si preme un tasto o si fa clic.
    async fn stay(mut self, text: &str, close: u32) -> Res<()> {
        loop {
            let b = self.next().await?;
            match b[0] & 0x7f {
                12 => self.draw(text.as_bytes()).await?,
                2 | 4 | 17 => return Ok(()),
                33 if words(&b, 12)? == close => return Ok(()),
                _ => {}
            }
        }
    }
}

/// Finestra di prova; torna quando si è aperta davvero.
pub async fn try_window(title: String, text: String) -> Res<()> {
    let open = async {
        let mut c = Client::open().await?;
        let close = c.show(&title, &text).await?;
        Ok::<_, String>((c, close))
    };
    // XQuartz, se era fermo, parte adesso.
    let late = |_| "Il server X non ha aperto la finestra di prova".to_string();
    let (c, close) = tokio::time::timeout(Duration::from_secs(40), open).await.map_err(late)??;
    tokio::spawn(async move {
        let _ = tokio::time::timeout(Duration::from_secs(600), c.stay(&text, close)).await;
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const REAL: [u8; 16] = [9; 16];

    /// Saluto di un server X con uno schermo largo `wide` pixel e 508 mm.
    fn welcome(wide: u16) -> Vec<u8> {
        let mut b = vec![0u8; 32 + 4 + 8 + 40];
        b[4..8].copy_from_slice(&0x0020_0000u32.to_le_bytes());
        b[16] = 3; // nome del produttore, da allineare a 4
        (b[20], b[21]) = (1, 1);
        let s = 32 + 4 + 8;
        b[s..s + 4].copy_from_slice(&77u32.to_le_bytes());
        b[s + 8..s + 12].copy_from_slice(&0x00ff_ffffu32.to_le_bytes());
        b[s + 20..s + 22].copy_from_slice(&wide.to_le_bytes());
        b[s + 24..s + 26].copy_from_slice(&508u16.to_le_bytes());
        let mut out = vec![1, 0, 11, 0, 0, 0];
        out.extend(((b.len() / 4) as u16).to_le_bytes());
        out.extend(b);
        out
    }

    async fn asked(io: &mut (impl Stream + Unpin)) -> Vec<u8> {
        let mut head = [0u8; 4];
        io.read_exact(&mut head).await.unwrap();
        let mut b = head.to_vec();
        b.resize(short(&head, 2).unwrap() as usize * 4, 0);
        io.read_exact(&mut b[4..]).await.unwrap();
        b
    }

    fn answer(at8: u32, extra: &[u8]) -> Vec<u8> {
        let mut b = vec![0u8; 32];
        b[0] = 1;
        b[4..8].copy_from_slice(&((extra.len() / 4) as u32).to_le_bytes());
        b[8..12].copy_from_slice(&at8.to_le_bytes());
        b.extend(extra);
        b
    }

    /// Un cliente e, dall'altra parte del controllo del cookie, il server X finto.
    async fn pair(wide: u16) -> (Client<tokio::io::DuplexStream>, tokio::io::DuplexStream) {
        let (mine, theirs) = tokio::io::duplex(1 << 16);
        let (local, mut server) = tokio::io::duplex(1 << 16);
        let cookie = new_cookie();
        tokio::spawn(serve_on(theirs, cookie.clone(), async { Ok((local, Some(REAL.to_vec()))) }));
        let greet = async {
            let mut hello = [0u8; 48];
            server.read_exact(&mut hello).await.unwrap();
            // Al server vero arriva il suo cookie, mai quello usa e getta.
            assert_eq!(hello[32..], REAL);
            server.write_all(&welcome(wide)).await.unwrap();
        };
        let (c, ()) = tokio::join!(Client::greet(mine, &cookie), greet);
        (c.unwrap(), server)
    }

    #[tokio::test]
    async fn la_finestra_di_prova_si_apre_e_si_chiude() {
        // 3840 pixel su 508 mm sono 192 punti per pollice: il doppio del normale.
        let (mut c, mut server) = pair(3840).await;
        assert_eq!((c.root, c.base, c.zoom), (77, 0x0020_0000, 2));
        let play = async {
            for n in [300u32, 301] {
                assert_eq!(asked(&mut server).await[0], 16);
                server.write_all(&answer(n, &[])).await.unwrap();
            }
            let create = asked(&mut server).await;
            assert_eq!((create[0], create.len()), (1, 40));
            assert_eq!((short(&create, 16).unwrap(), short(&create, 18).unwrap()), (840, 300));
            let name = asked(&mut server).await;
            assert_eq!((name[0], words(&name, 20).unwrap(), &name[24..29]), (18, 5, &b"Prova"[..]));
            let protocols = asked(&mut server).await;
            assert_eq!((words(&protocols, 8).unwrap(), words(&protocols, 24).unwrap()), (300, 301));
            assert_eq!((asked(&mut server).await[0], asked(&mut server).await[0]), (55, 8));
            server.write_all(&[&[12][..], &[0; 31]].concat()).await.unwrap();
            assert_eq!(asked(&mut server).await[0], 65);
            let text = asked(&mut server).await;
            // Una lettera che il protocollo di base non conosce non deve rovinare le altre.
            assert_eq!((text[0], text[1], &text[16..22]), (76, 6, &b"Va \xe8 ?"[..]));
        };
        let (close, ()) = tokio::join!(c.show("Prova", "Va è 好"), play);
        let stay = tokio::spawn(c.stay("Va", close.unwrap()));
        let mut bye = vec![0u8; 32];
        bye[0] = 33 | 0x80;
        bye[12..16].copy_from_slice(&301u32.to_le_bytes());
        server.write_all(&bye).await.unwrap();
        stay.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn il_cookie_sbagliato_non_arriva_allo_schermo() {
        let (mine, theirs) = tokio::io::duplex(1 << 16);
        let opened = std::sync::atomic::AtomicBool::new(false);
        let serve = serve_on(theirs, new_cookie(), async {
            opened.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok((tokio::io::duplex(1).0, None))
        });
        let other = new_cookie();
        let (served, greeted) = tokio::join!(serve, Client::greet(mine, &other));
        assert_eq!(served.unwrap_err(), "Applicazione X11 non autorizzata");
        assert!(greeted.is_err() && !opened.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[tokio::test]
    async fn un_rifiuto_del_server_si_legge() {
        let (mine, mut server) = tokio::io::duplex(1 << 16);
        let mut no = vec![0, 9, 11, 0, 0, 0, 3, 0];
        no.extend(b"No access\0\0\0");
        server.write_all(&no).await.unwrap();
        assert_eq!(Client::greet(mine, &new_cookie()).await.err().unwrap(), "Il server X non ha accettato la connessione: No access");
    }

    #[tokio::test]
    async fn la_scala_dei_testi_non_copre_quella_scelta() {
        for (old, changes) in [(0, true), (STRING, false)] {
            let (mut c, mut server) = pair(1920).await;
            assert_eq!(c.zoom, 1);
            let play = async {
                assert_eq!(asked(&mut server).await[0], 20);
                server.write_all(&answer(old, if old == 0 { &[] } else { b"ciao" })).await.unwrap();
                if changes {
                    let set = asked(&mut server).await;
                    assert_eq!((set[0], &set[24..37]), (18, &b"Xft.dpi:\t192\n"[..]));
                    assert_eq!(asked(&mut server).await[0], 16);
                    server.write_all(&answer(STRING, &[])).await.unwrap();
                }
            };
            tokio::join!(c.scale(192), play).0.unwrap();
        }
    }

    #[test]
    fn dove_risponde_uno_schermo() {
        assert_eq!(place("casa:10.0"), Some(Place::Port("casa".into(), 6010)));
        assert_eq!(place("127.0.0.1:0"), Some(Place::Port("127.0.0.1".into(), 6000)));
        for bad in ["", "casa", "casa:x", "casa:65000"] {
            assert_eq!(place(bad), None, "{bad}");
        }
        if cfg!(unix) {
            assert_eq!(place(":1.0"), Some(Place::Socket("/tmp/.X11-unix/X1".into())));
            assert_eq!(place("/tmp/niente/org.xquartz:0"), Some(Place::Socket("/tmp/niente/org.xquartz:0".into())));
        }
    }

    #[test]
    fn come_si_avvia_su_windows() {
        assert_eq!(options("127.0.0.1:0", 96), [":0", "-multiwindow", "-clipboard", "-noreset"]);
        assert_eq!(options("127.0.0.1:2.0", 192)[..], [":2", "-multiwindow", "-clipboard", "-noreset", "-dpi", "192"]);
        assert!(!options("x", 144).iter().any(|o| o == "-ac"));
    }
}
