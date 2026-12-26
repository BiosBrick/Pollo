//! Terminali che continuano sul server quando cade la linea, dentro `tmux`.
//! Shellhen usa un tmux tutto suo (`-L shellhen`), senza leggere né toccare la
//! configurazione dell'utente, e non installa nulla.

use serde::Serialize;

use crate::server::quote;
use crate::ssh::{Conn, Res, REFUSED};
use crate::store::is_var;

/// Il codice con cui [`open`] dice che il terminale si è chiuso ma il lavoro continua.
pub const ELSEWHERE: u32 = 90;

/// Lo script lo scrive subito prima di avviare tmux; i terminali ignorano una sequenza così.
/// Ciò che arriva dopo è di tmux: fino alla 3.2 butta via quello che si è scritto prima che sia pronto.
const READY: &[u8] = b"\x1b]6973;tmux\x07";

/// Riconosce quando tmux è pronto, anche se [`READY`] arriva a pezzi.
#[derive(Default)]
pub struct Watch {
    met: usize,
}

impl Watch {
    pub fn ready(&mut self, data: &[u8]) -> bool {
        for b in data {
            if self.met == READY.len() {
                return true;
            }
            self.met = if *b == READY[self.met] { self.met + 1 } else { usize::from(*b == READY[0]) };
        }
        false
    }
}

/// `T` è il nostro tmux. Fuori da una shell di accesso può mancare dal PATH.
const TMUX: &str = r#"t=$(PATH="$PATH:/usr/local/bin:/opt/homebrew/bin:/opt/local/bin:/usr/pkg/bin"; command -v tmux) || exit 9
T() { "$t" -u -L shellhen -f /dev/null "$@"; }
"#;

/// Riapre la sessione `n` o la crea, con `c` al posto della shell predefinita.
///
/// Senza schermo alternativo (`smcup`, `rmcup`) e senza scorrimento a blocchi
/// (`indn`) le righe che escono dall'alto restano nello storico del terminale:
/// rotella, selezione e ricerca funzionano come sempre. Riaprendo, lo storico si
/// riscrive da capo, perché quello completo è sul server.
const OPEN: &str = r#"if T has-session -t "$n" 2>/dev/null; then
printf '\033[0m\033[3J\033[H\033[2J'
h=$(T display-message -p -t "$n:" '#{history_size}' 2>/dev/null)
[ "${h:-0}" -gt 0 ] 2>/dev/null && T capture-pane -p -e -J -S - -E -1 -t "$n:"
printf '\033[0m'
r=$(stty size); r=${r%% *}
while [ "${r:-1}" -gt 1 ]; do echo; r=$((r-1)); done
printf '\033]6973;tmux\007'
T attach-session -d -t "$n"
else
set -- new-session -s "$n"; [ -z "$c" ] || set -- "$@" "$c"
printf '\033]6973;tmux\007'
T start-server \; set-option -gq history-limit 20000 \; set-option -gq status off \; set-option -gq mouse off \; \
set-option -gq prefix None \; set-option -gq prefix2 None \; set-option -gq escape-time 10 \; set-option -gq focus-events on \; \
set-option -gq set-clipboard on \; set-option -gq default-terminal screen-256color \; \
set-option -gq terminal-overrides '*:Tc:smcup@:rmcup@:indn@:Ms=\E]52;%p1%s;%p2%s\007:Ss=\E[%p1%d q:Se=\E[2 q' \; "$@"
fi
e=$?
T has-session -t "$n" 2>/dev/null && exit 90
exit $e"#;

/// Il segnale che tmux c'è. La parola si compone qui: un server che ripete il comando
/// nell'errore non deve sembrare d'accordo. La riga vuota la separa da ciò che scrive la shell.
const HERE: &str = "x=t; echo; echo \"@${x}mux\"\n";

const LIST: &str = "T list-sessions -F '#{session_name} #{session_created} #{session_attached} #{pane_current_command}' 2>/dev/null; true";

/// Una sessione rimasta aperta sul server.
#[derive(Debug, PartialEq, Serialize)]
pub struct Kept {
    pub name: String,
    /// Secondi dal 1970, secondo l'orologio del server.
    pub since: u64,
    /// La sta mostrando un terminale, qui o altrove.
    pub attached: bool,
    /// Programma in esecuzione.
    pub command: String,
}

/// I nomi li sceglie l'interfaccia e finiscono in uno script.
fn valid(name: &str) -> Res<()> {
    let ok = name.starts_with('s') && name.len() < 40 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if ok { Ok(()) } else { Err("Nome non valido".into()) }
}

/// Comando da eseguire al posto della shell.
pub fn open(name: &str, vars: &[String]) -> Res<String> {
    valid(name)?;
    // Il server tmux può essere già attivo: le variabili si danno alla nuova shell.
    let vars: Vec<String> = vars.iter().filter(|v| is_var(v)).map(|v| quote(v)).collect();
    let shell = if vars.is_empty() { "''".into() } else { format!("{}\"${{SHELL:-/bin/sh}} -l\"", quote(&format!(r"exec env {} ", vars.join(" ")))) };
    Ok(format!(r"exec sh -c {}", quote(&format!("{TMUX}n={name}; c={shell}\n{OPEN}"))))
}

/// Ciò che risponde `script` dopo il segnale; `None` se manca tmux. Un server che non
/// risponde in tempo è un errore: lì il lavoro può essere ancora in corso.
async fn ask(conn: &Conn, script: &str) -> Res<Option<String>> {
    match conn.script(&format!("{TMUX}{HERE}{script}"), 20).await {
        Ok((out, _)) => Ok(answer(&out).map(String::from)),
        // Niente comandi, come su molti apparati.
        Err(e) if e == REFUSED => Ok(None),
        Err(e) => Err(e),
    }
}

/// Prima del segnale può esserci ciò che scrive la configurazione della shell.
fn answer(out: &str) -> Option<&str> {
    let mut rest = out;
    while !rest.is_empty() {
        let (line, after) = rest.split_once('\n').unwrap_or((rest, ""));
        if line.trim() == "@tmux" {
            return Some(after);
        }
        rest = after;
    }
    None
}

/// `None` se manca tmux, altrimenti se la sessione c'è già.
pub async fn there(conn: &Conn, name: &str) -> Res<Option<bool>> {
    valid(name)?;
    let out = ask(conn, &format!("T has-session -t {name} 2>/dev/null && echo \"@${{x}}here\"; true")).await?;
    Ok(out.map(|o| o.lines().any(|l| l.trim() == "@there")))
}

/// `None` se manca tmux.
pub async fn list(conn: &Conn) -> Res<Option<Vec<Kept>>> {
    Ok(ask(conn, LIST).await?.map(|o| parse(&o)))
}

fn parse(list: &str) -> Vec<Kept> {
    list.lines()
        .filter_map(|l| {
            let mut p = l.splitn(4, ' ');
            let (name, since, attached) = (p.next()?, p.next()?.parse().ok()?, p.next()? != "0");
            Some(Kept { name: name.into(), since, attached, command: p.next().unwrap_or_default().into() })
        })
        .collect()
}

/// Chiude la sessione con tutto ciò che contiene.
pub async fn end(conn: &Conn, name: &str) -> Res<()> {
    valid(name)?;
    let (out, code) = conn.script(&format!("{TMUX}T has-session -t {name} 2>/dev/null || exit 0; T kill-session -t {name}"), 20).await?;
    if code == Some(0) { Ok(()) } else { Err(format!("Non riuscito: {}", out.trim())) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn elenco() {
        let v = parse(answer("benvenuto\n@tmux\nsab-1 1760000000 0 apt-get\nsab-2 1760000001 2 nome con spazi\nrotta\n").unwrap());
        assert_eq!(v.len(), 2);
        assert_eq!((v[0].since, v[0].attached, v[0].command.as_str()), (1760000000, false, "apt-get"));
        assert!(v[1].attached && v[1].command == "nome con spazi");
        assert_eq!(answer("@tmux\n"), Some(""));
        assert_eq!(answer("sh: command not found"), None);
        assert_eq!(answer("rifiutato: echo @tmux; T list-sessions\n"), None);
    }

    #[test]
    fn quando_tmux_e_pronto() {
        let mut w = Watch::default();
        assert!(!w.ready(b"storico\x1b[0m\x1b]69") && !w.ready(b"73;tmux") && !w.ready(b"\x07"));
        assert!(!w.ready(b"") && w.ready(b"x"));
        assert!(Watch::default().ready(b"\x1b\x1b]6973;tmux\x07\x1b[?1h"));
        assert!(!Watch::default().ready(b"\x1b]6973;tmux\x07"));
        assert!(open("s1", &[]).unwrap().matches("6973;tmux").count() == 2);
    }

    #[test]
    fn solo_nomi_nostri() {
        for bad in ["", "x1", "s1; reboot", "s$(id)", "s'"] {
            assert!(open(bad, &[]).is_err(), "{bad}");
        }
        assert!(open("sab12-9f", &[]).is_ok());
    }

    #[test]
    fn solo_variabili_vere() {
        let plain = open("s1", &[]).unwrap();
        for bad in ["-Ssh -c id x=1", "-i=1", "=1", "A", "1A=1", "A B=1", "A-B=1", "è=1", "A=1\nB=2", "A=\0"] {
            assert_eq!(open("s1", &[bad.into()]).unwrap(), plain, "{bad:?}");
        }
        assert!(open("s1", &["_a1=x = y".into()]).unwrap().contains("_a1=x = y"));
    }
}
