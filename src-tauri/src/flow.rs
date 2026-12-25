//! Testo che arriva dai server verso la pagina senza riempire la memoria: ciò che
//! non ci sta si conta invece di accumularsi.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use sha2::{Digest, Sha256};
use tokio::sync::watch;

/// La pagina dice quando ha finito con l'ultimo invio: fino ad allora non se ne fanno altri.
#[derive(Clone)]
pub struct Pace(Arc<AtomicBool>);

impl Default for Pace {
    fn default() -> Self {
        Pace(Arc::new(AtomicBool::new(true)))
    }
}

impl Pace {
    pub fn ack(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn ready(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    pub fn sent(&self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Aspetta che la persona interrompa.
pub async fn stopped(stop: &mut watch::Receiver<bool>) {
    let _ = stop.wait_for(|s| *s).await;
}

/// Byte in fondo che sono l'inizio di un carattere non ancora arrivato tutto.
fn partial(b: &[u8]) -> usize {
    for n in 1..=b.len().min(3) {
        let c = b[b.len() - n];
        if c & 0xC0 != 0x80 {
            let need = if c >= 0xF0 { 4 } else if c >= 0xE0 { 3 } else if c >= 0xC0 { 2 } else { 1 };
            return if need > n { n } else { 0 };
        }
    }
    0
}

/// L'inizio e la fine di un output, di cui si vede anche la parte in mezzo che manca.
pub struct Clip {
    /// Byte da tenere in testa, e altrettanti in coda.
    max: usize,
    /// Inizio non ancora consegnato.
    fresh: Vec<u8>,
    head: usize,
    full: bool,
    tail: VecDeque<u8>,
    pub total: u64,
    hash: Sha256,
    changed: bool,
}

/// `text` si aggiunge a ciò che è già arrivato, `tail` sostituisce la coda di prima.
#[derive(Debug, Default, PartialEq)]
pub struct Piece {
    pub text: String,
    pub tail: String,
    pub skipped: u64,
}

/// Quanto della coda si mostra mentre il comando lavora ancora.
const PEEK: usize = 2048;

impl Clip {
    pub fn new(max: usize) -> Self {
        Clip { max, fresh: vec![], head: 0, full: false, tail: VecDeque::new(), total: 0, hash: Sha256::new(), changed: false }
    }

    pub fn push(&mut self, data: &[u8]) {
        self.hash.update(data);
        self.total += data.len() as u64;
        self.changed = true;
        let n = if self.full { 0 } else { data.len().min(self.max - self.head) };
        self.fresh.extend_from_slice(&data[..n]);
        self.head += n;
        if self.head == self.max && !self.full {
            self.full = true;
            // Un carattere a cavallo del taglio va tutto nella coda.
            let cut = self.fresh.split_off(self.fresh.len() - partial(&self.fresh));
            self.head -= cut.len();
            self.tail.extend(cut);
        }
        // Di un pezzo enorme basta la fine.
        let rest = &data[n..];
        self.tail.extend(&rest[rest.len().saturating_sub(self.max)..]);
        let over = self.tail.len().saturating_sub(self.max);
        self.tail.drain(..over);
    }

    /// Impronta di tutto l'output, anche della parte che non si tiene.
    pub fn mark(&self) -> String {
        self.hash.clone().finalize().iter().take(16).map(|b| format!("{b:02x}")).collect()
    }

    pub fn take(&mut self, end: bool) -> Option<Piece> {
        if !std::mem::take(&mut self.changed) && !end {
            return None;
        }
        let keep = if end || self.full { 0 } else { partial(&self.fresh) };
        let left = self.fresh.split_off(self.fresh.len() - keep);
        let text = String::from_utf8_lossy(&std::mem::replace(&mut self.fresh, left)).into_owned();
        let show = if end { self.tail.len() } else { self.tail.len().min(PEEK) };
        let from = self.tail.len() - show;
        let mut tail: Vec<u8> = self.tail.range(from..).copied().collect();
        let mut skipped = self.total - self.head as u64 - show as u64;
        if skipped > 0 {
            let broken = tail.iter().take(3).take_while(|b| *b & 0xC0 == 0x80).count();
            tail.drain(..broken);
            skipped += broken as u64;
        }
        Some(Piece { text, tail: String::from_utf8_lossy(&tail).into_owned(), skipped })
    }
}

/// Divide in righe ciò che arriva a pezzi. Di una riga senza fine si tiene solo l'inizio.
pub struct Lines {
    buf: Vec<u8>,
    max: usize,
    cut: bool,
}

impl Lines {
    pub fn new(max: usize) -> Self {
        Lines { buf: vec![], max, cut: false }
    }

    pub fn feed(&mut self, data: &[u8], mut line: impl FnMut(&[u8], bool)) {
        for piece in data.split_inclusive(|b| *b == b'\n') {
            let (body, end) = piece.strip_suffix(b"\n").map_or((piece, false), |b| (b, true));
            let room = self.max - self.buf.len();
            self.cut |= body.len() > room;
            self.buf.extend_from_slice(&body[..body.len().min(room)]);
            if end {
                line(self.buf.strip_suffix(b"\r").unwrap_or(&self.buf), self.cut);
                self.buf.clear();
                self.cut = false;
            }
        }
    }

    /// L'ultima riga, se non finisce con un a capo.
    pub fn end(&mut self, mut line: impl FnMut(&[u8], bool)) {
        if !self.buf.is_empty() {
            line(&self.buf, self.cut);
            self.buf.clear();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caratteri_a_pezzi() {
        let all = "città € 🐔\n".repeat(40);
        for step in 1..9 {
            let mut c = Clip::new(1 << 20);
            let mut out = String::new();
            for d in all.as_bytes().chunks(step) {
                c.push(d);
                out += &c.take(false).unwrap().text;
            }
            assert_eq!(c.take(false), None);
            let p = c.take(true).unwrap();
            assert_eq!((out + &p.text, p.tail.as_str(), p.skipped), (all.clone(), "", 0));
        }
    }

    #[test]
    fn il_taglio_non_rovina_le_lettere() {
        let all = "è€🐔".repeat(50);
        for max in 200..230 {
            let mut c = Clip::new(max);
            c.push(all.as_bytes());
            let p = c.take(true).unwrap();
            assert!(!p.text.contains('\u{fffd}') && !p.tail.contains('\u{fffd}'), "{max}");
            assert!(all.starts_with(&p.text) && all.ends_with(&p.tail));
            assert_eq!(p.skipped as usize, all.len() - p.text.len() - p.tail.len());
        }
    }

    /// Un comando che non smette di scrivere non occupa più memoria di quella prevista.
    #[test]
    fn output_senza_fine() {
        let max = 64 * 1024;
        let mut c = Clip::new(max);
        let block = vec![b'x'; 1 << 20];
        let mut sent = 0;
        for _ in 0..200 {
            c.push(&block);
            sent += c.take(false).map_or(0, |p| p.text.len() + p.tail.len());
            assert!(c.tail.capacity() <= 4 * max && c.fresh.capacity() <= 4 * max);
        }
        // Alla pagina è arrivato l'inizio, poi solo un assaggio della coda.
        assert!(sent <= max + 200 * PEEK);
        c.push(b"fine");
        let p = c.take(true).unwrap();
        assert!(p.tail.ends_with("xfine") && p.tail.len() == max);
        assert_eq!(p.skipped, (200 << 20) + 4 - 2 * max as u64);
        // Stesso inizio e stessa fine, ma in mezzo una lettera diversa: non sono uguali.
        let mark = |at: usize| {
            let mut c = Clip::new(8);
            let mut d = vec![b'a'; 100];
            d[at] = b'b';
            c.push(&d);
            (c.take(true), c.mark())
        };
        assert_eq!(mark(50).0, mark(51).0);
        assert_ne!(mark(50).1, mark(51).1);
    }

    #[test]
    fn righe() {
        let mut l = Lines::new(10);
        let mut out = vec![];
        for d in ["uno\r\ndu", "e\n", "", "\nlunghissima riga", " che continua\nfi", "ne"] {
            l.feed(d.as_bytes(), |b, cut| out.push((String::from_utf8(b.into()).unwrap(), cut)));
            assert!(l.buf.len() <= 10);
        }
        l.end(|b, cut| out.push((String::from_utf8(b.into()).unwrap(), cut)));
        let want = [("uno", false), ("due", false), ("", false), ("lunghissim", true), ("fine", false)];
        assert_eq!(out, want.map(|(t, c)| (t.to_string(), c)));
    }
}
