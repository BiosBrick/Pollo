//! Log di servizi, container e file seguiti insieme. Legge soltanto: i comandi sono
//! fissi e dall'interfaccia arrivano solo nomi, sempre tra virgolette.

use std::collections::VecDeque;
use std::pin::pin;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use russh::client::Msg;
use russh::{Channel, ChannelMsg};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use crate::fleet::{LOST, STOPPED};
use crate::flow::{stopped, Lines, Pace};
use crate::server::quote;
use crate::ssh::{err, Conn, Res, REFUSED};

/// Righe in attesa della pagina: oltre si perdono le più vecchie, e si dice quante.
const WAITING: usize = 2000;
const BYTES: usize = 1 << 20;
/// Di una riga si tiene questo, in byte.
const LONG: usize = 16 << 10;

#[derive(Deserialize, Clone, Copy, PartialEq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Service,
    Docker,
    Podman,
    File,
}

#[derive(Serialize, Debug, Clone, PartialEq)]
pub struct Line {
    /// Millisecondi dal 1970 secondo il server, se la riga lo dice.
    pub at: Option<f64>,
    /// Gravità da 0 a 7 come in syslog, se la dice il registro di sistema.
    pub level: Option<u8>,
    pub text: String,
    /// Un messaggio del programma che legge, non del log.
    pub aside: bool,
}

#[derive(Serialize, Debug, Default)]
pub struct Batch {
    pub lines: Vec<Line>,
    /// Righe perse perché arrivavano più in fretta di quanto si riesca a mostrarle.
    pub lost: u64,
}

const NO_JOURNAL: u32 = 96;
const NO_FILE: u32 = 97;
const NO_READ: u32 = 98;
const NO_ENGINE: u32 = 99;

/// `lines`: quante di quelle già scritte. `since`: riprende da quel momento (secondi).
fn script(kind: Kind, name: &str, lines: u32, since: Option<f64>) -> Res<String> {
    if name.is_empty() || name.starts_with('-') || name.chars().any(char::is_control) {
        return Err(format!("Nome non valido: {name}"));
    }
    let n = quote(name);
    let read = match kind {
        Kind::Service => {
            let since = since.map_or(String::new(), |s| format!(" --since=@{s:.6}"));
            format!(
                "command -v journalctl >/dev/null || exit {NO_JOURNAL}\nset -- --no-pager -o json -f -n {lines}{since}\n\
                 ! journalctl --help 2>/dev/null | grep -q -e --output-fields || set -- \"$@\" --output-fields=MESSAGE,PRIORITY\n\
                 journalctl \"$@\" -u {n}"
            )
        }
        Kind::Docker | Kind::Podman => {
            let e = if kind == Kind::Docker { "docker" } else { "podman" };
            let since = since.map_or(String::new(), |s| format!(" --since {s:.6}"));
            format!("{}command -v {e} >/dev/null || exit {NO_ENGINE}\n{e} logs -f --timestamps --tail {lines}{since} {n}", crate::server::RUNTIME)
        }
        Kind::File => {
            if !name.starts_with('/') {
                return Err("Serve un percorso completo".into());
            }
            format!("[ -f {n} ] || exit {NO_FILE}\n[ -r {n} ] || exit {NO_READ}\ntail -n {lines} -F -- {n}")
        }
    };
    // Quando si chiude l'input si ferma anche il programma: da solo resterebbe sul server.
    Ok(format!(
        "{}exec 3<&0\n{read} 3<&- &\np=$!\n{{ read -r _; kill $p; }} <&3 >/dev/null 2>&1 &\nc=$!\nwait $p; r=$?\nkill $c 2>/dev/null\nexit $r",
        crate::server::PATH
    ))
}

/// Toglie colori e caratteri che non si vedono; la riga resta una riga.
fn clean(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.next() {
                Some('[') => while chars.next().is_some_and(|c| !('\x40'..='\x7e').contains(&c)) {},
                Some(']') => while chars.next().is_some_and(|c| c != '\x07' && c != '\x1b') {},
                _ => {}
            },
            '\n' | '\t' => out.push(' '),
            // Anche quelli che scambiano destra e sinistra, e potrebbero far leggere altro.
            c if c.is_control() || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}') => {}
            c => out.push(c),
        }
    }
    out
}

fn short(text: &str, cut: bool) -> String {
    let end = text.floor_char_boundary(LONG);
    clean(&text[..end]) + if cut || end < text.len() { "…" } else { "" }
}

/// Giorni dal 1970 di una data del calendario.
fn days(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    era * 146097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719468
}

/// "2026-12-25T10:00:00.123456789Z", anche con "+01:00".
fn rfc3339(t: &str) -> Option<f64> {
    let n = |a: usize, b: usize| t.get(a..b).filter(|s| s.bytes().all(|c| c.is_ascii_digit()))?.parse::<i64>().ok();
    if t.as_bytes().get(10) != Some(&b'T') {
        return None;
    }
    let secs = days(n(0, 4)?, n(5, 7)?, n(8, 10)?) * 86400 + n(11, 13)? * 3600 + n(14, 16)? * 60 + n(17, 19)?;
    let rest = t.get(19..)?;
    let at = rest.find(['Z', '+', '-'])?;
    let part: f64 = if at > 1 { format!("0{}", &rest[..at]).parse().ok()? } else { 0.0 };
    let zone = match &rest[at..] {
        "Z" => 0,
        z => {
            let (h, m) = (z.get(1..3)?.parse::<i64>().ok()?, z.get(4..6)?.parse::<i64>().ok()?);
            (h * 60 + m) * if z.starts_with('-') { -60 } else { 60 }
        }
    };
    Some((secs - zone) as f64 * 1000.0 + (part * 1e6).round() / 1000.0)
}

fn parse(kind: Kind, raw: &[u8], cut: bool, aside: bool) -> Line {
    let text = String::from_utf8_lossy(raw);
    let plain = |aside| Line { at: None, level: None, text: short(&text, cut), aside };
    match kind {
        Kind::Service if !aside => {
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(raw) else { return plain(false) };
            let field = |k: &str| v[k].as_str().and_then(|s| s.parse::<f64>().ok());
            let message = match &v["MESSAGE"] {
                serde_json::Value::String(s) => s.clone(),
                // Così arrivano i messaggi con byte che non sono testo.
                serde_json::Value::Array(a) => String::from_utf8_lossy(&a.iter().filter_map(|b| b.as_u64().map(|b| b as u8)).collect::<Vec<_>>()).into_owned(),
                _ => "…".into(),
            };
            Line { at: field("__REALTIME_TIMESTAMP").map(|us| us / 1000.0), level: field("PRIORITY").map(|p| p as u8), text: short(&message, false), aside: false }
        }
        Kind::Docker | Kind::Podman => match text.split_once(' ').and_then(|(t, rest)| Some((rfc3339(t)?, rest))) {
            Some((at, rest)) => Line { at: Some(at), level: None, text: short(rest, cut), aside: false },
            // Senza l'ora davanti non viene dal container, ma dal programma che lo legge.
            None => match rfc3339(&text) {
                Some(at) => Line { at: Some(at), level: None, text: String::new(), aside: false },
                None => plain(aside),
            },
        },
        _ => plain(aside),
    }
}

#[derive(Default)]
struct Pending {
    lines: VecDeque<Line>,
    bytes: usize,
    lost: u64,
}

impl Pending {
    fn push(&mut self, l: Line) {
        self.bytes += l.text.len();
        self.lines.push_back(l);
        while self.lines.len() > WAITING || self.bytes > BYTES {
            let Some(old) = self.lines.pop_front() else { break };
            self.bytes -= old.text.len();
            self.lost += 1;
        }
    }

    fn take(&mut self) -> Option<Batch> {
        self.bytes = 0;
        let b = Batch { lines: std::mem::take(&mut self.lines).into(), lost: std::mem::take(&mut self.lost) };
        (!b.lines.is_empty()).then_some(b)
    }
}

/// Come è finita la lettura.
#[derive(Serialize, Debug, PartialEq)]
pub struct End {
    /// "ended", "stopped", "lost" oppure "failed"
    pub why: &'static str,
    pub text: String,
}

fn end(why: &'static str, text: impl Into<String>) -> End {
    End { why, text: text.into() }
}

/// Segue un log finché non finisce, cade la linea o la persona lo ferma.
#[allow(clippy::too_many_arguments)]
pub async fn follow(mut ch: Channel<Msg>, kind: Kind, name: &str, lines: u32, since: Option<f64>, pace: &Pace, mut stop: watch::Receiver<bool>, send: impl Fn(Batch)) -> Res<End> {
    ch.exec(true, format!("exec sh -c {}", quote(&script(kind, name, lines.min(1000), since)?))).await.map_err(err)?;
    let max = if kind == Kind::Service { 256 << 10 } else { LONG };
    let (mut out, mut errors, mut pending) = (Lines::new(max), Lines::new(LONG), Pending::default());
    let mut said = String::new();
    let mut code = None;
    let mut beat = tokio::time::interval(Duration::from_millis(120));
    beat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut halt = pin!(stopped(&mut stop));
    let done = loop {
        let msg = tokio::select! {
            m = ch.wait() => m,
            _ = &mut halt => break end("stopped", STOPPED),
            _ = beat.tick() => {
                if pace.ready() {
                    if let Some(b) = pending.take() {
                        pace.sent();
                        send(b);
                    }
                }
                continue;
            }
        };
        match msg {
            Some(ChannelMsg::Data { data }) => out.feed(&data, |l, cut| pending.push(parse(kind, l, cut, false))),
            Some(ChannelMsg::ExtendedData { data, .. }) => errors.feed(&data, |l, cut| {
                let l = parse(kind, l, cut, true);
                if l.aside {
                    said = l.text.clone();
                }
                pending.push(l);
            }),
            Some(ChannelMsg::ExitStatus { exit_status }) => code = Some(exit_status),
            Some(ChannelMsg::Failure) => break end("failed", REFUSED),
            Some(_) => {}
            None => break match code {
                None => end("lost", LOST),
                Some(0) => end("ended", ""),
                Some(NO_JOURNAL) => end("failed", "Questo server non ha journalctl: i log dei servizi sono di solito nei file dentro /var/log"),
                Some(NO_FILE) => end("failed", "Il file non c'è, o non è un file normale"),
                Some(NO_READ) => end("failed", "Il tuo utente non può leggere questo file"),
                Some(NO_ENGINE) => end("failed", "Docker e Podman non sono installati, o il tuo utente non li trova"),
                Some(c) => end("failed", if said.is_empty() { format!("Il comando è finito con il codice {c}") } else { said }),
            },
        }
    };
    out.end(|l, cut| pending.push(parse(kind, l, cut, false)));
    errors.end(|l, cut| pending.push(parse(kind, l, cut, true)));
    if let Some(b) = pending.take() {
        send(b);
    }
    // La chiusura dell'input ferma la lettura anche sul server.
    let _ = ch.eof().await;
    let _ = ch.close().await;
    Ok(done)
}

/// L'orologio di un server rispetto a quello di questo computer.
#[derive(Serialize, Debug, PartialEq)]
pub struct Clock {
    /// Millisecondi: positivo se il server è avanti.
    pub offset: f64,
    /// Di quanto la misura può sbagliare.
    pub slack: f64,
    /// Fuso del server, in minuti.
    pub zone: i32,
}

fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64() * 1000.0)
}

/// `out` è "secondi.frazione" e fuso su due righe; dove `date` non sa le frazioni resta "%N" o "N".
fn read_clock(out: &str, before: f64, after: f64) -> Option<Clock> {
    let mut l = out.lines();
    let (secs, part) = l.next()?.split_once('.')?;
    let exact = !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let at = secs.parse::<f64>().ok()? * 1000.0 + if exact { format!("0.{part}").parse::<f64>().ok()? * 1000.0 } else { 500.0 };
    let zone = l.next().and_then(|z| {
        let n: i32 = z.trim().parse().ok()?;
        Some(n / 100 * 60 + n % 100)
    });
    Some(Clock { offset: at - (before + after) / 2.0, slack: (after - before) / 2.0 + if exact { 0.0 } else { 500.0 }, zone: zone.unwrap_or(0) })
}

pub async fn clock(conn: &Conn) -> Res<Clock> {
    let before = now();
    let (out, _) = conn.script(r"export LC_ALL=C; date +%s.%N; date +%z", 15).await?;
    read_clock(&out, before, now()).ok_or("Il server non dice che ora è".into())
}

/// File di log che il tuo utente può leggere, dai posti soliti.
pub async fn files(conn: &Conn) -> Res<Vec<String>> {
    const FIND: &str = r#"for f in /var/log/syslog /var/log/messages /var/log/*.log /var/log/*/*.log /var/log/*/*_log; do [ -f "$f" ] && [ -r "$f" ] && printf '%s\n' "$f"; done | head -n 300"#;
    let (out, _) = conn.script(FIND, 20).await?;
    Ok(out.lines().filter(|l| l.starts_with('/')).map(String::from).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_dei_container() {
        assert_eq!(rfc3339("1970-01-01T00:00:00Z"), Some(0.0));
        assert_eq!(rfc3339("2024-02-29T12:00:00.250000000Z"), Some(1_709_208_000_250.0));
        assert_eq!(rfc3339("2024-02-29T13:00:00.25+01:00"), Some(1_709_208_000_250.0));
        assert_eq!(rfc3339("2024-02-29T06:30:00-05:30"), Some(1_709_208_000_000.0));
        for bad in ["", "ciao", "2024-02-29", "2024-02-29T", "2024-02-29T13:00:00", "2024-02-29T13:00:00+", "20è4-02-29T13:00:00Z"] {
            assert_eq!(rfc3339(bad), None, "{bad}");
        }
    }

    #[test]
    fn righe_dei_registri() {
        let l = parse(Kind::Service, br#"{"__REALTIME_TIMESTAMP":"1709208000250000","PRIORITY":"3","MESSAGE":"rosso \u001b[31mqui\u001b[0m\ndue"}"#, false, false);
        assert_eq!(l, Line { at: Some(1_709_208_000_250.0), level: Some(3), text: "rosso qui due".into(), aside: false });
        assert_eq!(parse(Kind::Service, br#"{"MESSAGE":[99,105,255]}"#, false, false).text, "ci\u{fffd}");
        let l = parse(Kind::Docker, b"2024-02-29T12:00:00.25Z ciao mondo", false, true);
        assert_eq!((l.at, l.text.as_str(), l.aside), (Some(1_709_208_000_250.0), "ciao mondo", false));
        assert!(parse(Kind::Docker, b"Error: No such container: x", false, true).aside);
        assert!(parse(Kind::File, &vec![b'a'; LONG], true, false).text.ends_with("a…"));
        assert_eq!(clean("a\u{202e}b\x1b]0;titolo\x07c\x1b"), "abc");
    }

    #[test]
    fn un_log_velocissimo_non_riempie_la_memoria() {
        let mut p = Pending::default();
        for i in 0..100_000 {
            p.push(Line { at: None, level: None, text: format!("{i} {}", "x".repeat(i % 3000)), aside: false });
            assert!(p.lines.len() <= WAITING && p.bytes <= BYTES);
        }
        let b = p.take().unwrap();
        assert!(b.lines.last().unwrap().text.starts_with("99999 "));
        assert_eq!(b.lost + b.lines.len() as u64, 100_000);
        assert!(p.take().is_none());
    }

    #[test]
    fn nomi_sempre_tra_virgolette() {
        for k in [Kind::Service, Kind::Docker, Kind::Podman] {
            assert!(script(k, "a'; reboot; '", 5, None).unwrap().contains(r"'a'\''; reboot; '\'"));
            assert!(script(k, "--follow", 5, None).is_err());
        }
        assert!(script(Kind::File, "/a b/$(id)", 5, None).unwrap().contains("tail -n 5 -F -- '/a b/$(id)'"));
        for bad in ["", "a\nb", "relativo", "-n"] {
            assert!(script(Kind::File, bad, 5, None).is_err(), "{bad:?}");
        }
        assert!(script(Kind::Service, "web", 9, Some(1.5)).unwrap().contains("--since=@1.500000"));
    }

    #[test]
    fn orologi() {
        let c = read_clock("1000.250000000\n+0130\n", 940_000.0, 940_100.0).unwrap();
        assert_eq!((c.offset, c.slack, c.zone), (60_200.0, 50.0, 90));
        // macOS e BusyBox non sanno le frazioni.
        for t in ["1000.N\n-0330\n", "1000.%N\n-0330\n", "1000.\n-0330\n"] {
            let c = read_clock(t, 1_000_500.0, 1_000_500.0).unwrap();
            assert_eq!((c.offset, c.slack, c.zone), (0.0, 500.0, -210));
        }
        assert!(read_clock("date: errore", 0.0, 0.0).is_none());
    }
}
