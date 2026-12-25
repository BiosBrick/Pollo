//! Desktop remoto di Windows (RDP) dentro una scheda. Il protocollo e lo schermo si
//! leggono qui, con IronRDP: alla pagina arrivano solo le zone cambiate, già a colori.
//! Tutto ciò che manda il server è ritenuto ostile: misure, durata e memoria hanno un limite.

use std::collections::VecDeque;
use std::future::Future;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use ironrdp::cliprdr::backend::{ClipboardMessage, CliprdrBackend};
use ironrdp::cliprdr::pdu::{
    ClipboardFormat, ClipboardFormatId, ClipboardGeneralCapabilityFlags, FileContentsRequest, FileContentsResponse,
    FormatDataRequest, FormatDataResponse, LockDataId, OwnedFormatDataResponse,
};
use ironrdp::cliprdr::CliprdrClient;
use ironrdp::connector::connection_activation::ConnectionActivationState;
use ironrdp::connector::sspi::credssp::NStatusCode;
use ironrdp::connector::sspi::generator::NetworkRequest;
use ironrdp::connector::{
    self, ClientConnector, ClientConnectorState, ConnectionOutcome, ConnectionResult, ConnectorError, ConnectorErrorKind,
    ConnectorResult, Credentials, DesktopSize, Sequence,
};
use ironrdp::core::IntoOwned;
use ironrdp::displaycontrol::client::DisplayControlClient;
use ironrdp::displaycontrol::pdu::MonitorLayoutEntry;
use ironrdp::dvc::DrdynvcClient;
use ironrdp::graphics::image_processing::PixelFormat;
use ironrdp::input::{synchronize_event, Database, MouseButton, MousePosition, Operation, Scancode, WheelRotations};
use ironrdp::pdu::gcc::KeyboardType;
use ironrdp::pdu::geometry::{InclusiveRectangle, Rectangle};
use ironrdp::pdu::input::fast_path::FastPathInputEvent;
use ironrdp::pdu::rdp::capability_sets::{InputFlags, MajorPlatformType};
use ironrdp::pdu::rdp::client_info::{CompressionType, PerformanceFlags, TimezoneInfo};
use ironrdp::pdu::rdp::server_error_info::{ErrorInfo, ProtocolIndependentCode};
use ironrdp::pdu::Action;
use ironrdp::session::image::DecodedImage;
use ironrdp::session::{ActiveStage, ActiveStageBuilder, ActiveStageOutput};
use ironrdp_tokio::{FramedWrite, MovableTokioFramed, NetworkClient};
use serde::Deserialize;
use sha2::Digest;
use tokio::sync::{mpsc, oneshot};
use tokio::time::{timeout, Instant};
use tokio_rustls::rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use tokio_rustls::rustls::crypto::{aws_lc_rs, verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use tokio_rustls::rustls::{self, ClientConfig, DigitallySignedStruct, SignatureScheme};
use x509_cert::der::Decode;

use crate::net::Stream;
use crate::ssh::{err, Ask, AskFn, Field, KeyChange, Res};
use crate::wire::{hex, Consents};

/// Lato più lungo e punti in tutto: oltre, lo schermo non serve a nessuno e riempie la memoria.
const SIDE: u16 = 8192;
const AREA: usize = 1 << 24;
/// Zone cambiate tenute separate mentre la pagina è occupata.
const ZONES: usize = 32;
/// Disegni e frecce mandati alla pagina e non ancora mostrati.
const FLYING: u32 = 2;
/// Pezzi di fila senza che lo schermo cambi: un disegno intero sta in molti meno.
const PIECES: u32 = 4096;
/// Testo negli appunti, in un verso o nell'altro.
const CLIP: usize = 4 << 20;
/// La misura della scheda cambia di continuo mentre si trascina un bordo.
const CALM: Duration = Duration::from_millis(300);
const PATIENCE: Duration = Duration::from_secs(30);
/// Quanto si aspetta il testo del server: dopo, sostituirebbe gli appunti di chi sta già facendo altro.
const REPLY: Duration = Duration::from_secs(10);
/// Dopo quanto una richiesta senza risposta si dà per persa.
const LOST: Duration = Duration::from_secs(60);
const SILENT: &str = "Il server non ha dato i suoi appunti";

pub type Saved = Arc<dyn Fn() -> Pin<Box<dyn Future<Output = Option<String>> + Send>> + Send + Sync>;
pub type Remember = Arc<dyn Fn(String) -> Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;
pub type Dial = Arc<dyn Fn() -> Pin<Box<dyn Future<Output = Res<Box<dyn Stream>>> + Send>> + Send + Sync>;

pub struct Setup {
    pub host: String,
    pub port: u16,
    pub user: String,
    /// Legge la password salvata, quando serve: può aspettare lo sblocco della cassaforte o un
    /// gestore di password. Assente per le connessioni non salvate.
    pub saved: Option<Saved>,
    /// Dove ricordarla se la persona lo chiede.
    pub remember: Option<Remember>,
    pub size: (u16, u16),
    /// Disposizione dei tasti dichiarata al server, come la numera Windows.
    pub layout: u32,
    /// I certificati già accettati: vedi [`Consents`].
    pub trusted: PathBuf,
    pub ask: AskFn,
    pub dial: Dial,
}

/// Che cosa arriva alla pagina.
#[derive(Debug, PartialEq)]
pub enum Out {
    Size(u16, u16),
    /// `true` se il server accetta caratteri, non solo tasti.
    Ready(bool),
    /// Zone cambiate, già impacchettate: vedi [`batch`].
    Frame(Vec<u8>),
    /// Freccia del mouse: larghezza, altezza, punta (u16), poi i colori.
    Pointer(Vec<u8>),
    /// "default" oppure "none"
    Cursor(&'static str),
    Clip(String),
    Note(String),
    Exit(String),
}

/// Un gesto della persona, nell'ordine in cui è stato fatto.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Event {
    Key(u16, bool),
    Text(String),
    Move(u16, u16),
    Button(u8, bool),
    /// Verticale e orizzontale, in centoventesimi di scatto.
    Wheel(i16, i16),
    /// Blocco scorrimento, numeri e maiuscole.
    Locks(bool, bool, bool),
    Release,
}

/// Ciò che la pagina chiede al desktop aperto.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Cmd {
    Input(Vec<Event>),
    Size(u16, u16),
    /// La pagina ha mostrato un disegno o una freccia.
    Shown,
    /// Il testo che il server potrà incollare: solo questo, finché non cambia.
    Give(String),
    /// Chiede il testo che il server ha negli appunti.
    Take,
}

/// Finché esiste il desktop resta aperto.
pub struct Desk {
    tx: mpsc::UnboundedSender<Cmd>,
    _open: oneshot::Sender<()>,
}

impl Desk {
    pub fn send(&self, cmd: Cmd) {
        let _ = self.tx.send(cmd);
    }
}

pub fn open(setup: Setup, out: impl Fn(Out) + Send + 'static) -> Res<Desk> {
    let (tx, rx) = mpsc::unbounded_channel();
    let (keep, closed) = oneshot::channel();
    let here = tokio::runtime::Handle::current();
    // Un filo suo: leggere lo schermo è lavoro pesante, e non deve rallentare i terminali.
    std::thread::Builder::new()
        .name("rdp".into())
        .spawn(move || {
            let work = AssertUnwindSafe(|| {
                here.block_on(async {
                    tokio::select! {
                        r = run(setup, rx, &out) => Some(r.unwrap_or_else(|e| e)),
                        _ = closed => None,
                    }
                })
            });
            // Dati che mandano in errore il lettore: cade il desktop, non l'app.
            let why = catch_unwind(work).unwrap_or_else(|_| Some("Il server ha mandato dati che Shellhen non sa leggere".into()));
            if let Some(why) = why {
                out(Out::Exit(why));
            }
        })
        .map_err(err)?;
    Ok(Desk { tx, _open: keep })
}

// ---- certificato ----

/// Il certificato si confronta con quello ricordato dopo la stretta di mano; qui si controlla
/// che il server ne abbia davvero la chiave: altrimenti basterebbe copiarlo.
#[derive(Debug)]
struct Proof(CryptoProvider);

impl ServerCertVerifier for Proof {
    fn verify_server_cert(&self, _: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn verify_tls13_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.0.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

fn tls() -> Res<Arc<ClientConfig>> {
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    if let Some(c) = CONFIG.get() {
        return Ok(c.clone());
    }
    let provider = aws_lc_rs::default_provider();
    let mut config = ClientConfig::builder_with_provider(Arc::new(provider.clone()))
        .with_safe_default_protocol_versions()
        .map_err(err)?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(Proof(provider)))
        .with_no_client_auth();
    // La ripresa salterebbe la prova della chiave, e CredSSP non la prevede.
    config.resumption = rustls::client::Resumption::disabled();
    Ok(CONFIG.get_or_init(|| Arc::new(config)).clone())
}

/// Il sì a un certificato vale per il desktop di quell'indirizzo, non per i suoi file.
fn place(host: &str, port: u16) -> String {
    format!("rdp-cert {}:{port}", host.to_lowercase())
}

/// `true` se è servita una risposta: intanto il server può avere chiuso.
async fn check(setup: &Setup, cert: &[u8], name: &str) -> Res<bool> {
    let print = hex(&sha2::Sha256::digest(cert));
    let place = place(&setup.host, setup.port);
    let trusted = Consents(setup.trusted.clone());
    let old = trusted.get(&place)?;
    if old.as_ref() == Some(&print) {
        return Ok(false);
    }
    let (host, port) = (&setup.host, setup.port);
    // Windows mostra solo questa.
    let short = hex(&sha1::Sha1::digest(cert));
    let ask = match old {
        Some(old) => Ask {
            kind: "hostchange",
            title: format!("Il certificato di {host}:{port} è cambiato"),
            message: String::new(),
            fields: vec![],
            can_remember: false,
            change: Some(KeyChange { algorithm: "x509".into(), known: vec![(0, old)], new: format!("{print}\nSHA-1: {short}") }),
        },
        None => Ask {
            kind: "hostkey",
            title: format!("Verifica {host}:{port}"),
            message: format!("È la prima volta che apri questo desktop. Il computer si presenta come «{name}», con questo certificato:\n\nSHA-256: {print}\nSHA-1: {short}\n\nTi fidi di questo certificato?"),
            fields: vec![],
            can_remember: false,
            change: None,
        },
    };
    (setup.ask)(ask).await.ok_or("Certificato del server non accettato")?;
    trusted.set(&place, &print)?;
    Ok(true)
}

/// Il nome lo sceglie il server: niente a capo o testi lunghi dentro la domanda.
fn plain(name: &str) -> String {
    let mut s: String = name.chars().filter(|c| !c.is_control() && !matches!(c, '«' | '»' | '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}')).take(80).collect();
    if s.trim().is_empty() {
        s = "?".into();
    }
    s
}

// ---- accesso ----

type Framed = MovableTokioFramed<tokio_rustls::client::TlsStream<Box<dyn Stream>>>;

/// Kerberos chiederebbe un indirizzo della rete della persona: si usa solo NTLM.
struct NoNetwork;

impl NetworkClient for NoNetwork {
    async fn send(&mut self, _: &NetworkRequest) -> ConnectorResult<Vec<u8>> {
        Err(ConnectorError::new("rete", ConnectorErrorKind::General))
    }
}

enum Fail {
    /// Utente o password sbagliati: si può richiedere.
    Password,
    Other(String),
}

impl<T: Into<String>> From<T> for Fail {
    fn from(e: T) -> Self {
        Fail::Other(e.into())
    }
}

/// "DOMINIO\utente" diviso; "utente@dominio" resta com'è, lo capisce il server.
fn split(user: &str) -> (String, Option<String>) {
    match user.split_once('\\') {
        Some((d, u)) if !d.is_empty() => (u.into(), Some(d.into())),
        _ => (user.into(), None),
    }
}

// La struttura vuole tutti i campi, anche quello superato.
#[expect(deprecated)]
fn config(setup: &Setup, user: &str, password: &str) -> connector::Config {
    let (username, domain) = split(user);
    connector::Config {
        // Senza password chi non la pretende prima mostra il suo modulo di accesso.
        autologon: !password.is_empty(),
        credentials: Credentials::UsernamePassword { username, password: password.into() },
        domain,
        enable_tls: true,
        enable_credssp: true,
        enable_standard_rdp_security: false,
        keyboard_type: KeyboardType::IBM_ENHANCED,
        keyboard_subtype: 0,
        keyboard_layout: setup.layout,
        keyboard_functional_keys_count: 12,
        connection_type: ironrdp::pdu::gcc::ConnectionType::Lan,
        ime_file_name: String::new(),
        dig_product_id: String::new(),
        desktop_size: DesktopSize { width: setup.size.0, height: setup.size.1 },
        monitor_layout: None,
        // Solo immagini senza perdita, le più semplici da leggere.
        bitmap: None,
        client_build: 0,
        // Non il nome di questo computer.
        client_name: "shellhen".into(),
        client_dir: String::new(),
        platform: if cfg!(windows) { MajorPlatformType::WINDOWS } else if cfg!(target_os = "macos") { MajorPlatformType::MACINTOSH } else { MajorPlatformType::UNIX },
        enable_server_pointer: true,
        request_data: None,
        enable_audio_playback: false,
        enable_audio_capture: false,
        redirect_multiple_audio_devices: false,
        audio_playback_mode: None,
        compression_type: Some(CompressionType::K64),
        pointer_software_rendering: false,
        multitransport_flags: None,
        support_dyn_vc_gfx_protocol: false,
        rdp_version: ironrdp::pdu::gcc::RdpVersion::V5_PLUS,
        performance_flags: PerformanceFlags::default(),
        desktop_scale_factor: 0,
        desktop_physical_size: None,
        desktop_orientation: None,
        device_scale_factor: None,
        monitor_extended_layout: None,
        relative_mouse_input: false,
        hardware_id: None,
        license_cache: None,
        timezone_info: TimezoneInfo::default(),
        dynamic_time_zone: None,
        alternate_shell: String::new(),
        work_dir: String::new(),
        remote_application_mode: false,
        rail_support_level: ironrdp::pdu::rdp::capability_sets::RailSupportLevel::empty(),
    }
}

/// Perché l'accesso non è riuscito, con parole che aiutano.
fn refused(e: ConnectorError) -> Fail {
    Fail::Other(match e.kind() {
        ConnectorErrorKind::Credssp(s) => match s.nstatus {
            Some(NStatusCode::LOGON_FAILURE | NStatusCode::WRONG_PASSWORD | NStatusCode::NO_SUCH_USER) => return Fail::Password,
            Some(NStatusCode::PASSWORD_EXPIRED | NStatusCode::PASSWORD_MUST_CHANGE) => "La password è scaduta: va cambiata da un altro accesso prima di aprire il desktop".into(),
            Some(NStatusCode::ACCOUNT_LOCKED_OUT) => "L'utente è bloccato per troppi tentativi: riprova più tardi o chiedi a chi gestisce il server".into(),
            Some(NStatusCode::ACCOUNT_DISABLED) => "L'utente è disattivato su questo server".into(),
            Some(NStatusCode::ACCOUNT_RESTRICTION | NStatusCode::LOGON_TYPE_NOT_GRANTED | NStatusCode::INVALID_LOGON_HOURS | NStatusCode::INVALID_WORKSTATION) => "Questo utente non ha il permesso di entrare con il Desktop remoto".into(),
            _ => format!("Accesso al desktop non riuscito: {}", plain(&s.description)),
        },
        ConnectorErrorKind::AccessDenied => "Questo utente non ha il permesso di entrare con il Desktop remoto".into(),
        ConnectorErrorKind::Negotiation(_) => "Il server non accetta un collegamento cifrato con TLS: Shellhen non ne usa di più deboli".into(),
        _ => format!("Il server ha interrotto l'accesso al desktop: controlla utente e password. {}", plain(&e.report().to_string())),
    })
}

struct Login {
    user: String,
    password: String,
}

/// Un tentativo intero. `login` assente: ci si ferma dopo avere controllato il certificato.
/// `None` = è servita una risposta della persona, si ricomincia da capo.
async fn attempt(setup: &Setup, clip: &Arc<Mutex<Clip>>, login: Option<&Login>) -> Result<Option<(ConnectionResult, Framed)>, Fail> {
    let stream = (setup.dial)().await?;
    let mut framed = MovableTokioFramed::new(stream);
    let (user, password) = login.map_or(("", ""), |l| (&l.user, &l.password));
    let here = ([127, 0, 0, 1], 0).into();
    let mut client = ClientConnector::new(config(setup, user, password), here)
        .with_static_channel(DrdynvcClient::new().with_max_transport_message_size(1 << 20).with_max_message_size(1 << 20).with_dynamic_channel(DisplayControlClient::new(|_| Ok(vec![]))))
        .with_static_channel(CliprdrClient::new(Box::new(Clipboard(clip.clone()))));

    let late = || "Il server non risponde come un Desktop remoto".to_string();
    let upgrade = timeout(PATIENCE, ironrdp_tokio::connect_begin(&mut framed, &mut client)).await.map_err(|_| late())?.map_err(|e| match e.kind() {
        ConnectorErrorKind::Negotiation(_) => refused(e),
        _ => Fail::Other(late()),
    })?;
    let ClientConnectorState::EnhancedSecurityUpgrade { selected_protocol } = &client.state else { return Err(late().into()) };
    if selected_protocol.is_standard_rdp_security() {
        return Err(Fail::Other("Il server non accetta un collegamento cifrato con TLS: Shellhen non ne usa di più deboli".into()));
    }

    let name = ServerName::try_from(setup.host.clone()).map_err(|_| "Host o utente non validi".to_string())?;
    let tls = timeout(PATIENCE, tokio_rustls::TlsConnector::from(tls()?).connect(name, framed.into_inner_no_leftover()))
        .await
        .map_err(|_| late())?
        .map_err(|e| format!("Collegamento cifrato non riuscito: {e}"))?;
    let cert = tls.get_ref().1.peer_certificates().and_then(|c| c.first()).ok_or("Il server non ha un certificato")?.clone();
    let read = x509_cert::Certificate::from_der(&cert).map_err(|_| "Il certificato del server non si può leggere".to_string())?;
    let tbs = read.tbs_certificate();
    // Prima di questo punto al server non è arrivato niente della persona.
    if check(setup, &cert, &plain(&tbs.subject().to_string())).await? || login.is_none() {
        return Ok(None);
    }
    let key = tbs.subject_public_key_info().subject_public_key.as_bytes().ok_or("Il certificato del server non si può leggere")?.to_vec();

    let upgraded = ironrdp_tokio::mark_as_upgraded(upgrade, &mut client);
    let mut framed = MovableTokioFramed::new(tls);
    let done = timeout(PATIENCE, ironrdp_tokio::connect_finalize(upgraded, client, &mut framed, &mut NoNetwork, setup.host.clone().into(), key, None))
        .await
        .map_err(|_| "Tempo scaduto: il server non risponde".to_string())?
        .map_err(refused)?;
    match done {
        ConnectionOutcome::Connected(r) => Ok(Some((r, framed))),
        ConnectionOutcome::Redirected(..) => Err(Fail::Other("Il server manda a un altro computer, e Shellhen non lo segue: per questo desktop usa il programma del sistema".into())),
    }
}

/// La password salvata, da provare una volta sola prima di chiedere.
async fn recall(setup: &Setup, saved: &mut Option<Saved>) -> Option<Login> {
    let password = saved.take()?().await?;
    Some(Login { user: setup.user.clone(), password })
}

async fn enter(setup: &Setup, clip: &Arc<Mutex<Clip>>) -> Res<(ConnectionResult, Framed)> {
    if setup.host.is_empty() || [&setup.host, &setup.user].iter().any(|v| v.chars().any(char::is_control)) {
        return Err("Host o utente non validi".into());
    }
    let mut saved = setup.saved.clone().filter(|_| !setup.user.is_empty());
    let mut login = None;
    // Un desktop nuovo mostra prima il certificato: la password si prende solo dopo il sì.
    if Consents(setup.trusted.clone()).get(&place(&setup.host, setup.port))?.is_some() {
        login = recall(setup, &mut saved).await;
    }
    let (mut remember, mut wrong) = (false, 0);
    loop {
        match attempt(setup, clip, login.as_ref()).await {
            Ok(Some(open)) => {
                if let (true, Some(l), Some(save)) = (remember, &login, &setup.remember) {
                    save(l.password.clone()).await;
                }
                return Ok(open);
            }
            // Il certificato è stato accettato adesso: con la password in mano si riparte.
            Ok(None) if login.is_some() => continue,
            Ok(None) => {}
            Err(Fail::Password) if wrong < 3 => wrong += 1,
            Err(Fail::Password) => return Err(format!("Accesso negato per {}", login.map_or(setup.user.clone(), |l| l.user))),
            Err(Fail::Other(e)) => return Err(e),
        }
        if let Some(l) = recall(setup, &mut saved).await {
            login = Some(l);
            continue;
        }
        let named = !setup.user.is_empty();
        let mut fields = vec![Field { label: "Password".into(), echo: false }];
        if !named {
            fields.insert(0, Field { label: "Utente".into(), echo: true });
        }
        let ask = Ask {
            kind: "secret",
            title: if named { format!("{}@{}", setup.user, setup.host) } else { setup.host.clone() },
            message: if wrong > 0 { "Password non accettata, riprova.".into() } else { String::new() },
            fields,
            can_remember: named && setup.remember.is_some(),
            change: None,
        };
        let mut a = (setup.ask)(ask).await.ok_or("Accesso annullato")?;
        let password = a.values.pop().unwrap_or_default();
        let user = if named { setup.user.clone() } else { a.values.pop().unwrap_or_default().trim().to_string() };
        if user.chars().any(char::is_control) {
            return Err("Host o utente non validi".into());
        }
        remember = a.remember;
        login = Some(Login { user, password });
    }
}

// ---- appunti ----

/// Passa solo ciò che la persona ha chiesto di passare, un testo alla volta.
#[derive(Debug, Default)]
struct Clip {
    /// Il testo che il server può incollare.
    offer: Option<String>,
    /// Il server ha del testo da dare.
    theirs: bool,
    /// Si sta aspettando il testo del server, fino a quando.
    wanted: Option<Instant>,
    /// Le richieste senza risposta, dalla più vecchia: per ognuna, quali appunti chiedeva.
    /// Una risposta non dice di quale è, ma il canale è ordinato.
    asked: VecDeque<u32>,
    /// Da quando ce n'è almeno una.
    since: Option<Instant>,
    /// Cresce ogni volta che gli appunti del server cambiano.
    edition: u32,
    ready: bool,
    todo: Vec<ClipboardMessage>,
    got: Option<Res<String>>,
}

impl Clip {
    /// Chiede il testo al server. Un secondo clic mentre si aspetta non chiede due volte.
    fn ask(&mut self) {
        let now = Instant::now();
        if self.wanted.is_some() {
            return;
        }
        // Un server che ne ha saltata una non la manda più: contarla per sempre scarterebbe ogni risposta buona.
        // Si conta dalla prima, non dall'ultimo clic: altrimenti chi riprova allungherebbe l'attesa da sé.
        if self.since.is_some_and(|t| now - t > LOST) {
            self.asked.clear();
        }
        if self.asked.is_empty() {
            self.since = Some(now);
        }
        self.asked.push_back(self.edition);
        self.wanted = Some(now + REPLY);
        self.todo.push(ClipboardMessage::SendInitiatePaste(ClipboardFormatId::CF_UNICODETEXT));
    }

    /// È arrivata una risposta; `None`: il server non ha dato il testo.
    fn answer(&mut self, text: Option<String>) {
        let Some(edition) = self.asked.pop_front() else { return };
        // Di una richiesta scaduta vale solo se gli appunti sono ancora quelli: altrimenti è il testo di prima.
        let late = self.asked.back().is_some_and(|last| *last != edition || text.is_none());
        if !late && self.wanted.take().is_some() {
            self.got = Some(text.map(|t| t.replace("\r\n", "\n")).ok_or(SILENT.into()));
        }
    }
}

#[derive(Debug)]
struct Clipboard(Arc<Mutex<Clip>>);

impl Clipboard {
    fn clip(&self) -> std::sync::MutexGuard<'_, Clip> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }
}

ironrdp::core::impl_as_any!(Clipboard);

impl CliprdrBackend for Clipboard {
    fn max_message_size(&self) -> Option<usize> {
        Some(CLIP + 1024)
    }
    fn temporary_directory(&self) -> &str {
        ""
    }
    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
        ClipboardGeneralCapabilityFlags::empty()
    }
    fn on_ready(&mut self) {
        self.clip().ready = true;
    }
    fn on_request_format_list(&mut self) {
        // Il canale si apre dicendo che qui non c'è niente.
        self.clip().todo.push(ClipboardMessage::SendInitiateCopy(vec![]));
    }
    fn on_process_negotiated_capabilities(&mut self, _: ClipboardGeneralCapabilityFlags) {}
    fn on_remote_copy(&mut self, formats: &[ClipboardFormat]) {
        let mut c = self.clip();
        c.theirs = formats.iter().any(|f| f.id == ClipboardFormatId::CF_UNICODETEXT);
        c.offer = None;
        c.edition = c.edition.wrapping_add(1);
    }
    fn on_format_data_request(&mut self, request: FormatDataRequest) {
        let mut c = self.clip();
        let answer = match &c.offer {
            Some(t) if request.format == ClipboardFormatId::CF_UNICODETEXT => OwnedFormatDataResponse::new_unicode_string(t),
            _ => OwnedFormatDataResponse::new_error(),
        };
        // Una risposta per volta: chi ne chiede mille non ne accumula mille.
        c.todo.retain(|m| !matches!(m, ClipboardMessage::SendFormatData(_)));
        c.todo.push(ClipboardMessage::SendFormatData(answer.into_owned()));
    }
    fn on_format_data_response(&mut self, response: FormatDataResponse<'_>) {
        self.clip().answer(if response.is_error() { None } else { response.to_unicode_string().ok() });
    }
    // I file non passano: non sono mai stati offerti né chiesti.
    fn on_file_contents_request(&mut self, _: FileContentsRequest) {}
    fn on_file_contents_response(&mut self, _: FileContentsResponse<'_>) {}
    fn on_lock(&mut self, _: LockDataId) {}
    fn on_unlock(&mut self, _: LockDataId) {}
}

// ---- schermo ----

/// Una zona: colonna, riga, larghezza, altezza.
type Zone = (u16, u16, u16, u16);

/// Unisce una zona a quelle in attesa: poche e senza doppioni, così un server frettoloso
/// non riempie la memoria e la pagina non ridisegna due volte lo stesso punto.
fn join(all: &mut Vec<Zone>, z: Zone) {
    let holds = |a: &Zone, b: &Zone| a.0 <= b.0 && a.1 <= b.1 && a.0 as u32 + a.2 as u32 >= b.0 as u32 + b.2 as u32 && a.1 as u32 + a.3 as u32 >= b.1 as u32 + b.3 as u32;
    if z.2 == 0 || z.3 == 0 || all.iter().any(|a| holds(a, &z)) {
        return;
    }
    all.retain(|a| !holds(&z, a));
    all.push(z);
    if all.len() > ZONES {
        let (x, y) = (all.iter().map(|a| a.0).min().unwrap_or(0), all.iter().map(|a| a.1).min().unwrap_or(0));
        let (r, b) = (all.iter().map(|a| a.0 + a.2).max().unwrap_or(0), all.iter().map(|a| a.1 + a.3).max().unwrap_or(0));
        *all = vec![(x, y, r - x, b - y)];
    }
}

/// Quante zone, poi per ognuna posizione e misure (u16, prima il byte basso) e i punti RGBA.
fn batch(image: &DecodedImage, zones: &[Zone]) -> Vec<u8> {
    let (data, line) = (image.data(), image.width() as usize * 4);
    let mut v = Vec::with_capacity(2 + zones.iter().map(|z| 8 + z.2 as usize * z.3 as usize * 4).sum::<usize>());
    v.extend((zones.len() as u16).to_le_bytes());
    for &(x, y, w, h) in zones {
        [x, y, w, h].iter().for_each(|n| v.extend(n.to_le_bytes()));
        let from = v.len();
        for row in y as usize..(y + h) as usize {
            let at = row * line + x as usize * 4;
            v.extend_from_slice(&data[at..at + w as usize * 4]);
        }
        // Il quarto byte del server non è una trasparenza.
        v[from..].iter_mut().skip(3).step_by(4).for_each(|a| *a = 255);
    }
    v
}

fn screen(size: DesktopSize) -> Res<DecodedImage> {
    let (w, h) = (size.width, size.height);
    if w == 0 || h == 0 || w > SIDE || h > SIDE || w as usize * h as usize > AREA {
        return Err(format!("Il server chiede uno schermo di {w}×{h} punti: è troppo grande"));
    }
    Ok(DecodedImage::new(PixelFormat::RgbA32, w, h))
}

/// Misura che ogni server accetta: larghezza pari, lati e area nei limiti.
fn fit((w, h): (u16, u16)) -> (u16, u16) {
    let (w, h) = MonitorLayoutEntry::adjust_display_size(w.into(), h.into());
    let h = h.min(AREA as u32 / w);
    (w as u16, h as u16)
}

/// Il motivo detto dal server, per i casi che capitano davvero.
fn reason(info: ErrorInfo) -> Option<String> {
    use ProtocolIndependentCode as C;
    Some(match info {
        ErrorInfo::ProtocolIndependentCode(c) => match c {
            C::LogoffByUser | C::RpcInitiatedDisconnectByuser => "Sei uscito dal desktop".into(),
            C::RpcInitiatedDisconnect | C::RpcInitiatedLogoff => "Un amministratore ha chiuso questo desktop".into(),
            C::IdleTimeout => "Il server ha chiuso il desktop perché non lo usavi".into(),
            C::LogonTimeout => "Il server ha chiuso il desktop: è finito il tempo permesso".into(),
            C::DisconnectedByOtherconnection => "Qualcuno ha aperto lo stesso desktop da un altro computer".into(),
            C::ServerDeniedConnection => "Il server ha rifiutato il desktop".into(),
            C::ServerInsufficientPrivileges => "Questo utente non ha il permesso di entrare con il Desktop remoto".into(),
            C::ServerShutdown | C::ServerReboot => "Il server si sta spegnendo o riavviando".into(),
            C::None => return None,
            c => format!("Il server ha chiuso il desktop: {}", c.description()),
        },
        other => format!("Il server ha chiuso il desktop: {}", other.description()),
    })
}

// ---- tastiera e mouse ----

fn events(keys: &mut Database, list: Vec<Event>, unicode: bool) -> Vec<FastPathInputEvent> {
    let mut all = Vec::new();
    for e in list {
        match e {
            Event::Key(code, true) => all.extend(keys.apply([Operation::KeyPressed(Scancode::from_u16(code))])),
            Event::Key(code, false) => all.extend(keys.apply([Operation::KeyReleased(Scancode::from_u16(code))])),
            Event::Text(t) if unicode => {
                for c in t.chars().filter(|c| !c.is_control()) {
                    all.extend(keys.apply([Operation::UnicodeKeyPressed(c), Operation::UnicodeKeyReleased(c)]));
                }
            }
            Event::Text(_) => {}
            Event::Move(x, y) => all.extend(keys.apply([Operation::MouseMove(MousePosition { x, y })])),
            Event::Button(b, down) => {
                if let Some(b) = MouseButton::from_web_button(b) {
                    all.extend(keys.apply([if down { Operation::MouseButtonPressed(b) } else { Operation::MouseButtonReleased(b) }]));
                }
            }
            Event::Wheel(v, h) => {
                for (is_vertical, rotation_units) in [(true, v), (false, h)] {
                    if rotation_units != 0 {
                        all.extend(keys.apply([Operation::WheelRotations(WheelRotations { is_vertical, rotation_units })]));
                    }
                }
            }
            Event::Locks(scroll, num, caps) => all.push(synchronize_event(scroll, num, caps, false)),
            Event::Release => all.extend(keys.release_all()),
        }
    }
    all
}

// ---- sessione ----

struct Live<'a> {
    stage: ActiveStage,
    image: DecodedImage,
    framed: Framed,
    zones: Vec<Zone>,
    /// L'ultima freccia che la pagina non ha ancora avuto.
    arrow: Option<Out>,
    flying: u32,
    clip: Arc<Mutex<Clip>>,
    out: &'a dyn Fn(Out),
}

fn broken(e: impl std::fmt::Display) -> String {
    format!("Connessione interrotta: {}", plain(&e.to_string()))
}

impl Live<'_> {
    async fn write(&mut self, frame: &[u8]) -> Res<()> {
        timeout(PATIENCE, self.framed.write_all(frame)).await.map_err(|_| "Tempo scaduto: il server non risponde")?.map_err(broken)
    }

    fn draw(&mut self) {
        if self.flying < FLYING {
            if let Some(a) = self.arrow.take() {
                (self.out)(a);
                self.flying += 1;
            }
        }
        if self.flying < FLYING && !self.zones.is_empty() {
            (self.out)(Out::Frame(batch(&self.image, &self.zones)));
            self.zones.clear();
            self.flying += 1;
        }
    }

    fn dirty(&mut self, r: &InclusiveRectangle) {
        let (w, h) = (self.image.width(), self.image.height());
        if r.left < w && r.top < h {
            join(&mut self.zones, (r.left, r.top, r.width().min(w - r.left), r.height().min(h - r.top)));
        }
    }

    /// Ciò che gli appunti vogliono mandare al server o alla pagina.
    async fn clips(&mut self) -> Res<()> {
        let (todo, got) = {
            let mut c = self.clip.lock().unwrap_or_else(|e| e.into_inner());
            (std::mem::take(&mut c.todo), c.got.take())
        };
        match got {
            Some(Ok(t)) => (self.out)(Out::Clip(t)),
            Some(Err(e)) => (self.out)(Out::Note(e)),
            None => {}
        }
        for m in todo {
            let Some(channel) = self.stage.get_svc_processor_mut::<CliprdrClient>() else { continue };
            let messages = match m {
                ClipboardMessage::SendInitiateCopy(f) => channel.initiate_copy(&f),
                ClipboardMessage::SendFormatData(d) => channel.submit_format_data(d),
                ClipboardMessage::SendInitiatePaste(f) => channel.initiate_paste(f),
                _ => continue,
            };
            let frame = self.stage.process_svc_processor_messages(messages.map_err(broken)?).map_err(broken)?;
            self.write(&frame).await?;
        }
        Ok(())
    }

    fn give(&self, text: String) {
        let mut c = self.clip.lock().unwrap_or_else(|e| e.into_inner());
        let note = if !c.ready {
            "Il server non accetta gli appunti"
        } else if text.encode_utf16().count() * 2 > CLIP {
            "Il testo è troppo lungo per gli appunti del server"
        } else {
            c.offer = Some(text.replace("\r\n", "\n").replace('\n', "\r\n"));
            c.edition = c.edition.wrapping_add(1);
            c.todo.push(ClipboardMessage::SendInitiateCopy(vec![ClipboardFormat::new(ClipboardFormatId::CF_UNICODETEXT)]));
            "Testo pronto sul server: ora incollalo lì"
        };
        drop(c);
        (self.out)(Out::Note(note.into()));
    }

    fn take(&self) {
        let mut c = self.clip.lock().unwrap_or_else(|e| e.into_inner());
        if c.ready && c.theirs {
            return c.ask();
        }
        drop(c);
        (self.out)(Out::Note("Sul server non c'è testo negli appunti".into()));
    }
}

async fn run(setup: Setup, mut rx: mpsc::UnboundedReceiver<Cmd>, out: &dyn Fn(Out)) -> Res<String> {
    let setup = Setup { size: fit(setup.size), ..setup };
    let clip = Arc::new(Mutex::new(Clip::default()));
    let (r, framed) = enter(&setup, &clip).await?;
    if !r.input_flags.intersects(InputFlags::FASTPATH_INPUT | InputFlags::FASTPATH_INPUT_2) {
        return Err("Il server riceve tastiera e mouse in un modo vecchio che Shellhen non conosce: per questo desktop usa il programma del sistema".into());
    }
    let unicode = r.input_flags.contains(InputFlags::UNICODE);
    let mut size = r.desktop_size;
    let image = screen(size)?;
    out(Out::Size(size.width, size.height));
    out(Out::Ready(unicode));
    let activation = r.activation_factory;
    let stage = ActiveStageBuilder {
        static_channels: r.static_channels,
        user_channel_id: r.user_channel_id,
        io_channel_id: r.io_channel_id,
        message_channel_id: r.message_channel_id,
        share_id: r.share_id,
        compression_type: r.compression_type,
        enable_server_pointer: r.enable_server_pointer,
        pointer_software_rendering: r.pointer_software_rendering,
    }
    .build();
    let mut live = Live { stage, image, framed, zones: vec![], arrow: None, flying: 0, clip, out };
    let mut keys = Database::new();
    let mut silent = 0;
    // La misura voluta dalla pagina, finché il server non la può ricevere.
    let mut wanted: Option<((u16, u16), Instant)> = None;

    loop {
        live.draw();
        let due = wanted.map(|w| w.1);
        let late = live.clip.lock().unwrap_or_else(|e| e.into_inner()).wanted;
        tokio::select! {
            () = async { tokio::time::sleep_until(late.unwrap_or_else(Instant::now)).await }, if late.is_some() => {
                // Può essere arrivato proprio adesso.
                if live.clip.lock().unwrap_or_else(|e| e.into_inner()).wanted.take().is_some() {
                    out(Out::Note(SILENT.into()));
                }
            }
            cmd = rx.recv() => {
                let Some(cmd) = cmd else { return Ok("Connessione chiusa".into()) };
                match cmd {
                    Cmd::Shown => live.flying = live.flying.saturating_sub(1),
                    Cmd::Size(w, h) => wanted = Some((fit((w, h)), Instant::now() + CALM)),
                    Cmd::Give(t) => live.give(t),
                    Cmd::Take => live.take(),
                    Cmd::Input(list) => {
                        let list = events(&mut keys, list, unicode);
                        for o in live.stage.process_fastpath_input(&mut live.image, &list).map_err(broken)? {
                            if let ActiveStageOutput::ResponseFrame(f) = o {
                                live.write(&f).await?;
                            }
                        }
                    }
                }
                live.clips().await?;
            }
            () = async { tokio::time::sleep_until(due.unwrap_or_else(Instant::now)).await }, if due.is_some() => {
                let Some(((w, h), _)) = wanted else { continue };
                if (w, h) == (size.width, size.height) {
                    wanted = None;
                } else if let Some(frame) = live.stage.encode_resize(w.into(), h.into(), None, None) {
                    wanted = None;
                    live.write(&frame.map_err(broken)?).await?;
                } else {
                    // Il canale si apre poco dopo lo schermo; se non si apre mai, la pagina rimpicciolisce.
                    wanted = Some(((w, h), Instant::now() + Duration::from_secs(2)));
                }
            }
            pdu = live.framed.read_pdu() => {
                let (action, frame) = pdu.map_err(|e| match e.kind() {
                    std::io::ErrorKind::UnexpectedEof => "Connessione chiusa dal server".to_string(),
                    _ => broken(e),
                })?;
                let at = live.framed.last_read_at();
                let mut list = live.stage.process(&mut live.image, action, &frame, at).map_err(broken)?;
                // Un disegno a pezzi che non finisce mai riempirebbe la memoria.
                let drawn = list.iter().any(|o| !matches!(o, ActiveStageOutput::ResponseFrame(_)));
                silent = if drawn { 0 } else { silent + u32::from(matches!(action, Action::FastPath)) };
                if silent > PIECES {
                    return Err("Il server ha mandato dati che Shellhen non sa leggere".into());
                }
                let again = list.iter().any(|o| matches!(o, ActiveStageOutput::DeactivateAll));
                for o in list.drain(..) {
                    match o {
                        ActiveStageOutput::ResponseFrame(f) => live.write(&f).await?,
                        ActiveStageOutput::GraphicsUpdate(r) => live.dirty(&r),
                        ActiveStageOutput::PointerDefault => live.arrow = Some(Out::Cursor("default")),
                        ActiveStageOutput::PointerHidden => live.arrow = Some(Out::Cursor("none")),
                        ActiveStageOutput::PointerBitmap(p) => {
                            let mut v = Vec::with_capacity(8 + p.bitmap_data.len());
                            [p.width, p.height, p.hotspot_x, p.hotspot_y].iter().for_each(|n| v.extend(n.to_le_bytes()));
                            v.extend_from_slice(&p.bitmap_data);
                            live.arrow = Some(Out::Pointer(v));
                        }
                        ActiveStageOutput::Terminate(_) => {
                            let why = live.stage.take_server_error_info().and_then(reason);
                            return Ok(why.unwrap_or_else(|| "Connessione chiusa dal server".into()));
                        }
                        _ => {}
                    }
                }
                live.clips().await?;
                if again {
                    // Il server ha cambiato schermo, di solito perché è cambiata la scheda.
                    let mut seq = activation.create();
                    let mut buf = ironrdp::core::WriteBuf::new();
                    timeout(PATIENCE, async {
                        while !seq.state().is_terminal() {
                            ironrdp_tokio::single_sequence_step(&mut live.framed, &mut seq, &mut buf).await?;
                        }
                        Ok::<_, ConnectorError>(())
                    })
                    .await
                    .map_err(|_| "Tempo scaduto: il server non risponde")?
                    .map_err(broken)?;
                    let ConnectionActivationState::Finalized { desktop_size, share_id, static_channel_chunk_size, enable_server_pointer, pointer_software_rendering, .. } = seq.connection_activation_state() else {
                        return Err("Connessione chiusa dal server".into());
                    };
                    live.stage.reactivate(seq.io_channel_id(), seq.user_channel_id(), share_id, enable_server_pointer, pointer_software_rendering, static_channel_chunk_size);
                    live.image = screen(desktop_size)?;
                    live.zones.clear();
                    size = desktop_size;
                    out(Out::Size(size.width, size.height));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::RngExt;

    #[test]
    fn le_risposte_degli_appunti_trovano_la_loro_richiesta() {
        // Un clic dopo che la richiesta di prima è scaduta.
        let click = |c: &mut Clip| {
            c.wanted = None;
            c.ask();
        };
        let reply = |c: &mut Clip, t: Option<&str>| {
            c.answer(t.map(Into::into));
            c.got.take()
        };
        let mut c = Clip::default();
        // Nessuno ha chiesto.
        assert_eq!(reply(&mut c, Some("a")), None);
        // Gli stessi appunti: la risposta in ritardo ha il testo giusto, e quella dopo non si conta due volte.
        click(&mut c);
        click(&mut c);
        assert_eq!(reply(&mut c, Some("a")), Some(Ok("a".into())));
        assert_eq!((reply(&mut c, Some("a")), c.asked.len()), (None, 0));
        // Un no in ritardo non chiude l'attesa di adesso.
        click(&mut c);
        click(&mut c);
        assert_eq!(reply(&mut c, None), None);
        assert_eq!(reply(&mut c, None), Some(Err(SILENT.into())));
        // Appunti cambiati a ogni clic: ognuna la sua.
        for _ in 0..3 {
            c.edition += 1;
            click(&mut c);
        }
        assert_eq!([reply(&mut c, Some("1")), reply(&mut c, Some("2"))], [None, None]);
        assert_eq!(reply(&mut c, Some("3")), Some(Ok("3".into())));
        // Una persa per sempre, con appunti sempre nuovi: dopo un po' non si aspetta più.
        click(&mut c);
        c.edition += 1;
        click(&mut c);
        assert_eq!(reply(&mut c, Some("nuovo")), None);
        // Anche se la persona continua a riprovare ogni 20 secondi.
        let mut tries = 0;
        loop {
            c.edition += 1;
            c.since = c.since.and_then(|t| t.checked_sub(Duration::from_secs(20)));
            click(&mut c);
            if reply(&mut c, Some("nuovo")) == Some(Ok("nuovo".into())) {
                break;
            }
            tries += 1;
            assert!(tries < 4, "non riparte più");
        }
    }

    #[test]
    fn le_zone_restano_poche_e_coprono_tutto() {
        let mut rng = rand::rng();
        for _ in 0..200 {
            let (mut all, mut each) = (vec![], vec![]);
            for _ in 0..rng.random_range(1..90) {
                let (x, y) = (rng.random_range(0..200u16), rng.random_range(0..100u16));
                let z = (x, y, rng.random_range(1..=200 - x), rng.random_range(1..=100 - y));
                each.push(z);
                join(&mut all, z);
                assert!(all.len() <= ZONES);
            }
            for (x, y, w, h) in each {
                for (px, py) in [(x, y), (x + w - 1, y + h - 1), (x + w / 2, y + h / 2)] {
                    assert!(all.iter().any(|a| px >= a.0 && py >= a.1 && px < a.0 + a.2 && py < a.1 + a.3));
                }
            }
            let image = DecodedImage::new(PixelFormat::RgbA32, 200, 100);
            assert_eq!(batch(&image, &all).len(), 2 + all.iter().map(|z| 8 + z.2 as usize * z.3 as usize * 4).sum::<usize>());
        }
    }

    #[test]
    fn misure_utenti_e_nomi() {
        assert_eq!(fit((801, 10)), (800, 200));
        assert_eq!(fit((65535, 65535)), (8192, 2048));
        assert!(screen(DesktopSize { width: 8192, height: 8192 }).is_err() && screen(DesktopSize { width: 0, height: 5 }).is_err());
        assert_eq!(split("CASA\\anna"), ("anna".into(), Some("CASA".into())));
        assert_eq!(split("anna@casa.example"), ("anna@casa.example".into(), None));
        assert_eq!(plain("CN=a\n\nTi fidi?\u{202e}»"), "CN=aTi fidi?");
        assert_eq!(plain("\u{7}"), "?");
        assert!(plain(&"x".repeat(999)).len() == 80);
    }

    #[test]
    fn i_gesti_si_leggono_come_li_manda_la_pagina() {
        let cmd: Cmd = serde_json::from_str(r#"{"input":[{"key":[57419,true]},{"text":"è"},{"move":[1,2]},{"button":[0,true]},{"wheel":[-120,0]},{"locks":[false,true,false]},"release"]}"#).unwrap();
        let Cmd::Input(list) = cmd else { panic!() };
        assert_eq!(events(&mut Database::new(), list.clone(), true).len(), 9);
        // Senza caratteri Unicode sul server, non si mandano.
        assert_eq!(events(&mut Database::new(), list, false).len(), 7);
        for ok in [r#"{"size":[800,600]}"#, r#""shown""#, r#""take""#, r#"{"give":"x"}"#] {
            assert!(serde_json::from_str::<Cmd>(ok).is_ok(), "{ok}");
        }
    }
}
