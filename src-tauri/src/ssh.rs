//! Connessione SSH: chiavi host, autenticazione, jump host e shell.
//! Non dipende da Tauri: le domande all'utente passano da [`AskFn`].

use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use russh::client::{self, AuthResult, ChannelOpenHandle, KeyboardInteractiveAuthResponse, Msg};
use russh::keys::agent::AgentIdentity;
use russh::keys::{load_openssh_certificate, Algorithm, Certificate, HashAlg, PrivateKeyWithHashAlg, PublicKey};
use russh::{cipher, kex, mac, Channel, ChannelMsg, ChannelOpenFailure, MethodKind, MethodSet};
use russh_sftp::client::SftpSession;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, watch, OnceCell, OwnedMutexGuard, OwnedSemaphorePermit, Semaphore};
use zeroize::Zeroizing;

use crate::agent;
use crate::cert::{self, Signed};
use crate::known::{self, same_kind, Mark};
use crate::line::{Line, Net, Quiet, Watched, EVERY};
use crate::proxy;
use crate::store::Session;
use crate::term::{Flow, Term, TermCmd, TermOut};

pub type Res<T> = Result<T, String>;

/// Inizio dell'errore di un server che non accetta altri canali.
pub const FULL: &str = "Il server non apre un'altra shell";
/// Più lavori di quanti canali apra un server.
const WORKS: u32 = 1024;
/// Il server non esegue il comando: diverso da un server che non risponde.
pub const REFUSED: &str = "Il server ha rifiutato il comando";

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
    /// "hostkey", "hostchange", "secret", "command", "admin", "certificate" oppure "open"
    pub kind: &'static str,
    pub title: String,
    pub message: String,
    pub fields: Vec<Field>,
    pub can_remember: bool,
    /// Presente solo per "hostchange".
    pub change: Option<KeyChange>,
}

/// La chiave di un server non è più quella registrata.
#[derive(Clone, Debug, Serialize)]
pub struct KeyChange {
    pub algorithm: String,
    /// Impronte registrate, con la riga di known_hosts.
    pub known: Vec<(usize, String)>,
    pub new: String,
}

/// Un passo dell'accesso: un testo fisso, tradotto dall'interfaccia, e i suoi valori.
#[derive(Clone, Debug, Serialize)]
pub struct Step {
    pub text: &'static str,
    pub values: Vec<String>,
}

#[derive(Clone, Debug, Default, Deserialize)]
pub struct Answer {
    pub values: Vec<String>,
    #[serde(default)]
    pub remember: bool,
}

pub type BoxFut<T> = Pin<Box<dyn Future<Output = T> + Send>>;
pub type AskFn = Arc<dyn Fn(Ask) -> BoxFut<Option<Answer>> + Send + Sync>;
/// Che cosa serve di una voce salvata.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Need {
    Secret,
    /// Il codice a due fattori, se lo dà un gestore di password.
    Code,
}
/// La voce, che cosa serve, e se manca qualcuno che possa sbloccare la cassaforte.
pub type SecretFn = Arc<dyn Fn(String, Need, bool) -> BoxFut<Res<Option<Zeroizing<String>>>> + Send + Sync>;

/// Tutto ciò che la connessione prende dall'ambiente.
#[derive(Clone)]
pub struct Env {
    pub ask: AskFn,
    pub known_hosts: PathBuf,
    pub use_agent: bool,
    /// Avvisi che non interrompono la connessione.
    pub notice: Arc<dyn Fn(String) + Send + Sync>,
    pub mode: Mode,
}

/// In quale circostanza ci si connette. Uno per ogni connessione.
#[derive(Clone, Default)]
pub struct Mode {
    /// Nessuno sta guardando (riconnessione da sola, Flotta): una chiave
    /// cambiata si rifiuta e basta.
    pub automatic: bool,
    /// Nessuno può rispondere alle domande: la cassaforte bloccata resta bloccata.
    pub alone: bool,
    /// Riprende una connessione caduta: vale ciò che è già stato scritto.
    pub again: bool,
    pub typed: Arc<Typed>,
    pub net: Arc<Net>,
    /// Turno tra le riconnessioni; si lascia agli altri quando si aspetta una persona.
    pub slot: Arc<Mutex<Option<OwnedSemaphorePermit>>>,
    /// Domande ancora senza risposta.
    pub asking: Arc<AtomicUsize>,
    /// Programmi approvati per raggiungere i server; vuoto = si chiede sempre.
    pub trusted: PathBuf,
    /// Legge un segreto salvato, nel momento in cui serve.
    pub secrets: Option<SecretFn>,
    /// Autorità di cui fidarsi per TLS; assente = quelle di questo computer.
    pub roots: Option<Arc<rustls::RootCertStore>>,
    /// Racconta ogni passo dell'accesso, solo se la persona lo ha chiesto.
    pub trace: Option<Arc<dyn Fn(Step) + Send + Sync>>,
    /// Un dispositivo di sicurezza aspetta la persona (vero) o ha finito, con l'accesso a cui serve.
    pub touch: Option<Arc<dyn Fn(&str, bool) + Send + Sync>>,
}

/// Finché esiste si sta aspettando una persona, non il server.
pub(crate) struct Pause(Arc<AtomicUsize>);

impl Drop for Pause {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Mode {
    pub(crate) fn pause(&self) -> Pause {
        self.slot.lock().unwrap().take();
        self.asking.fetch_add(1, Ordering::SeqCst);
        Pause(self.asking.clone())
    }
}

impl Env {
    /// Nel registro va soltanto il testo; i valori si vedono solo a schermo.
    fn step(&self, text: &'static str, values: &[&dyn std::fmt::Display]) {
        if let Some(trace) = &self.mode.trace {
            crate::diary::note(text);
            trace(Step { text, values: values.iter().map(|v| v.to_string()).collect() });
        }
    }

    async fn read(&self, id: &str, need: Need) -> Option<String> {
        let f = self.mode.secrets.clone().filter(|_| !id.is_empty())?;
        // Può aspettare che la persona sblocchi la cassaforte o il gestore di password.
        let _pause = self.mode.pause();
        match f(id.into(), need, self.mode.alone).await {
            Ok(s) => s.map(|s| s.to_string()),
            // Si può ancora scrivere a mano, ma si deve sapere perché. Da soli lo dirà la domanda senza risposta.
            Err(e) => {
                if !self.mode.alone {
                    (self.notice)(e);
                }
                None
            }
        }
    }

    pub(crate) async fn saved(&self, id: &str) -> Option<String> {
        self.read(id, Need::Secret).await
    }

    pub(crate) fn recall(&self, what: String) -> Recall {
        Recall::new(&self.mode, what)
    }

    pub(crate) async fn ask(&self, ask: Ask) -> Option<Answer> {
        let _pause = self.mode.pause();
        (self.ask)(ask).await
    }
}

#[derive(Default)]
struct Cell {
    value: Mutex<Option<String>>,
    turn: Arc<tokio::sync::Mutex<()>>,
}

/// Password e passphrase scritte a mano e accettate. Restano solo in memoria,
/// per non chiederle di nuovo quando cade la linea.
#[derive(Default)]
pub struct Typed {
    cells: Mutex<HashMap<String, Arc<Cell>>>,
    /// Quelle che i luoghi aperti usano a ogni richiesta.
    held: Mutex<Vec<Weak<Held>>>,
}

impl Typed {
    pub fn clear(&self) {
        self.cells.lock().unwrap().clear();
    }

    /// Tutte, per coprirle dove non devono comparire.
    pub(crate) fn all(&self) -> Vec<Zeroizing<String>> {
        self.cells.lock().unwrap().values().filter_map(|c| c.value.lock().unwrap().clone().map(Zeroizing::new)).collect()
    }

    /// La cassaforte si è bloccata: non resta niente, nemmeno per ciò che è aperto.
    pub fn lock(&self) {
        self.clear();
        self.held.lock().unwrap().retain(|h| h.upgrade().inspect(|h| h.forget()).is_some());
    }

    pub(crate) fn hold(&self) -> Arc<Held> {
        let h = Arc::<Held>::default();
        let mut all = self.held.lock().unwrap();
        all.retain(|h| h.strong_count() > 0);
        all.push(Arc::downgrade(&h));
        h
    }
}

/// La password, o la chiave segreta, di un luogo di soli file: serve a ogni richiesta o collegamento,
/// quindi resta in memoria finché è aperto o finché si blocca la cassaforte.
#[derive(Default)]
pub(crate) struct Held {
    value: Mutex<Option<Zeroizing<String>>>,
    /// Quante volte è stata dimenticata: ciò che si leggeva intanto non va più tenuto.
    times: AtomicUsize,
    /// Una lettura, e una domanda, per volta.
    pub turn: tokio::sync::Mutex<()>,
}

impl Held {
    pub fn get(&self) -> Option<Zeroizing<String>> {
        self.value.lock().unwrap().clone()
    }

    pub fn times(&self) -> usize {
        self.times.load(Ordering::SeqCst)
    }

    /// `times`: quello di prima di leggerla.
    pub fn set(&self, times: usize, secret: &str) {
        let mut v = self.value.lock().unwrap();
        *v = (times == self.times()).then(|| Zeroizing::new(secret.into()));
    }

    pub fn forget(&self) {
        let mut v = self.value.lock().unwrap();
        self.times.fetch_add(1, Ordering::SeqCst);
        *v = None;
    }
}

/// Ciò che è già stato scritto per un accesso, durante una connessione.
pub(crate) struct Recall {
    mode: Mode,
    cell: Arc<Cell>,
    tried: Option<String>,
    turn: Option<OwnedMutexGuard<()>>,
}

impl Recall {
    fn new(mode: &Mode, what: String) -> Self {
        let cell = mode.typed.cells.lock().unwrap().entry(what).or_default().clone();
        Self { mode: mode.clone(), cell, tried: None, turn: None }
    }

    fn fresh(&mut self) -> Option<String> {
        let v = self.cell.value.lock().unwrap().clone().filter(|v| self.tried.as_ref() != Some(v))?;
        self.tried = Some(v.clone());
        Some(v)
    }

    /// Un segreto non ancora provato. Se manca, una sola scheda per volta lo
    /// chiede: le altre aspettano e usano la sua risposta.
    pub(crate) async fn next(&mut self) -> Option<String> {
        if !self.mode.again {
            return None;
        }
        if let Some(v) = self.fresh() {
            return Some(v);
        }
        if self.turn.is_none() {
            let _pause = self.mode.pause();
            self.turn = Some(self.cell.turn.clone().lock_owned().await);
        }
        self.fresh()
    }

    pub(crate) fn accepted(&self, secret: &str) {
        *self.cell.value.lock().unwrap() = Some(secret.into());
    }
}

/// Un salto della catena.
pub struct Hop {
    pub session: Session,
    /// Un segreto già in mano; altrimenti si legge quando il server lo chiede.
    pub secret: Option<String>,
}

pub type Forwards = Arc<Mutex<HashMap<u32, (String, u16, Arc<crate::tunnel::Traffic>)>>>;

/// Come si è entrati.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Access {
    /// "none", "agent", "key", "password" oppure "interactive"
    pub kind: &'static str,
    /// Nome della chiave.
    pub name: String,
    pub fingerprint: String,
    /// Presente se si è entrati con un certificato.
    pub certificate: Option<Signed>,
}

/// Come è protetta una connessione.
#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Info {
    pub host: String,
    pub port: u16,
    /// Programma che il server dichiara di usare.
    pub server: String,
    pub kex: String,
    pub cipher: String,
    /// Vuoto quando il controllo d'integrità è già nella cifratura.
    pub mac: String,
    pub host_key: String,
    pub fingerprint: String,
    /// Il certificato del server, se è quello che lo ha fatto riconoscere.
    pub certificate: Option<Signed>,
    /// Lo scambio di chiavi resiste anche ai futuri computer quantistici.
    pub quantum: bool,
    /// Compatibilità con i dispositivi vecchi accesa per questa connessione.
    pub legacy: bool,
    /// Metodi deboli davvero in uso.
    pub weak: Vec<String>,
    pub access: Access,
}

/// Metodi che i dispositivi vecchi conoscono e che di solito restano spenti.
/// Vanno in coda: se il server ne ha di migliori si usano quelli.
fn old_methods(p: &mut russh::Preferred) {
    p.kex.to_mut().extend([kex::ECDH_SHA2_NISTP256, kex::ECDH_SHA2_NISTP384, kex::ECDH_SHA2_NISTP521, kex::DH_GEX_SHA1, kex::DH_G14_SHA1, kex::DH_G1_SHA1]);
    p.cipher.to_mut().extend([cipher::AES_128_GCM, cipher::AES_256_CBC, cipher::AES_192_CBC, cipher::AES_128_CBC, cipher::TRIPLE_DES_CBC]);
    p.mac.to_mut().extend([mac::HMAC_SHA1_ETM, mac::HMAC_SHA1]);
}

fn weak(name: &str) -> bool {
    name.ends_with("-sha1") || name.starts_with("hmac-sha1") || name.ends_with("-cbc") || name == "ssh-rsa"
}

pub struct ClientHandler {
    host: String,
    port: u16,
    env: Env,
    failure: Arc<Mutex<Option<String>>>,
    /// Il server ha chiuso di proposito, salutando: non è caduta la linea.
    dismissed: Arc<AtomicBool>,
    forwards: Forwards,
    /// Cookie temporaneo; assente se X11 non è attivo per la sessione.
    x11: Option<String>,
    agent_forward: bool,
    /// Agent da inoltrare: quello scelto, oppure quello trovato durante l'accesso.
    agent: Arc<Mutex<String>>,
    info: Arc<Mutex<Info>>,
}

impl ClientHandler {
    async fn verify(&self, key: &PublicKey, signed: Option<&Certificate>) -> Res<()> {
        let (host, port, file) = (&self.host, self.port, &self.env.known_hosts);
        self.env.step("Chiave del server: {0}, {1}", &[&key.algorithm(), &key.fingerprint(HashAlg::Sha256)]);
        let known = known::lookup(file, host, port)?;
        let is = |k: &PublicKey, other: &PublicKey| k.key_data() == other.key_data();
        let ca = signed.map(cert::authority);
        if let Some(k) = known.iter().find(|k| k.mark == Mark::Revoked && (is(&k.key, key) || ca.as_ref().is_some_and(|c| is(&k.key, c)))) {
            return Err(if is(&k.key, key) {
                format!(
                    "La chiave di {host}:{port} è stata revocata (known_hosts, riga {}): qualcuno potrebbe \
                     averla rubata. Connessione rifiutata. Chiedi a chi gestisce il server.",
                    k.line
                )
            } else {
                format!(
                    "Il certificato di {host}:{port} è firmato da un'autorità revocata (known_hosts, riga {}). \
                     Connessione rifiutata. Chiedi a chi gestisce il server.",
                    k.line
                )
            });
        }
        // Come OpenSSH: un certificato che non convince lascia il posto alla sua chiave nuda.
        let mut wrong = None;
        if let Some((c, k)) = signed.zip(ca.as_ref().and_then(|ca| known::authority(&known, ca))) {
            match cert::host(c, host, cert::now()) {
                Ok(()) => {
                    self.env.step("Il certificato è firmato da un'autorità che conosci (known_hosts, riga {0})", &[&k.line]);
                    self.info.lock().unwrap().certificate = Some(cert::describe(c));
                    return Ok(());
                }
                Err(e) => wrong = Some(e),
            }
        }
        if let Some(k) = known::keys(&known).find(|k| is(&k.key, key)) {
            self.env.step("La conosci già (known_hosts, riga {0})", &[&k.line]);
            return Ok(());
        }
        // Chi si affida a un'autorità non deve decidere a mano su un certificato sbagliato.
        if let Some(e) = wrong {
            return Err(format!("{e}. Il server {host}:{port} non si può riconoscere: connessione rifiutata. Chiedi a chi lo gestisce un certificato nuovo."));
        }
        self.env.step("Non è tra quelle conosciute: serve la tua conferma", &[]);
        let fp = key.fingerprint(HashAlg::Sha256).to_string();
        let mut ask = Ask {
            kind: "hostkey",
            title: format!("Verifica {host}:{port}"),
            message: String::new(),
            fields: vec![],
            can_remember: false,
            change: None,
        };
        let mut old: Vec<_> = known::exact(&known).collect();
        // Al server si chiede prima il tipo già conosciuto: se ne arriva un altro,
        // la chiave conosciuta non c'è più, ed è un cambiamento anche questo.
        if old.iter().any(|k| same_kind(&k.key.algorithm(), &key.algorithm())) {
            old.retain(|k| same_kind(&k.key.algorithm(), &key.algorithm()));
        }
        if let Some(first) = old.first() {
            if self.env.mode.automatic {
                return Err(format!(
                    "ATTENZIONE: la chiave di {host}:{port} è cambiata (known_hosts, riga {}). \
                     Il server potrebbe essere stato reinstallato, oppure qualcuno sta intercettando \
                     la connessione. Nuova impronta: {fp}. Connessione rifiutata: per vedere cosa \
                     controllare, apri tu la connessione in una scheda.",
                    first.line
                ));
            }
            ask.kind = "hostchange";
            ask.title = format!("La chiave di {host}:{port} è cambiata");
            ask.change = Some(KeyChange {
                algorithm: key.algorithm().to_string(),
                known: old.iter().map(|k| (k.line, k.key.fingerprint(HashAlg::Sha256).to_string())).collect(),
                new: fp,
            });
            self.env.ask(ask).await.ok_or("Chiave del server non accettata")?;
            let old: Vec<_> = old.iter().map(|k| k.key.clone()).collect();
            return known::replace(file, host, port, &old, key);
        }
        ask.message = format!(
            "È la prima volta che ti connetti a questo server.\n\n{}\n{fp}\n\nTi fidi di questa chiave?",
            key.algorithm()
        );
        self.env.ask(ask).await.ok_or("Chiave del server non accettata")?;
        known::learn(file, host, port, key)
    }
}

impl client::Handler for ClientHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        presented: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        use russh::keys::PublicKeyOrCertificate as P;
        let (key, signed) = match presented {
            P::PublicKey { key, .. } => (key.clone(), None),
            P::Certificate(c) => (PublicKey::from(c.public_key().clone()), Some(c)),
        };
        self.info.lock().unwrap().fingerprint = key.fingerprint(HashAlg::Sha256).to_string();
        match self.verify(&key, signed).await {
            Ok(()) => Ok(true),
            Err(e) => {
                *self.failure.lock().unwrap() = Some(e);
                Ok(false)
            }
        }
    }

    async fn kex_done(&mut self, _: Option<&[u8]>, n: &russh::Names, session: &mut client::Session) -> Result<(), Self::Error> {
        let text = |a: &str, b: &str| if a == b { a.to_string() } else { format!("{a}, {b}") };
        let mut i = self.info.lock().unwrap();
        i.server = String::from_utf8_lossy(session.remote_sshid()).into_owned();
        i.kex = n.kex.as_ref().into();
        i.host_key = n.key.to_string();
        i.cipher = text(n.client_cipher.as_ref(), n.server_cipher.as_ref());
        let sealed = |c: &str| c.contains("gcm") || c.contains("poly1305");
        i.mac = if sealed(&i.cipher) { String::new() } else { text(n.client_mac.as_ref(), n.server_mac.as_ref()) };
        i.quantum = ["mlkem", "sntrup"].iter().any(|k| i.kex.contains(k));
        i.weak = [&i.kex, &i.host_key, &i.cipher, &i.mac].iter().flat_map(|v| v.split(", ")).filter(|v| weak(v)).map(String::from).collect();
        Ok(())
    }

    async fn disconnected(&mut self, reason: client::DisconnectReason<Self::Error>) -> Result<(), Self::Error> {
        match reason {
            client::DisconnectReason::ReceivedDisconnect(_) => {
                self.dismissed.store(true, Ordering::SeqCst);
                Ok(())
            }
            client::DisconnectReason::Error(e) => Err(e),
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
            let Some((host, port, traffic)) = target else {
                return reply.reject(ChannelOpenFailure::AdministrativelyProhibited).await;
            };
            match TcpStream::connect((host.as_str(), port)).await {
                Ok(tcp) => {
                    let mut tcp = crate::tunnel::Counted::new(tcp, traffic);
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
        let which = self.agent.lock().unwrap().clone();
        tokio::spawn(async move {
            match agent::stream(&which).await {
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

/// La linea verso il server. Un luogo di soli file non ha SSH: ricorda soltanto se è aperta.
pub struct Link {
    ssh: Option<client::Handle<ClientHandler>>,
    shut: watch::Sender<bool>,
    /// Chi, in un luogo di soli file, ha ancora qualcosa da sistemare sul server.
    turns: watch::Sender<()>,
}

/// Finché esiste, chi chiude il luogo aspetta. Poco: vedi [`Link::leave`].
pub(crate) type Turn = watch::Receiver<()>;

impl Link {
    fn new(ssh: Option<client::Handle<ClientHandler>>) -> Arc<Self> {
        Arc::new(Link { ssh, shut: watch::Sender::new(false), turns: watch::Sender::new(()) })
    }

    /// Senza SSH non ci sono canali: è come un server che li rifiuta tutti.
    fn ssh(&self) -> Result<&client::Handle<ClientHandler>, russh::Error> {
        self.ssh.as_ref().ok_or(russh::Error::ChannelOpenFailure(ChannelOpenFailure::AdministrativelyProhibited))
    }

    pub fn is_closed(&self) -> bool {
        self.ssh.as_ref().map_or_else(|| *self.shut.borrow(), |h| h.is_closed())
    }

    /// Chiude un luogo di soli file: ciò che è in viaggio si ferma.
    pub(crate) fn shut(&self) {
        self.shut.send_replace(true);
    }

    pub(crate) fn turn(&self) -> Turn {
        self.turns.subscribe()
    }

    /// Finisce quando il luogo si chiude.
    pub(crate) async fn ended(&self) {
        let _ = self.shut.subscribe().wait_for(|c| *c).await;
    }

    pub async fn channel_open_session(&self) -> Result<Channel<Msg>, russh::Error> {
        self.ssh()?.channel_open_session().await
    }

    pub async fn channel_open_direct_tcpip(&self, host: impl Into<String>, port: u32, from: &str, from_port: u32) -> Result<Channel<Msg>, russh::Error> {
        self.ssh()?.channel_open_direct_tcpip(host, port, from, from_port).await
    }

    pub async fn channel_open_direct_streamlocal(&self, path: String) -> Result<Channel<Msg>, russh::Error> {
        self.ssh()?.channel_open_direct_streamlocal(path).await
    }

    pub async fn tcpip_forward(&self, address: &str, port: u32) -> Result<u32, russh::Error> {
        self.ssh()?.tcpip_forward(address, port).await
    }

    pub async fn cancel_tcpip_forward(&self, address: &str, port: u32) -> Result<(), russh::Error> {
        self.ssh()?.cancel_tcpip_forward(address, port).await
    }

    pub async fn send_keepalive(&self, want_reply: bool) -> Result<(), russh::Error> {
        self.ssh()?.send_keepalive(want_reply).await
    }

    async fn leave(&self) {
        match &self.ssh {
            Some(h) => drop(h.disconnect(russh::Disconnect::ByApplication, "", "").await),
            None => {
                self.shut();
                let _ = tokio::time::timeout(Duration::from_secs(3), self.turns.closed()).await;
            }
        }
    }
}

pub struct Conn {
    pub handle: Arc<Link>,
    /// Un luogo di soli file, e che cosa sa fare; assente per un server SSH.
    pub place: Option<crate::place::Can>,
    pub forwards: Forwards,
    pub line: Arc<Line>,
    /// Secondi tra un controllo della linea e l'altro.
    pub every: u32,
    sftp: OnceCell<SftpSession>,
    /// Il server non offre SFTP: ai file pensa la sua shell.
    by_shell: AtomicBool,
    shell_ok: OnceCell<bool>,
    rename_ok: OnceCell<bool>,
    /// Tiene vivo il jump host finché serve.
    parent: Option<Arc<Conn>>,
    x11: Option<String>,
    agent_forward: bool,
    term_type: String,
    env_vars: Vec<String>,
    pub(crate) notice: Arc<dyn Fn(String) + Send + Sync>,
    /// Dove tenere le versioni precedenti dei file sostituiti; senza, non si conservano.
    pub past: std::sync::OnceLock<crate::past::Past>,
    /// Le variabili rifiutate si segnalano una volta, non a ogni pannello.
    warned: AtomicBool,
    /// Ha già accettato almeno un canale.
    used: AtomicBool,
    /// Lavori in corso, un posto ciascuno: chi vuole chiuderla con calma li chiede tutti.
    work: Arc<Semaphore>,
    /// Segreto da salvare perché l'utente ha scelto "ricorda".
    pub remember: Mutex<Vec<(String, String)>>,
    pub admin: crate::admin::Admin,
    info: Arc<Mutex<Info>>,
}

impl Conn {
    /// Chiude tutta la catena senza aspettare risposte.
    pub fn cut(&self) {
        self.line.cut();
        if self.place.is_some() {
            self.handle.shut();
        }
        if let Some(p) = &self.parent {
            p.cut();
        }
    }

    /// Come è protetto ogni salto, dal primo jump host alla destinazione.
    pub fn info(&self) -> Vec<Info> {
        let mut v = self.parent.as_ref().map_or(vec![], |p| p.info());
        v.push(self.info.lock().unwrap().clone());
        v
    }

    /// Un indirizzo usato dalla catena non è più di questo computer.
    pub fn gone(&self) -> bool {
        self.line.gone() || self.parent.as_ref().is_some_and(|p| p.gone())
    }

    pub async fn sftp(&self) -> Res<&SftpSession> {
        self.sftp
            .get_or_try_init(|| async {
                let cfg = russh_sftp::client::Config {
                    request_timeout_secs: 30,
                    // Con 40 ms di distanza, 16 pacchetti alla volta sono al massimo 13 MB/s.
                    max_concurrent_writes: 32,
                    ..Default::default()
                };
                let mut ch = self.channel().await?;
                ch.request_subsystem(true, "sftp").await.map_err(err)?;
                // Chi non ce l'ha può rifiutarlo lasciando aperto il canale: nessuno risponderebbe.
                let answer = tokio::time::timeout(Duration::from_secs(30), async {
                    loop {
                        match ch.wait().await {
                            Some(ChannelMsg::Success) => return true,
                            Some(ChannelMsg::Failure) | None => return false,
                            _ => {}
                        }
                    }
                });
                let e = if answer.await.unwrap_or(false) {
                    match SftpSession::new_with_config(ch.into_stream(), cfg.clone()).await {
                        Ok(s) => return Ok(s),
                        Err(e) => err(e),
                    }
                } else {
                    "il server lo ha rifiutato".into()
                };
                let shell = if self.handle.is_closed() { None } else { crate::shell::Shell::new(self.handle.clone()).await };
                let shell = shell.ok_or_else(|| format!("SFTP non disponibile: {e}"))?;
                self.by_shell.store(true, Ordering::Relaxed);
                // Ogni file è un flusso solo: tante richieste insieme non lo fanno andare prima.
                let cfg = russh_sftp::client::Config { max_concurrent_reads: 4, max_concurrent_writes: 8, ..cfg };
                SftpSession::new_with_config(crate::place::serve(shell, None), cfg).await.map_err(|e| format!("SFTP non disponibile: {e}"))
            })
            .await
    }

    /// I file passano dalla shell, perché il server non offre SFTP.
    pub fn by_shell(&self) -> bool {
        self.by_shell.load(Ordering::Relaxed)
    }

    /// Il server esegue comandi, e non soltanto SFTP? Si chiede una volta per connessione.
    pub async fn has_shell(&self) -> bool {
        // Conta la risposta: un account solo SFTP può accettare il comando e ignorarlo, o ripeterlo
        // in un errore. Su due righe come gli script veri, che csh non accetta.
        *self.shell_ok.get_or_init(|| async { self.script("x=s\necho \"@${x}i\"", 5).await.is_ok_and(|(out, _)| out.lines().any(|l| l.trim() == "@si")) }).await
    }

    /// Il server sa sostituire un file rinominandone un altro? Si prova con un nome che non esiste.
    pub async fn has_rename(&self) -> Res<bool> {
        self.rename_ok
            .get_or_try_init(|| async {
                let no = format!("{}{}", crate::put::DRAFT, uuid::Uuid::new_v4().simple());
                match self.sftp().await?.posix_rename(no.as_str(), no.as_str()).await {
                    Ok(ok) => Ok(ok),
                    Err(russh_sftp::client::error::Error::Status(_)) => Ok(true),
                    Err(e) => Err(err(e)),
                }
            })
            .await
            .copied()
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
        let mut ch = self.channel().await?;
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
                ChannelMsg::Failure => return Err(REFUSED.into()),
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

    /// Chiede le variabili della sessione. Quasi tutti i server ne accettano
    /// poche (`AcceptEnv`) e rifiutano le altre: va detto, non è un errore.
    async fn set_env(&self, ch: &mut Channel<Msg>) -> Res<()> {
        let mut refused = vec![];
        for (name, value) in self.env_vars.iter().filter_map(|v| v.split_once('=')) {
            ch.set_env(true, name, value).await.map_err(err)?;
            let reply = async {
                loop {
                    match ch.wait().await {
                        Some(ChannelMsg::Success) => return true,
                        Some(ChannelMsg::Failure) | None => return false,
                        _ => {}
                    }
                }
            };
            match tokio::time::timeout(Duration::from_secs(5), reply).await {
                Ok(true) => {}
                Ok(false) => refused.push(name),
                // Un server che non risponde non risponderà neanche alle altre.
                Err(_) => {
                    refused.push(name);
                    break;
                }
            }
        }
        if !refused.is_empty() && !self.warned.swap(true, Ordering::SeqCst) {
            (self.notice)(format!("Variabili non accettate dal server: {}. Vanno permesse con AcceptEnv in sshd_config.", refused.join(", ")));
        }
        Ok(())
    }

    /// Apre una shell interattiva; più shell condividono la stessa connessione.
    pub async fn shell(&self, cols: u32, rows: u32, out: impl Fn(TermOut) + Send + 'static) -> Res<Term> {
        self.terminal(None, cols, rows, out).await
    }

    /// Una shell che continua sul server anche senza linea. Il secondo valore dice
    /// se era già aperta; `None`: manca tmux, ed è una shell come le altre.
    pub async fn shell_kept(&self, name: &str, cols: u32, rows: u32, out: impl Fn(TermOut) + Send + 'static) -> Res<(Term, Option<bool>)> {
        let there = crate::keep::there(self, name).await?;
        let command = there.map(|_| crate::keep::open(name, &self.env_vars)).transpose()?;
        Ok((self.terminal(command, cols, rows, out).await?, there))
    }

    pub async fn channel(&self) -> Res<Channel<Msg>> {
        let ch = self.handle.channel_open_session().await.map_err(|e| match e {
            russh::Error::ChannelOpenFailure(_) => format!("{FULL} ({e}). Potrebbe limitarne il numero con MaxSessions."),
            _ => crate::fleet::LOST.into(),
        })?;
        self.used.store(true, Ordering::Relaxed);
        Ok(ch)
    }

    pub(crate) fn used(&self) -> bool {
        self.used.load(Ordering::Relaxed)
    }

    /// Finché si tiene il risultato, [`retire`](Self::retire) aspetta.
    pub(crate) fn working(&self) -> Res<OwnedSemaphorePermit> {
        self.work.clone().try_acquire_owned().map_err(|_| crate::fleet::LOST.into())
    }

    /// Si chiude appena finisce ciò che sta facendo: non prende altri lavori.
    pub(crate) fn retired(&self) -> bool {
        self.work.available_permits() == 0
    }

    /// Chiude quando finiscono i lavori in corso; altri non ne partono più.
    pub(crate) async fn retire(&self) {
        if let Ok(all) = self.work.acquire_many(WORKS).await {
            all.forget();
        }
        self.disconnect().await;
    }

    async fn terminal(&self, command: Option<String>, cols: u32, rows: u32, out: impl Fn(TermOut) + Send + 'static) -> Res<Term> {
        let mut ch = self.channel().await?;
        ch.request_pty(false, self.term_type.as_str(), cols, rows, 0, 0, &[])
            .await
            .map_err(err)?;
        // Nelle shell che continuano le variabili sono già nel comando.
        if command.is_none() {
            self.set_env(&mut ch).await?;
        }
        if let Some(cookie) = &self.x11 {
            ch.request_x11(false, false, crate::x11::PROTOCOL, cookie.as_str(), 0)
                .await
                .map_err(err)?;
        }
        if self.agent_forward {
            ch.agent_forward(false).await.map_err(err)?;
        }
        let kept = command.is_some();
        match command {
            Some(c) => ch.exec(true, c).await,
            None => ch.request_shell(true).await,
        }
        .map_err(err)?;

        let (mut read, write) = ch.split();
        let (tx, mut rx) = mpsc::unbounded_channel();
        let flow = Arc::new(Flow::default());
        let (start, mut ready) = tokio::sync::oneshot::channel::<()>();
        let mut start = kept.then_some(start);

        tokio::spawn(async move {
            // Ciò che si scrive prima che tmux sia pronto si tiene da parte: lui lo butterebbe via.
            let (mut early, mut holding) = (vec![], kept);
            let patience = tokio::time::sleep(std::time::Duration::from_secs(15));
            tokio::pin!(patience);
            loop {
                let cmd = tokio::select! {
                    biased;
                    _ = async { tokio::select! { _ = &mut ready => {} _ = &mut patience => {} } }, if holding => {
                        holding = false;
                        if early.is_empty() { continue }
                        TermCmd::Data(std::mem::take(&mut early))
                    }
                    cmd = rx.recv() => match cmd { Some(c) => c, None => break },
                };
                let sent = match cmd {
                    TermCmd::Data(d) if holding => {
                        early.extend(d);
                        continue;
                    }
                    TermCmd::Data(d) => write.data_bytes(d).await,
                    TermCmd::Resize(c, r) => write.window_change(c, r, 0, 0).await,
                    TermCmd::Serial(..) => continue,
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
            let mut watch = crate::keep::Watch::default();
            loop {
                f.ready().await;
                match read.wait().await {
                    Some(ChannelMsg::Data { data }) | Some(ChannelMsg::ExtendedData { data, .. }) => {
                        if start.is_some() && watch.ready(&data) {
                            let _ = start.take().map(|s| s.send(()));
                        }
                        f.sent(data.len());
                        out(TermOut::Data(data.to_vec()));
                    }
                    Some(ChannelMsg::ExitStatus { exit_status: crate::keep::ELSEWHERE }) if kept => {
                        reason = "Terminale aperto altrove: il lavoro continua sul server".into();
                        ended = true;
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
        self.admin.forget();
        self.handle.leave().await;
        if let Some(p) = &self.parent {
            Box::pin(p.disconnect()).await;
        }
    }
}

/// Connette attraverso tutti i salti; l'ultimo è la destinazione.
pub async fn connect(hops: Vec<Hop>, env: Env) -> Res<Arc<Conn>> {
    let slot = env.mode.slot.clone();
    let result = connect_all(hops, env).await;
    // La connessione conserva `env`: senza questo terrebbe il turno finché è aperta.
    slot.lock().unwrap().take();
    result
}

async fn connect_all(hops: Vec<Hop>, env: Env) -> Res<Arc<Conn>> {
    let mut current: Option<Arc<Conn>> = None;
    let ways: Vec<String> = (1..=hops.len()).map(|n| crate::past::address(&hops[..n])).collect();
    for (hop, way) in hops.into_iter().zip(ways) {
        let label = format!("{}:{}", hop.session.host, hop.session.port);
        let next = match hop.session.protocol.as_str() {
            "s3" => crate::s3::open(&hop.session, &way, hop.secret, current.clone(), &env).await,
            "webdav" => crate::dav::open(&hop.session, &way, hop.secret, current.clone(), &env).await,
            "ftp" => crate::ftp::open(&hop.session, &way, hop.secret, current.clone(), &env).await,
            _ => connect_one(hop, &way, current.clone(), &env).await.map(Arc::new),
        };
        match next.map_err(|e| format!("{label}: {e}")) {
            Ok(c) => current = Some(c),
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

async fn connect_one(hop: Hop, way: &str, parent: Option<Arc<Conn>>, env: &Env) -> Res<Conn> {
    let s = &hop.session;
    let every = if s.keepalive == 0 { EVERY } else { s.keepalive.clamp(5, 300) };
    let mut config = client::Config::default();
    config.keepalive_interval = Some(Duration::from_secs(every.into()));
    config.nodelay = true;
    // Come OpenSSH: preferisci il tipo di chiave già registrato per questo host.
    let known = known::lookup(&env.known_hosts, &s.host, s.port)?;
    let mut algs = config.preferred.key.to_vec();
    let has = |a: &Algorithm| known::keys(&known).any(|k| same_kind(&k.key.algorithm(), a));
    algs.sort_by_key(|a| !has(a));
    // I certificati si chiedono solo se known_hosts sa giudicarli. Con la sola revoca di
    // un'autorità restano davanti le chiavi già conosciute.
    if known.iter().any(|k| k.mark != Mark::Host) {
        let all = known.iter().any(|k| k.mark == Mark::Authority) || !algs.iter().any(has);
        config.preferred.host_key_certificates = algs.iter().filter(|a| all || has(a)).cloned().collect::<Vec<_>>().into();
    }
    config.preferred.key = algs.into();

    if s.legacy {
        old_methods(&mut config.preferred);
        config.gex = client::GexParams::new(2048, 2048, 8192).map_err(err)?;
    }

    let info = Arc::new(Mutex::new(Info { host: s.host.clone(), port: s.port, legacy: s.legacy, ..Default::default() }));
    let failure = Arc::new(Mutex::new(None));
    let dismissed = Arc::new(AtomicBool::new(false));
    let forwards = Forwards::default();
    let agent = Arc::new(Mutex::new(s.agent.clone()));
    let x11 = s.x11.then(crate::x11::new_cookie);
    let handler = ClientHandler {
        host: s.host.clone(),
        port: s.port,
        env: env.clone(),
        failure: failure.clone(),
        dismissed: dismissed.clone(),
        forwards: forwards.clone(),
        x11: x11.clone(),
        agent_forward: s.agent_forward,
        agent: agent.clone(),
        info: info.clone(),
    };
    let mut keep = None;
    let mut said = None;
    let proxied = parent.is_none() && matches!(s.proxy.kind.as_str(), "socks5" | "http" | "command");
    let (stream, local): (Box<dyn Stream>, _) = match &parent {
        Some(p) => {
            env.step("Raggiungo {0}:{1} passando dal server precedente", &[&s.host, &s.port]);
            let ch = p
                .handle
                .channel_open_direct_tcpip(s.host.clone(), s.port as u32, "127.0.0.1", 0)
                .await
                .map_err(|e| format!("Il jump host non riesce a raggiungerlo: {e}"))?;
            (Box::new(ch.into_stream()), None)
        }
        None if s.proxy.kind == "command" => {
            env.step("Raggiungo {0}:{1} con un programma di questo computer", &[&s.host, &s.port]);
            let (stream, errors) = proxy::command(s, env).await?;
            said = Some(errors);
            (Box::new(stream), None)
        }
        None if proxied => {
            env.step("Contatto il proxy {0}:{1}", &[&s.proxy.host, &s.proxy.port]);
            let (tcp, password) = proxy::dial(&s.proxy, &s.host, s.port, env).await?;
            keep = password;
            let local = tcp.local_addr().ok();
            (Box::new(tcp), local)
        }
        None => {
            env.step("Contatto {0}:{1}", &[&s.host, &s.port]);
            let tcp = tokio::time::timeout(Duration::from_secs(15), env.mode.net.dial(&s.host, s.port))
                .await
                .map_err(|_| "Tempo scaduto: il server non risponde".to_string())?
                .map_err(err)?;
            let _ = tcp.set_nodelay(true);
            let local = tcp.local_addr().ok();
            (Box::new(tcp), local)
        }
    };
    let (stream, line) = Watched::new(stream, local);
    let enter = async {
        env.step("Collegato: ci accordiamo sulla cifratura", &[]);
        let mut handle = match client::connect_stream(Arc::new(config), stream, handler).await {
            Ok(h) => h,
            Err(e) => {
                let known = failure.lock().unwrap().take();
                // Metodi incompatibili: il server ha risposto, il proxy non c'entra.
                let answered = matches!(e, russh::Error::NoCommonAlgo { .. });
                return Err(match (known, &mut said) {
                    (Some(e), _) => e,
                    (None, Some(said)) if !answered => proxy::blame(said).await,
                    (None, _) if proxied && !answered => format!("Il proxy funziona, ma il server non risponde: {e}"),
                    _ => err(e),
                });
            }
        };
        env.step("Canale cifrato aperto: accedo come {0}", &[&s.user]);
        let remember = authenticate(&mut handle, &hop, way, env, &info, &agent, &dismissed).await?;
        env.step("Accesso riuscito", &[]);
        Ok((handle, remember))
    };
    let (handle, remember) = tokio::select! {
        r = enter => r,
        _ = stuck(&line, &env.mode) => {
            line.cut();
            Err("Tempo scaduto: il server non risponde".to_string())
        }
    }?;
    Ok(Conn {
        handle: Link::new(Some(handle)),
        place: None,
        forwards,
        line,
        every,
        sftp: OnceCell::new(),
        by_shell: AtomicBool::new(false),
        shell_ok: OnceCell::new(),
        rename_ok: OnceCell::new(),
        parent,
        x11,
        agent_forward: s.agent_forward,
        term_type: s.terminal().into(),
        env_vars: s.env_vars.clone(),
        notice: env.notice.clone(),
        past: Default::default(),
        warned: AtomicBool::new(false),
        used: AtomicBool::new(false),
        work: Arc::new(Semaphore::new(WORKS as usize)),
        remember: Mutex::new(remember.into_iter().chain(keep).collect()),
        admin: crate::admin::Admin::new(env.ask.clone()),
        info,
    })
}

/// Una connessione verso un luogo di soli file: `make` lo prepara, conoscendo la linea che lo ferma.
/// `secrets`: password da conservare, se la persona lo ha chiesto.
pub(crate) async fn place<P: crate::place::Place>(s: &Session, parent: Option<Arc<Conn>>, env: &Env, handle: Arc<Link>, place: P, can: crate::place::Can, secrets: Vec<(String, String)>) -> Res<Arc<Conn>> {
    // Le attese le decide il luogo, che risponde sempre: spostare un file grande può volerci molto.
    let cfg = russh_sftp::client::Config { request_timeout_secs: PATIENT, max_concurrent_reads: 4, max_concurrent_writes: 8, ..Default::default() };
    let sftp = SftpSession::new_with_config(crate::place::serve(place, Some(handle.clone())), cfg).await.map_err(err)?;
    let info = Info { host: s.host.clone(), port: s.port, ..Default::default() };
    Ok(Arc::new(Conn {
        handle,
        place: Some(can),
        forwards: Default::default(),
        line: Default::default(),
        every: EVERY,
        sftp: OnceCell::new_with(Some(sftp)),
        by_shell: AtomicBool::new(false),
        shell_ok: OnceCell::new_with(Some(false)),
        rename_ok: OnceCell::new_with(Some(true)),
        parent,
        x11: None,
        agent_forward: false,
        term_type: String::new(),
        env_vars: vec![],
        notice: env.notice.clone(),
        past: Default::default(),
        warned: AtomicBool::new(false),
        used: AtomicBool::new(false),
        work: Arc::new(Semaphore::new(WORKS as usize)),
        remember: Mutex::new(secrets),
        admin: crate::admin::Admin::new(env.ask.clone()),
        info: Arc::new(Mutex::new(info)),
    }))
}

/// Secondi: praticamente per sempre.
const PATIENT: u64 = 7 * 86_400;

/// Una linea per un luogo di soli file, ancora da raggiungere.
pub(crate) fn line_of_place() -> Arc<Link> {
    Link::new(None)
}

trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

/// Termina se la linea muore durante l'accesso, quando i controlli periodici
/// non ci sono ancora. Due minuti: può servire un'approvazione dal telefono.
async fn stuck(line: &Line, mode: &Mode) {
    let mut news = mode.net.watch();
    let mut quiet = Quiet::default();
    loop {
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(1)) => {}
            _ = news.changed() => if line.gone() { return },
        }
        if mode.asking.load(Ordering::SeqCst) > 0 {
            quiet = Quiet::default();
        } else if quiet.tick(line) > 120 {
            return;
        }
    }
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
    fn names(&self) -> String {
        self.0.iter().map(<&str>::from).collect::<Vec<_>>().join(", ")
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

/// Il segreto salvato: si legge solo se serve davvero, e una volta sola per accesso.
struct Stored<'a> {
    ready: Option<String>,
    id: Option<&'a str>,
}

impl Stored<'_> {
    async fn take(&mut self, env: &Env) -> Option<String> {
        match (self.ready.take(), self.id.take()) {
            (None, Some(id)) => env.saved(id).await,
            (s, _) => s,
        }
    }
}

/// Il server chiede un codice a due fattori?
fn asks_code(prompt: &str) -> bool {
    let p = prompt.to_lowercase();
    ["verification", "one-time", "otp", "passcode", "authenticat", "token", "2fa", "two-factor", "codice"].iter().any(|w| p.contains(w))
}

/// Il modo provato va bene, ma il server ne vuole anche un altro.
fn partial(r: &AuthResult) -> bool {
    matches!(r, AuthResult::Failure { partial_success: true, .. })
}

/// Restituisce `(voce del portachiavi, segreto)` se l'utente vuole ricordarlo.
async fn authenticate(
    handle: &mut client::Handle<ClientHandler>,
    hop: &Hop,
    way: &str,
    env: &Env,
    info: &Mutex<Info>,
    used: &Mutex<String>,
    dismissed: &AtomicBool,
) -> Res<Option<(String, String)>> {
    let s = &hop.session;
    // La libreria risponde "rifiutato" anche quando cade la linea: dirlo così
    // fermerebbe la riconnessione.
    let dropped = |h: &client::Handle<ClientHandler>| {
        if h.is_closed() && !dismissed.load(Ordering::SeqCst) { Err("Connessione interrotta durante l'accesso") } else { Ok(()) }
    };
    // L'ultimo modo provato è quello che ha aperto la porta.
    let trying = |kind, name: &str, fingerprint: String, c: Option<&Certificate>| {
        info.lock().unwrap().access = Access { kind, name: name.into(), fingerprint, certificate: c.map(cert::describe) };
    };
    trying("none", "", String::new(), None);
    let user = s.user.as_str();
    let secret_id = s.secret_id();
    let can_remember = !secret_id.is_empty();
    let mut methods = Methods(MethodSet::empty());
    if methods.update(handle.authenticate_none(user).await.map_err(err)?) {
        return Ok(None);
    }
    env.step("Metodi accettati dal server: {0}", &[&methods.names()]);
    let mut remember = None;
    let mut notes: Vec<String> = vec![];

    if s.auth != "password" && methods.has(MethodKind::PublicKey) {
        let rsa = handle.best_supported_rsa_hash().await.map_err(err)?.flatten();

        // Il certificato firma una chiave precisa: vale solo con quella.
        let given = match s.certificate.as_str() {
            "" => None,
            c => Some(load_openssh_certificate(expand_home(c)).map_err(|e| format!("Certificato {c} non leggibile: {e}"))?),
        };
        let print = |k: &PublicKey| k.fingerprint(HashAlg::Sha256).to_string();
        let certified = |c: &Certificate| print(&PublicKey::from(c.public_key().clone()));
        // Come OpenSSH: un file .pub indica quale chiave dell'agent usare.
        let public = (s.auth == "key").then(|| expand_home(&s.key_path)).and_then(|p| russh::keys::load_public_key(&p).ok().or_else(|| crate::keys::device_public(&p)));
        let only = match (&public, s.auth.as_str()) {
            (Some(k), _) => print(k),
            (None, "agent") => s.agent_key.clone(),
            _ => String::new(),
        };
        // Chi ha scelto l'agent vuole quello: se manca bisogna dirlo.
        let must = s.auth == "agent" || public.is_some();
        // Il segreto di queste chiavi sta nel dispositivo: il file non basta per firmare.
        let device = public.as_ref().is_some_and(|k| agent::on_device(&k.algorithm()));

        if must || s.auth == "auto" && s.agent != "none" && (env.use_agent || !s.agent.is_empty()) {
            let found = {
                // Può aspettare che la persona sblocchi il gestore di password.
                let _pause = env.mode.pause();
                agent::open(&s.agent, &only).await
            };
            if must && found.is_none() {
                return Err(if device {
                    "Questa chiave sta in un dispositivo di sicurezza, e Shellhen la usa tramite l'agent SSH: aggiungila con ssh-add, poi riprova".into()
                } else if only.is_empty() {
                    "Nessuna chiave dall'agent SSH: apri o sblocca il programma che le conserva".into()
                } else {
                    "La chiave scelta non è nell'agent SSH: apri o sblocca il programma che la conserva, oppure scegline un'altra".into()
                });
            }
            if let Some((which, mut agent, ids)) = found {
                *used.lock().unwrap() = which;
                if given.as_ref().is_some_and(|c| !ids.iter().any(|i| print(&i.public_key()) == certified(c))) {
                    notes.push("Il certificato è di un'altra chiave".into());
                }
                for id in ids {
                    let key = id.public_key().into_owned();
                    env.step("Provo la chiave {0} dell'agent: {1}", &[&key.algorithm(), &print(&key)]);
                    let hash = matches!(key.algorithm(), Algorithm::Rsa { .. }).then_some(rsa).flatten();
                    let signed = match &id {
                        AgentIdentity::Certificate { certificate, .. } => Some(certificate),
                        _ => given.as_ref().filter(|c| certified(c) == print(&key)),
                    };
                    // Scaduto non serve: resta la chiave.
                    let signed = signed.filter(|c| cert::user(c, &key, cert::now()).map_err(|e| notes.push(e)).is_ok());
                    trying("agent", agent::comment(&id), print(&key), signed);
                    let device = agent::on_device(&key.algorithm());
                    let mut signer = agent::Signer { agent: &mut agent, mode: &env.mode, who: format!("{user}@{}", s.host), device };
                    let result = match signed {
                        Some(c) => handle.authenticate_certificate_with(user, c.clone(), hash, &mut signer).await,
                        None => handle.authenticate_publickey_with(user, key, hash, &mut signer).await,
                    };
                    match result {
                        Ok(r) => {
                            notes.extend(signed.filter(|_| !partial(&r)).map(|c| cert::refused(c, user)));
                            if methods.update(r) {
                                return Ok(None);
                            }
                            env.step("Non accettata dal server", &[]);
                        }
                        Err(e) if device => {
                            dropped(handle)?;
                            // Scelta apposta: la password chiesta al suo posto confonderebbe.
                            if !only.is_empty() {
                                return Err(agent::UNSIGNED.into());
                            }
                            notes.push(agent::UNSIGNED.into());
                            if !agent::declined(&e) {
                                break;
                            }
                        }
                        Err(e) => notes.push(format!("agent: {e}")),
                    }
                    dropped(handle)?;
                    if handle.is_closed() {
                        return Err(if only.is_empty() {
                            "Il server ha chiuso la connessione: troppe chiavi nell'agent. Modifica la connessione \
                             e in Accesso scegli Agent, poi la chiave giusta."
                        } else {
                            "Il server non accetta la chiave scelta e ha chiuso la connessione"
                        }
                        .into());
                    }
                    if !methods.has(MethodKind::PublicKey) {
                        break;
                    }
                }
            } else {
                env.step("Nessun agent con le chiavi in funzione", &[]);
            }
        }

        let paths: Vec<PathBuf> = if must {
            vec![]
        } else if s.auth == "key" {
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
            env.step("Provo la chiave {0}", &[&path.display()]);
            let own = s.auth == "key";
            let mut stored = Stored { ready: hop.secret.clone().filter(|_| own), id: Some(secret_id.as_str()).filter(|_| own) };
            let (key, keep) = match load_key(&path, &mut stored, env, can_remember && own).await {
                Ok(v) => v,
                Err(e) if s.auth == "key" => return Err(e),
                Err(e) => {
                    env.step("Non si può usare", &[]);
                    notes.push(e);
                    continue;
                }
            };
            let (name, public) = (path.display().to_string(), key.public_key().clone());
            let mark = print(&public);
            let key = PrivateKeyWithHashAlg::new(Arc::new(key), rsa);
            if let Some(k) = keep {
                remember = Some((secret_id.clone(), k));
            }
            // Senza indicazioni vale quello accanto alla chiave, come per OpenSSH.
            let near = given.is_none().then(|| load_openssh_certificate(format!("{name}-cert.pub")).ok()).flatten();
            let signed = given.clone().or(near).filter(|c| cert::user(c, &public, cert::now()).map_err(|e| notes.push(e)).is_ok());
            if let Some(c) = signed {
                trying("key", &name, mark.clone(), Some(&c));
                let r = handle.authenticate_openssh_cert(user, key.clone(), c.clone()).await.map_err(err)?;
                let half = partial(&r);
                if methods.update(r) {
                    return Ok(remember);
                }
                if !half {
                    notes.push(cert::refused(&c, user));
                }
                if !methods.has(MethodKind::PublicKey) {
                    break;
                }
            }
            trying("key", &name, mark, None);
            if methods.update(handle.authenticate_publickey(user, key).await.map_err(err)?) {
                return Ok(remember);
            }
            env.step("Non accettata dal server", &[]);
        }
    }

    // Con una chiave quello salvato è la sua passphrase, non la password.
    let own = s.auth != "key" && s.auth != "agent";
    let mut stored = Stored { ready: hop.secret.clone().filter(|_| own), id: Some(secret_id.as_str()).filter(|_| own) };
    let mut coded = false;
    // Per un'altra strada lo stesso indirizzo può essere un altro computer.
    let mut recall = Recall::new(&env.mode, way.to_string());
    for attempt in 0..4 {
        if handle.is_closed() {
            break;
        }
        if methods.has(MethodKind::Password) {
            env.step("Provo con la password", &[]);
            let (known, typed) = match stored.take(env).await {
                Some(p) => (Some(p), false),
                None => (recall.next().await, true),
            };
            let (pw, keep) = match known {
                Some(p) => (p, false),
                None => {
                    let a = env.ask(Ask {
                        kind: "secret",
                        title: format!("{user}@{}", s.host),
                        message: if attempt == 0 { String::new() } else { "Password non accettata, riprova.".into() },
                        fields: vec![Field { label: "Password".into(), echo: false }],
                        can_remember: can_remember && s.auth != "key" && s.auth != "agent",
                        change: None,
                    })
                    .await
                    .ok_or("Accesso annullato")?;
                    (a.values.into_iter().next().unwrap_or_default(), a.remember)
                }
            };
            trying("password", "", String::new(), None);
            let result = handle.authenticate_password(user, pw.clone()).await.map_err(err)?;
            let partial = partial(&result);
            let ok = methods.update(result);
            if ok || partial {
                // Quella salvata si rilegge ogni volta: non resta in memoria.
                if typed {
                    recall.accepted(&pw);
                }
                if keep {
                    remember = Some((secret_id.clone(), pw));
                }
            }
            if ok {
                return Ok(remember);
            }
            env.step(if partial { "Giusta, ma il server chiede altro" } else { "Non accettata dal server" }, &[]);
        } else if methods.has(MethodKind::KeyboardInteractive) {
            trying("interactive", "", String::new(), None);
            env.step("Il server fa le sue domande", &[]);
            let mut typed: Option<String> = None;
            let mut step = handle
                .authenticate_keyboard_interactive_start(user, None)
                .await
                .map_err(err)?;
            loop {
                match step {
                    KeyboardInteractiveAuthResponse::Success => {
                        if let Some(p) = &typed {
                            recall.accepted(p);
                        }
                        return Ok(remember);
                    }
                    KeyboardInteractiveAuthResponse::Failure { remaining_methods, .. } => {
                        methods.0 = remaining_methods;
                        env.step("Risposte non accettate", &[]);
                        break;
                    }
                    KeyboardInteractiveAuthResponse::InfoRequest { name, instructions, prompts } => {
                        let is_password = prompts.len() == 1
                            && !prompts[0].echo
                            && prompts[0].prompt.to_lowercase().contains("password");
                        let (known, by_hand) = if is_password {
                            match stored.take(env).await {
                                Some(p) => (Some(p), false),
                                None => (recall.next().await, true),
                            }
                        } else if !coded && prompts.len() == 1 && asks_code(&prompts[0].prompt) {
                            // Una volta sola: se è sbagliato lo scrive la persona.
                            coded = true;
                            (env.read(&secret_id, Need::Code).await, false)
                        } else {
                            (None, false)
                        };
                        let values = if prompts.is_empty() {
                            vec![]
                        } else if let Some(p) = known {
                            vec![p]
                        } else {
                            env.ask(Ask {
                                kind: "secret",
                                title: format!("{user}@{}", s.host),
                                message: [name, instructions].join("\n").trim().to_string(),
                                fields: prompts
                                    .into_iter()
                                    .map(|p| Field { label: p.prompt, echo: p.echo })
                                    .collect(),
                                can_remember: false,
                                change: None,
                            })
                            .await
                            .ok_or("Accesso annullato")?
                            .values
                        };
                        if by_hand {
                            typed = values.first().cloned();
                        }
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
    dropped(handle)?;
    let extra = if notes.is_empty() { String::new() } else { format!(" ({})", notes.join("; ")) };
    Err(format!("Accesso negato per {user}{extra}"))
}

async fn load_key(
    path: &Path,
    saved: &mut Stored<'_>,
    env: &Env,
    can_remember: bool,
) -> Res<(russh::keys::PrivateKey, Option<String>)> {
    use russh::keys::{load_secret_key, ssh_key, Error};
    let name = path.display();
    match load_secret_key(path, None) {
        Ok(k) => return Ok((k, None)),
        Err(Error::KeyIsEncrypted) => {}
        // Per i file .ppk di PuTTY la libreria risponde in un altro modo.
        Err(Error::SshKey(ssh_key::Error::Ppk(e))) if format!("{e:?}") == "Encrypted" => {}
        Err(e) => return Err(format!("Chiave {name} non leggibile: {e}")),
    }
    if let Some(p) = saved.take(env).await {
        if let Ok(k) = load_secret_key(path, Some(&p)) {
            return Ok((k, None));
        }
    }
    let mut recall = Recall::new(&env.mode, name.to_string());
    for attempt in 0..3 {
        if let Some(p) = recall.next().await {
            if let Ok(k) = load_secret_key(path, Some(&p)) {
                return Ok((k, None));
            }
        }
        let a = env.ask(Ask {
            kind: "secret",
            title: "Chiave protetta".into(),
            message: format!("{name}{}", if attempt > 0 { "\nPassphrase errata, riprova." } else { "" }),
            fields: vec![Field { label: "Passphrase".into(), echo: false }],
            can_remember,
            change: None,
        })
        .await
        .ok_or_else(|| format!("Chiave {name}: passphrase non fornita"))?;
        let pass = a.values.into_iter().next().unwrap_or_default();
        if let Ok(k) = load_secret_key(path, Some(&pass)) {
            recall.accepted(&pass);
            return Ok((k, a.remember.then_some(pass)));
        }
    }
    Err(format!("Chiave {name}: passphrase errata"))
}
