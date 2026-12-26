//! Modello locale: scaricamento, motore e domande.
//! Il motore è un processo a parte che ascolta solo su un socket del sistema,
//! in una cartella privata: nessuna porta di rete, e se si blocca l'app resta viva.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::Child;

use crate::leash::{launch, Leash};
use crate::ssh::{err, Res};

/// Gemma 4 E2B pubblicato da Google, licenza Apache 2.0, a una versione precisa.
pub const URL: &str = "https://huggingface.co/google/gemma-4-E2B-it-qat-q4_0-gguf/resolve/675cff42a74c774d6cb76f76d8eacb49b48c9b93/gemma-4-E2B_q4_0-it.gguf";
pub const SIZE: u64 = 3_349_516_256;
pub const SHA: &str = "fa401b55b07ee70a54c6dae3903c783a6e65064312529ea57175cb5f8dec6634";
const NAME: &str = "gemma-4-E2B-q4_0.gguf";

/// Il motore usa la scheda grafica solo sui Mac con Apple Silicon; altrove lavora il processore.
const GPU: bool = cfg!(all(target_os = "macos", target_arch = "aarch64"));
/// Quanto aspettare che il modello sia in memoria, e poi una risposta intera.
const LOAD: Duration = Duration::from_secs(if GPU { 60 } else { 240 });
const ANSWER: Duration = Duration::from_secs(if GPU { 600 } else { 2400 });

/// Ciò che conta di questo computer per il modello.
#[derive(Clone, Debug)]
pub struct Machine {
    /// Memoria in byte; 0 = non si sa, e allora non decide nulla.
    pub memory: u64,
    /// Il processore ha le istruzioni con cui è compilato il motore.
    pub able: bool,
    pub cores: usize,
}

impl Machine {
    pub fn here() -> &'static Machine {
        static HERE: std::sync::OnceLock<Machine> = std::sync::OnceLock::new();
        HERE.get_or_init(|| Machine { memory: memory().unwrap_or(0), able: able(), cores: std::thread::available_parallelism().map_or(0, |n| n.get()) })
    }

    /// Perché qui il modello non può girare: "cpu", "memory" o niente.
    fn why(&self) -> &'static str {
        if !self.able {
            "cpu"
        // Un computer da 8 GB ne dichiara un po' meno: una parte è del sistema o della scheda grafica.
        } else if self.memory != 0 && self.memory < 6_500_000_000 {
            "memory"
        } else {
            ""
        }
    }

    /// Prima di scaricare 3 GB che non servirebbero.
    pub fn check(&self) -> Res<()> {
        match self.why() {
            "cpu" => Err("Il processore di questo computer è troppo vecchio per il modello: gli manca AVX2".into()),
            "memory" => Err("Questo computer non ha abbastanza memoria per il modello: servono almeno 8 GB".into()),
            _ => Ok(()),
        }
    }
}

fn able() -> bool {
    #[cfg(target_arch = "x86_64")]
    return std::is_x86_feature_detected!("avx2")
        && std::is_x86_feature_detected!("fma")
        && std::is_x86_feature_detected!("f16c")
        && std::is_x86_feature_detected!("bmi2");
    #[cfg(not(target_arch = "x86_64"))]
    true
}

#[cfg(target_os = "macos")]
fn memory() -> Option<u64> {
    let o = std::process::Command::new("/usr/sbin/sysctl").args(["-n", "hw.memsize"]).output().ok()?;
    String::from_utf8_lossy(&o.stdout).trim().parse().ok()
}

#[cfg(target_os = "linux")]
fn memory() -> Option<u64> {
    let t = std::fs::read_to_string("/proc/meminfo").ok()?;
    Some(t.lines().find_map(|l| l.strip_prefix("MemTotal:"))?.split_whitespace().next()?.parse::<u64>().ok()? * 1024)
}

#[cfg(windows)]
fn memory() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    // SAFETY: la struttura è nostra e dichiara la propria dimensione.
    (unsafe { GlobalMemoryStatusEx(&mut m) } != 0).then_some(m.ullTotalPhys)
}

/// Il curl del sistema: c'è su macOS e Windows, su Linux quasi sempre.
pub(crate) fn curl() -> Res<PathBuf> {
    let path = if cfg!(windows) {
        PathBuf::from(std::env::var_os("SystemRoot").unwrap_or("C:\\Windows".into())).join("System32").join("curl.exe")
    } else {
        "/usr/bin/curl".into()
    };
    if path.exists() { Ok(path) } else { Err("Manca il programma curl: installalo e riprova".into()) }
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    /// "unsupported", "absent", "paused", "loading", "checking" o "ready"
    pub phase: &'static str,
    pub have: u64,
    pub total: u64,
    /// Se "unsupported": "engine" (questa versione non ha il motore), "cpu" o "memory".
    pub why: &'static str,
    pub memory: u64,
    /// Lavora solo il processore: "yes", oppure "very" se è anche piccolo.
    pub slow: &'static str,
}

#[derive(Default)]
pub struct Ai {
    /// Fase del lavoro in corso, e il filo che lo tiene in vita.
    job: Mutex<Option<(&'static str, Option<Leash>)>>,
    engine: tokio::sync::Mutex<Option<Engine>>,
    /// Interrompe la domanda in corso.
    pub stop: tokio::sync::Notify,
}

struct Engine {
    child: Child,
    /// Lasciarlo andare basta a fermare il motore.
    leash: Option<Leash>,
    dir: PathBuf,
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.leash = None;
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
    pub fn status(&self, dir: &Path, engine: bool, machine: &Machine) -> Status {
        let have = length(&dir.join(NAME));
        let part = length(&dir.join(format!("{NAME}.part")));
        let phase = match self.job.lock().unwrap().as_ref() {
            _ if !engine => "unsupported",
            Some((p, _)) => p,
            None if have == SIZE => "ready",
            None if part > 0 => "paused",
            // Chi lo ha già scaricato deve poterlo eliminare: per lui valgono le voci qui sopra.
            None if !machine.why().is_empty() => "unsupported",
            None => "absent",
        };
        Status {
            phase, have: if phase == "ready" { have } else { part }, total: SIZE, why: if engine { machine.why() } else { "engine" }, memory: machine.memory,
            slow: if GPU { "" } else if machine.cores < 4 { "very" } else { "yes" },
        }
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
            let (mut child, line) = launch(
                &curl()?,
                &["-sSfL", "--proto", proto, "--proto-redir", proto, "--connect-timeout", "20", "--speed-limit", "1000",
                  "--speed-time", "60", "--retry", "5", "-C", "-", "-A", "Mozilla/5.0", "-o", &out, url],
            )?;
            if let Some(j) = self.job.lock().unwrap().as_mut() {
                j.1 = Some(line);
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
            e.leash = None;
            let _ = tokio::time::timeout(Duration::from_secs(5), e.child.wait()).await;
        }
    }

    /// Fa una domanda; `on_text` riceve la risposta man mano.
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
            r = tokio::time::timeout(ANSWER, work) => r.unwrap_or_else(|_| Err("Il modello non ha risposto in tempo".into())),
            _ = self.stop.notified() => Err("Interrotto".into()),
        };
        // Dopo un errore o un'interruzione si riparte da un motore pulito.
        if r.is_err() {
            *slot = None;
        }
        r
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

#[cfg(unix)]
async fn free_space(dir: &Path) -> Option<u64> {
    let o = tokio::process::Command::new("/bin/df").arg("-Pk").arg(dir).output().await.ok()?;
    let t = String::from_utf8_lossy(&o.stdout).into_owned();
    Some(t.lines().nth(1)?.split_whitespace().nth(3)?.parse::<u64>().ok()? * 1024)
}

#[cfg(windows)]
async fn free_space(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    let path: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
    let mut free = 0;
    // SAFETY: il percorso finisce con zero; i due valori che non servono possono mancare.
    let ok = unsafe { windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(path.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(free)
}

/// Una cartella che solo questo utente può aprire: su Windows lo è già quella dei file temporanei.
#[cfg_attr(windows, allow(unused_mut))]
fn private(dir: &Path) -> std::io::Result<()> {
    let mut b = std::fs::DirBuilder::new();
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
    b.create(dir)
}

/// Accende il motore: ascolta soltanto sul socket `ai.sock` della sua cartella, mai sulla rete.
fn power(engine: &Path, model: &Path) -> Res<Engine> {
    // Nome breve: i percorsi dei socket hanno un limite di circa cento caratteri.
    let dir = std::env::temp_dir().join(format!("shn-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]));
    private(&dir).map_err(err)?;
    let sock = dir.join("ai.sock");
    let started = launch(
        engine,
        &["-m", &model.to_string_lossy(), "--host", &sock.to_string_lossy(), "-c", "16384", "-np", "1", "-ngl", "99", "--offline", "--no-ui", "--no-slots", "--log-disable"],
    );
    match started {
        Ok((child, leash)) => Ok(Engine { child, leash: Some(leash), dir }),
        Err(e) => {
            let _ = std::fs::remove_dir_all(&dir);
            Err(e)
        }
    }
}

async fn start(engine: &Path, model: &Path) -> Res<Engine> {
    if length(model) != SIZE {
        return Err("Il modello non è ancora stato scaricato".into());
    }
    let mut e = power(engine, model)?;
    let sock = e.dir.join("ai.sock");
    let from = std::time::Instant::now();
    while from.elapsed() < LOAD {
        if e.child.try_wait().map_err(err)?.is_some() {
            return Err("Il motore AI non è partito: chiudi qualche programma per liberare memoria e riprova. Su Mac serve macOS 13.3 o successivo".into());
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

#[cfg(unix)]
async fn dial(sock: &Path) -> std::io::Result<tokio::net::UnixStream> {
    tokio::net::UnixStream::connect(sock).await
}

/// Anche Windows ha questi socket, protetti dai permessi della cartella, ma tokio non li conosce.
#[cfg(windows)]
async fn dial(sock: &Path) -> std::io::Result<tokio::io::DuplexStream> {
    let sock = sock.to_path_buf();
    let s = tokio::task::spawn_blocking(move || uds_windows::UnixStream::connect(sock)).await??;
    let shut = |s: &uds_windows::UnixStream| drop(s.shutdown(std::net::Shutdown::Both));
    Ok(bridge(s.try_clone()?, s, shut))
}

/// Porta un canale che blocca dentro tokio, con un filo per verso. Chiuso uno dei due lati finiscono entrambi.
#[cfg(any(windows, test))]
fn bridge<S: std::io::Read + std::io::Write + Send + 'static>(mut from: S, mut to: S, shut: impl Fn(&S) + Send + 'static) -> tokio::io::DuplexStream {
    let (here, there) = tokio::io::duplex(1 << 16);
    let (mut r, mut w) = tokio::io::split(there);
    let rt = tokio::runtime::Handle::current();
    let back = rt.clone();
    std::thread::spawn(move || {
        let mut b = [0; 16384];
        while let Ok(n @ 1..) = rt.block_on(r.read(&mut b)) {
            if to.write_all(&b[..n]).is_err() {
                break;
            }
        }
        shut(&to);
    });
    std::thread::spawn(move || {
        let mut b = [0; 16384];
        while let Ok(n @ 1..) = from.read(&mut b) {
            if back.block_on(w.write_all(&b[..n])).is_err() {
                break;
            }
        }
        let _ = back.block_on(w.shutdown());
    });
    here
}

/// HTTP essenziale su socket locale: stato, corpo, e ogni riga appena arriva.
async fn request(sock: &Path, method: &str, path: &str, body: &str, on_line: &impl Fn(&str)) -> Res<(u16, String)> {
    let mut s = dial(sock).await.map_err(err)?;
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
    use super::*;
    use std::sync::Arc;

    const GOOD: Machine = Machine { memory: 16_000_000_000, able: true, cores: 8 };

    #[test]
    fn il_computer_si_controlla_prima_di_scaricare() {
        let dir = tempfile::tempdir().unwrap();
        let ai = Ai::default();
        let see = |m: &Machine, engine| { let s = ai.status(dir.path(), engine, m); (s.phase, s.why) };
        assert_eq!(see(&GOOD, true), ("absent", ""));
        assert_eq!(see(&GOOD, false), ("unsupported", "engine"));
        // Un portatile da 8 GB, uno da 4, uno senza AVX2, e uno di cui non si sa la memoria.
        assert_eq!(see(&Machine { memory: 7_400_000_000, ..GOOD }, true), ("absent", ""));
        let small = Machine { memory: 3_900_000_000, ..GOOD };
        assert_eq!(see(&small, true), ("unsupported", "memory"));
        assert!(small.check().unwrap_err().contains("8 GB"));
        assert_eq!(see(&Machine { able: false, ..GOOD }, true), ("unsupported", "cpu"));
        assert_eq!(see(&Machine { memory: 0, ..GOOD }, true), ("absent", ""));
        // Uno scaricamento già a metà si può ancora eliminare.
        std::fs::write(dir.path().join(format!("{NAME}.part")), "x").unwrap();
        assert_eq!(see(&small, true).0, "paused");
        assert!(Machine::here().memory > 500_000_000, "{:?}", Machine::here());
    }

    #[cfg(unix)]
    use std::os::unix::net::{UnixListener, UnixStream};
    #[cfg(windows)]
    use uds_windows::{UnixListener, UnixStream};

    /// Un motore finto sul suo socket: risponde a pezzi, come quello vero.
    fn fake(sock: &Path) -> std::thread::JoinHandle<String> {
        use std::io::{Read, Write};
        let l = UnixListener::bind(sock).unwrap();
        std::thread::spawn(move || {
            let (mut s, _) = l.accept().unwrap();
            let mut b = vec![0; 1 << 16];
            let mut got = String::new();
            while !got.contains("ciao\"}") {
                let n = s.read(&mut b).unwrap();
                got.push_str(&String::from_utf8_lossy(&b[..n]));
            }
            s.write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n").unwrap();
            for (t, end) in [("pol", "null"), ("lo", "\"stop\"")] {
                let line = format!("data: {{\"choices\":[{{\"delta\":{{\"content\":\"{t}\"}},\"finish_reason\":{end}}}]}}\n\n");
                s.write_all(format!("{:x}\r\n{line}\r\n", line.len()).as_bytes()).unwrap();
            }
            s.write_all(b"0\r\n\r\n").unwrap();
            got
        })
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn domanda_e_risposta_sul_canale_privato() {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("ai.sock");
        let t = fake(&sock);
        let seen = Mutex::new(vec![]);
        let r = talk(&sock, &serde_json::json!({ "q": "ciao" }), &|t: &str| seen.lock().unwrap().push(t.to_string())).await.unwrap();
        assert_eq!((r.as_str(), seen.into_inner().unwrap()), ("pollo", vec!["pol".to_string(), "lo".into()]));
        assert!(t.join().unwrap().starts_with("POST /v1/chat/completions"));
    }

    /// Il ponte che serve su Windows, provato ovunque: grandi quantità nei due versi, e la chiusura.
    #[tokio::test(flavor = "multi_thread")]
    async fn ponte_tra_canale_e_tokio() {
        let dir = tempfile::tempdir().unwrap();
        let l = UnixListener::bind(dir.path().join("s")).unwrap();
        let s = UnixStream::connect(dir.path().join("s")).unwrap();
        let (mut other, _) = l.accept().unwrap();
        let mut here = bridge(s.try_clone().unwrap(), s, |s: &UnixStream| drop(s.shutdown(std::net::Shutdown::Both)));
        let echo = std::thread::spawn(move || {
            use std::io::{Read, Write};
            let mut b = vec![0; 300_000];
            other.read_exact(&mut b).unwrap();
            other.write_all(&b).unwrap();
            // Chi ha chiamato se ne va: si deve sapere anche da questa parte.
            assert_eq!(other.read(&mut b).unwrap(), 0);
        });
        let data: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        here.write_all(&data).await.unwrap();
        let mut back = vec![0; data.len()];
        here.read_exact(&mut back).await.unwrap();
        assert!(back == data);
        drop(here);
        tokio::task::spawn_blocking(move || echo.join().unwrap()).await.unwrap();
    }

    /// Il motore vero, se è compilato: risponde sul suo socket e non apre porte.
    /// Il modello è un file che non arriva mai, così il motore resta acceso senza averne uno.
    #[cfg(unix)]
    #[tokio::test]
    async fn il_motore_non_ascolta_sulla_rete() {
        let bin = Path::new(env!("CARGO_MANIFEST_DIR")).join("engine/shellhen-ai");
        if !bin.exists() {
            eprintln!("motore non compilato: prova saltata");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let model = dir.path().join("m.gguf");
        assert!(std::process::Command::new("mkfifo").arg(&model).status().unwrap().success());
        let mut e = power(&bin, &model).unwrap();
        let sock = e.dir.join("ai.sock");
        let mut code = 0;
        // Appena compilato può partire tardi: il sistema lo controlla e prepara la scheda grafica.
        for _ in 0..600 {
            assert_eq!(e.child.try_wait().unwrap(), None, "il motore si è chiuso da solo");
            if let Ok(r) = request(&sock, "GET", "/health", "", &|_| {}).await {
                code = r.0;
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert_eq!(code, 503, "sta caricando");
        // Il motore è figlio della guardia che lo tiene legato all'app.
        let guard = e.child.id().unwrap().to_string();
        let find = std::process::Command::new("pgrep").args(["-P", &guard, "-f", "shellhen-ai"]).output().unwrap();
        let pid = String::from_utf8_lossy(&find.stdout).lines().next().expect("motore non trovato").to_string();
        let open = std::process::Command::new("lsof").args(["-nP", "-a", "-p", &pid, "-i"]).output().unwrap();
        assert!(open.stdout.is_empty(), "{}", String::from_utf8_lossy(&open.stdout));
        // Anche fermo a metà del caricamento si spegne, quando l'app lo lascia.
        e.leash = None;
        tokio::time::timeout(Duration::from_secs(8), e.child.wait()).await.expect("motore ancora acceso").unwrap();
        assert!(!std::process::Command::new("kill").args(["-0", &pid]).stderr(std::process::Stdio::null()).status().unwrap().success());
    }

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
        // La pausa ha senso quando qualcosa è arrivato: su un computer lento curl parte tardi.
        for _ in 0..1000 {
            if ai.status(dir.path(), true, &GOOD).have > 0 { break }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(ai.status(dir.path(), true, &GOOD).phase, "loading");
        ai.pause();
        t.await.unwrap().unwrap();
        let s = ai.status(dir.path(), true, &GOOD);
        assert_eq!(s.phase, "paused");
        assert!(s.have > 0 && s.have < size, "{s:?}");
        ai.download(dir.path(), &url, size, &sha).await.unwrap();
        assert_eq!(std::fs::read(dir.path().join(NAME)).unwrap(), *data);

        // Un file diverso da quello atteso non deve restare.
        ai.delete(dir.path()).await.unwrap();
        assert!(ai.download(dir.path(), &url, size, "0").await.is_err());
        assert_eq!(ai.status(dir.path(), true, &GOOD).phase, "absent");
    }

    /// Con il motore e il modello veri: AI_MODELLI=cartella cargo test -- --ignored motore
    #[cfg(unix)]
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
