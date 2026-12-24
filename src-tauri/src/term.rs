//! Terminali: controllo di flusso comune e shell locali.

use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use portable_pty::{native_pty_system, CommandBuilder, PtySize};
use tokio::sync::{mpsc, Notify};

use crate::ssh::{err, Res};

pub enum TermCmd {
    Data(Vec<u8>),
    Resize(u32, u32),
    Close,
}

pub enum TermOut {
    Data(Vec<u8>),
    Exit(String),
}

/// Byte inviati all'interfaccia e non ancora disegnati: oltre la soglia si
/// smette di leggere, così un `cat` enorme non blocca l'app.
#[derive(Default)]
pub struct Flow {
    pending: AtomicUsize,
    closed: AtomicBool,
    notify: Notify,
}

const HIGH_WATER: usize = 1 << 20;

impl Flow {
    pub async fn ready(&self) {
        while self.pending.load(Ordering::SeqCst) > HIGH_WATER && !self.closed.load(Ordering::SeqCst) {
            self.notify.notified().await;
        }
    }
    pub fn sent(&self, n: usize) {
        self.pending.fetch_add(n, Ordering::SeqCst);
    }
    pub fn ack(&self, n: usize) {
        let _ = self
            .pending
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |p| Some(p.saturating_sub(n)));
        self.notify.notify_one();
    }
    fn close(&self) {
        self.closed.store(true, Ordering::SeqCst);
        self.notify.notify_one();
    }
}

pub struct Term {
    pub tx: mpsc::UnboundedSender<TermCmd>,
    pub flow: Arc<Flow>,
}

impl Term {
    pub fn close(&self) {
        let _ = self.tx.send(TermCmd::Close);
        self.flow.close();
    }
}

fn size(cols: u32, rows: u32) -> PtySize {
    PtySize { rows: rows as u16, cols: cols as u16, pixel_width: 0, pixel_height: 0 }
}

/// Shell locale. Va chiamata dentro un runtime tokio.
pub fn local(cols: u32, rows: u32, out: impl Fn(TermOut) + Send + 'static) -> Res<Term> {
    let pair = native_pty_system().openpty(size(cols, rows)).map_err(err)?;
    let mut cmd = CommandBuilder::new_default_prog();
    if cfg!(windows) {
        cmd = CommandBuilder::new("powershell.exe");
        cmd.arg("-NoLogo");
    }
    cmd.env("TERM", "xterm-256color");
    cmd.env("COLORTERM", "truecolor");
    if cfg!(target_os = "macos") && std::env::var_os("LANG").is_none() {
        // Le app avviate dal Finder non ereditano la lingua.
        cmd.env("LANG", "en_US.UTF-8");
    }
    if let Some(home) = dirs::home_dir() {
        cmd.cwd(home);
    }
    let mut child = pair.slave.spawn_command(cmd).map_err(err)?;
    drop(pair.slave);
    let mut killer = child.clone_killer();
    let mut reader = pair.master.try_clone_reader().map_err(err)?;
    let mut writer = pair.master.take_writer().map_err(err)?;
    let master = pair.master;

    let (tx, mut rx) = mpsc::unbounded_channel();
    let flow = Arc::new(Flow::default());

    std::thread::spawn(move || {
        while let Some(cmd) = rx.blocking_recv() {
            match cmd {
                TermCmd::Data(d) => {
                    if writer.write_all(&d).and_then(|_| writer.flush()).is_err() {
                        break;
                    }
                }
                TermCmd::Resize(c, r) => {
                    let _ = master.resize(size(c, r));
                }
                TermCmd::Close => break,
            }
        }
        let _ = killer.kill();
    });

    let out = Arc::new(std::sync::Mutex::new(out));
    let (f, o) = (flow.clone(), out.clone());
    let rt = tokio::runtime::Handle::current();
    let reading = std::thread::spawn(move || {
        let mut buf = vec![0u8; 32 * 1024];
        loop {
            rt.block_on(f.ready());
            match reader.read(&mut buf) {
                Ok(n) if n > 0 => {
                    f.sent(n);
                    (o.lock().unwrap())(TermOut::Data(buf[..n].to_vec()));
                }
                _ => break,
            }
        }
    });
    // Su Windows (ConPTY) la lettura non finisce quando la shell esce, quindi
    // l'uscita si rileva dal processo. Altrove si svuota prima l'output.
    std::thread::spawn(move || {
        let _ = child.wait();
        if cfg!(windows) {
            std::thread::sleep(std::time::Duration::from_millis(200));
        } else {
            let _ = reading.join();
        }
        (out.lock().unwrap())(TermOut::Exit("Shell terminata".into()));
    });
    Ok(Term { tx, flow })
}
