//! Lavorare come amministratore con `sudo` o `doas`, senza entrare come root.
//!
//! La password si chiede solo quando serve e viaggia sullo standard input, dopo che il
//! programma l'ha domandata: mai in un comando, che sul server vedrebbero tutti, e mai prima,
//! perché la leggerebbe chi sta dopo. `doas` la vuole da un terminale: se ne apre uno muto,
//! che nessuna scheda mostra e nessuna registrazione vede.

use std::sync::Mutex;
use std::time::Duration;

use russh::client::Msg;
use russh::{Channel, ChannelMsg, Pty};
use russh_sftp::protocol::FileAttributes;
use tauri::State;
use tokio::time::Instant;

use crate::files::{decode, join, saved, Entry, Listing, Saved, Text, MAX_EDIT};
use crate::put::{mark, Done, BROKEN, DRAFT, LOST, ROOM, SAME, SPILL, UNKEPT};
use crate::server::{quote, PATH};
use crate::ssh::{err, Answer, Ask, AskFn, Conn, Field, Res};
use crate::{past, App};

/// Oltre questa misura l'uscita di un comando non è quella che ci si aspetta.
const MAX_OUT: usize = 64 << 20;

/// Come far arrivare la password.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    /// Senza: se serve, il programma fallisce subito.
    Quiet,
    Input,
    Tty,
}

#[derive(Default)]
struct Known {
    /// Solo in memoria, e solo se la persona è d'accordo.
    secret: Option<String>,
    /// La password serve: inutile riprovare senza.
    locked: Option<(String, Way)>,
    /// Quante volte si è chiesto di dimenticare: chi era già al lavoro non la rimette.
    left: u32,
}

/// Ciò che una connessione ricorda dell'amministratore. Finisce con lei.
pub struct Admin {
    ask: AskFn,
    known: Mutex<Known>,
    /// Una domanda alla volta: chi aspetta usa la stessa risposta.
    turn: tokio::sync::Mutex<()>,
}

impl Admin {
    pub(crate) fn new(ask: AskFn) -> Self {
        Admin { ask, known: Default::default(), turn: Default::default() }
    }

    pub fn forget(&self) {
        let mut k = self.known.lock().unwrap();
        (k.secret, k.left) = (None, k.left + 1);
    }

    pub(crate) fn kept(&self) -> Option<String> {
        self.known.lock().unwrap().secret.clone()
    }

    /// Chiede la password a chi sta usando l'app, e se va ricordata. `None`: risposta vuota.
    pub(crate) async fn question(&self, conn: &Conn, tool: &str, again: bool) -> Res<(Option<String>, bool)> {
        let host = conn.info().last().map(|i| i.host.clone()).unwrap_or_default();
        let message = if again { format!("Password non accettata: riprova. {tool} chiede la password su {host}") } else { format!("{tool} chiede la password su {host}") };
        let field = Field { label: "Password".into(), echo: false };
        let ask = Ask { kind: "admin", title: "Password di amministratore".into(), message, fields: vec![field], can_remember: true, change: None };
        let Answer { values, remember } = (self.ask)(ask).await.ok_or("Annullato: serve la password di amministratore")?;
        // Un a capo dentro la password ne farebbe due risposte.
        Ok((values.into_iter().next().filter(|v| !v.is_empty() && !v.contains(['\n', '\r', '\0'])), remember))
    }

    /// Quante volte si è usciti: chi tiene una password la butta se il numero è cambiato.
    pub(crate) fn left(&self) -> u32 {
        self.known.lock().unwrap().left
    }

    /// Ricorda una password accettata, se da `left` in poi non si è usciti.
    pub(crate) fn learn(&self, secret: &str, left: u32) {
        let mut known = self.known.lock().unwrap();
        if known.left == left {
            known.secret = Some(secret.into());
        }
    }

    /// Dimentica una password rifiutata.
    pub(crate) fn refuse(&self, secret: &str) {
        self.known.lock().unwrap().secret.take_if(|s| s == secret);
    }
}

struct Out {
    data: Vec<u8>,
    /// `None`: il comando era partito, ma non si sa com'è finito.
    code: Option<u32>,
}

enum End {
    Ran(Out),
    Locked(String, Way),
    Wrong,
}

/// Un'operazione, anche in più comandi: la password si chiede una volta sola.
pub(crate) struct Op<'a> {
    conn: &'a Conn,
    secret: Option<String>,
}

/// Il canale di un'operazione. Chi smette di aspettarla lo chiude: uno script che guarda soltanto
/// si ferma appena scrive, quelli che cambiano qualcosa finiscono comunque.
struct Shut(Option<Channel<Msg>>);

impl std::ops::Deref for Shut {
    type Target = Channel<Msg>;
    fn deref(&self) -> &Channel<Msg> {
        self.0.as_ref().unwrap()
    }
}

impl std::ops::DerefMut for Shut {
    fn deref_mut(&mut self) -> &mut Channel<Msg> {
        self.0.as_mut().unwrap()
    }
}

impl Drop for Shut {
    fn drop(&mut self) {
        if let (Some(ch), Ok(rt)) = (self.0.take(), tokio::runtime::Handle::try_current()) {
            rt.spawn(async move { ch.close().await });
        }
    }
}

/// Chiama il programma che c'è. `$1`… sono il comando da eseguire.
const RAISE: &str = r#"[ "$(id -u)" != 0 ] || exec "$@"
if command -v sudo >/dev/null 2>&1; then e=sudo; elif command -v doas >/dev/null 2>&1; then e=doas; else NONE; fi
echo "@pronto-$m $e" >&2
exec $e FLAG "$@""#;

/// L'ultima riga, se non è finita: è una domanda che aspetta risposta.
fn pending(text: &str) -> &str {
    text.rsplit(['\n', '\r']).next().unwrap_or("").trim()
}

impl<'a> Op<'a> {
    pub(crate) fn new(conn: &'a Conn) -> Self {
        Op { conn, secret: None }
    }

    /// La stessa operazione su un'altra connessione allo stesso server.
    pub(crate) fn elsewhere<'b>(&self, conn: &'b Conn) -> Op<'b> {
        Op { conn, secret: self.secret.clone().or_else(|| self.conn.admin.kept()) }
    }

    /// Come [`script`](Self::script), ma solo l'uscita come testo.
    pub(crate) async fn text(&mut self, script: &str, input: &[u8], seconds: u64) -> Res<String> {
        Ok(String::from_utf8_lossy(&self.script(script, input, seconds).await?.data).into_owned())
    }

    /// Esegue uno script fisso; `input` gli arriva sullo standard input.
    async fn script(&mut self, script: &str, input: &[u8], seconds: u64) -> Res<Out> {
        let m = uuid::Uuid::new_v4().simple().to_string();
        let script = format!("{PATH}[ ! -t 1 ] || stty -echo -opost <&1 2>/dev/null\nprintf '\\n@via-%s\\n' {m}\n{script}");
        self.run(&format!("set -- sh -c {}", quote(&script)), Some(&m), input, seconds).await
    }

    /// `prelude` mette il comando in `$@`. `mark`: segno che stampa appena parte, se può.
    async fn run(&mut self, prelude: &str, mark: Option<&str>, input: &[u8], seconds: u64) -> Res<Out> {
        let admin = &self.conn.admin;
        let left = admin.left();
        let locked = admin.known.lock().unwrap().locked.clone().filter(|_| mark.is_some());
        let (tool, mut way) = match locked {
            Some(l) => l,
            None => match self.attempt(prelude, mark, Way::Quiet, "", input, seconds).await? {
                End::Ran(out) => return Ok(out),
                End::Wrong => return Err(DENIED.into()),
                End::Locked(tool, way) => {
                    if mark.is_some() {
                        admin.known.lock().unwrap().locked = Some((tool.clone(), way));
                    }
                    (tool, way)
                }
            },
        };
        let (mut turn, mut asked, mut keep_later) = (None, 0, false);
        loop {
            let mut keep = std::mem::take(&mut keep_later);
            let secret = match self.secret.clone().or_else(|| admin.kept()) {
                Some(s) => s,
                None if turn.is_none() => {
                    turn = Some(admin.turn.lock().await);
                    continue;
                }
                None if asked == 3 => return Err("Password di amministratore non accettata".into()),
                None => {
                    let (value, remember) = admin.question(self.conn, &tool, asked > 0).await?;
                    asked += 1;
                    keep = remember;
                    match value {
                        Some(s) => s,
                        None => continue,
                    }
                }
            };
            match self.attempt(prelude, mark, way, &secret, input, seconds).await? {
                End::Ran(out) => {
                    if keep {
                        admin.learn(&secret, left);
                    }
                    self.secret = Some(secret);
                    return Ok(out);
                }
                End::Wrong => {
                    self.secret = None;
                    admin.refuse(&secret);
                }
                // Solo ora ha detto che la vuole da un terminale.
                End::Locked(_, Way::Tty) if way != Way::Tty => {
                    way = Way::Tty;
                    if let Some(l) = admin.known.lock().unwrap().locked.as_mut() {
                        l.1 = way;
                    }
                    self.secret = Some(secret.clone());
                    keep_later = keep;
                }
                End::Locked(..) => return Err(DENIED.into()),
            }
        }
    }

    async fn attempt(&self, prelude: &str, mark: Option<&str>, way: Way, secret: &str, input: &[u8], seconds: u64) -> Res<End> {
        let id = mark.map_or_else(|| uuid::Uuid::new_v4().simple().to_string(), Into::into);
        let raise = RAISE
            .replace("NONE", if mark.is_some() { "echo \"@niente-$m\" >&2; exit 1" } else { "exec \"$@\"" })
            .replace("FLAG", match way { Way::Quiet => "-n", Way::Input => "-S", Way::Tty => "" });
        let command = format!("exec sh -c {}", quote(&format!("{PATH}m={id}\n{prelude}\n{raise}")));
        let mut ch = Shut(Some(self.conn.channel().await?));
        if way == Way::Tty {
            let modes = [(Pty::ECHO, 0), (Pty::ECHONL, 0), (Pty::OPOST, 0), (Pty::ONLCR, 0)];
            ch.request_pty(false, "dumb", 200, 50, 0, 0, &modes).await.map_err(err)?;
        }
        ch.exec(true, command).await.map_err(err)?;
        if way == Way::Quiet && input.is_empty() {
            let _ = ch.eof().await;
        }
        let (ready, via) = (format!("@pronto-{id} "), format!("\n@via-{id}"));
        let (mut out, mut said, mut code) = (vec![], vec![], None);
        // Dove comincia ciò che stampa lo script, e la domanda a cui si è già risposto.
        let (mut start, mut asked, mut from) = (None, None::<String>, 0);
        let end = tokio::time::sleep_until(Instant::now() + Duration::from_secs(seconds));
        tokio::pin!(end);
        loop {
            let talk = if way == Way::Tty { &out } else { &said };
            let text = if start.is_none() { String::from_utf8_lossy(&talk[from..]).into_owned() } else { String::new() };
            let text = if asked.is_some() { &text[..] } else { text.split_once(&ready).and_then(|t| t.1.split_once('\n')).map_or("", |t| t.1) };
            let question = Some(pending(text)).filter(|q| !q.is_empty() && !q.starts_with("@via") && way != Way::Quiet && !(mark.is_none() && asked.is_some() && asked.as_deref() != Some(*q)));
            // Di solito finisce con i due punti; altrimenti si aspetta di vedere che non continua.
            let sure = question.is_some_and(|q| q.ends_with(':'));
            let msg = if sure { None } else {
                tokio::select! {
                    m = ch.wait() => Some(m),
                    _ = tokio::time::sleep(Duration::from_secs(1)), if question.is_some() => None,
                    _ = &mut end => {
                        let _ = ch.close().await;
                        // Partito e senza risposta: chi chiama deve sapere che forse ha finito.
                        if start.is_some() { break }
                        return Err(format!("Nessuna risposta dal server entro {seconds} secondi"));
                    }
                }
            };
            let Some(msg) = msg else {
                let q = question.unwrap_or_default().to_string();
                if let Some(first) = &asked {
                    let _ = ch.close().await;
                    return if *first == q { Ok(End::Wrong) } else { Err("Il server non chiede solo la password: qui non si può rispondere".into()) };
                }
                from = talk.len();
                ch.data_bytes(format!("{secret}\n").into_bytes()).await.map_err(err)?;
                if mark.is_none() && way == Way::Input {
                    let _ = ch.eof().await;
                }
                asked = Some(q);
                continue;
            };
            match msg {
                Some(ChannelMsg::Data { data }) => out.extend_from_slice(&data),
                Some(ChannelMsg::ExtendedData { data, .. }) => said.extend_from_slice(&data),
                Some(ChannelMsg::ExitStatus { exit_status }) => code = Some(exit_status),
                Some(ChannelMsg::Failure) => return Err(crate::ssh::REFUSED.into()),
                Some(_) => {}
                None => break,
            }
            if out.len() + said.len() > MAX_OUT {
                let _ = ch.close().await;
                return Err("Il server ha risposto con troppi dati".into());
            }
            if mark.is_some() && start.is_none() {
                start = find(&out, via.as_bytes()).and_then(|at| Some(at + out[at + 1..].iter().position(|b| *b == b'\n')? + 2));
                if start.is_some() {
                    if !input.is_empty() {
                        ch.data(input).await.map_err(err)?;
                    }
                    if way != Way::Tty {
                        let _ = ch.eof().await;
                    }
                }
            }
        }
        if let Some(at) = start {
            return Ok(End::Ran(Out { data: out.split_off(at), code }));
        }
        let all = [out, said].concat();
        let text = String::from_utf8_lossy(&all);
        if text.contains(&format!("@niente-{id}")) {
            return Err("Su questo server non ci sono né sudo né doas".into());
        }
        let Some((_, rest)) = text.split_once(&ready) else {
            return if mark.is_none() && code.is_some() { Ok(End::Ran(Out { data: all, code })) } else { Err("Connessione chiusa".into()) };
        };
        let (tool, rest) = rest.split_once('\n').unwrap_or((rest, ""));
        let has = |words: &[&str]| rest.lines().any(|l| words.iter().any(|w| l.contains(w)));
        let own = rest.lines().filter(|l| l.starts_with("sudo") || l.starts_with("doas")).any(|l| l.contains("required") || l.contains("tty"));
        if code == Some(0) {
            // Solo un comando senza segno: con il segno sarebbe partito.
            return if mark.is_none() { Ok(End::Ran(Out { data: clean(&all, &ready), code })) } else { Err(DENIED.into()) };
        }
        if own && way != Way::Tty {
            let way = if tool.trim() == "doas" || way == Way::Input || has(&[r"must have a tty"]) { Way::Tty } else { Way::Input };
            return Ok(End::Locked(tool.trim().into(), way));
        }
        if asked.is_some() && has(&[r"incorrect password", r"incorrect authentication", r"uthentication fail", r"uthentication error"]) {
            return Ok(End::Wrong);
        }
        if has(&[r"not in the sudoers", r"not allowed to", r"may not run", r"I'm sorry", r"doas: Operation not permitted"]) {
            return Err(DENIED.into());
        }
        if mark.is_none() && code.is_some() {
            return Ok(End::Ran(Out { data: clean(&all, &ready), code }));
        }
        let last = rest.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or_default();
        // Un server che ripete ciò che riceve non deve far comparire la password.
        Err(format!("Non riuscito: {}", if secret.is_empty() { last.into() } else { last.replace(secret, "•••") }))
    }
}

const NOT_HERE: &str = "Questo percorso non si può usare come amministratore";

const DENIED: &str = "Il tuo utente non può lavorare come amministratore su questo server";

fn find(data: &[u8], what: &[u8]) -> Option<usize> {
    data.windows(what.len()).position(|w| w == what)
}

/// Senza la riga del segno, che serve solo a noi.
fn clean(data: &[u8], ready: &str) -> Vec<u8> {
    let text = String::from_utf8_lossy(data);
    text.split_inclusive('\n').filter(|l| !l.contains(ready)).collect::<String>().into_bytes()
}

/// Uscita ed errori di uno script, come `Conn::script`.
pub(crate) async fn script(conn: &Conn, script: &str, seconds: u64) -> Res<(String, Option<u32>)> {
    let out = Op::new(conn).script(&format!("exec 2>&1 </dev/null\n{script}"), b"", seconds).await?;
    Ok((String::from_utf8_lossy(&out.data).into_owned(), out.code))
}

/// Un comando solo, senza passare da una shell: `sudo` può permettere quello e non altri.
pub(crate) async fn direct(conn: &Conn, prelude: &str, seconds: u64) -> Res<(String, Option<u32>)> {
    let out = Op::new(conn).run(prelude, None, b"", seconds).await?;
    Ok((String::from_utf8_lossy(&out.data).into_owned(), out.code))
}

// ---- file ----

/// Permessi, proprietario e gruppo, come li danno i due `stat` che esistono.
const STAT: &str = "st() { stat -c '%a %u %g' \"$1\" 2>/dev/null || stat -f '%Mp%Lp %u %g' \"$1\" 2>/dev/null; }\n";

const LOOK: &str = r#"exec 2>/dev/null </dev/null
nl='
'
if r=$(readlink -f "$f" && echo .) && r=${r%"$nl".} && [ -n "$r" ]; then f=$r
elif r=$(cd -P "${f%/*}/" && pwd -P && echo .); then r=${r%"$nl".}; f=${r%/}/${f##*/}; fi
case $f in *"$nl"*) echo @strano; exit;; esac
if [ -f "$f" ]; then s=$(($(wc -c <"$f"))); printf '@file %s %s\n%s\n' "$s" "$(st "$f")" "$f"
[ "$s" -gt "$max" ] || cat <"$f"
elif [ -e "$f" ] || [ -L "$f" ]; then echo @strano
else printf '@manca\n%s\n' "$f"; fi"#;

/// Il contenuto arriva a righe di soli caratteri stampabili, fino a un punto: passa intatto anche
/// da un terminale, e se la linea cade manca il punto e il file non è stato toccato. Da lì in poi
/// è lo stesso travaso di `put.rs`, che va avanti da solo. Si lavora in una cartella chiusa, perché
/// quella del file può essere di un altro utente: vedi `ROOM`.
const WRITE: &str = r#"trap '' HUP INT TERM PIPE; umask 077; exec 2>/dev/null
no() { cd /; rmdir "${f%/*}/$d" "/var/tmp/$d"; echo @no; exit; }
if room "${f%/*}" "$d"; then [ "${q%/}/${f##*/}" = "$f" ] || no; t=../${f##*/}
else cd /; rmdir "${f%/*}/$d"; t=$f; room /var/tmp "$d" || no; fi
end() { rm -f l part part.old; cd ..; rmdir "$d"; echo "$1"; exit; }
l=
while IFS= read -r l; do [ "$l" != . ] || break; printf %b "$l"; done >part
[ "$l" = . ] || end @interrotto
[ "$(($(wc -c <part)))" = "$b" ] || end @spazio
there() { [ -e "$t" ] || [ -L "$t" ]; }
if [ -z "$h" ]; then
! there || end @esiste
chmod "$p" part; [ -z "$o" ] || chown "$o" part
! ln -n part "$t" || end @fatto
! there || end @esiste
mine "${t%/*}/." || end @no
(set -C; : >"$t") || { there && end @esiste; end @no; }
cat part >"$t" || { rm -f "$t"; end @spazio; }
chmod "$p" "$t"; [ -z "$o" ] || chown "$o" "$t"
end @fatto
fi
hold "$t" || { [ -f "$t" ] && [ ! -L "$t" ] || end @cambiato; end @no; }
x=$(sha256sum <"$f" || shasum -a 256 <"$f" || sha256 -q <"$f"); x=${x%% *}
[ ${#x} != 64 ] || [ "$x" = "$h" ] || end @cambiato
a=$(st "$f")
# Scrivere può togliere setuid e setgid.
after() { [ "$(st "$f")" = "$a" ] || chmod "${a%% *}" "$f"; }
"#;

/// Un dispositivo piccolo può non avere `stat`: senza, la cartella sembrerebbe vuota.
const LIST: &str = r#"command -v stat >/dev/null && command -v find >/dev/null || exit 4
cd -P "$f" 2>/dev/null || exit 3
exec 2>/dev/null </dev/null
nl='
'; p=$(pwd -P && echo .); p=${p%"$nl".}; printf '%s/\n' "$p"
if stat -c %f / >/dev/null; then find . ! -name . -prune -exec stat -c '%f %s %Y %n/' {} +
else find . ! -name . -prune -exec stat -f '%Xp %z %m %N/' {} +; fi
printf '@link/\n'
find . ! -name . -prune -type l -exec sh -c 'for x do [ ! -d "$x" ] || printf "%s/\n" "$x"; done' sh {} +
exit 0"#;

/// Il percorso finisce in un comando con tutti i permessi: niente giri e niente nomi letti male.
fn check(path: &str) -> Res<&str> {
    let bad = !path.starts_with('/') || path.contains(['\n', '\r', '\0', '\u{fffd}']) || path.split('/').any(|p| p == "." || p == "..");
    if bad { Err(NOT_HERE.into()) } else { Ok(path) }
}

struct Seen {
    /// Senza link: è qui che si scrive.
    real: String,
    /// Contenuto, permessi e proprietario; `None` se il file non c'è.
    file: Option<(Vec<u8>, Option<u32>, Option<(u32, u32)>)>,
}

async fn look(op: &mut Op<'_>, path: &str, max: u64) -> Res<Seen> {
    let script = format!("f={} max={max}\n{STAT}{LOOK}", quote(check(path)?));
    let out = op.script(&script, b"", 120).await?;
    let broken = || "Il file non è arrivato per intero: riprova".to_string();
    let mut parts = out.data.splitn(3, |b| *b == b'\n').map(<[u8]>::to_vec);
    let mut line = || String::from_utf8_lossy(&parts.next().unwrap_or_default()).into_owned();
    let (head, real) = (line(), line());
    let mut head = head.split_whitespace();
    match head.next() {
        Some("@manca") => return Ok(Seen { real, file: None }),
        Some("@strano") => return Err(format!("{path} non è un file normale")),
        Some("@file") => {}
        _ => return Err(broken()),
    }
    let size: u64 = head.next().and_then(|s| s.parse().ok()).ok_or_else(broken)?;
    if size > max {
        return Err(if max == MAX_EDIT { "File troppo grande per l'editor (massimo 5 MB): scaricalo" } else { "File troppo grande per lavorarci come amministratore (massimo 10 MB)" }.into());
    }
    let data = parts.next().unwrap_or_default();
    if data.len() as u64 != size {
        return Err(broken());
    }
    let mode = head.next().and_then(|m| u32::from_str_radix(m, 8).ok());
    let owner = head.next().and_then(|u| Some((u.parse().ok()?, head.next()?.parse().ok()?)));
    Ok(Seen { real, file: Some((data, mode, owner)) })
}

/// Righe corte che `printf %b` riporta agli stessi byte, con `read` e senza altri programmi.
pub(crate) fn lines(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() * 5 / 4 + 2);
    for part in data.chunks(180) {
        for b in part {
            if (0x20..0x7f).contains(b) && *b != b'\\' { out.push(*b) } else { out.extend(format!("\\0{b:03o}").bytes()) }
        }
        // Una riga che è solo un punto vuol dire "fine".
        if part == b"." {
            out.splice(out.len() - 1.., *b"\\0056");
        }
        out.push(b'\n');
    }
    out.extend(b".\n");
    out
}

/// Sostituisce il file solo se è ancora `base`; con `base` vuota lo crea, solo se non c'è.
/// `mode` e `owner` valgono per un file nuovo: di uno che c'era non cambiano.
pub(crate) async fn write(conn: &Conn, path: &str, data: &[u8], base: &str, mode: Option<u32>, owner: Option<(u32, u32)>, why: &str) -> Res<Done> {
    write_with(&mut Op::new(conn), path, data, base, mode, owner, why).await
}

/// Come [`write`], dentro un'operazione già cominciata.
pub(crate) async fn write_with(op: &mut Op<'_>, path: &str, data: &[u8], base: &str, mode: Option<u32>, owner: Option<(u32, u32)>, why: &str) -> Res<Done> {
    let conn = op.conn;
    let now = look(op, path, past::MAX).await?;
    let mut kept = None;
    match now.file {
        None if !base.is_empty() => return Ok(Done::Changed(None)),
        Some(_) if base.is_empty() => return Ok(Done::Exists),
        Some((old, ..)) if mark(&old) != base => return Ok(if old == data { Done::Saved } else { Done::Changed(Some(old)) }),
        Some((old, mode, owner)) => {
            // Prima di toccare il file, come per tutti gli altri.
            let keep = async {
                let Some(past) = conn.past.get() else { return Ok(None) };
                let Some(open) = past.wanted().await? else { return Ok(None) };
                std::sync::Arc::new(open).keep_bytes(now.real.clone(), old, mode, owner, why, data).await
            };
            match keep.await {
                Ok(k) => kept = k,
                Err(e) => (conn.notice)(format!("{UNKEPT}{e}")),
            }
        }
        None => {}
    }
    let done = replace(op, &now.real, data, base, mode, owner).await;
    let maybe = |e: &String| e == LOST || e.starts_with(BROKEN);
    if let Some(file) = kept.filter(|_| done != Ok(Done::Saved) && !done.as_ref().is_err_and(maybe)) {
        let _ = std::fs::remove_file(file);
    }
    done
}

fn writer(real: &str, len: usize, base: &str, mode: Option<u32>, owner: Option<(u32, u32)>) -> Res<String> {
    Ok(format!(
        "f={} d={DRAFT}{} b={len} s= h={} p={:o} o={}\n{STAT}{ROOM}{WRITE}{SPILL}",
        quote(check(real)?),
        uuid::Uuid::new_v4().simple(),
        quote(base),
        mode.unwrap_or(0o644) & 0o777,
        owner.map(|(u, g)| format!("{u}:{g}")).unwrap_or_default(),
    ))
}

async fn replace(op: &mut Op<'_>, real: &str, data: &[u8], base: &str, mode: Option<u32>, owner: Option<(u32, u32)>) -> Res<Done> {
    let script = writer(real, data.len(), base, mode, owner)?;
    let out = op.script(&script, &lines(data), 120 + data.len() as u64 / 50_000).await?;
    let text = String::from_utf8_lossy(&out.data);
    let mut said = text.lines();
    match said.next().unwrap_or("").trim() {
        "@fatto" => Ok(Done::Saved),
        "@esiste" => Ok(Done::Exists),
        "@cambiato" => Ok(Done::Changed(look(op, real, past::MAX).await?.file.map(|f| f.0))),
        "@spazio" => Err(format!("Spazio esaurito sul server. {SAME}")),
        "@interrotto" => Err(format!("Il server non ha ricevuto tutto il file. {SAME}")),
        "@no" => Err(format!("Questo file non si può scrivere nemmeno come amministratore. {SAME}")),
        "@rotto" => {
            let n = said.next().unwrap_or_default();
            Err(format!("{BROKEN}{n}/part.old, quello nuovo in {n}/part"))
        }
        _ => Err(LOST.into()),
    }
}

/// Contenuto e percorso senza link, per l'elenco delle versioni.
pub(crate) async fn content(conn: &Conn, path: &str) -> Res<(String, Option<Vec<u8>>)> {
    let seen = look(&mut Op::new(conn), path, past::MAX).await?;
    Ok((seen.real, seen.file.map(|f| f.0)))
}

pub async fn read_text(conn: &Conn, path: &str) -> Res<Text> {
    let (data, mode, _) = look(&mut Op::new(conn), path, MAX_EDIT).await?.file.ok_or("Il file non c'è più")?;
    let mark = mark(&data);
    let (text, encoding) = decode(&data).ok_or("Non è un file di testo")?;
    Ok(Text { text, encoding, mark, mode: mode.map(|m| m & 0o777) })
}

pub async fn write_as(conn: &Conn, path: &str, text: &str, encoding: &str, base: &str, mode: Option<u32>) -> Res<Saved> {
    let data = crate::files::encode(text, encoding)?;
    Ok(saved(write(conn, path, &data, base, mode, None, "editor").await?, &data))
}

pub async fn list(conn: &Conn, path: &str) -> Res<Listing> {
    let out = Op::new(conn).script(&format!("f={}\n{LIST}", quote(check(path)?)), b"", 60).await?;
    if out.code == Some(3) {
        return Err("Cartella non leggibile".into());
    }
    if out.code == Some(4) {
        return Err("Su questo server mancano i comandi stat o find: qui non si può lavorare come amministratore".into());
    }
    let text = String::from_utf8_lossy(&out.data);
    // In un nome può esserci un a capo, mai una barra.
    let mut parts = text.split("/\n");
    let broken = "L'elenco non è arrivato per intero: riprova";
    let path = parts.next().filter(|p| p.is_empty() || p.starts_with('/')).ok_or(broken)?;
    let path = if path.is_empty() { "/" } else { path }.to_string();
    let mut entries: Vec<Entry> = vec![];
    let mut links = false;
    for p in parts.filter(|p| !p.is_empty()) {
        if p == "@link" {
            links = true;
        } else if links {
            let name = p.trim_start_matches("./");
            entries.iter_mut().filter(|e| e.name == name).for_each(|e| e.is_dir = true);
        } else {
            let mut f = p.splitn(4, ' ');
            let mut next = || f.next().ok_or(broken);
            let mode = u32::from_str_radix(next()?, 16).map_err(|_| broken)?;
            let (size, mtime, name) = (next()?.parse().unwrap_or(0), next()?.parse().ok(), next()?.trim_start_matches("./"));
            let meta = FileAttributes { permissions: Some(mode), ..Default::default() };
            entries.push(Entry { name: name.into(), path: join(&path, name), is_dir: meta.is_dir(), is_link: meta.is_symlink(), size, mtime, mode: Some(mode & 0o7777), perms: meta.permissions().to_string() });
        }
    }
    if !links {
        return Err(broken.into());
    }
    entries.sort_by_key(|e| (!e.is_dir, e.name.to_lowercase()));
    Ok(Listing { path, entries })
}

/// Si entra nella cartella mostrata nell'elenco: se intanto al suo posto c'è un link, ci si ferma.
/// Da lì in poi si usano nomi relativi, che non passano più da nessun link.
const ENTER: &str = r#"cd -P "${d%/}/" && [ "$(pwd -P)" = "$d" ] || exit 5
"#;

/// Un nome che proprio ora diventa un link a una cartella non deve portarci dentro il file.
const RENAME: &str = r#"if [ -e "./$t" ] || [ -L "./$t" ]; then exit 4; fi
case $(mv --help 2>&1) in *" -T"*) o=-T;; *-h*v]*) o=-h;; *) o=; mine . || exit 7;; esac
mv $o "./$n" "./$t""#;

/// `chmod` segue i link. In una cartella dove scrivono altri si lavora su un secondo nome del
/// file, in una cartella chiusa: vedi `ROOM`.
const CHMOD: &str = r#"[ ! -L "./$n" ] || exit 6
if [ -d "./$n" ]; then cd -P "./$n" && [ "$(pwd -P)" = "${d%/}/$n" ] || exit 5; chmod $p .
elif mine .; then chmod $p "./$n"
else trap '' HUP INT TERM PIPE
x=$w
room . "$x" && : >part || { cd /; rmdir "${d%/}/$x"; exit 7; }
c=7
! hold "../$n" || { chmod $p "$f"; c=$?; }
rm -f part l; cd ..; rmdir "$w"
exit $c; fi"#;

/// Il comando per cambiare un file o una cartella. Qui si rifiutano i percorsi pericolosi:
/// chi lo esegue ha tutti i permessi.
fn order(what: &str, path: &str, to: &str, mode: u32) -> Res<String> {
    let split = |p| check(p)?.trim_end_matches('/').rsplit_once('/').filter(|(_, n)| !n.is_empty()).ok_or_else(|| NOT_HERE.to_string());
    let (dir, name) = split(path)?;
    let go = format!("d={} n={}\n{ENTER}", quote(if dir.is_empty() { "/" } else { dir }), quote(name));
    Ok(match what {
        "mkdir" => format!("{go}mkdir \"./$n\""),
        "rename" => {
            let (there, new) = split(to)?;
            if there != dir {
                return Err(NOT_HERE.into());
            }
            format!("{ROOM}{go}t={}\n{RENAME}", quote(new))
        }
        "chmod" => format!("{ROOM}{go}p={:o} w={DRAFT}{}\n{CHMOD}", mode & 0o7777, uuid::Uuid::new_v4().simple()),
        "delete" => format!("{go}rm -rf \"./$n\""),
        _ => return Err("Azione sconosciuta".into()),
    })
}

/// `to`: il nome nuovo, solo per "rename"; `mode` solo per "chmod".
pub async fn change(conn: &Conn, what: &str, path: &str, to: &str, mode: u32) -> Res<()> {
    match script(conn, &order(what, path, to, mode)?, 300).await? {
        (_, Some(0)) => Ok(()),
        (_, Some(4)) => Err(format!("{to} esiste già")),
        (_, Some(5)) => Err("Questa cartella nel frattempo è cambiata: aggiorna l'elenco e riprova".into()),
        (_, Some(6)) => Err("È un collegamento: cambia i permessi del file a cui porta".into()),
        (_, Some(7)) => Err("Altri utenti possono scrivere in questa cartella, e qui non si può cambiare il file senza rischi".into()),
        (_, None) => Err("Connessione chiusa".into()),
        (out, _) => Err(format!("Non riuscito: {}", out.trim())),
    }
}

// ---- comandi ----

/// Dimentica la password prima che la connessione si chiuda, anche nelle altre connessioni allo
/// stesso server: quelle di Flotta, controllo e guide restano aperte con la loro scheda.
#[tauri::command]
pub(crate) fn admin_forget(app: State<App>, conn_id: String) {
    let Ok(c) = app.conn(&conn_id) else { return };
    c.admin.forget();
    let id = app.session_of(&conn_id).0;
    if !id.is_empty() {
        app.pool.of(&id).iter().for_each(|c| c.admin.forget());
    }
}

#[tauri::command]
pub(crate) async fn admin_list(app: State<'_, App>, conn_id: String, path: String) -> Res<Listing> {
    list(&*app.conn(&conn_id)?, &path).await
}

#[tauri::command]
pub(crate) async fn admin_change(app: State<'_, App>, conn_id: String, what: String, path: String, to: Option<String>, mode: Option<u32>) -> Res<()> {
    change(&*app.conn(&conn_id)?, &what, &path, &to.unwrap_or_default(), mode.unwrap_or(0)).await
}

#[tauri::command]
pub(crate) async fn admin_read_text(app: State<'_, App>, conn_id: String, path: String) -> Res<Text> {
    read_text(&*app.conn(&conn_id)?, &path).await
}

#[tauri::command]
pub(crate) async fn admin_write_text(app: State<'_, App>, conn_id: String, path: String, text: String, encoding: String, base: String, mode: Option<u32>) -> Res<Saved> {
    write_as(&*app.conn(&conn_id)?, &path, &text, &encoding, &base, mode).await
}

#[tauri::command]
pub(crate) async fn admin_log(app: State<'_, App>, conn_id: String, kind: String, target: String) -> Res<String> {
    crate::server::log(&*app.conn(&conn_id)?, &kind, &target).await
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Si guarda solo il comando composto: non si esegue nulla.
    #[test]
    fn percorsi_pericolosi_rifiutati() {
        for what in ["delete", "rename", "chmod", "mkdir"] {
            for bad in ["", "/", "//", "/etc/..", "/etc/../..", "/./", "relativo", "/a\nb", "/a\0", "/a\u{fffd}"] {
                assert!(order(what, bad, "/x", 0).is_err(), "{what} {bad:?}");
            }
        }
        assert!(order("rename", "/a", "/b/../c", 0).is_err() && order("altro", "/a", "", 0).is_err());
        assert!(order("rename", "/a/x", "/b/x", 0).is_err());
        assert_eq!(order("delete", "/a/l'ora; x", "", 0).unwrap(), format!("d='/a' n='l'\\''ora; x'\n{ENTER}rm -rf \"./$n\""));
        assert!(order("chmod", "/a", "", 0o104755).unwrap().contains("d='/' n='a'\n") && order("chmod", "/a", "", 0o104755).unwrap().contains("\np=4755 "));
    }

    /// Ogni byte torna uguale con le shell che ci sono qui, e nessuna riga sembra la fine.
    #[cfg(unix)]
    #[test]
    fn righe_per_ogni_shell() {
        use std::io::Write;
        use std::process::{Command, Stdio};
        let mut data: Vec<u8> = (0..=255u8).chain(*b"\\0101 %s\\c \\n  ").cycle().take(5000).collect();
        data.resize(180 * 30, b'x');
        data.push(b'.');
        let sent = lines(&data);
        assert!(sent.iter().all(|b| (0x20..0x7f).contains(b) || *b == b'\n') && sent.split(|b| *b == b'\n').all(|l| l.len() < 1000));
        assert_eq!(sent.split(|b| *b == b'\n').filter(|l| *l == b".").count(), 1);
        for sh in ["/bin/sh", "/bin/dash", "/bin/bash", "/bin/ksh"].iter().filter(|s| std::path::Path::new(s).exists()) {
            let script = "while IFS= read -r l; do [ \"$l\" != . ] || break; printf %b \"$l\"; done";
            let mut c = Command::new(sh).args(["-c", script]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
            let (mut to, sent) = (c.stdin.take().unwrap(), sent.clone());
            let feed = std::thread::spawn(move || to.write_all(&sent));
            assert!(c.wait_with_output().unwrap().stdout == data, "{sh}");
            feed.join().unwrap().unwrap();
        }
    }

    #[test]
    fn domande_riconosciute() {
        assert_eq!(pending("Ricorda.\n\n[sudo] password for io: "), "[sudo] password for io:");
        assert_eq!(pending("riga finita\n"), "");
        assert_eq!(pending("\rdoas (io@web) password: "), "doas (io@web) password:");
    }

    /// Se la cartella di appoggio non nasce solo nostra, come su NFS o FAT, ci si ferma e non resta lì.
    #[cfg(unix)]
    #[test]
    fn permessi_senza_lasciare_cartelle() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &std::path::Path, m| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
        for sh in ["/bin/sh", "/bin/dash", "/bin/bash", "/bin/ksh"].iter().filter(|s| std::path::Path::new(s).exists()) {
            for (shared, code) in [(true, 7), (false, 0)] {
                let tmp = tempfile::tempdir().unwrap();
                let (bin, dir) = (tmp.path().join("bin"), tmp.path().canonicalize().unwrap().join("di tutti"));
                for d in [&bin, &dir] { std::fs::create_dir(d).unwrap() }
                std::fs::write(bin.join("mkdir"), "#!/bin/sh\n/bin/mkdir \"$@\" && for d do :; done && chmod 777 \"$d\"\n").unwrap();
                mode(&bin.join("mkdir"), 0o755);
                std::fs::write(dir.join("f"), "x").unwrap();
                mode(&dir, 0o777);
                let path = format!("{}/usr/bin:/bin", if shared { format!("{}:", bin.display()) } else { String::new() });
                let script = order("chmod", dir.join("f").to_str().unwrap(), "", 0o640).unwrap();
                let out = std::process::Command::new(sh).args(["-c", &script]).env("PATH", path).output().unwrap();
                assert_eq!(out.status.code(), Some(code), "{sh}: {}", String::from_utf8_lossy(&out.stderr));
                assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "{sh}: avanzi");
            }
        }
    }

    /// Accanto al file o, se la cartella è di sola lettura, in quella temporanea; un link al posto del file non si segue.
    #[cfg(unix)]
    #[test]
    fn scrive_con_ogni_shell() {
        use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
        use std::process::{Command, Stdio};
        for sh in ["/bin/sh", "/bin/dash", "/bin/bash", "/bin/ksh"].iter().filter(|s| std::path::Path::new(s).exists()) {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path().canonicalize().unwrap();
            let f = dir.join("l'ora -n");
            let run = |base: &str| {
                let script = writer(f.to_str().unwrap(), 5, base, Some(0o640), None).unwrap();
                let id = script.split_once(" d=").unwrap().1.split_once(' ').unwrap().0.to_string();
                let mut c = Command::new(sh).args(["-c", &script]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
                std::io::Write::write_all(&mut c.stdin.take().unwrap(), &lines(b"nuovo")).unwrap();
                let out = c.wait_with_output().unwrap();
                assert!(!std::path::Path::new("/var/tmp").join(id).exists(), "{sh}: avanzi");
                String::from_utf8(out.stdout).unwrap().trim().to_string()
            };
            let mode = |p: &std::path::Path, m| std::fs::set_permissions(p, std::fs::Permissions::from_mode(m)).unwrap();
            assert_eq!(run(""), "@fatto", "{sh}");
            assert_eq!((std::fs::read(&f).unwrap().as_slice(), std::fs::metadata(&f).unwrap().mode() & 0o7777), (&b"nuovo"[..], 0o640));
            assert_eq!(run(""), "@esiste", "{sh}");
            for closed in [false, true] {
                std::fs::write(&f, "uno").unwrap();
                mode(&f, 0o4751);
                let before = std::fs::metadata(&f).unwrap();
                mode(&dir, if closed { 0o555 } else { 0o755 });
                let word = run(&mark(b"uno"));
                mode(&dir, 0o755);
                assert_eq!(word, "@fatto", "{sh} {closed}");
                let now = std::fs::metadata(&f).unwrap();
                assert_eq!((std::fs::read(&f).unwrap().as_slice(), now.mode(), now.ino(), now.nlink()), (&b"nuovo"[..], before.mode(), before.ino(), 1));
            }
            assert_eq!(run(&mark(b"altro")), "@cambiato", "{sh}");
            std::fs::rename(&f, dir.join("vero")).unwrap();
            symlink("vero", &f).unwrap();
            assert_eq!((run(&mark(b"nuovo")).as_str(), run("").as_str()), ("@cambiato", "@esiste"), "{sh}");
            assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2, "{sh}: avanzi");
        }
        // Alcuni server piccoli (dropbear) non accettano comandi oltre 9000 byte.
        let script = quote(&writer("/etc/nginx/sites-enabled/default", 5_000_000, &mark(b""), None, None).unwrap());
        let sent = quote(&format!("{PATH}{RAISE}set -- sh -c {}", quote(&script))).len();
        assert!(sent < 9000, "{sent}");
    }
}
