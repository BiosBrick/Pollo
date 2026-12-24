//! Registrazione dell'output in formato aperto asciicast v2.
//! Si registra solo ciò che appare, non i tasti premuti.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::ssh::{err, Res};

pub struct Recorder {
    file: BufWriter<File>,
    start: Instant,
    /// Carattere UTF-8 arrivato a metà.
    tail: Vec<u8>,
}

pub type Slot = Arc<Mutex<Option<Recorder>>>;

impl Recorder {
    pub fn new(path: &Path, cols: u32, rows: u32) -> Res<Self> {
        let mut file = BufWriter::new(File::create(path).map_err(err)?);
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let head = serde_json::json!({ "version": 2, "width": cols, "height": rows, "timestamp": now });
        writeln!(file, "{head}").map_err(err)?;
        Ok(Self { file, start: Instant::now(), tail: vec![] })
    }

    fn event(&mut self, kind: &str, text: &str) -> std::io::Result<()> {
        let t = self.start.elapsed().as_secs_f64();
        writeln!(self.file, "{}", serde_json::json!([t, kind, text]))?;
        // Subito su disco: se l'app si chiude la registrazione resta completa.
        self.file.flush()
    }

    pub fn output(&mut self, data: &[u8]) -> std::io::Result<()> {
        self.tail.extend_from_slice(data);
        let cut = match std::str::from_utf8(&self.tail) {
            // Sequenza incompleta in fondo: si aspetta il resto.
            Err(e) if e.error_len().is_none() => e.valid_up_to(),
            _ => self.tail.len(),
        };
        let rest = self.tail.split_off(cut);
        let text = String::from_utf8_lossy(&std::mem::replace(&mut self.tail, rest)).into_owned();
        if text.is_empty() { Ok(()) } else { self.event("o", &text) }
    }

    pub fn resize(&mut self, cols: u32, rows: u32) {
        let _ = self.event("r", &format!("{cols}x{rows}"));
    }

    pub fn finish(mut self) -> Res<()> {
        self.file.flush().map_err(err)
    }
}
