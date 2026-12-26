//! Invio di file sulla seriale: XMODEM, YMODEM e ZMODEM, scritti a partire
//! dalle descrizioni pubbliche dei protocolli.

use std::collections::VecDeque;
use std::io::{Read, Seek, SeekFrom};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::ssh::{err, Res};

const SOH: u8 = 0x01;
const STX: u8 = 0x02;
const EOT: u8 = 0x04;
const ACK: u8 = 0x06;
const NAK: u8 = 0x15;
const CAN: u8 = 0x18;
const PAD: u8 = 0x1a;
const TRIES: usize = 10;
const CANCELLED: &str = "Il dispositivo ha interrotto l'invio";

#[derive(Clone, Copy, PartialEq, Debug, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Xmodem,
    /// XMODEM con blocchi da 1024 byte.
    Xmodem1k,
    Ymodem,
    Zmodem,
}

pub struct Job {
    pub path: PathBuf,
    pub kind: Kind,
    pub cancel: Arc<AtomicBool>,
    pub report: Box<dyn Fn(u64, u64) + Send>,
}

/// Linea verso il dispositivo durante un invio.
pub struct Link<'a> {
    pub write: &'a dyn Fn(&[u8]) -> Res<()>,
    pub rx: Receiver<Vec<u8>>,
    pub buf: VecDeque<u8>,
    /// Vero quando il terminale è stato chiuso.
    pub closed: &'a dyn Fn() -> bool,
    pub baud: u32,
    /// Attesa di una risposta, oltre al tempo per trasmettere i dati.
    pub wait: Duration,
}

struct Source {
    file: std::fs::File,
    name: String,
    size: u64,
    /// Data di modifica, in secondi.
    mtime: u64,
}

pub fn send(link: &mut Link, job: &Job) -> Res<()> {
    let file = std::fs::File::open(&job.path).map_err(err)?;
    let meta = file.metadata().map_err(err)?;
    if !meta.is_file() {
        return Err("Scegli un file, non una cartella".into());
    }
    // ZMODEM conta i byte in 32 bit; per gli altri è comunque un'enormità.
    if meta.len() > u32::MAX as u64 {
        return Err("File troppo grande (massimo 4 GB)".into());
    }
    let mut src = Source {
        file,
        name: job.path.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        size: meta.len(),
        mtime: meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs()),
    };
    let result = match job.kind {
        Kind::Xmodem => link.xmodem(&mut src, false, job),
        Kind::Xmodem1k => link.xmodem(&mut src, true, job),
        Kind::Ymodem => link.ymodem(&mut src, job),
        Kind::Zmodem => link.zmodem(&mut src, job),
    };
    if result.is_err() {
        // Il dispositivo smette di aspettare.
        let _ = (link.write)(&[CAN; 8]);
    }
    result
}

/// CRC a 16 bit (polinomio 0x1021), comune ai tre protocolli.
fn crc16(data: &[u8]) -> u16 {
    data.iter().fold(0, |crc, &b| {
        (0..8).fold(crc ^ ((b as u16) << 8), |c, _| if c & 0x8000 != 0 { (c << 1) ^ 0x1021 } else { c << 1 })
    })
}

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0, |crc, &b| {
        (0..8).fold(crc ^ b as u32, |c, _| if c & 1 != 0 { (c >> 1) ^ 0xedb8_8320 } else { c >> 1 })
    })
}

impl Link<'_> {
    /// Prossimo byte ricevuto, oppure `None` se scade il tempo.
    fn byte(&mut self, until: Instant, cancel: &AtomicBool) -> Res<Option<u8>> {
        loop {
            if cancel.load(Ordering::SeqCst) || (self.closed)() {
                return Err("Invio annullato".into());
            }
            if let Some(b) = self.buf.pop_front() {
                return Ok(Some(b));
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            match self.rx.recv_timeout(left.min(Duration::from_millis(100))) {
                Ok(d) => self.buf.extend(d),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Err("Dispositivo scollegato".into()),
            }
        }
    }

    /// Dimentica le risposte vecchie: una conferma doppia varrebbe per il blocco dopo.
    fn drain(&mut self) {
        self.buf.clear();
        while self.rx.try_recv().is_ok() {}
    }

    /// Scadenza per la risposta a `n` byte appena scritti, forse ancora in coda.
    fn until(&self, n: usize) -> Instant {
        Instant::now() + self.wait + Duration::from_secs_f64(n as f64 * 12.0 / self.baud.max(1) as f64)
    }

    // ---- XMODEM e YMODEM ----

    /// Aspetta uno dei byte `wanted`; due CAN di fila sono una rinuncia.
    fn reply(&mut self, wanted: &[u8], until: Instant, job: &Job) -> Res<Option<u8>> {
        let mut last = 0;
        while let Some(b) = self.byte(until, &job.cancel)? {
            if b == CAN && last == CAN {
                return Err(CANCELLED.into());
            }
            if wanted.contains(&b) {
                return Ok(Some(b));
            }
            last = b;
        }
        Ok(None)
    }

    /// Il ricevente comincia lui: "C" chiede il CRC, NAK la somma semplice.
    fn start(&mut self, wanted: &[u8], job: &Job) -> Res<bool> {
        match self.reply(wanted, Instant::now() + self.wait * 6, job)? {
            Some(b) => Ok(b == b'C'),
            None => Err("Il dispositivo non ha iniziato a ricevere: avvia prima lì la ricezione".into()),
        }
    }

    fn block(&mut self, num: u8, data: &[u8], crc: bool, job: &Job) -> Res<()> {
        let mut v = vec![if data.len() == 1024 { STX } else { SOH }, num, !num];
        v.extend(data);
        if crc {
            v.extend(crc16(data).to_be_bytes());
        } else {
            v.push(data.iter().fold(0, |a: u8, b| a.wrapping_add(*b)));
        }
        self.confirmed(&v, job)
    }

    /// Scrive e riprova finché non arriva la conferma.
    fn confirmed(&mut self, bytes: &[u8], job: &Job) -> Res<()> {
        for _ in 0..TRIES {
            self.drain();
            (self.write)(bytes)?;
            if self.reply(&[ACK, NAK], self.until(bytes.len()), job)? == Some(ACK) {
                return Ok(());
            }
        }
        Err("Troppi errori sulla linea: controlla velocità e cavo".into())
    }

    fn body(&mut self, src: &mut Source, large: bool, crc: bool, job: &Job) -> Res<()> {
        let (mut done, mut num) = (0, 1u8);
        while done < src.size {
            let left = src.size - done;
            let size = if large && left > 128 { 1024 } else { 128 };
            let n = left.min(size as u64) as usize;
            let mut data = vec![PAD; size];
            src.file.read_exact(&mut data[..n]).map_err(err)?;
            self.block(num, &data, crc, job)?;
            num = num.wrapping_add(1);
            done += n as u64;
            (job.report)(done, src.size);
        }
        self.confirmed(&[EOT], job)
    }

    fn xmodem(&mut self, src: &mut Source, large: bool, job: &Job) -> Res<()> {
        let crc = self.start(&[b'C', NAK], job)?;
        // I blocchi grandi esistono solo con il CRC.
        self.body(src, large && crc, crc, job)
    }

    fn ymodem(&mut self, src: &mut Source, job: &Job) -> Res<()> {
        self.start(b"C", job)?;
        let mut head = src.name.clone().into_bytes();
        head.push(0);
        head.extend(format!("{} {:o}", src.size, src.mtime).bytes());
        head.resize(if head.len() < 128 { 128 } else { 1024 }, 0);
        self.block(0, &head, true, job)?;
        self.start(b"C", job)?;
        self.body(src, true, true, job)?;
        // Un'intestazione vuota chiude la serie; il file è già confermato.
        if self.reply(b"C", self.until(0), job)?.is_some() {
            self.block(0, &[0; 128], true, job)?;
        }
        Ok(())
    }

    // ---- ZMODEM ----

    /// Prossima intestazione valida: chi riceve le manda sempre in esadecimale.
    fn header(&mut self, until: Instant, job: &Job) -> Res<Option<(u8, [u8; 4])>> {
        let (mut seen, mut cans) = ([0, 0], 0);
        while let Some(b) = self.byte(until, &job.cancel)? {
            cans = if b == CAN { cans + 1 } else { 0 };
            if cans == 5 {
                return Err(CANCELLED.into());
            }
            if b == b'B' && seen == [b'*', CAN] {
                let mut hex = String::new();
                while hex.len() < 14 {
                    let Some(b) = self.byte(until, &job.cancel)? else { return Ok(None) };
                    hex.push((b & 0x7f) as char);
                }
                let v: Vec<u8> = (0..14).step_by(2).filter_map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok()).collect();
                if v.len() == 7 && crc16(&v[..5]) == u16::from_be_bytes([v[5], v[6]]) {
                    return Ok(Some((v[0], [v[1], v[2], v[3], v[4]])));
                }
            }
            seen = [seen[1], b];
        }
        Ok(None)
    }

    fn zmodem(&mut self, src: &mut Source, job: &Job) -> Res<()> {
        let mut caps = None;
        for _ in 0..TRIES {
            (self.write)(&zhex(ZRQINIT, [0; 4]))?;
            let until = self.until(0);
            while caps.is_none() {
                match self.header(until, job)? {
                    Some((ZRINIT, p)) => caps = Some(p),
                    Some((ZCHALLENGE, p)) => (self.write)(&zhex(ZACK, p))?,
                    Some(_) => {}
                    None => break,
                }
            }
            if caps.is_some() {
                break;
            }
        }
        let caps = caps.ok_or("Il dispositivo non ha iniziato a ricevere: avvia prima lì la ricezione")?;
        let z = Zmodem { crc32: caps[3] & 0x20 != 0, all: caps[3] & 0x40 != 0 };
        // Zero = riceve senza pause; altrimenti è la grandezza della sua memoria.
        let room = u16::from_le_bytes([caps[0], caps[1]]) as usize;
        let frame = if room == 0 { 8192 } else { room.min(8192) };

        let mut info = src.name.clone().into_bytes();
        info.push(0);
        info.extend(format!("{} {:o} 0 0 1 {}\0", src.size, src.mtime, src.size).bytes());
        let mut open = z.header(ZFILE, [0, 0, 0, 1]);
        z.packet(&mut open, &info, ZCRCW);

        let mut pos = None;
        let mut out = open;
        let mut end = 0;
        let mut errors = 0;
        while errors < TRIES {
            self.drain();
            (self.write)(&out)?;
            let until = self.until(out.len());
            loop {
                match (self.header(until, job)?, pos) {
                    (Some((ZRPOS, p)), _) => {
                        // La prima volta è il via, poi è la richiesta di rimandare.
                        errors += pos.is_some() as usize;
                        pos = Some(u32::from_le_bytes(p) as u64);
                        break;
                    }
                    (Some((ZACK, p)), Some(at)) if at < src.size && u32::from_le_bytes(p) as u64 == end => {
                        errors = 0;
                        pos = Some(end);
                        (job.report)(end, src.size);
                        break;
                    }
                    // Il file è arrivato tutto: resta da salutare.
                    (Some((ZRINIT, _)), Some(at)) if at >= src.size => return self.bye(job),
                    (Some((ZSKIP | ZABORT | ZFERR, _)), _) => return Err("Il dispositivo ha rifiutato il file".into()),
                    (Some((ZNAK, _)), _) | (None, _) => {
                        errors += 1;
                        break;
                    }
                    _ => {}
                }
            }
            let Some(at) = pos else { continue };
            if at >= src.size {
                out = z.header(ZEOF, (src.size as u32).to_le_bytes());
                continue;
            }
            let mut data = vec![0; (src.size - at).min(frame as u64) as usize];
            src.file.seek(SeekFrom::Start(at)).map_err(err)?;
            src.file.read_exact(&mut data).map_err(err)?;
            end = at + data.len() as u64;
            out = z.header(ZDATA, (at as u32).to_le_bytes());
            let last = data.len().div_ceil(1024) - 1;
            for (i, part) in data.chunks(1024).enumerate() {
                z.packet(&mut out, part, if i == last { ZCRCW } else { ZCRCG });
            }
        }
        Err("Troppi errori sulla linea: controlla velocità e cavo".into())
    }

    fn bye(&mut self, job: &Job) -> Res<()> {
        for _ in 0..3 {
            (self.write)(&zhex(ZFIN, [0; 4]))?;
            let until = self.until(0);
            while let Some((kind, _)) = self.header(until, job)? {
                if kind == ZFIN {
                    return (self.write)(b"OO");
                }
            }
        }
        Ok(())
    }
}

const ZRQINIT: u8 = 0;
const ZRINIT: u8 = 1;
const ZACK: u8 = 3;
const ZFILE: u8 = 4;
const ZSKIP: u8 = 5;
const ZNAK: u8 = 6;
const ZABORT: u8 = 7;
const ZFIN: u8 = 8;
const ZRPOS: u8 = 9;
const ZDATA: u8 = 10;
const ZEOF: u8 = 11;
const ZFERR: u8 = 12;
const ZCHALLENGE: u8 = 14;
/// Fine di un pacchetto: ne segue un altro, oppure si aspetta la conferma.
const ZCRCG: u8 = b'i';
const ZCRCW: u8 = b'k';

fn zhex(kind: u8, p: [u8; 4]) -> Vec<u8> {
    let mut v = vec![kind];
    v.extend(p);
    v.extend(crc16(&v).to_be_bytes());
    let hex: String = v.iter().map(|b| format!("{b:02x}")).collect();
    let xon: &[u8] = if kind == ZFIN || kind == ZACK { b"" } else { b"\x11" };
    [b"**\x18B", hex.as_bytes(), b"\r\x8a", xon].concat()
}

/// Come vuole i dati il ricevente.
struct Zmodem {
    crc32: bool,
    /// Tutti i caratteri di controllo vanno protetti.
    all: bool,
}

impl Zmodem {
    fn escape(&self, out: &mut Vec<u8>, data: &[u8]) {
        for &b in data {
            // CAN, DLE, XON, XOFF e CR darebbero fastidio lungo la strada.
            if matches!(b & 0x7f, 0x0d | 0x10 | 0x11 | 0x13) || b == CAN || (self.all && b & 0x60 == 0) {
                out.extend([CAN, b ^ 0x40]);
            } else {
                out.push(b);
            }
        }
    }

    fn sum(&self, out: &mut Vec<u8>, data: &[u8]) {
        if self.crc32 {
            self.escape(out, &crc32(data).to_le_bytes());
        } else {
            self.escape(out, &crc16(data).to_be_bytes());
        }
    }

    fn header(&self, kind: u8, p: [u8; 4]) -> Vec<u8> {
        let mut out = vec![b'*', CAN, if self.crc32 { b'C' } else { b'A' }];
        let v = [&[kind][..], &p].concat();
        self.escape(&mut out, &v);
        self.sum(&mut out, &v);
        out
    }

    fn packet(&self, out: &mut Vec<u8>, data: &[u8], end: u8) {
        self.escape(out, data);
        out.extend([CAN, end]);
        self.sum(out, &[data, &[end]].concat());
        if end == ZCRCW {
            out.push(0x11);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{channel, Sender};
    use std::sync::Mutex;

    /// Lato del dispositivo, scritto a parte per non ripetere gli stessi errori.
    struct Device {
        rx: Receiver<Vec<u8>>,
        tx: Sender<Vec<u8>>,
        buf: VecDeque<u8>,
    }

    impl Device {
        fn get(&mut self) -> u8 {
            while self.buf.is_empty() {
                self.buf.extend(self.rx.recv_timeout(Duration::from_secs(5)).expect("il mittente tace"));
            }
            self.buf.pop_front().unwrap()
        }
        fn take(&mut self, n: usize) -> Vec<u8> {
            (0..n).map(|_| self.get()).collect()
        }
        fn put(&self, b: &[u8]) {
            let _ = self.tx.send(b.to_vec());
        }

        /// Riceve blocchi fino a EOT; il secondo viene rifiutato una volta.
        fn blocks(&mut self, crc: bool) -> Vec<u8> {
            let (mut out, mut next, mut refused) = (vec![], 1u8, false);
            loop {
                let size = match self.get() {
                    SOH => 128,
                    STX => 1024,
                    EOT => {
                        // Molti riceventi rifiutano il primo EOT per sicurezza.
                        self.put(&[NAK]);
                        assert_eq!(self.get(), EOT);
                        self.put(&[ACK]);
                        return out;
                    }
                    b => panic!("inatteso {b}"),
                };
                let (n, inv) = (self.get(), self.get());
                assert_eq!((n, inv), (next, 255 - next));
                let data = self.take(size);
                if crc {
                    let sum = self.take(2);
                    assert_eq!(crc16(&data).to_be_bytes(), sum[..]);
                } else {
                    assert_eq!(data.iter().map(|b| *b as u32).sum::<u32>() as u8, self.get());
                }
                if n == 2 && !refused {
                    refused = true;
                    self.put(&[NAK]);
                    continue;
                }
                out.extend(data);
                next = next.wrapping_add(1);
                self.put(&[ACK]);
            }
        }

        // ---- ZMODEM ----

        /// Byte senza protezione; `Err` è la fine di un pacchetto.
        fn plain(&mut self) -> Result<u8, u8> {
            match self.get() {
                0x18 => match self.get() {
                    e @ b'h'..=b'k' => Err(e),
                    b => {
                        assert_eq!(b & 0x60, 0x40, "protezione non valida");
                        Ok(b ^ 0x40)
                    }
                },
                b => {
                    assert!(![0x11, 0x13, 0x91, 0x93].contains(&b), "XON/XOFF nudo");
                    Ok(b)
                }
            }
        }
        fn head(&mut self) -> (u8, u32) {
            while self.get() != b'*' {}
            let mut b = self.get();
            while b == b'*' {
                b = self.get();
            }
            assert_eq!(b, 0x18);
            let v: Vec<u8> = match self.get() {
                b'A' => {
                    let v: Vec<u8> = (0..7).map(|_| self.plain().unwrap()).collect();
                    assert_eq!(crc16(&v), 0);
                    v
                }
                b'C' => {
                    let v: Vec<u8> = (0..9).map(|_| self.plain().unwrap()).collect();
                    assert_eq!(crc32(&v[..5]).to_le_bytes(), v[5..]);
                    v
                }
                b'B' => {
                    let hex = String::from_utf8(self.take(14)).unwrap();
                    (0..7).map(|i| u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).unwrap()).collect()
                }
                b => panic!("formato {b}"),
            };
            (v[0], u32::from_le_bytes([v[1], v[2], v[3], v[4]]))
        }
        fn data(&mut self, wide: bool) -> (Vec<u8>, u8) {
            let mut v = vec![];
            let end = loop {
                match self.plain() {
                    Ok(b) => v.push(b),
                    Err(e) => break e,
                }
            };
            let sum: Vec<u8> = (0..if wide { 4 } else { 2 }).map(|_| self.plain().unwrap()).collect();
            v.push(end);
            if wide {
                assert_eq!(crc32(&v).to_le_bytes(), sum[..]);
            } else {
                assert_eq!(crc16(&v).to_be_bytes(), sum[..]);
            }
            v.pop();
            (v, end)
        }
    }

    /// Manda `content` a un dispositivo simulato; torna l'esito e l'ultimo avanzamento.
    fn run<T: Send + 'static>(kind: Kind, content: &[u8], device: impl FnOnce(&mut Device) -> T + Send + 'static) -> (Res<()>, T, u64) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("prova.bin");
        std::fs::write(&path, content).unwrap();
        let (to_dev, dev_rx) = channel();
        let (to_us, rx) = channel();
        let thread = std::thread::spawn(move || device(&mut Device { rx: dev_rx, tx: to_us, buf: VecDeque::new() }));
        let done = Arc::new(Mutex::new(0));
        let d = done.clone();
        let job = Job { path, kind, cancel: Default::default(), report: Box::new(move |n, _| *d.lock().unwrap() = n) };
        let write = |b: &[u8]| {
            let _ = to_dev.send(b.to_vec());
            Ok(())
        };
        let mut link = Link { write: &write, rx, buf: VecDeque::new(), closed: &|| false, baud: 115200, wait: Duration::from_millis(400) };
        let result = send(&mut link, &job);
        let got = thread.join().unwrap();
        let n = *done.lock().unwrap();
        (result, got, n)
    }

    /// Tutti i valori possibili, in lunghezza scomoda.
    fn sample(n: usize) -> Vec<u8> {
        (0..n).map(|i| (i * 7 + i / 256) as u8).collect()
    }

    #[test]
    fn valori_noti() {
        assert_eq!(crc16(b"123456789"), 0x31c3);
        assert_eq!(crc32(b"123456789"), 0xcbf4_3926);
        // Intestazioni come compaiono sul terminale quando parte un ricevente.
        assert_eq!(zhex(ZRQINIT, [0; 4]), b"**\x18B00000000000000\r\x8a\x11");
        assert_eq!(zhex(ZRINIT, [0, 0, 0, 0x23]), b"**\x18B0100000023be50\r\x8a\x11");
        assert_eq!(zhex(ZFIN, [0; 4]), b"**\x18B0800000000022d\r\x8a");
    }

    #[test]
    fn xmodem_con_somma_e_con_crc() {
        let data = sample(40_000); // Più di 256 blocchi: il numero riparte da zero.
        for (kind, first, crc) in [(Kind::Xmodem, NAK, false), (Kind::Xmodem, b'C', true), (Kind::Xmodem1k, b'C', true), (Kind::Xmodem1k, NAK, false)] {
            let (r, got, n) = run(kind, &data, move |d| {
                d.put(&[first]);
                d.blocks(crc)
            });
            r.unwrap();
            assert_eq!(got[..data.len()], data);
            assert!(got[data.len()..].iter().all(|b| *b == PAD));
            assert_eq!(n, data.len() as u64);
        }
    }

    #[test]
    fn ymodem_manda_nome_e_grandezza() {
        let data = sample(5000);
        let (r, (head, got), _) = run(Kind::Ymodem, &data, |d| {
            d.put(b"C");
            assert_eq!(d.take(3), [SOH, 0, 255]);
            let head = d.take(130);
            assert_eq!(crc16(&head), 0);
            d.put(&[ACK, b'C']);
            let got = d.blocks(true);
            d.put(b"C");
            assert_eq!(d.take(3), [SOH, 0, 255]);
            assert!(d.take(130).iter().all(|b| *b == 0));
            d.put(&[ACK]);
            (head, got)
        });
        r.unwrap();
        assert!(head.starts_with(b"prova.bin\x005000 "));
        assert_eq!(got[..5000], data);
    }

    #[test]
    fn zmodem_nei_due_formati_e_con_un_errore() {
        let data = sample(20_000);
        // Capacità: CRC a 32 bit; CRC a 16 con memoria da 3000 byte e tutto protetto.
        for caps in [[0, 0, 0, 0x23], [0xb8, 0x0b, 0, 0x43]] {
            let (r, got, n) = run(Kind::Zmodem, &data, move |d| {
                let wide = caps[3] & 0x20 != 0;
                assert_eq!(d.head().0, ZRQINIT);
                d.put(&zhex(ZRINIT, caps));
                assert_eq!(d.head().0, ZFILE);
                let (info, _) = d.data(wide);
                assert!(info.starts_with(b"prova.bin\x0020000 "));
                d.put(&zhex(ZRPOS, [0; 4]));
                let (mut got, mut refused) = (vec![], false);
                loop {
                    let (kind, at) = d.head();
                    if kind == ZEOF {
                        assert_eq!(at as usize, got.len());
                        break;
                    }
                    assert_eq!((kind, at as usize), (ZDATA, got.len()));
                    let mut frame = vec![];
                    loop {
                        let (part, end) = d.data(wide);
                        frame.extend(part);
                        if end == ZCRCW {
                            break;
                        }
                    }
                    if !got.is_empty() && !refused {
                        // Come se la riga si fosse sporcata: si riparte da prima.
                        refused = true;
                        got.truncate(1000);
                        d.put(&zhex(ZRPOS, 1000u32.to_le_bytes()));
                        continue;
                    }
                    got.extend(frame);
                    d.put(&zhex(ZACK, (got.len() as u32).to_le_bytes()));
                }
                d.put(&zhex(ZRINIT, caps));
                assert_eq!(d.head().0, ZFIN);
                d.put(&zhex(ZFIN, [0; 4]));
                assert_eq!({ while d.get() != b'O' {} d.get() }, b'O');
                got
            });
            r.unwrap();
            assert_eq!(got, data);
            assert_eq!(n, 20_000);
        }
    }

    #[test]
    fn rinuncia_e_silenzio() {
        let (r, _, _) = run(Kind::Xmodem, b"x", |d| d.put(&[CAN, CAN]));
        assert_eq!(r.unwrap_err(), CANCELLED);
        let (r, _, _) = run(Kind::Zmodem, b"x", |d| d.put(&[CAN; 5]));
        assert_eq!(r.unwrap_err(), CANCELLED);
        // Il canale resta aperto ma nessuno risponde.
        let (r, _, _) = run(Kind::Ymodem, b"x", |d| std::mem::forget(d.tx.clone()));
        assert!(r.unwrap_err().contains("non ha iniziato"));
    }
}
