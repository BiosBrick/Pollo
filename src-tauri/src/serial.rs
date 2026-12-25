//! Porte seriali: impostazioni della linea, segnali, invio di file e nomi dei dispositivi.

use std::collections::{HashMap, VecDeque};
use std::io::ErrorKind;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::Serialize;
use serial2::{CharSize, FlowControl, Parity, SerialPort, Settings, StopBits};
use tokio::sync::mpsc;

use crate::modem;
use crate::ssh::{err, Res};
use crate::store::Session;
use crate::term::{Flow, Term, TermCmd, TermOut};

pub enum Action {
    Break,
    Dtr(bool),
    Rts(bool),
    Send(modem::Job),
}

/// Riporta sulla porta le scelte della sessione; i campi vuoti valgono 8N1.
fn configure(s: &Session, set: &mut Settings) -> std::io::Result<()> {
    set.set_raw();
    set.set_baud_rate(s.baud)?;
    set.set_char_size(match s.data_bits {
        5 => CharSize::Bits5,
        6 => CharSize::Bits6,
        7 => CharSize::Bits7,
        _ => CharSize::Bits8,
    });
    set.set_parity(match s.parity.as_str() {
        "even" => Parity::Even,
        "odd" => Parity::Odd,
        _ => Parity::None,
    });
    set.set_stop_bits(if s.stop_bits == 2 { StopBits::Two } else { StopBits::One });
    set.set_flow_control(match s.flow.as_str() {
        "xonxoff" => FlowControl::XonXoff,
        "rtscts" => FlowControl::RtsCts,
        _ => FlowControl::None,
    });
    Ok(())
}

/// Scrive a pezzi di circa un secondo: i tempi massimi valgono per ogni pezzo.
fn push(port: &SerialPort, baud: u32, data: &[u8]) -> std::io::Result<()> {
    data.chunks((baud / 10).clamp(16, 4096) as usize).try_for_each(|c| port.write_all(c))
}

type Tap = Arc<Mutex<Option<std::sync::mpsc::Sender<Vec<u8>>>>>;

pub fn open(s: &Session, out: impl Fn(TermOut) + Send + 'static) -> Res<Term> {
    let path = &s.host;
    let mut port = SerialPort::open(path, |mut set: Settings| configure(s, &mut set).map(|_| set)).map_err(|e| format!("{path}: {e}"))?;
    port.set_read_timeout(Duration::from_millis(100)).map_err(err)?;
    // Windows li apre spenti, gli altri accesi: molte schede senza DTR tacciono.
    let _ = port.set_dtr(true);
    if s.flow != "rtscts" {
        let _ = port.set_rts(true);
    }
    let port = Arc::new(port);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let flow = Arc::new(Flow::default());
    let out = Arc::new(Mutex::new(out));
    // Motivo della chiusura decisa da chi scrive.
    let end = Arc::new(Mutex::new(None::<String>));
    // Durante l'invio di un file le risposte vanno al protocollo, non a schermo.
    let tap = Tap::default();

    let (p, o, e, t, f, s) = (port.clone(), out.clone(), end.clone(), tap.clone(), flow.clone(), s.clone());
    std::thread::spawn(move || {
        let mut reason = "Porta chiusa".to_string();
        while let Some(cmd) = rx.blocking_recv() {
            match cmd {
                TermCmd::Data(b) => match push(&p, s.baud, &b) {
                    Ok(()) => {}
                    Err(e) if e.kind() == ErrorKind::TimedOut => {
                        (o.lock().unwrap())(TermOut::Note("Il dispositivo non accetta dati: controlla cavo e controllo di flusso".into()))
                    }
                    Err(e) => {
                        reason = format!("Dispositivo scollegato: {e}");
                        break;
                    }
                },
                TermCmd::Serial(action, reply) => {
                    let result = match action {
                        // Un quarto di secondo basta anche alle velocità più basse.
                        Action::Break => p.set_break(true).and_then(|_| {
                            std::thread::sleep(Duration::from_millis(250));
                            p.set_break(false)
                        }).map_err(refused),
                        Action::Dtr(on) => p.set_dtr(on).map_err(refused),
                        Action::Rts(on) => p.set_rts(on).map_err(refused),
                        Action::Send(job) => {
                            transfer(&p, &s, &t, &f, &job, |rest| {
                                f.sent(rest.len());
                                (o.lock().unwrap())(TermOut::Data(rest));
                            })
                        }
                    };
                    let _ = reply.send(result);
                }
                TermCmd::Resize(..) => {}
                TermCmd::Close => break,
            }
        }
        *e.lock().unwrap() = Some(reason);
    });

    let f = flow.clone();
    let rt = tokio::runtime::Handle::current();
    std::thread::spawn(move || {
        let mut buf = vec![0u8; 4096];
        let reason = loop {
            if let Some(r) = end.lock().unwrap().take() {
                break r;
            }
            rt.block_on(f.ready());
            match port.read(&mut buf) {
                Ok(0) => break "Dispositivo scollegato".into(),
                Ok(n) => {
                    let data = buf[..n].to_vec();
                    if let Some(t) = &*tap.lock().unwrap() {
                        let _ = t.send(data);
                        continue;
                    }
                    f.sent(n);
                    (out.lock().unwrap())(TermOut::Data(data));
                }
                Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::Interrupted | ErrorKind::WouldBlock) => {}
                // L'interfaccia riconosce questo testo per riaprire la porta.
                Err(e) => break format!("Dispositivo scollegato: {e}"),
            }
        };
        // Un invio in corso si accorge che non arriverà più niente.
        *tap.lock().unwrap() = None;
        (out.lock().unwrap())(TermOut::Exit(reason));
    });
    Ok(Term { tx, flow })
}

fn refused(e: std::io::Error) -> String {
    format!("La porta non lo permette: {e}")
}

/// Invia un file; a `show` va ciò che il dispositivo ha scritto dopo.
fn transfer(port: &SerialPort, s: &Session, tap: &Tap, flow: &Flow, job: &modem::Job, show: impl FnOnce(Vec<u8>)) -> Res<()> {
    if matches!(s.data_bits, 5..=7) {
        return Err("Per inviare un file servono 8 bit di dati".into());
    }
    if s.flow == "xonxoff" && job.kind != modem::Kind::Zmodem {
        return Err("Con il controllo di flusso XON/XOFF usa ZMODEM".into());
    }
    let (tx, rx) = std::sync::mpsc::channel();
    *tap.lock().unwrap() = Some(tx);
    let write = |b: &[u8]| push(port, s.baud, b).map_err(err);
    let closed = || flow.is_closed();
    let mut link = modem::Link { write: &write, rx, buf: VecDeque::new(), closed: &closed, baud: s.baud, wait: Duration::from_secs(10) };
    let result = modem::send(&mut link, job);
    // Chi legge aspetta qui: ciò che arriva adesso va a schermo dopo il resto, non prima.
    let mut tap = tap.lock().unwrap();
    *tap = None;
    let mut rest: Vec<u8> = link.buf.into();
    rest.extend(link.rx.try_iter().flatten());
    if !rest.is_empty() {
        show(rest);
    }
    result
}

#[derive(Clone, Serialize)]
pub struct Port {
    pub path: String,
    /// Marca e modello, se il sistema li conosce.
    pub name: String,
}

pub fn ports() -> Res<Vec<Port>> {
    // L'elenco si richiede di continuo: i nomi si cercano solo quando cambia.
    static LAST: Mutex<Vec<Port>> = Mutex::new(vec![]);
    let mut paths: Vec<String> =
        SerialPort::available_ports().map_err(err)?.into_iter().map(|p| p.display().to_string()).collect();
    paths.sort();
    let mut last = LAST.lock().unwrap();
    if !last.iter().map(|p| &p.path).eq(&paths) {
        let mut names = names(&paths);
        *last = paths.into_iter().map(|path| Port { name: names.remove(&path).unwrap_or_default(), path }).collect();
    }
    Ok(last.clone())
}

fn names(paths: &[String]) -> HashMap<String, String> {
    if cfg!(target_os = "macos") {
        return from_ioreg(&output("/usr/sbin/ioreg", &["-r", "-c", "IOUSBHostDevice", "-l", "-w0"]));
    }
    if cfg!(windows) {
        let keys = ["USB", "FTDIBUS"].map(|k| output("reg.exe", &["query", &format!(r"HKLM\SYSTEM\CurrentControlSet\Enum\{k}"), "/s"]));
        return from_registry(&keys.concat());
    }
    paths.iter().filter_map(|p| Some((p.clone(), from_sysfs(p)?))).collect()
}

fn output(program: &str, args: &[&str]) -> String {
    let mut c = std::process::Command::new(program);
    // Senza questo su Windows lampeggia una finestra nera.
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut c, 0x0800_0000);
    c.args(args).stdin(std::process::Stdio::null()).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

/// "Marca Modello", senza ripetere la marca se il modello la contiene già.
fn full_name(maker: &str, model: &str) -> String {
    let (maker, model) = (maker.trim(), model.trim());
    if model.to_lowercase().contains(&maker.to_lowercase()) { model.into() } else { format!("{maker} {model}").trim().into() }
}

/// macOS: ogni dispositivo USB è seguito dalle porte che ha creato.
fn from_ioreg(text: &str) -> HashMap<String, String> {
    let (mut out, mut maker, mut model) = (HashMap::new(), "", "");
    for line in text.lines() {
        if line.contains("<class IOUSBHostDevice") {
            (maker, model) = ("", "");
            continue;
        }
        let Some((key, value)) = line.trim_start_matches([' ', '|']).split_once(" = ") else { continue };
        let value = value.trim_matches('"');
        match key {
            "\"USB Vendor Name\"" => maker = value,
            "\"USB Product Name\"" => model = value,
            "\"IOCalloutDevice\"" | "\"IODialinDevice\"" if !model.is_empty() => {
                out.insert(value.into(), full_name(maker, model));
            }
            _ => {}
        }
    }
    out
}

/// Windows: il nome descrittivo finisce con la porta, es. "USB-SERIAL CH340 (COM3)".
fn from_registry(text: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    // Righe rientrate: valori della chiave scritta sopra.
    let (mut maker, mut name) = ("", "");
    for line in text.lines().chain(["HKEY"]) {
        if line.starts_with("HKEY") {
            if let Some((model, port)) = name.rsplit_once(" (").filter(|(_, p)| p.starts_with("COM")) {
                out.insert(port.trim_end_matches(')').into(), full_name(maker, model));
            }
            (maker, name) = ("", "");
        } else if let Some((key, value)) = line.split_once("REG_SZ") {
            // Il testo vero segue l'ultimo punto e virgola: "@oem5.inf,%x%;wch.cn".
            let value = value.rsplit(';').next().unwrap_or_default().trim();
            match key.trim() {
                "Mfg" => maker = value,
                "FriendlyName" => name = value,
                _ => {}
            }
        }
    }
    out
}

/// Linux: marca e modello stanno nella cartella del dispositivo USB, più in alto.
fn from_sysfs(path: &str) -> Option<String> {
    let dir = std::fs::canonicalize(format!("/sys/class/tty/{}/device", path.strip_prefix("/dev/")?)).ok()?;
    let read = |d: &std::path::Path, f: &str| std::fs::read_to_string(d.join(f)).ok();
    dir.ancestors().find_map(|d| Some(full_name(&read(d, "manufacturer").unwrap_or_default(), &read(d, "product")?)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nomi_dei_dispositivi() {
        let mac = from_ioreg(
            "+-o USB Serial@14200000  <class IOUSBHostDevice, id 0x1, registered>\n  | {\n  |   \"USB Vendor Name\" = \"FTDI\"\n\
             \x20 |   \"USB Product Name\" = \"FT232R USB UART\"\n  | }\n  +-o AppleUSBFTDI\n    |     \"IOCalloutDevice\" = \"/dev/cu.usbserial-A1\"\n\
             +-o Mouse@2  <class IOUSBHostDevice, id 0x2>\n      \"USB Product Name\" = \"Mouse\"\n",
        );
        assert_eq!(mac.len(), 1);
        assert_eq!(mac["/dev/cu.usbserial-A1"], "FTDI FT232R USB UART");
        let win = from_registry(
            "HKEY_LOCAL_MACHINE\\X\\USB\\VID_1A86\\5&1\r\n    Mfg    REG_SZ    @oem5.inf,%wch%;wch.cn\r\n    FriendlyName    REG_SZ    USB-SERIAL CH340 (COM3)\r\n\r\n\
             HKEY_LOCAL_MACHINE\\X\\USB\\VID_1\\6\r\n    FriendlyName    REG_SZ    Webcam (HD)\r\n\r\nHKEY_LOCAL_MACHINE\\X\\FTDIBUS\\7\r\n    FriendlyName    REG_SZ    USB Serial Port (COM12)\r\n",
        );
        assert_eq!(win.len(), 2);
        assert_eq!((win["COM3"].as_str(), win["COM12"].as_str()), ("wch.cn USB-SERIAL CH340", "USB Serial Port"));
        assert_eq!(full_name("Arduino", "Arduino Uno"), "Arduino Uno");
    }

    #[cfg(unix)]
    mod virtuali {
        use super::*;
        use portable_pty::{native_pty_system, MasterPty, PtyPair, PtySize};
        use std::io::{Read, Write};
        use std::sync::atomic::AtomicBool;
        use tokio::sync::oneshot;

        /// Porta virtuale: chi collauda tiene il capo del "dispositivo".
        fn pair() -> (PtyPair, Session) {
            let p = native_pty_system().openpty(PtySize::default()).unwrap();
            let host = MasterPty::tty_name(&*p.master).unwrap().display().to_string();
            (p, Session { protocol: "serial".into(), host, baud: 9600, ..Default::default() })
        }

        fn line(s: &Session) -> (u32, CharSize, Parity, StopBits, FlowControl) {
            let c = SerialPort::open(&s.host, serial2::KeepSettings).unwrap().get_configuration().unwrap();
            (c.get_baud_rate().unwrap(), c.get_char_size().unwrap(), c.get_parity().unwrap(), c.get_stop_bits().unwrap(), c.get_flow_control().unwrap())
        }

        fn listen() -> (std::sync::mpsc::Receiver<String>, impl Fn(TermOut) + Send + 'static) {
            let (tx, rx) = std::sync::mpsc::channel();
            (rx, move |o| {
                let _ = tx.send(match o {
                    TermOut::Data(d) => String::from_utf8_lossy(&d).into_owned(),
                    TermOut::Note(n) => format!("[{n}]"),
                    TermOut::Exit(r) => format!("<<{r}>>"),
                });
            })
        }

        const WAIT: Duration = Duration::from_secs(5);

        #[tokio::test]
        async fn impostazioni_della_linea() {
            let (_p, mut s) = pair();
            let _t = open(&s, |_| {}).unwrap();
            assert_eq!(line(&s), (9600, CharSize::Bits8, Parity::None, StopBits::One, FlowControl::None));

            // Le porte virtuali di Linux accettano solo 8 bit senza parità.
            #[cfg(target_os = "macos")]
            for (bits, parity, size, p) in [(7, "even", CharSize::Bits7, Parity::Even), (6, "odd", CharSize::Bits6, Parity::Odd), (5, "", CharSize::Bits5, Parity::None)] {
                (s.data_bits, s.parity) = (bits, parity.into());
                let _t = open(&s, |_| {}).unwrap();
                assert_eq!(line(&s), (9600, size, p, StopBits::One, FlowControl::None));
            }
            (s.data_bits, s.parity, s.stop_bits, s.baud) = (8, "".into(), 2, 115200);
            for (flow, want) in [("xonxoff", FlowControl::XonXoff), ("rtscts", FlowControl::RtsCts)] {
                s.flow = flow.into();
                let _t = open(&s, |_| {}).unwrap();
                assert_eq!(line(&s), (115200, CharSize::Bits8, Parity::None, StopBits::Two, want));
            }
        }

        /// Senza passare da una porta: vale anche dove quelle virtuali non bastano.
        #[test]
        fn ogni_combinazione() {
            let (_p, mut s) = pair();
            let mut c = SerialPort::open(&s.host, serial2::KeepSettings).unwrap().get_configuration().unwrap();
            for (bits, size) in [(0, CharSize::Bits8), (5, CharSize::Bits5), (6, CharSize::Bits6), (7, CharSize::Bits7), (8, CharSize::Bits8)] {
                for (parity, p) in [("", Parity::None), ("even", Parity::Even), ("odd", Parity::Odd)] {
                    for (stop, n) in [(0, StopBits::One), (1, StopBits::One), (2, StopBits::Two)] {
                        (s.data_bits, s.parity, s.stop_bits) = (bits, parity.into(), stop);
                        configure(&s, &mut c).unwrap();
                        assert_eq!((c.get_char_size().unwrap(), c.get_parity().unwrap(), c.get_stop_bits().unwrap()), (size, p, n));
                    }
                }
            }
        }

        #[tokio::test]
        async fn dati_segnali_e_distacco() {
            let (p, s) = pair();
            let (rx, out) = listen();
            let t = open(&s, out).unwrap();
            let mut device = p.master.take_writer().unwrap();
            let mut from = p.master.try_clone_reader().unwrap();
            device.write_all("perché\r\n".as_bytes()).unwrap();
            assert_eq!(rx.recv_timeout(WAIT).unwrap(), "perché\r\n");
            t.tx.send(TermCmd::Data(b"show version\r".to_vec())).ok().unwrap();
            let mut buf = [0; 13];
            from.read_exact(&mut buf).unwrap();
            assert_eq!(&buf, b"show version\r");

            // Le porte virtuali non hanno i segnali: l'errore va detto, senza chiudere.
            let (tx, answer) = oneshot::channel();
            t.tx.send(TermCmd::Serial(Action::Dtr(false), tx)).ok().unwrap();
            assert!(answer.await.unwrap().unwrap_err().contains("non lo permette"));
            let (tx, answer) = oneshot::channel();
            t.tx.send(TermCmd::Serial(Action::Break, tx)).ok().unwrap();
            let _ = answer.await.unwrap();
            device.write_all(b"vivo").unwrap();
            assert_eq!(rx.recv_timeout(WAIT).unwrap(), "vivo");

            // Cavo staccato, poi lo stesso dispositivo che torna.
            drop((device, from, p));
            // portable-pty saluta con "\n" e fine file prima di chiudere.
            let last = std::iter::from_fn(|| rx.recv_timeout(WAIT).ok()).find(|m| m.starts_with("<<")).unwrap();
            assert!(last.starts_with("<<Dispositivo scollegato"), "{last}");
            t.close();
        }

        #[tokio::test]
        async fn chiusura_voluta() {
            let (_p, s) = pair();
            let (rx, out) = listen();
            open(&s, out).unwrap().close();
            assert_eq!(rx.recv_timeout(WAIT).unwrap(), "<<Porta chiusa>>");
        }

        #[tokio::test]
        async fn invio_di_un_file_e_ritorno_al_terminale() {
            let (p, mut s) = pair();
            let (rx, out) = listen();
            let t = open(&s, out).unwrap();
            let file = tempfile::NamedTempFile::new().unwrap();
            std::fs::write(file.path(), b"configurazione").unwrap();
            let mut device = p.master.take_writer().unwrap();
            let mut from = p.master.try_clone_reader().unwrap();
            let job = |kind| modem::Job { path: file.path().into(), kind, cancel: Arc::new(AtomicBool::new(false)), report: Box::new(|_, _| {}) };
            let (tx, answer) = oneshot::channel();
            t.tx.send(TermCmd::Serial(Action::Send(job(modem::Kind::Xmodem)), tx)).ok().unwrap();
            let got = std::thread::spawn(move || {
                // Come un vero ricevente ripete la richiesta finché il mittente non la sente: con il
                // computer carico la prima può arrivare quando l'invio non è ancora cominciato.
                let (heard, begun) = std::sync::mpsc::channel();
                let asking = std::thread::spawn(move || {
                    while device.write_all(b"C").is_ok() && begun.recv_timeout(Duration::from_millis(100)) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {}
                    device
                });
                let mut block = [0; 133];
                from.read_exact(&mut block).unwrap();
                heard.send(()).unwrap();
                let mut device = asking.join().unwrap();
                device.write_all(&[6]).unwrap();
                let mut eot = [0];
                from.read_exact(&mut eot).unwrap();
                device.write_all(&[6]).unwrap();
                device.write_all(b"Router>").unwrap();
                (block, eot, device, from)
            });
            answer.await.unwrap().unwrap();
            // Chiudendo il suo capo portable-pty scrive "\n" e fine file: a schermo arriverebbero dopo "Router>".
            let (block, eot, _device, _from) = got.join().unwrap();
            assert_eq!((&block[3..17], eot), (&b"configurazione"[..], [4]));
            // A schermo solo le richieste di prima dell'invio, non le risposte del protocollo.
            let mut shown = String::new();
            while !shown.ends_with('>') {
                shown += &rx.recv_timeout(WAIT).unwrap();
            }
            assert_eq!(shown.trim_start_matches('C'), "Router>");

            s.data_bits = 7;
            let flow = Flow::default();
            let port = SerialPort::open(&s.host, serial2::KeepSettings).unwrap();
            assert!(transfer(&port, &s, &Tap::default(), &flow, &job(modem::Kind::Xmodem), |_| {}).unwrap_err().contains("8 bit"));
        }
    }
}
