//! X11 forwarding verso il server grafico già presente sul computer.
//!
//! Al server SSH si dà un cookie usa e getta: solo chi lo presenta può
//! aprire finestre, e il cookie vero non lascia mai questo computer.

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

fn display() -> String {
    std::env::var("DISPLAY").ok().filter(|d| !d.is_empty()).unwrap_or_else(|| {
        if cfg!(windows) { "127.0.0.1:0".into() } else { ":0".into() }
    })
}

async fn open_display() -> Res<Box<dyn Stream>> {
    let d = display();
    let missing = || {
        let hint = if cfg!(target_os = "macos") {
            "avvia XQuartz"
        } else if cfg!(windows) {
            "avvia un server X, ad esempio VcXsrv"
        } else {
            "serve una sessione grafica X11 o XWayland"
        };
        format!("Nessun server X su {d}: {hint}")
    };
    let (host, rest) = d.rsplit_once(':').ok_or_else(missing)?;
    let number: u16 = rest.split('.').next().unwrap_or("").parse().map_err(|_| missing())?;
    #[cfg(unix)]
    {
        // Su macOS DISPLAY è il percorso di un socket che termina in ":0".
        let path = if d.starts_with('/') {
            d.split_once('.').filter(|(p, _)| !std::path::Path::new(&d).exists() && std::path::Path::new(p).exists())
                .map_or(d.clone(), |(p, _)| p.to_string())
        } else {
            format!("/tmp/.X11-unix/X{number}")
        };
        if d.starts_with('/') || host.is_empty() || host == "unix" {
            let s = tokio::net::UnixStream::connect(path).await.map_err(|_| missing())?;
            return Ok(Box::new(s));
        }
    }
    let host = if host.is_empty() { "127.0.0.1" } else { host };
    let port = 6000u16.checked_add(number).ok_or_else(missing)?;
    let s = tokio::net::TcpStream::connect((host, port)).await.map_err(|_| missing())?;
    Ok(Box::new(s))
}

/// Cookie vero del server X locale, se `xauth` lo conosce.
async fn real_cookie() -> Option<Vec<u8>> {
    for bin in ["xauth", "/opt/X11/bin/xauth"] {
        let Ok(out) = Command::new(bin).args(["list", &display()]).output().await else { continue };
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
pub async fn serve(mut remote: impl Stream, expected: String) -> Res<()> {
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

    let mut local = open_display().await?;
    let cookie = real_cookie().await;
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
