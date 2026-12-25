//! Ripetere una guida: una shell sola per server, così `cd` e variabili valgono anche nei
//! passi dopo. I comandi li sceglie sempre la persona; qui si eseguono e si dice com'è finita.
//! Il progetto è in docs/ripeti-una-guida.md.

use std::sync::Arc;
use std::time::Duration;

use russh::client::Msg;
use russh::{Channel, ChannelMsg, Pty, Sig};
use tokio::sync::watch;
use tokio::time::{sleep_until, timeout, Instant};

use crate::admin::lines;
use crate::fleet::{OpenFn, Outcome, LOST, STOPPED};
use crate::flow::stopped;
use crate::pool::{alive, roomy};
use crate::server::quote;
use crate::ssh::{err, BoxFut, Conn, Res, REFUSED};

pub const RESTARTED: &str = "La shell sul server si è chiusa: cartella e variabili dei passi precedenti sono perse. Controlla il comando prima di riprovare";

/// Legge un comando fino a una riga con un punto solo, lo esegue e ne dice il codice.
/// I programmi non leggono i comandi dopo, perché il loro input è vuoto; `sudo` invece
/// può chiedere la password al terminale, con una domanda diversa a ogni passo. Di `%%` sudo
/// ne scrive uno solo: chi stampa le variabili non sembra una domanda.
/// Ciò che arriva prima del segno d'inizio non l'ha letto nessuno, e non è un comando.
/// Interrompere chiude la shell: il resto del passo non deve partire.
const LOOP: &str = r#"export PAGER=cat SYSTEMD_PAGER=cat GIT_PAGER=cat
printf '\n@passo-%s 0\n' "$__shn_m"
__shn_l=
while :; do
until case $__shn_l in "@comando-$__shn_m "*) ;; *) false;; esac; do IFS= read -r __shn_l || exit; done
export SUDO_PROMPT="@sudo-%%-${__shn_l##* } "
trap 'exit 130' INT
__shn_c=
__shn_l=
while IFS= read -r __shn_l; do
[ "$__shn_l" != . ] || break
__shn_c=$__shn_c$(printf %b "$__shn_l"; echo x)
__shn_c=${__shn_c%x}
done
[ "$__shn_l" = . ] || exit
eval "$__shn_c" </dev/null
printf '\n@passo-%s %s\n' "$__shn_m" "$?"
done"#;

/// Una riga lasciata a metà per tanto tempo di solito è una domanda.
const QUIET: Duration = Duration::from_secs(4);

pub struct Shell {
    /// La sua: un altro passo potrebbe riceverne una diversa, con un'altra password ricordata.
    conn: Arc<Conn>,
    ch: Channel<Msg>,
    mark: String,
    /// Il segno di questo passo, nella domanda di sudo.
    turn: String,
    buf: Vec<u8>,
    /// Con quante volte si era usciti: dopo un'altra uscita non vale più.
    secret: Option<(String, u32)>,
}

/// La shell di un server; vuota finché non serve.
#[derive(Default)]
pub struct Slot {
    shell: Option<Shell>,
    /// Ha già eseguito qualcosa: ricominciare vuol dire perdere cartella e variabili.
    used: bool,
}

enum Got {
    Code(u32),
    Sudo,
    Nothing,
}

impl Shell {
    /// `stop`: chi rinuncia mentre si apre non lascia sul server una shell che nessuno userà.
    async fn open(conn: Arc<Conn>, mut stop: watch::Receiver<bool>) -> Res<Shell> {
        let mark = uuid::Uuid::new_v4().simple().to_string();
        let text = quote(&format!("__shn_m={mark}\n{LOOP}"));
        // Quasi sempre si registra in bash; con le impostazioni di accesso, dove di solito sta il PATH.
        let script = format!("l={text}\ncommand -v bash >/dev/null 2>&1 && exec bash -l -c \"$l\"\nexec sh -c \"$l\"");
        let c = conn.clone();
        let mut asked = Box::pin(async move { c.channel().await });
        let ch = tokio::select! {
            ch = &mut asked => ch?,
            _ = stopped(&mut stop) => {
                // Il canale può aprirsi lo stesso, un attimo dopo.
                tokio::spawn(async move { if let Ok(ch) = asked.await { let _ = ch.close().await; } });
                return Err(STOPPED.into());
            }
        };
        let mut s = Shell { conn, ch, mark, turn: String::new(), buf: vec![], secret: None };
        let ready = timeout(Duration::from_secs(20), async {
            let modes = [(Pty::ECHO, 0), (Pty::ECHONL, 0), (Pty::OPOST, 0), (Pty::ONLCR, 0)];
            s.ch.request_pty(false, "dumb", 200, 50, 0, 0, &modes).await.map_err(err)?;
            s.ch.exec(true, format!("exec sh -c {}", quote(&script))).await.map_err(err)?;
            loop {
                if let Got::Code(_) = s.read(&|_| {}) { return Ok(()) }
                match s.ch.wait().await {
                    Some(ChannelMsg::Data { data }) => s.buf.extend_from_slice(&data),
                    Some(ChannelMsg::Failure) => return Err(REFUSED.to_string()),
                    Some(_) => {}
                    None => return Err("Questo server non apre una shell in cui ripetere la guida".into()),
                }
            }
        });
        let ready = tokio::select! {
            r = ready => r.unwrap_or_else(|_| Err("Questo server non apre una shell in cui ripetere la guida".into())),
            _ = stopped(&mut stop) => Err(STOPPED.into()),
        };
        match ready {
            Ok(()) => Ok(s),
            Err(e) => {
                s.end().await;
                Err(e)
            }
        }
    }

    /// Come in `fleet::command`: chi non ha ascoltato Ctrl+C riceve il segnale, e poi si aspetta che sia arrivato.
    async fn end(mut self) {
        let _ = self.ch.signal(Sig::TERM).await;
        let _ = self.ch.close().await;
        let _ = timeout(Duration::from_secs(1), async { while self.ch.wait().await.is_some() {} }).await;
    }

    /// Consegna ciò che è arrivato, tranne l'inizio di un segno nostro ancora incompleto.
    fn read(&mut self, out: &dyn Fn(&[u8])) -> Got {
        let (end, sudo) = (format!("\n@passo-{} ", self.mark), format!("@sudo-%-{} ", self.turn));
        let find = |b: &[u8], what: &str| b.windows(what.len()).position(|w| w == what.as_bytes());
        if let Some(at) = find(&self.buf, &end) {
            let from = at + end.len();
            if let Some(n) = self.buf[from..].iter().position(|b| *b == b'\n') {
                let code = String::from_utf8_lossy(&self.buf[from..from + n]).trim().parse().unwrap_or(1);
                out(&self.buf[..at]);
                self.buf.drain(..=from + n);
                return Got::Code(code);
            }
            return Got::Nothing;
        }
        if let Some(at) = find(&self.buf, &sudo) {
            out(&self.buf[..at]);
            self.buf.drain(..at + sudo.len());
            return Got::Sudo;
        }
        let keep = (1..end.len().min(self.buf.len() + 1)).rev().find(|n| {
            let tail = &self.buf[self.buf.len() - n..];
            end.as_bytes().starts_with(tail) || sudo.as_bytes().starts_with(tail)
        });
        let n = self.buf.len() - keep.unwrap_or(0);
        if n > 0 {
            out(&self.buf[..n]);
            self.buf.drain(..n);
        }
        Got::Nothing
    }

    /// Con un errore la shell non serve più: chi è stato fermato non deve proseguire.
    async fn step(&mut self, command: &str, seconds: u64, stop: &mut watch::Receiver<bool>, asking: &(dyn Fn(bool) + Sync), out: &(dyn Fn(&[u8]) + Sync)) -> Res<u32> {
        let conn = self.conn.clone();
        self.turn = uuid::Uuid::new_v4().simple().to_string();
        let mut data = format!("@comando-{} {}\n", self.mark, self.turn).into_bytes();
        data.extend(lines(command.as_bytes()));
        self.ch.data_bytes(data).await.map_err(|_| LOST)?;
        let mut end = Instant::now() + Duration::from_secs(seconds);
        // Dove è rimasta l'ultima riga, e se è già stata segnalata.
        let line = std::sync::Mutex::new(Vec::<u8>::new());
        // Che cosa si è visto dopo l'ultima password.
        let since = std::sync::Mutex::new(Vec::<u8>::new());
        let tell = |d: &[u8]| {
            let mut l = line.lock().unwrap();
            match d.iter().rposition(|b| *b == b'\n') {
                Some(at) => *l = d[at + 1..].to_vec(),
                None => l.extend_from_slice(d),
            }
            let over = l.len().saturating_sub(400);
            l.drain(..over);
            let mut s = since.lock().unwrap();
            let room = 400usize.saturating_sub(s.len()).min(d.len());
            s.extend_from_slice(&d[..room]);
            out(d);
        };
        let (mut why, mut told, mut code) = (None::<String>, false, None);
        // L'ultima password data, e da quando ricordarla se è giusta.
        let mut given: Option<(String, Option<u32>)> = None;
        loop {
            let got = self.read(&tell);
            let old = {
                let l = String::from_utf8_lossy(&line.lock().unwrap()).trim().to_lowercase();
                // Le versioni di sudo che non accettano la nostra domanda, e doas. Può scriverlo chiunque,
                // anche un log: la password ricordata non parte, decide la persona.
                l.ends_with(&format!("@sudo-%%-{}", self.turn)) && !l.contains("sudo_prompt=") || l.ends_with(':') && (l.starts_with("[sudo") || l.starts_with("doas (")) && l.contains("password")
            };
            match got {
                Got::Code(c) => {
                    if let Some((secret, Some(left))) = given {
                        conn.admin.learn(&secret, left);
                    }
                    return why.map_or(Ok(c), Err);
                }
                Got::Sudo | Got::Nothing if why.is_none() && (matches!(got, Got::Sudo) || old) => {
                    line.lock().unwrap().clear();
                    // Un altro sudo la chiede da capo, e prima non c'è scritto nulla; lo stesso sudo invece
                    // dice che era sbagliata. Se non si capisce si chiede alla persona: troppi errori bloccano l'utente.
                    let between = String::from_utf8_lossy(&since.lock().unwrap()).trim().to_lowercase();
                    let wrong = between.contains("again") || between.contains("incorrect");
                    if let Some((old, _)) = given.take().filter(|_| !between.is_empty()) {
                        self.secret = None;
                        conn.admin.refuse(&old);
                    }
                    since.lock().unwrap().clear();
                    let waited = Instant::now();
                    let left = conn.admin.left();
                    let secret = match self.secret.take().filter(|s| s.1 == left).map(|s| s.0).or_else(|| conn.admin.kept()).filter(|_| matches!(got, Got::Sudo)) {
                        Some(s) => Ok((Some(s), false)),
                        None => tokio::select! { q = conn.admin.question(&conn, "sudo", wrong) => q, _ = stopped(stop) => Err(STOPPED.into()) },
                    };
                    end += waited.elapsed();
                    match secret {
                        Ok((s, remember)) => {
                            let s = s.unwrap_or_default();
                            self.ch.data_bytes(format!("{s}\n").into_bytes()).await.map_err(|_| LOST)?;
                            self.secret = Some((s.clone(), left));
                            given = Some((s, remember.then_some(left)));
                        }
                        Err(e) => {
                            why = Some(e);
                            end = self.interrupt().await;
                        }
                    }
                    continue;
                }
                _ => {}
            }
            let open = why.is_none() && !told && !line.lock().unwrap().iter().all(u8::is_ascii_whitespace);
            tokio::select! {
                m = self.ch.wait() => match m {
                    Some(ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. }) => {
                        self.buf.extend_from_slice(&data);
                        if std::mem::take(&mut told) { asking(false) }
                    }
                    Some(ChannelMsg::ExitStatus { exit_status }) => code = Some(exit_status),
                    Some(_) => {}
                    None => return Err(match (why, code) {
                        (Some(w), _) => w,
                        (_, Some(c)) => format!("Il comando ha chiuso la shell, con il codice {c}"),
                        _ => LOST.into(),
                    }),
                },
                _ = tokio::time::sleep(QUIET), if open => { told = true; asking(true) }
                _ = sleep_until(end) => match why {
                    // Non si ferma nemmeno così: si chiude tutta la shell.
                    Some(w) => return Err(w),
                    None => { why = Some(format!("Tempo scaduto dopo {seconds} secondi")); end = self.interrupt().await; }
                },
                _ = stopped(stop), if why.is_none() => { why = Some(STOPPED.into()); end = self.interrupt().await; }
            }
        }
    }

    /// Come Ctrl+C in un terminale. Restituisce fino a quando aspettare che faccia effetto.
    async fn interrupt(&mut self) -> Instant {
        let _ = self.ch.data_bytes(vec![3]).await;
        Instant::now() + Duration::from_secs(5)
    }
}

/// Un passo. `open`: come aprire le connessioni del server. `start`: la shell c'è e il comando parte.
/// `asking`: il comando sembra aspettare una risposta, oppure non più.
#[allow(clippy::too_many_arguments)]
pub async fn step(slot: &mut Slot, open: &OpenFn, command: &str, seconds: u64, stop: &mut watch::Receiver<bool>, start: impl Fn(), asking: impl Fn(bool) + Sync, out: impl Fn(&[u8]) + Sync) -> Res<Outcome> {
    if command.trim().is_empty() || command.contains('\0') {
        return Err("Il comando è vuoto".into());
    }
    if slot.shell.as_ref().is_some_and(|s| !alive(&s.conn)) {
        slot.shell = None;
    }
    if slot.shell.is_none() {
        // Un comando come "rm -rf *" in un'altra cartella farebbe danni: prima si avvisa.
        if std::mem::take(&mut slot.used) {
            return Err(RESTARTED.into());
        }
        // Mentre ci si collega basta smettere; dopo, la shell aperta va chiusa.
        let halt = stop.clone();
        let near = |spare| -> BoxFut<Res<Arc<Conn>>> {
            let (conn, mut halt) = (open(spare), halt.clone());
            Box::pin(async move { tokio::select! { c = conn => c, _ = stopped(&mut halt) => Err(STOPPED.into()) } })
        };
        slot.shell = Some(roomy(&near, |c| Shell::open(c, halt.clone())).await?);
    }
    let shell = slot.shell.as_mut().unwrap();
    let _busy = shell.conn.working()?;
    slot.used = true;
    start();
    match shell.step(command, seconds, stop, &asking, &out).await {
        Ok(c) => Ok(Outcome { code: Some(c), note: String::new() }),
        Err(e) => {
            if let Some(s) = slot.shell.take() {
                s.end().await;
            }
            Err(e)
        }
    }
}
