//! Modello locale: scaricamento, motore e domande.
//! Il motore è un processo a parte che ascolta solo su un socket del sistema,
//! in una cartella privata: nessuna porta di rete, e se si blocca l'app resta viva.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, Command};

use crate::ssh::{err, Res};

/// Gemma 4 E2B pubblicato da Google, licenza Apache 2.0, a una versione precisa.
pub const URL: &str = "https://huggingface.co/google/gemma-4-E2B-it-qat-q4_0-gguf/resolve/675cff42a74c774d6cb76f76d8eacb49b48c9b93/gemma-4-E2B_q4_0-it.gguf";
pub const SIZE: u64 = 3_349_516_256;
pub const SHA: &str = "fa401b55b07ee70a54c6dae3903c783a6e65064312529ea57175cb5f8dec6634";
const NAME: &str = "gemma-4-E2B-q4_0.gguf";

/// Lancia il programma in modo che si chiuda da solo se l'app sparisce: lo
/// tiene in vita un filo collegato all'app, che si spezza con lei.
const GUARD: &str = r#"exec 3<&0; "$0" "$@" 3<&- </dev/null & p=$!; (cat <&3 >/dev/null; kill $p 2>/dev/null) & w=$!; wait $p; c=$?; kill $w 2>/dev/null; exit $c"#;

fn guarded(program: &Path, args: &[&str]) -> Command {
    let mut c = Command::new("/bin/sh");
    c.arg("-c").arg(GUARD).arg(program).args(args).stdin(Stdio::piped()).stdout(Stdio::null()).kill_on_drop(false);
    c
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// "unsupported", "absent", "paused", "loading", "checking" o "ready"
    pub phase: &'static str,
    pub have: u64,
    pub total: u64,
}

#[derive(Default)]
pub struct Ai {
    /// Fase del lavoro in corso, e il filo che lo tiene in vita.
    job: Mutex<Option<(&'static str, Option<tokio::process::ChildStdin>)>>,
    engine: tokio::sync::Mutex<Option<Engine>>,
    /// Interrompe la domanda in corso.
    pub stop: tokio::sync::Notify,
}

struct Engine {
    child: Child,
    dir: PathBuf,
}

impl Drop for Engine {
    fn drop(&mut self) {
        // Chiudere il filo basta a fermare il motore.
        drop(self.child.stdin.take());
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

pub fn folder() -> Res<PathBuf> {
    Ok(crate::store::dir()?.join("models"))
}

fn length(p: &Path) -> u64 {
    std::fs::metadata(p).map(|m| m.len()).unwrap_or(0)
}

impl Ai {
    pub fn status(&self, dir: &Path, engine: bool) -> Status {
        let have = length(&dir.join(NAME));
        let part = length(&dir.join(format!("{NAME}.part")));
        let phase = match self.job.lock().unwrap().as_ref() {
            _ if !engine => "unsupported",
            Some((p, _)) => p,
            None if have == SIZE => "ready",
            None if part > 0 => "paused",
            None => "absent",
        };
        Status { phase, have: if phase == "ready" { have } else { part }, total: SIZE }
    }

    /// Scarica, riprendendo da dove era rimasto. Torna anche se messo in pausa.
    pub async fn download(&self, dir: &Path, url: &str, size: u64, sha: &str) -> Res<()> {
        {
            let mut job = self.job.lock().unwrap();
            if job.is_some() {
                return Ok(());
            }
            *job = Some(("loading", None));
        }
        let r = self.fetch(dir, url, size, sha).await;
        *self.job.lock().unwrap() = None;
        r
    }

    async fn fetch(&self, dir: &Path, url: &str, size: u64, sha: &str) -> Res<()> {
        std::fs::create_dir_all(dir).map_err(err)?;
        let part = dir.join(format!("{NAME}.part"));
        if length(&part) > size {
            std::fs::remove_file(&part).map_err(err)?;
        }
        if length(&part) < size {
            let need = size - length(&part) + 500_000_000;
            if free_space(dir).await.is_some_and(|f| f < need) {
                return Err(format!("Spazio su disco insufficiente: servono {} GB liberi", need.div_ceil(1_000_000_000)).into());
            }
            // Nelle prove il server è locale e senza certificato.
            let proto = if cfg!(test) { "=https,http" } else { "=https" };
            let out = part.to_string_lossy().into_owned();
            let mut child = guarded(
                Path::new("/usr/bin/curl"),
                &["-sSfL", "--proto", proto, "--proto-redir", proto, "--connect-timeout", "20", "--speed-limit", "1000",
                  "--speed-time", "60", "--retry", "5", "-C", "-", "-A", "Mozilla/5.0", "-o", &out, url],
            )
            .stderr(Stdio::null())
            .spawn()
            .map_err(err)?;
            let line = child.stdin.take();
            if let Some(j) = self.job.lock().unwrap().as_mut() {
                j.1 = line;
            }
            let ok = child.wait().await.map_err(err)?.success();
            // Messo in pausa: il filo non c'è più.
            let paused = self.job.lock().unwrap().as_ref().is_none_or(|j| j.1.is_none());
            if paused {
                return Ok(());
            }
            if !ok || length(&part) != size {
                return Err("Scaricamento interrotto. Controlla la connessione e premi Riprendi: riparte da dove era arrivato.".into());
            }
        }
        if let Some(j) = self.job.lock().unwrap().as_mut() {
            *j = ("checking", None);
        }
        let file = part.clone();
        let sum = tokio::task::spawn_blocking(move || digest(&file)).await.map_err(err)??;
        if sum != sha {
            std::fs::remove_file(&part).map_err(err)?;
            return Err("Il file scaricato non è integro ed è stato eliminato: riprova".into());
        }
        std::fs::rename(&part, dir.join(NAME)).map_err(err)
    }

    pub fn pause(&self) {
        if let Some(j) = self.job.lock().unwrap().as_mut() {
            j.1 = None;
        }
    }

    pub async fn delete(&self, dir: &Path) -> Res<()> {
        if self.job.lock().unwrap().is_some() {
            return Err("Metti prima in pausa lo scaricamento".into());
        }
        self.close().await;
        for n in [NAME.to_string(), format!("{NAME}.part")] {
            match std::fs::remove_file(dir.join(n)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(err(e)),
                _ => {}
            }
        }
        Ok(())
    }

    /// Spegne il motore e libera la memoria.
    pub async fn close(&self) {
        if let Some(mut e) = self.engine.lock().await.take() {
            drop(e.child.stdin.take());
            let _ = tokio::time::timeout(Duration::from_secs(5), e.child.wait()).await;
        }
    }

    /// Fa una domanda; `on_text` riceve la risposta man mano.
    #[cfg(unix)]
    pub async fn ask(&self, engine: &Path, dir: &Path, body: serde_json::Value, on_text: impl Fn(&str)) -> Res<String> {
        let mut slot = self.engine.lock().await;
        let work = async {
            if slot.as_mut().is_none_or(|e| e.child.try_wait().ok().flatten().is_some()) {
                *slot = None;
                *slot = Some(start(engine, &dir.join(NAME)).await?);
            }
            let sock = slot.as_ref().unwrap().dir.join("ai.sock");
            talk(&sock, &body, &on_text).await
        };
        let r = tokio::select! {
            r = tokio::time::timeout(Duration::from_secs(600), work) => r.unwrap_or_else(|_| Err("Il modello non ha risposto in tempo".into())),
            _ = self.stop.notified() => Err("Interrotto".into()),
        };
        // Dopo un errore o un'interruzione si riparte da un motore pulito.
        if r.is_err() {
            *slot = None;
        }
        r
    }

    #[cfg(not(unix))]
    pub async fn ask(&self, _: &Path, _: &Path, _: serde_json::Value, _: impl Fn(&str)) -> Res<String> {
        Err("L'AI non è ancora disponibile per questo computer".into())
    }
}

fn digest(p: &Path) -> Res<String> {
    let mut f = std::fs::File::open(p).map_err(err)?;
    let mut h = Sha256::new();
    let mut b = vec![0; 1 << 20];
    loop {
        let n = std::io::Read::read(&mut f, &mut b).map_err(err)?;
        if n == 0 {
            return Ok(h.finalize().iter().map(|x| format!("{x:02x}")).collect());
        }
        h.update(&b[..n]);
    }
}

async fn free_space(dir: &Path) -> Option<u64> {
    let o = Command::new("/bin/df").arg("-Pk").arg(dir).output().await.ok()?;
    let t = String::from_utf8_lossy(&o.stdout).into_owned();
    Some(t.lines().nth(1)?.split_whitespace().nth(3)?.parse::<u64>().ok()? * 1024)
}

#[cfg(unix)]
async fn start(engine: &Path, model: &Path) -> Res<Engine> {
    use std::os::unix::fs::DirBuilderExt;
    if length(model) != SIZE {
        return Err("Il modello non è ancora stato scaricato".into());
    }
    // Nome breve: i percorsi dei socket hanno un limite di circa cento caratteri.
    let dir = std::env::temp_dir().join(format!("shn-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]));
    std::fs::DirBuilder::new().mode(0o700).create(&dir).map_err(err)?;
    let sock = dir.join("ai.sock");
    let child = guarded(
        engine,
        &["-m", &model.to_string_lossy(), "--host", &sock.to_string_lossy(), "-c", "16384", "-np", "1", "-ngl", "99", "--offline", "--no-ui", "--no-slots", "--log-disable"],
    )
    .stderr(Stdio::null())
    .spawn()
    .map_err(err)?;
    let mut e = Engine { child, dir };
    for _ in 0..600 {
        if e.child.try_wait().map_err(err)?.is_some() {
            return Err("Il motore AI non è partito: serve macOS 13.3 o successivo e abbastanza memoria libera".into());
        }
        if let Ok(r) = request(&sock, "GET", "/health", "", &|_| {}).await {
            if r.0 == 200 {
                return Ok(e);
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    Err("Il modello non ha risposto in tempo".into())
}

#[cfg(unix)]
async fn talk(sock: &Path, body: &serde_json::Value, on_text: &impl Fn(&str)) -> Res<String> {
    let text = Mutex::new(String::new());
    let finished = Mutex::new(String::new());
    let on_line = |l: &str| {
        let Some(v) = l.strip_prefix("data: ").and_then(|d| serde_json::from_str::<serde_json::Value>(d).ok()) else { return };
        let c = &v["choices"][0];
        if let Some(r) = c["finish_reason"].as_str() {
            *finished.lock().unwrap() = r.into();
        }
        if let Some(t) = c["delta"]["content"].as_str() {
            text.lock().unwrap().push_str(t);
            on_text(t);
        }
    };
    let (code, raw) = request(sock, "POST", "/v1/chat/completions", &body.to_string(), &on_line).await?;
    if code != 200 {
        let v: serde_json::Value = serde_json::from_str(&raw).unwrap_or_default();
        return Err(format!("Il modello ha dato un errore: {}", v["error"]["message"].as_str().unwrap_or("?")).into());
    }
    let done = finished.into_inner().unwrap();
    if done != "stop" {
        return Err("La risposta del modello è rimasta a metà".into());
    }
    Ok(text.into_inner().unwrap())
}

/// HTTP essenziale su socket locale: stato, corpo, e ogni riga appena arriva.
#[cfg(unix)]
async fn request(sock: &Path, method: &str, path: &str, body: &str, on_line: &impl Fn(&str)) -> Res<(u16, String)> {
    let mut s = tokio::net::UnixStream::connect(sock).await.map_err(err)?;
    let head = format!("{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    s.write_all(head.as_bytes()).await.map_err(err)?;
    s.write_all(body.as_bytes()).await.map_err(err)?;
    let mut raw: Vec<u8> = Vec::new();
    let mut buf = [0; 16384];
    let mut plain: Vec<u8> = Vec::new();
    let mut said = 0;
    let mut code = 0;
    let mut chunked = false;
    let mut in_body = false;
    loop {
        let n = s.read(&mut buf).await.map_err(err)?;
        raw.extend_from_slice(&buf[..n]);
        if !in_body {
            if let Some(i) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
                let h = String::from_utf8_lossy(&raw[..i]).to_lowercase();
                code = h.split_whitespace().nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
                chunked = h.contains("transfer-encoding: chunked");
                raw.drain(..i + 4);
                in_body = true;
            }
        }
        let mut last = n == 0;
        if in_body {
            last |= if chunked { unchunk(&mut raw, &mut plain) } else { plain.append(&mut raw); false };
            while let Some(i) = plain[said..].iter().position(|&b| b == b'\n') {
                on_line(String::from_utf8_lossy(&plain[said..said + i]).trim_end());
                said += i + 1;
            }
        }
        if last {
            return if in_body { Ok((code, String::from_utf8_lossy(&plain).into_owned())) } else { Err("Il motore AI si è chiuso".into()) };
        }
    }
}

/// Sposta in `out` i blocchi completi; vero all'ultimo.
fn unchunk(raw: &mut Vec<u8>, out: &mut Vec<u8>) -> bool {
    loop {
        let Some(i) = raw.windows(2).position(|w| w == b"\r\n") else { return false };
        let size = std::str::from_utf8(&raw[..i]).ok().and_then(|t| usize::from_str_radix(t.split(';').next()?.trim(), 16).ok()).unwrap_or(0);
        if size == 0 {
            return true;
        }
        if raw.len() < i + 2 + size + 2 {
            return false;
        }
        out.extend_from_slice(&raw[i + 2..i + 2 + size]);
        raw.drain(..i + 2 + size + 2);
    }
}

#[cfg(test)]
mod tests {
    #![cfg(unix)]
    use super::*;
    use std::sync::Arc;

    #[test]
    fn blocchi_http() {
        let mut raw = b"4\r\nciao\r\n4\r\n a".to_vec();
        let mut out = vec![];
        assert!(!unchunk(&mut raw, &mut out));
        assert_eq!(out, b"ciao");
        raw.extend_from_slice(b"\r\n\r\n0\r\n\r\n");
        assert!(unchunk(&mut raw, &mut out));
        assert_eq!(out, b"ciao a\r\n");
    }

    /// Un server che manda i byte piano e sa riprendere da metà.
    async fn serve(data: Arc<Vec<u8>>, step: Duration) -> String {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/m", l.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let data = data.clone();
                tokio::spawn(async move {
                    let mut b = vec![0; 4096];
                    let n = s.read(&mut b).await.unwrap();
                    let h = String::from_utf8_lossy(&b[..n]).to_lowercase();
                    let from: usize = h.split("range: bytes=").nth(1).and_then(|t| t.split('-').next()?.parse().ok()).unwrap_or(0);
                    let head = if from > 0 { format!("HTTP/1.1 206 X\r\nContent-Range: bytes {from}-{}/{}\r\n", data.len() - 1, data.len()) } else { "HTTP/1.1 200 OK\r\n".into() };
                    let _ = s.write_all(format!("{head}Content-Length: {}\r\nConnection: close\r\n\r\n", data.len() - from).as_bytes()).await;
                    for c in data[from..].chunks(20_000) {
                        if s.write_all(c).await.is_err() {
                            return;
                        }
                        tokio::time::sleep(step).await;
                    }
                });
            }
        });
        url
    }

    #[tokio::test]
    async fn pausa_ripresa_e_controllo() {
        let data: Arc<Vec<u8>> = Arc::new((0..400_000u32).map(|i| (i * 7 % 251) as u8).collect());
        let size = data.len() as u64;
        let dir = tempfile::tempdir().unwrap();
        let good = dir.path().join("atteso");
        std::fs::write(&good, &*data).unwrap();
        let sha = digest(&good).unwrap();
        let url = serve(data.clone(), Duration::from_millis(60)).await;
        let ai = Arc::new(Ai::default());
        let (a, d, u, h) = (ai.clone(), dir.path().to_path_buf(), url.clone(), sha.clone());
        let t = tokio::spawn(async move { a.download(&d, &u, size, &h).await });
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(ai.status(dir.path(), true).phase, "loading");
        ai.pause();
        t.await.unwrap().unwrap();
        let s = ai.status(dir.path(), true);
        assert_eq!(s.phase, "paused");
        assert!(s.have > 0 && s.have < size, "{s:?}");
        ai.download(dir.path(), &url, size, &sha).await.unwrap();
        assert_eq!(std::fs::read(dir.path().join(NAME)).unwrap(), *data);

        // Un file diverso da quello atteso non deve restare.
        ai.delete(dir.path()).await.unwrap();
        assert!(ai.download(dir.path(), &url, size, "0").await.is_err());
        assert_eq!(ai.status(dir.path(), true).phase, "absent");
    }

    /// Con il motore e il modello veri: AI_MODELLI=cartella cargo test -- --ignored motore
    #[tokio::test]
    #[ignore]
    async fn motore_vero() {
        let dir = PathBuf::from(std::env::var("AI_MODELLI").unwrap());
        let bin = Path::new(env!("CARGO_MANIFEST_DIR")).join("engine/shellhen-ai");
        let ai = Arc::new(Ai::default());
        let body = |q: &str, n: u32| serde_json::json!({"stream": true, "max_tokens": n, "messages": [{"role": "user", "content": q}], "chat_template_kwargs": {"enable_thinking": false}});
        let r = ai.ask(&bin, &dir, body("Rispondi solo con la parola: gallina", 20), |_| {}).await.unwrap();
        assert!(r.to_lowercase().contains("gallina"), "{r}");
        assert!(ai.ask(&bin, &dir, body("Conta fino a mille", 5), |_| {}).await.is_err());
        // Interruzione a metà.
        let (a, b, d) = (ai.clone(), bin.clone(), dir.clone());
        let long = body("Scrivi una storia lunghissima", 4000);
        let t = tokio::spawn(async move { a.ask(&b, &d, long, |_| {}).await });
        tokio::time::sleep(Duration::from_secs(4)).await;
        ai.stop.notify_waiters();
        assert_eq!(t.await.unwrap().unwrap_err().to_string(), "Interrotto");
        tokio::time::sleep(Duration::from_secs(1)).await;
        let left = std::process::Command::new("pgrep").args(["-f", "engine/shellhen-ai -m"]).output().unwrap();
        assert!(left.stdout.is_empty(), "il motore è rimasto acceso");
    }
}
