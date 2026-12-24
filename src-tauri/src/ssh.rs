//! Connessione SSH: chiavi host, autenticazione, jump host e shell.
//! Non dipende da Tauri: le domande all'utente passano da [`AskFn`].

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use russh::client::{self, AuthResult, ChannelOpenHandle, KeyboardInteractiveAuthResponse, Msg};
use russh::keys::agent::client::{AgentClient, AgentStream};
use russh::keys::agent::AgentIdentity;
use russh::keys::{known_hosts, Algorithm, HashAlg, PrivateKeyWithHashAlg, PublicKey};
use russh::{Channel, ChannelMsg, ChannelOpenFailure, MethodKind, MethodSet};
use russh_sftp::client::SftpSession;
use serde::{Deserialize, Serialize};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, OnceCell};

use crate::store::Session;
use crate::term::{Flow, Term, TermCmd, TermOut};

pub type Res<T> = Result<T, String>;

pub fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

#[derive(Clone, Debug, Serialize)]
pub struct Field {
    pub label: String,
    pub echo: bool,
}

/// Una domanda da mostrare all'utente durante la connessione.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Ask {
    /// "hostkey" oppure "secret"
    pub kind: &'static str,
    pub title: String,
    pub message: String,
    pub fields: Vec<Field>,
    pub can_remember: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Answer {
    pub values: Vec<String>,
    #[serde(default)]
    pub remember: bool,
}

pub type BoxFut<T> = Pin<Box<dyn Future<Output = T> + Send>>;
pub type AskFn = Arc<dyn Fn(Ask) -> BoxFut<Option<Answer>> + Send + Sync>;

/// Tutto ciò che la connessione prende dall'ambiente.
#[derive(Clone)]
pub struct Env {
    pub ask: AskFn,
    pub known_hosts: PathBuf,
    pub use_agent: bool,
    /// Avvisi che non interrompono la connessione.
    pub notice: Arc<dyn Fn(String) + Send + Sync>,
}

/// Un salto della catena: il profilo più il segreto salvato, se c'è.
pub struct Hop {
    pub session: Session,
    pub secret: Option<String>,
}

pub type Forwards = Arc<Mutex<HashMap<u32, (String, u16)>>>;

pub struct ClientHandler {
    host: String,
    port: u16,
    env: Env,
    failure: Arc<Mutex<Option<String>>>,
    forwards: Forwards,
    /// Cookie temporaneo; assente se X11 non è attivo per la sessione.
    x11: Option<String>,
    agent_forward: bool,
}

fn same_kind(a: &Algorithm, b: &Algorithm) -> bool {
    a == b || matches!((a, b), (Algorithm::Rsa { .. }, Algorithm::Rsa { .. }))
}

impl ClientHandler {
    async fn verify(&self, key: &PublicKey) -> Res<()> {
        let known = known_hosts::known_host_keys_path(&self.host, self.port, &self.env.known_hosts)
            .map_err(|e| format!("Impossibile leggere known_hosts: {e}"))?;
        if known.iter().any(|(_, k)| k.key_data() == key.key_data()) {
            return Ok(());
        }
        let fp = key.fingerprint(HashAlg::Sha256);
        if let Some((line, _)) = known
            .iter()
            .find(|(_, k)| same_kind(&k.algorithm(), &key.algorithm()))
        {
            return Err(format!(
                "ATTENZIONE: la chiave di {}:{} è cambiata (known_hosts, riga {line}). \
                 Il server potrebbe essere stato reinstallato, oppure qualcuno sta intercettando \
                 la connessione. Nuova impronta: {fp}. Connessione rifiutata: se il cambio è \
                 legittimo, rimuovi quella riga e riprova.",
                self.host, self.port
            ));
        }
        let note = if known.is_empty() {
            "È la prima volta che ti connetti a questo server."
        } else {
            "Conosci già questo server, ma con una chiave di tipo diverso."
        };
        let answer = (self.env.ask)(Ask {
            kind: "hostkey",
            title: format!("Verifica {}:{}", self.host, self.port),
            message: format!("{note}\n\n{}\n{fp}\n\nTi fidi di questa chiave?", key.algorithm()),
            fields: vec![],
            can_remember: false,
        })
        .await;
        if answer.is_none() {
            return Err("Chiave del server non accettata".into());
        }
        known_hosts::learn_known_hosts_path(&self.host, self.port, key, &self.env.known_hosts)
            .map_err(|e| format!("Impossibile scrivere known_hosts: {e}"))
    }
}

impl client::Handler for ClientHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        presented: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        use russh::keys::PublicKeyOrCertificate as P;
        let key = match presented {
            P::PublicKey { key, .. } => key.clone(),
            P::Certificate(c) => PublicKey::from(c.public_key().clone()),
        };
        match self.verify(&key).await {
            Ok(()) => Ok(true),
            Err(e) => {
                *self.failure.lock().unwrap() = Some(e);
                Ok(false)
            }
        }
    }

    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: Channel<Msg>,
        _addr: &str,
        port: u32,
        _orig: &str,
        _orig_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let target = self.forwards.lock().unwrap().get(&port).cloned();
        tokio::spawn(async move {
            let Some((host, port)) = target else {
                return reply.reject(ChannelOpenFailure::AdministrativelyProhibited).await;
            };
            match TcpStream::connect((host.as_str(), port)).await {
                Ok(mut tcp) => {
                    reply.accept().await;
                    let mut stream = channel.into_stream();
                    let _ = tokio::io::copy_bidirectional(&mut tcp, &mut stream).await;
                }
                Err(_) => reply.reject(ChannelOpenFailure::ConnectFailed).await,
            }
        });
        Ok(())
    }

    async fn server_channel_open_x11(
        &mut self,
        channel: Channel<Msg>,
        _orig: &str,
        _orig_port: u32,
        reply: ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        let Some(cookie) = self.x11.clone() else {
            reply.reject(ChannelOpenFailure::AdministrativelyProhibited).await;
            return Ok(());
        };
        let notice = self.env.notice.clone();
        tokio::spawn(async move {
            reply.accept().await;
            if let Err(e) = crate::x11::serve(channel.into_stream(), cookie).await {
                notice(e);
            }
        });
        Ok(())
    }

    async fn server_channel_open_agent_forward(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> Result<(), Self::Error> {
        if !self.agent_forward {
            reply.reject(ChannelOpenFailure::AdministrativelyProhibited).await;
            return Ok(());
        }
        tokio::spawn(async move {
            match agent_stream().await {
                Some(mut agent) => {
                    reply.accept().await;
                    let mut stream = channel.into_stream();
                    let _ = tokio::io::copy_bidirectional(&mut agent, &mut stream).await;
                }
                None => reply.reject(ChannelOpenFailure::ConnectFailed).await,
            }
        });
        Ok(())
    }
}

#[cfg(unix)]
async fn agent_stream() -> Option<tokio::net::UnixStream> {
    tokio::net::UnixStream::connect(std::env::var_os("SSH_AUTH_SOCK")?).await.ok()
}

#[cfg(windows)]
async fn agent_stream() -> Option<tokio::net::windows::named_pipe::NamedPipeClient> {
    tokio::net::windows::named_pipe::ClientOptions::new()
        .open(r"\\.\pipe\openssh-ssh-agent")
        .ok()
}

pub struct Conn {
    pub handle: client::Handle<ClientHandler>,
    pub forwards: Forwards,
    sftp: OnceCell<SftpSession>,
    /// Tiene vivo il jump host finché serve.
    parent: Option<Arc<Conn>>,
    x11: Option<String>,
    agent_forward: bool,
    /// Segreto da salvare perché l'utente ha scelto "ricorda".
    pub remember: Mutex<Vec<(String, String)>>,
}

impl Conn {
    pub async fn sftp(&self) -> Res<&SftpSession> {
        self.sftp
            .get_or_try_init(|| async {
                let ch = self.handle.channel_open_session().await.map_err(err)?;
                ch.request_subsystem(true, "sftp").await.map_err(err)?;
                let cfg = russh_sftp::client::Config {
                    request_timeout_secs: 30,
                    ..Default::default()
                };
                SftpSession::new_with_config(ch.into_stream(), cfg)
                    .await
                    .map_err(|e| format!("SFTP non disponibile: {e}"))
            })
            .await
    }

    /// Esegue un comando e ne restituisce lo standard output.
    pub async fn exec(&self, command: &str) -> Res<String> {
        let mut ch = self.handle.channel_open_session().await.map_err(err)?;
        ch.exec(true, command).await.map_err(err)?;
        let mut out = Vec::new();
        while let Some(msg) = ch.wait().await {
            if let ChannelMsg::Data { data } = msg {
                out.extend_from_slice(&data);
                if out.len() > 1 << 20 {
                    break;
                }
            }
        }
        Ok(String::from_utf8_lossy(&out).into_owned())
    }

    /// Come [`exec`](Self::exec), ma unisce lo standard error e dà il codice di uscita.
    pub async fn exec_full(&self, command: &str) -> Res<(String, Option<u32>)> {
        let mut ch = self.handle.channel_open_session().await.map_err(err)?;
        ch.exec(true, command).await.map_err(err)?;
        // Nessun input: un comando che lo aspetta termina invece di bloccarsi.
        let _ = ch.eof().await;
        let (mut out, mut code) = (Vec::new(), None);
        while let Some(msg) = ch.wait().await {
            match msg {
                ChannelMsg::Data { data } | ChannelMsg::ExtendedData { data, .. } => {
                    out.extend_from_slice(&data);
                    if out.len() > 1 << 20 {
                        out.truncate(1 << 20);
                        out.extend_from_slice("\n[output troncato a 1 MB]".as_bytes());
                        let _ = ch.close().await;
                        break;
                    }
                }
                ChannelMsg::ExitStatus { exit_status } => code = Some(exit_status),
                ChannelMsg::Failure => return Err("Il server ha rifiutato il comando".into()),
                _ => {}
            }
        }
        Ok((String::from_utf8_lossy(&out).into_owned(), code))
    }

    /// Come [`exec_full`](Self::exec_full), con un tempo massimo e sempre in `sh`:
    /// la shell dell'utente può non capire la sintassi (es. fish).
    pub async fn script(&self, script: &str, seconds: u64) -> Res<(String, Option<u32>)> {
        let command = format!("exec sh -c {}", crate::server::quote(script));
        tokio::time::timeout(Duration::from_secs(seconds), self.exec_full(&command))
            .await
            .map_err(|_| format!("Nessuna risposta dal server entro {seconds} secondi"))?
    }

    /// Apre una shell interattiva; più shell condividono la stessa connessione.
    pub async fn shell(
        &self,
        cols: u32,
        rows: u32,
        out: impl Fn(TermOut) + Send + 'static,
    ) -> Res<Term> {
        let ch = self.handle.channel_open_session().await.map_err(|e| {
            format!("Il server non apre un'altra shell ({e}). Potrebbe limitarne il numero con MaxSessions.")
        })?;
        ch.request_pty(false, "xterm-256color", cols, rows, 0, 0, &[])
            .await
            .map_err(err)?;
        if let Some(cookie) = &self.x11 {
            ch.request_x11(false, false, crate::x11::PROTOCOL, cookie.as_str(), 0)
                .await
                .map_err(err)?;
        }
        if self.agent_forward {
            ch.agent_forward(false).await.map_err(err)?;
        }
        ch.request_shell(true).await.map_err(err)?;

        let (mut read, write) = ch.split();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let flow = Arc::new(Flow::default());

        tokio::spawn(async move {
            while let Some(cmd) = rx.recv().await {
                let sent = match cmd {
                    TermCmd::Data(d) => write.data_bytes(d).await,
                    TermCmd::Resize(c, r) => write.window_change(c, r, 0, 0).await,
                    TermCmd::Close => break,
                };
                if sent.is_err() {
                    break;
                }
            }
            let _ = write.close().await;
        });

        let f = flow.clone();
        tokio::spawn(async move {
            let mut reason = "Connessione chiusa".to_string();
            let mut ended = false;
            loop {
                f.ready().await;
                match read.wait().await {
                    Some(ChannelMsg::Data { data }) | Some(ChannelMsg::ExtendedData { data, .. }) => {
                        f.sent(data.len());
                        out(TermOut::Data(data.to_vec()));
                    }
                    Some(ChannelMsg::ExitStatus { exit_status }) => {
                        reason = format!("Sessione terminata (codice {exit_status})");
                        ended = true;
                    }
                    Some(ChannelMsg::ExitSignal { .. }) => {
                        reason = "Sessione terminata".into();
                        ended = true;
                    }
                    Some(ChannelMsg::Failure) => reason = "Il server ha rifiutato la shell".into(),
                    Some(ChannelMsg::Close) => break,
                    // Il canale sparisce senza saluti: è caduta la linea.
                    // L'interfaccia riconosce questo testo per riconnettersi.
                    None => {
                        if !ended {
                            reason = "Connessione interrotta".into();
                        }
                        break;
                    }
                    _ => {}
                }
            }
            out(TermOut::Exit(reason));
        });
        Ok(Term { tx, flow })
    }

    pub async fn disconnect(&self) {
        let _ = self
            .handle
            .disconnect(russh::Disconnect::ByApplication, "", "")
            .await;
        if let Some(p) = &self.parent {
            Box::pin(p.disconnect()).await;
        }
    }
}

/// Connette attraverso tutti i salti; l'ultimo è la destinazione.
pub async fn connect(hops: Vec<Hop>, env: Env) -> Res<Arc<Conn>> {
    let mut current: Option<Arc<Conn>> = None;
    for hop in hops {
        let label = format!("{}:{}", hop.session.host, hop.session.port);
        let next = connect_one(hop, current.clone(), &env)
            .await
            .map_err(|e| format!("{label}: {e}"));
        match next {
            Ok(c) => current = Some(Arc::new(c)),
            Err(e) => {
                if let Some(c) = current {
                    c.disconnect().await;
                }
                return Err(e);
            }
        }
    }
    current.ok_or_else(|| "Nessun host".into())
}

async fn connect_one(hop: Hop, parent: Option<Arc<Conn>>, env: &Env) -> Res<Conn> {
    let s = &hop.session;
    let mut config = client::Config::default();
    config.keepalive_interval = Some(Duration::from_secs(30));
    config.nodelay = true;
    // Come OpenSSH: preferisci il tipo di chiave già registrato per questo host.
    let known = known_hosts::known_host_keys_path(&s.host, s.port, &env.known_hosts)
        .map_err(|e| format!("Impossibile leggere known_hosts: {e}"))?;
    let mut algs = config.preferred.key.to_vec();
    algs.sort_by_key(|a| !known.iter().any(|(_, k)| same_kind(&k.algorithm(), a)));
    config.preferred.key = algs.into();

    let failure = Arc::new(Mutex::new(None));
    let forwards = Forwards::default();
    let x11 = s.x11.then(crate::x11::new_cookie);
    let handler = ClientHandler {
        host: s.host.clone(),
        port: s.port,
        env: env.clone(),
        failure: failure.clone(),
        forwards: forwards.clone(),
        x11: x11.clone(),
        agent_forward: s.agent_forward,
    };
    let config = Arc::new(config);
    let connected = match &parent {
        Some(p) => {
            let ch = p
                .handle
                .channel_open_direct_tcpip(s.host.clone(), s.port as u32, "127.0.0.1", 0)
                .await
                .map_err(|e| format!("Il jump host non riesce a raggiungerlo: {e}"))?;
            client::connect_stream(config, ch.into_stream(), handler).await
        }
        None => {
            let tcp = tokio::time::timeout(
                Duration::from_secs(15),
                TcpStream::connect((s.host.as_str(), s.port)),
            )
            .await
            .map_err(|_| "Tempo scaduto: il server non risponde".to_string())?
            .map_err(err)?;
            let _ = tcp.set_nodelay(true);
            client::connect_stream(config, tcp, handler).await
        }
    };
    let mut handle = connected.map_err(|e| failure.lock().unwrap().take().unwrap_or(err(e)))?;
    let remember = authenticate(&mut handle, &hop, env).await?;
    Ok(Conn {
        handle,
        forwards,
        sftp: OnceCell::new(),
        parent,
        x11,
        agent_forward: s.agent_forward,
        remember: Mutex::new(remember.into_iter().collect()),
    })
}

type Agent = AgentClient<Box<dyn AgentStream + Send + Unpin>>;

#[cfg(unix)]
async fn agent() -> Option<Agent> {
    Some(AgentClient::connect_env().await.ok()?.dynamic())
}

#[cfg(windows)]
async fn agent() -> Option<Agent> {
    if let Ok(a) = AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent").await {
        return Some(a.dynamic());
    }
    Some(AgentClient::connect_pageant().await.ok()?.dynamic())
}

pub fn expand_home(path: &str) -> PathBuf {
    match (path.strip_prefix("~/"), dirs::home_dir()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(path),
    }
}

/// Stato dei metodi ancora ammessi dal server.
struct Methods(MethodSet);

impl Methods {
    fn has(&self, m: MethodKind) -> bool {
        self.0.contains(&m)
    }
    /// Aggiorna lo stato; `true` se l'accesso è riuscito.
    fn update(&mut self, r: AuthResult) -> bool {
        match r {
            AuthResult::Success => true,
            AuthResult::Failure { remaining_methods, .. } => {
                self.0 = remaining_methods;
                false
            }
        }
    }
}

/// Restituisce `(id sessione, segreto)` se l'utente vuole ricordarlo.
async fn authenticate(
    handle: &mut client::Handle<ClientHandler>,
    hop: &Hop,
    env: &Env,
) -> Res<Option<(String, String)>> {
    let s = &hop.session;
    let user = s.user.as_str();
    let can_remember = !s.id.is_empty();
    let mut methods = Methods(MethodSet::empty());
    if methods.update(handle.authenticate_none(user).await.map_err(err)?) {
        return Ok(None);
    }
    let mut remember = None;
    let mut notes: Vec<String> = vec![];

    if s.auth != "password" && methods.has(MethodKind::PublicKey) {
        let rsa = handle.best_supported_rsa_hash().await.map_err(err)?.flatten();

        if s.auth == "auto" && env.use_agent {
            if let Some(mut agent) = agent().await {
                for id in agent.request_identities().await.unwrap_or_default() {
                    let AgentIdentity::PublicKey { key, .. } = id else { continue };
                    let hash = matches!(key.algorithm(), Algorithm::Rsa { .. }).then_some(rsa).flatten();
                    match handle.authenticate_publickey_with(user, key, hash, &mut agent).await {
                        Ok(r) => {
                            if methods.update(r) {
                                return Ok(None);
                            }
                        }
                        Err(e) => notes.push(format!("agent: {e}")),
                    }
                    if handle.is_closed() {
                        return Err("Il server ha chiuso la connessione: troppe chiavi nell'agent. \
                                    Indica una chiave specifica nella sessione."
                            .into());
                    }
                    if !methods.has(MethodKind::PublicKey) {
                        break;
                    }
                }
            }
        }

        let paths: Vec<PathBuf> = if s.auth == "key" {
            vec![expand_home(&s.key_path)]
        } else {
            ["id_ed25519", "id_ecdsa", "id_rsa"]
                .iter()
                .map(|n| expand_home(&format!("~/.ssh/{n}")))
                .filter(|p| p.exists())
                .collect()
        };
        for path in paths {
            if !methods.has(MethodKind::PublicKey) {
                break;
            }
            let secret = if s.auth == "key" { hop.secret.clone() } else { None };
            let (key, keep) = match load_key(&path, secret, env, can_remember && s.auth == "key").await {
                Ok(v) => v,
                Err(e) if s.auth == "key" => return Err(e),
                Err(e) => {
                    notes.push(e);
                    continue;
                }
            };
            let key = PrivateKeyWithHashAlg::new(Arc::new(key), rsa);
            if let Some(k) = keep {
                remember = Some((s.id.clone(), k));
            }
            if methods.update(handle.authenticate_publickey(user, key).await.map_err(err)?) {
                return Ok(remember);
            }
        }
    }

    let mut saved = if s.auth == "key" { None } else { hop.secret.clone() };
    for attempt in 0..4 {
        if handle.is_closed() {
            break;
        }
        if methods.has(MethodKind::Password) {
            let (pw, keep) = match saved.take() {
                Some(p) => (p, false),
                None => {
                    let a = (env.ask)(Ask {
                        kind: "secret",
                        title: format!("{user}@{}", s.host),
                        message: if attempt == 0 { String::new() } else { "Password non accettata, riprova.".into() },
                        fields: vec![Field { label: "Password".into(), echo: false }],
                        can_remember: can_remember && s.auth != "key",
                    })
                    .await
                    .ok_or("Accesso annullato")?;
                    (a.values.into_iter().next().unwrap_or_default(), a.remember)
                }
            };
            let result = handle.authenticate_password(user, pw.clone()).await.map_err(err)?;
            let partial = matches!(result, AuthResult::Failure { partial_success: true, .. });
            let ok = methods.update(result);
            if keep && (ok || partial) {
                remember = Some((s.id.clone(), pw));
            }
            if ok {
                return Ok(remember);
            }
        } else if methods.has(MethodKind::KeyboardInteractive) {
            let mut step = handle
                .authenticate_keyboard_interactive_start(user, None)
                .await
                .map_err(err)?;
            loop {
                match step {
                    KeyboardInteractiveAuthResponse::Success => return Ok(remember),
                    KeyboardInteractiveAuthResponse::Failure { remaining_methods, .. } => {
                        methods.0 = remaining_methods;
                        break;
                    }
                    KeyboardInteractiveAuthResponse::InfoRequest { name, instructions, prompts } => {
                        let is_password = prompts.len() == 1
                            && !prompts[0].echo
                            && prompts[0].prompt.to_lowercase().contains("password");
                        let values = if prompts.is_empty() {
                            vec![]
                        } else if let (true, Some(p)) = (is_password, saved.take()) {
                            vec![p]
                        } else {
                            (env.ask)(Ask {
                                kind: "secret",
                                title: format!("{user}@{}", s.host),
                                message: [name, instructions].join("\n").trim().to_string(),
                                fields: prompts
                                    .into_iter()
                                    .map(|p| Field { label: p.prompt, echo: p.echo })
                                    .collect(),
                                can_remember: false,
                            })
                            .await
                            .ok_or("Accesso annullato")?
                            .values
                        };
                        step = handle
                            .authenticate_keyboard_interactive_respond(values)
                            .await
                            .map_err(err)?;
                    }
                }
            }
        } else {
            break;
        }
    }
    let extra = if notes.is_empty() { String::new() } else { format!(" ({})", notes.join("; ")) };
    Err(format!("Accesso negato per {user}{extra}"))
}

async fn load_key(
    path: &Path,
    saved: Option<String>,
    env: &Env,
    can_remember: bool,
) -> Res<(russh::keys::PrivateKey, Option<String>)> {
    use russh::keys::{load_secret_key, Error};
    let name = path.display();
    match load_secret_key(path, None) {
        Ok(k) => return Ok((k, None)),
        Err(Error::KeyIsEncrypted) => {}
        Err(e) => return Err(format!("Chiave {name} non leggibile: {e}")),
    }
    if let Some(p) = saved {
        if let Ok(k) = load_secret_key(path, Some(&p)) {
            return Ok((k, None));
        }
    }
    for attempt in 0..3 {
        let a = (env.ask)(Ask {
            kind: "secret",
            title: "Chiave protetta".into(),
            message: format!("{name}{}", if attempt > 0 { "\nPassphrase errata, riprova." } else { "" }),
            fields: vec![Field { label: "Passphrase".into(), echo: false }],
            can_remember,
        })
        .await
        .ok_or_else(|| format!("Chiave {name}: passphrase non fornita"))?;
        let pass = a.values.into_iter().next().unwrap_or_default();
        if let Ok(k) = load_secret_key(path, Some(&pass)) {
            return Ok((k, a.remember.then_some(pass)));
        }
    }
    Err(format!("Chiave {name}: passphrase errata"))
}
