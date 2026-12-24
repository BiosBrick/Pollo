//! Tunnel SSH: locale (-L), remoto (-R) e SOCKS5 dinamico (-D).

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;

use crate::ssh::{err, Conn, Res};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TunnelSpec {
    pub id: String,
    /// "local", "remote" oppure "dynamic"
    pub kind: String,
    pub listen_port: u16,
    #[serde(default)]
    pub target_host: String,
    #[serde(default)]
    pub target_port: u16,
}

pub struct Tunnel {
    task: Option<tokio::task::JoinHandle<()>>,
    remote_port: Option<u32>,
    pub port: u16,
}

/// Avvia il tunnel. In ascolto solo su loopback, mai sulla rete.
pub async fn start(conn: Arc<Conn>, spec: &TunnelSpec) -> Res<Tunnel> {
    if spec.kind == "remote" {
        let target = (spec.target_host.clone(), spec.target_port);
        let requested = spec.listen_port as u32;
        if requested != 0 {
            conn.forwards.lock().unwrap().insert(requested, target.clone());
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
        return Ok(Tunnel { task: None, remote_port: Some(port), port: port as u16 });
    }

    let listener = TcpListener::bind(("127.0.0.1", spec.listen_port))
        .await
        .map_err(|e| format!("Porta locale {}: {e}", spec.listen_port))?;
    let port = listener.local_addr().map_err(err)?.port();
    let target = (spec.kind != "dynamic").then(|| (spec.target_host.clone(), spec.target_port));
    let task = tokio::spawn(async move {
        // Le connessioni aperte finiscono insieme al tunnel.
        let mut open = JoinSet::new();
        loop {
            while open.try_join_next().is_some() {}
            match listener.accept().await {
                Ok((tcp, _)) => {
                    open.spawn(serve(conn.clone(), tcp, target.clone()));
                }
                // Es. troppi file aperti: aspetta invece di girare a vuoto.
                Err(_) => tokio::time::sleep(std::time::Duration::from_millis(200)).await,
            }
        }
    });
    Ok(Tunnel { task: Some(task), remote_port: None, port })
}

pub async fn stop(conn: &Conn, t: Tunnel) {
    if let Some(task) = t.task {
        task.abort();
    }
    if let Some(p) = t.remote_port {
        conn.forwards.lock().unwrap().remove(&p);
        let _ = conn.handle.cancel_tcpip_forward("localhost", p).await;
    }
}

async fn serve(conn: Arc<Conn>, mut tcp: TcpStream, target: Option<(String, u16)>) {
    let socks = target.is_none();
    let (host, port) = match target {
        Some(t) => t,
        None => match socks_request(&mut tcp).await {
            Ok(t) => t,
            Err(_) => return,
        },
    };
    let opened = conn
        .handle
        .channel_open_direct_tcpip(host, port as u32, "127.0.0.1", 0)
        .await;
    if socks {
        let code = if opened.is_ok() { 0 } else { 5 };
        if tcp.write_all(&[5, code, 0, 1, 0, 0, 0, 0, 0, 0]).await.is_err() {
            return;
        }
    }
    if let Ok(ch) = opened {
        let _ = tokio::io::copy_bidirectional(&mut tcp, &mut ch.into_stream()).await;
    }
}

/// Handshake SOCKS5 senza autenticazione, solo CONNECT.
async fn socks_request(s: &mut TcpStream) -> std::io::Result<(String, u16)> {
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
