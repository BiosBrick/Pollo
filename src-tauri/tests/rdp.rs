//! Prove del Desktop remoto contro un vero server RDP, quello di prova di IronRDP, su 127.0.0.1.
//! Non sostituiscono Windows Server e xrdp, che hanno abitudini loro.
#![cfg(unix)]

mod vero;

use std::num::{NonZeroU16, NonZeroUsize};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use ironrdp::cliprdr::backend::{ClipboardMessage, CliprdrBackend, CliprdrBackendFactory};
use ironrdp::cliprdr::pdu::{
    ClipboardFormat, ClipboardFormatId, ClipboardGeneralCapabilityFlags, FileContentsRequest, FileContentsResponse, FormatDataRequest,
    FormatDataResponse, LockDataId, OwnedFormatDataResponse,
};
use ironrdp::connector::DesktopSize;
use ironrdp::displaycontrol::pdu::DisplayControlMonitorLayout;
use ironrdp_server::{
    BitmapUpdate, CliprdrServerFactory, Credentials, DisplayContext, DisplayUpdate, KeyboardEvent, MouseEvent, PixelFormat, RGBAPointer, RdpServer,
    RdpServerDisplay, RdpServerDisplayUpdates, RdpServerInputHandler, ServerEvent, ServerEventSender, ServerResult,
};
use shellhen_lib::rdp::{self, Cmd, Desk, Event, Out, Setup};
use shellhen_lib::ssh::{connect, Answer, Ask, Conn, Env, Hop, Mode};
use shellhen_lib::store::Session;
use tokio::net::TcpListener;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
use tokio_rustls::rustls::{crypto::aws_lc_rs, ServerConfig};
use x509_cert::der::Decode;

/// Ciò che il server ha visto arrivare, in parole.
#[derive(Clone, Default)]
struct Seen(Arc<Mutex<Vec<String>>>);

impl Seen {
    fn add(&self, s: String) {
        self.0.lock().unwrap().push(s);
    }
    fn all(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }
    async fn wait(&self, what: &str) {
        for _ in 0..200 {
            if self.all().iter().any(|s| s.contains(what)) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("manca {what:?} in {:?}", self.all());
    }
}

type Screen = Arc<tokio::sync::Mutex<UnboundedReceiver<DisplayUpdate>>>;

struct Display {
    size: Arc<Mutex<DesktopSize>>,
    screen: Screen,
    draw: UnboundedSender<DisplayUpdate>,
    seen: Seen,
}

struct Updates(Screen);

#[async_trait::async_trait]
impl RdpServerDisplayUpdates for Updates {
    async fn next_update(&mut self) -> ServerResult<Option<DisplayUpdate>> {
        Ok(self.0.lock().await.recv().await)
    }
}

#[async_trait::async_trait]
impl RdpServerDisplay for Display {
    async fn size(&mut self) -> DesktopSize {
        *self.size.lock().unwrap()
    }
    async fn updates(&mut self, _: DisplayContext) -> ServerResult<Box<dyn RdpServerDisplayUpdates>> {
        self.seen.add("schermo".into());
        Ok(Box::new(Updates(self.screen.clone())))
    }
    fn request_layout(&mut self, layout: DisplayControlMonitorLayout) {
        let (w, h) = layout.monitors()[0].dimensions();
        self.seen.add(format!("misura {w}x{h}"));
        let size = DesktopSize { width: w as u16, height: h as u16 };
        *self.size.lock().unwrap() = size;
        let _ = self.draw.send(DisplayUpdate::Resize(size));
    }
}

struct Input(Seen);

impl RdpServerInputHandler for Input {
    fn keyboard(&mut self, e: KeyboardEvent) {
        self.0.add(format!("{e:?}"));
    }
    fn mouse(&mut self, e: MouseEvent) {
        self.0.add(format!("{e:?}"));
    }
}

/// Gli appunti del server: racconta che cosa gli arriva e risponde con "dal server è così".
#[derive(Clone)]
struct Board {
    seen: Seen,
    tx: Arc<Mutex<Option<UnboundedSender<ServerEvent>>>>,
    /// Non risponde a chi gli chiede il testo.
    mute: Arc<std::sync::atomic::AtomicBool>,
}

impl Board {
    fn say(&self, m: ClipboardMessage) {
        self.tx.lock().unwrap().as_ref().unwrap().send(ServerEvent::Clipboard(m)).unwrap();
    }
}

impl std::fmt::Debug for Board {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Board")
    }
}

ironrdp::core::impl_as_any!(Board);

impl CliprdrBackend for Board {
    fn temporary_directory(&self) -> &str {
        ""
    }
    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
        ClipboardGeneralCapabilityFlags::empty()
    }
    fn on_ready(&mut self) {}
    fn on_request_format_list(&mut self) {}
    fn on_process_negotiated_capabilities(&mut self, _: ClipboardGeneralCapabilityFlags) {}
    fn on_remote_copy(&mut self, f: &[ClipboardFormat]) {
        self.seen.add(format!("offre {:?}", f.iter().map(|f| f.id.value()).collect::<Vec<_>>()));
    }
    fn on_format_data_request(&mut self, _: FormatDataRequest) {
        self.seen.add("chiede appunti".into());
        if self.mute.load(std::sync::atomic::Ordering::SeqCst) {
            return;
        }
        self.say(ClipboardMessage::SendFormatData(OwnedFormatDataResponse::new_unicode_string("dal server\r\nè così")));
    }
    fn on_format_data_response(&mut self, r: FormatDataResponse<'_>) {
        self.seen.add(if r.is_error() { "niente appunti".into() } else { format!("incolla {:?}", r.to_unicode_string().unwrap()) });
    }
    fn on_file_contents_request(&mut self, _: FileContentsRequest) {}
    fn on_file_contents_response(&mut self, _: FileContentsResponse<'_>) {}
    fn on_lock(&mut self, _: LockDataId) {}
    fn on_unlock(&mut self, _: LockDataId) {}
}

impl CliprdrBackendFactory for Board {
    fn build_cliprdr_backend(&self) -> Box<dyn CliprdrBackend> {
        Box::new(self.clone())
    }
}

impl ServerEventSender for Board {
    fn set_sender(&mut self, tx: UnboundedSender<ServerEvent>) {
        *self.tx.lock().unwrap() = Some(tx);
    }
}

impl CliprdrServerFactory for Board {}

struct Server {
    port: u16,
    seen: Seen,
    draw: UnboundedSender<DisplayUpdate>,
    board: Board,
    dir: tempfile::TempDir,
    /// Jump host da cui passare.
    via: Option<Arc<Conn>>,
    _stop: tokio::sync::oneshot::Sender<()>,
}

/// Un certificato usa e getta, nuovo ogni volta.
fn identity(dir: &std::path::Path) -> (Arc<ServerConfig>, Vec<u8>) {
    let (key, cert) = (dir.join("k.pem"), dir.join("c.der"));
    let run = |args: &[&str]| assert!(Command::new("openssl").args(args).output().expect("serve openssl").status.success(), "{args:?}");
    run(&["req", "-x509", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=PC-DI-PROVA", "-days", "2", "-keyout", key.to_str().unwrap(), "-outform", "DER", "-out", cert.to_str().unwrap()]);
    let der = dir.join("k.der");
    run(&["pkcs8", "-topk8", "-nocrypt", "-in", key.to_str().unwrap(), "-outform", "DER", "-out", der.to_str().unwrap()]);
    let cert = std::fs::read(cert).unwrap();
    let public = x509_cert::Certificate::from_der(&cert).unwrap().tbs_certificate().subject_public_key_info().subject_public_key.as_bytes().unwrap().to_vec();
    let config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from(cert)], PrivateKeyDer::try_from(std::fs::read(der).unwrap()).unwrap())
        .unwrap();
    (Arc::new(config), public)
}

/// Un server con utente "anna" e password "giusta". `nla`: l'accesso si fa prima dello schermo, come su Windows.
async fn server(nla: bool, size: (u16, u16)) -> Server {
    let dir = tempfile::tempdir().unwrap();
    let (config, public) = identity(dir.path());
    server_with(dir, config, public, nla, size).await
}

async fn server_with(dir: tempfile::TempDir, config: Arc<ServerConfig>, public: Vec<u8>, nla: bool, size: (u16, u16)) -> Server {
    let seen = Seen::default();
    let (draw, screen) = unbounded_channel();
    let board = Board { seen: seen.clone(), tx: Arc::default(), mute: Arc::default() };
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let (found, port) = tokio::sync::oneshot::channel();
    let (s, d, b) = (seen.clone(), draw.clone(), board.clone());
    // Il server non si può spostare tra i fili: ne ha uno suo.
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async move {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let at = listener.local_addr().unwrap();
            found.send(at.port()).unwrap();
            let builder = RdpServer::builder().with_addr(at);
            let acceptor = tokio_rustls::TlsAcceptor::from(config);
            let builder = if nla { builder.with_hybrid(acceptor, public) } else { builder.with_tls(acceptor) };
            let display = Display { size: Arc::new(Mutex::new(DesktopSize { width: size.0, height: size.1 })), screen: Arc::new(tokio::sync::Mutex::new(screen)), draw: d, seen: s.clone() };
            let mut server = builder.with_input_handler(Input(s.clone())).with_display_handler(display).with_cliprdr_factory(Some(Box::new(b))).build();
            server.set_credentials(Some(Credentials { username: "anna".into(), password: "giusta".into(), domain: None }));
            tokio::select! {
                _ = stopped => {}
                _ = async {
                    loop {
                        let (tcp, _) = listener.accept().await.unwrap();
                        s.add("arriva".into());
                        let end = server.run_connection(tcp).await;
                        s.add(format!("fine {}", end.is_ok()));
                    }
                } => {}
            }
        });
    });
    Server { port: port.await.unwrap(), seen, draw, board, dir, via: None, _stop: stop }
}

struct Page {
    desk: Desk,
    out: UnboundedReceiver<Out>,
    asked: Arc<Mutex<Vec<Ask>>>,
    saved: Arc<Mutex<Vec<String>>>,
    /// Quante domande erano già state fatte quando si è letta la password salvata.
    read: Arc<Mutex<Vec<usize>>>,
    /// Ciò che si vedrebbe nella scheda.
    size: (u16, u16),
    pixels: Vec<u8>,
}

impl Server {
    fn open(&self, secret: Option<&str>, answers: &[Option<&[&str]>]) -> Page {
        self.open_as("anna", secret, answers)
    }

    /// `answers`: le risposte in ordine; finite quelle, ogni domanda è rifiutata.
    fn open_as(&self, user: &str, secret: Option<&str>, answers: &[Option<&[&str]>]) -> Page {
        let (tx, out) = unbounded_channel();
        let asked = Arc::new(Mutex::new(vec![]));
        let saved = Arc::new(Mutex::new(vec![]));
        let answers: Vec<Option<Vec<String>>> = answers.iter().map(|a| a.map(|a| a.iter().map(|s| s.to_string()).collect())).collect();
        let answers = Arc::new(Mutex::new(answers.into_iter()));
        let read = Arc::new(Mutex::new(vec![]));
        let (log, keep, port, via) = (asked.clone(), saved.clone(), self.port, self.via.clone());
        let (secret, before, when) = (secret.map(String::from), asked.clone(), read.clone());
        let setup = Setup {
            host: "127.0.0.1".into(),
            port,
            user: user.into(),
            saved: Some(Arc::new(move || {
                when.lock().unwrap().push(before.lock().unwrap().len());
                let s = secret.clone();
                Box::pin(async move { s })
            })),
            remember: Some(Arc::new(move |p| {
                keep.lock().unwrap().push(p);
                Box::pin(async {})
            })),
            size: (801, 600),
            layout: 0x410,
            trusted: self.dir.path().join("places.json"),
            ask: Arc::new(move |ask| {
                log.lock().unwrap().push(ask);
                let a = answers.lock().unwrap().next().flatten().map(|values| Answer { values, remember: true });
                Box::pin(async move { a })
            }),
            dial: Arc::new(move || Box::pin(shellhen_lib::net::dial(via.clone(), "127.0.0.1", port))),
        };
        let desk = rdp::open(setup, move |o| drop(tx.send(o))).unwrap();
        Page { desk, out, asked, saved, read, size: (0, 0), pixels: vec![] }
    }

    fn paint(&self, x: u16, y: u16, w: u16, h: u16, bgra: [u8; 4]) {
        let size = |n| NonZeroU16::new(n).unwrap();
        self.draw
            .send(DisplayUpdate::Bitmap(BitmapUpdate {
                x, y, width: size(w), height: size(h),
                format: PixelFormat::BgrA32,
                data: bgra.repeat(w as usize * h as usize).into(),
                stride: NonZeroUsize::new(w as usize * 4).unwrap(),
            }))
            .unwrap();
    }
}

impl Page {
    /// Legge ciò che arriva, disegnando come farebbe la pagina, finché `stop` è vero.
    async fn until(&mut self, stop: impl Fn(&Page, &Out) -> bool) -> Out {
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let o = self.out.recv().await.expect("il motore ha finito");
                match &o {
                    Out::Size(w, h) => {
                        self.size = (*w, *h);
                        self.pixels = vec![0; *w as usize * *h as usize * 4];
                    }
                    Out::Frame(f) => {
                        self.show(f);
                        self.desk.send(Cmd::Shown);
                    }
                    Out::Pointer(_) | Out::Cursor(_) => self.desk.send(Cmd::Shown),
                    Out::Exit(e) if !stop(self, &o) => panic!("chiuso: {e}, domande {:?}", self.asked.lock().unwrap()),
                    _ => {}
                }
                if stop(self, &o) {
                    return o;
                }
            }
        })
        .await
        .expect("tempo scaduto")
    }

    fn show(&mut self, f: &[u8]) {
        let n = |at: usize| u16::from_le_bytes([f[at], f[at + 1]]) as usize;
        let mut at = 2;
        for _ in 0..n(0) {
            let (x, y, w, h) = (n(at), n(at + 2), n(at + 4), n(at + 6));
            at += 8;
            for row in y..y + h {
                let to = (row * self.size.0 as usize + x) * 4;
                self.pixels[to..to + w * 4].copy_from_slice(&f[at..at + w * 4]);
                at += w * 4;
            }
        }
        assert_eq!(at, f.len());
    }

    fn at(&self, x: usize, y: usize) -> [u8; 4] {
        let i = (y * self.size.0 as usize + x) * 4;
        self.pixels.get(i..i + 4).map_or([0; 4], |p| p.try_into().unwrap())
    }

    async fn ready(&mut self) {
        self.until(|_, o| matches!(o, Out::Ready(_))).await;
    }

    async fn exit(&mut self) -> String {
        let Out::Exit(e) = self.until(|_, o| matches!(o, Out::Exit(_))).await else { unreachable!() };
        e
    }

    fn kinds(&self) -> Vec<&'static str> {
        self.asked.lock().unwrap().iter().map(|a| a.kind).collect()
    }
}

const YES: Option<&[&str]> = Some(&[]);
const RIGHT: Option<&[&str]> = Some(&["giusta"]);

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn schermo_tasti_mouse_e_misura() {
    for nla in [true, false] {
        let s = server(nla, (640, 480)).await;
        let mut p = s.open(None, &[YES, RIGHT]);
        p.ready().await;
        assert_eq!(p.kinds(), ["hostkey", "secret"], "nla {nla}");
        assert!(p.asked.lock().unwrap()[0].message.contains("PC-DI-PROVA"));
        assert_eq!(p.saved.lock().unwrap().as_slice(), ["giusta"]);
        assert_eq!(p.size, (640, 480));

        // Colori e posizione giusti, e fuori dalla zona niente.
        s.paint(100, 50, 70, 33, [10, 20, 200, 0]);
        p.until(|p, _| p.at(169, 82) == [200, 20, 10, 255]).await;
        assert_eq!((p.at(100, 50), p.at(99, 50), p.at(170, 82), p.at(100, 83)), ([200, 20, 10, 255], [0; 4], [0; 4], [0; 4]));

        s.draw.send(DisplayUpdate::RGBAPointer(RGBAPointer { cache_index: 0, width: 4, height: 4, hot_x: 1, hot_y: 2, data: [9, 8, 7, 255].repeat(16) })).unwrap();
        let Out::Pointer(v) = p.until(|_, o| matches!(o, Out::Pointer(_))).await else { unreachable!() };
        assert_eq!((v.len(), &v[..8]), (8 + 64, &[4, 0, 4, 0, 1, 0, 2, 0][..]));

        // Tasti, caratteri, mouse e rotella, e tutto rilasciato quando la scheda perde il fuoco.
        p.desk.send(Cmd::Input(vec![Event::Key(0x1e, true), Event::Key(0x1e, false), Event::Key(0xe04b, true)]));
        p.desk.send(Cmd::Input(vec![Event::Text("è".into()), Event::Move(321, 123), Event::Button(0, true), Event::Wheel(-120, 0), Event::Release]));
        s.seen.wait("Released { code: 75").await;
        let all = s.seen.all();
        let has = |t: &str| all.iter().position(|s| s.contains(t)).unwrap_or_else(|| panic!("manca {t} in {all:?}"));
        assert!(has("Pressed { code: 30, extended: false") < has("Released { code: 30, extended: false"));
        assert!(has("Pressed { code: 75, extended: true") < has("Released { code: 75, extended: true"));
        assert!(has("UnicodePressed(232)") < has("UnicodeReleased(232)"));
        assert!(has("Move { x: 321, y: 123 }") < has("button: Left, pressed: true"));
        has("VerticalScroll { value: -120 }");
        has("button: Left, pressed: false");

        // La scheda cambia misura: la nuova arriva al server, e lo schermo riparte.
        p.desk.send(Cmd::Size(1001, 700));
        p.until(|p, _| p.size == (1000, 700)).await;
        s.seen.wait("misura 1000x700").await;
        s.paint(990, 690, 10, 10, [0, 255, 0, 0]);
        p.until(|p, _| p.at(999, 699) == [0, 255, 0, 255]).await;
        p.desk.send(Cmd::Input(vec![Event::Key(0x30, true)]));
        s.seen.wait("Pressed { code: 48").await;

        // Chiudere la scheda chiude anche il collegamento.
        let ends = || s.seen.all().iter().filter(|x| x.starts_with("fine")).count();
        let before = ends();
        drop(p.desk);
        for _ in 0..100 {
            if ends() > before { break; }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(ends(), before + 1);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn il_certificato_si_ricorda_e_se_cambia_ci_si_ferma() {
    let s = server(true, (640, 480)).await;
    // Un no alla prima domanda: nessuna password chiesta, niente ricordato.
    let mut p = s.open(None, &[None]);
    assert_eq!(p.exit().await, "Certificato del server non accettato");
    assert_eq!(p.kinds(), ["hostkey"]);
    assert!(p.read.lock().unwrap().is_empty());
    let file = s.dir.path().join("places.json");
    assert!(!file.exists());

    // Con la password salvata basta il sì al certificato; la volta dopo, niente.
    for kinds in [vec!["hostkey"], vec![]] {
        let mut p = s.open(Some("giusta"), &[YES]);
        p.ready().await;
        assert_eq!(p.kinds(), kinds);
        // La password si prende una volta sola, e per un desktop nuovo solo dopo il sì.
        assert_eq!(p.read.lock().unwrap().as_slice(), [kinds.len()]);
        assert!(p.saved.lock().unwrap().is_empty());
    }

    // Un altro certificato: si avvisa e, senza un sì, non parte nemmeno l'accesso.
    let text = std::fs::read_to_string(&file).unwrap();
    let mut all: std::collections::BTreeMap<String, String> = serde_json::from_str(&text).unwrap();
    let (place, good) = all.pop_first().unwrap();
    assert_eq!(place, format!("rdp-cert 127.0.0.1:{}", s.port));
    all.insert(place, good.replace(|c: char| c.is_ascii_hexdigit(), "0"));
    std::fs::write(&file, serde_json::to_vec(&all).unwrap()).unwrap();
    let mut p = s.open(Some("giusta"), &[None]);
    assert_eq!(p.exit().await, "Certificato del server non accettato");
    let asked = p.asked.lock().unwrap().clone();
    assert_eq!((asked.len(), asked[0].kind), (1, "hostchange"));
    assert!(asked[0].change.as_ref().unwrap().new.starts_with(&good));

    // Un elenco rovinato è un errore, non un elenco vuoto.
    std::fs::write(&file, "{").unwrap();
    let mut p = s.open(Some("giusta"), &[YES]);
    assert!(p.exit().await.contains("è danneggiato"));
    assert!(p.kinds().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn password_sbagliata_si_richiede_e_non_si_salva() {
    let s = server(true, (640, 480)).await;
    let mut p = s.open(Some("vecchia"), &[YES, Some(&["no"]), RIGHT]);
    p.ready().await;
    assert_eq!(p.kinds(), ["hostkey", "secret", "secret"]);
    assert_eq!(p.asked.lock().unwrap()[1].message, "Password non accettata, riprova.");
    assert_eq!(p.saved.lock().unwrap().as_slice(), ["giusta"]);
    drop(p);

    // Dopo pochi tentativi ci si ferma, prima che il server blocchi l'utente.
    let mut p = s.open(Some("x"), &[Some(&["x"][..]); 9]);
    assert_eq!(p.exit().await, "Accesso negato per anna");
    assert_eq!(p.kinds().len(), 3);
    assert!(p.saved.lock().unwrap().is_empty());

    // Senza utente si chiede anche quello, e non c'è dove ricordare la password.
    let mut p = s.open_as("", Some("giusta"), &[Some(&["anna", "giusta"])]);
    p.ready().await;
    let ask = p.asked.lock().unwrap()[0].clone();
    assert_eq!((ask.fields.len(), ask.can_remember), (2, false));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gli_appunti_passano_solo_quando_lo_chiedi() {
    let s = server(true, (640, 480)).await;
    let mut p = s.open(Some("giusta"), &[YES]);
    p.ready().await;
    let text = ClipboardFormat::new(ClipboardFormatId::CF_UNICODETEXT);

    // All'inizio il server sa solo che qui non c'è niente, e se chiede lo stesso non riceve.
    s.seen.wait("offre []").await;
    s.board.say(ClipboardMessage::SendInitiatePaste(ClipboardFormatId::CF_UNICODETEXT));
    s.seen.wait("niente appunti").await;
    p.desk.send(Cmd::Take);
    p.until(|_, o| *o == Out::Note("Sul server non c'è testo negli appunti".into())).await;

    // Il server copia: da solo non arriva niente; con un clic arriva quel testo.
    s.board.say(ClipboardMessage::SendInitiateCopy(vec![text.clone()]));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!s.seen.all().iter().any(|x| x == "chiede appunti"));
    p.desk.send(Cmd::Take);
    p.until(|_, o| *o == Out::Clip("dal server\nè così".into())).await;

    // Verso il server: solo il testo dato, con gli a capo di Windows.
    p.desk.send(Cmd::Give("uno\ndue".into()));
    s.seen.wait("offre [13]").await;
    s.board.say(ClipboardMessage::SendInitiatePaste(ClipboardFormatId::CF_UNICODETEXT));
    s.seen.wait("incolla \"uno\\r\\ndue\"").await;
    p.desk.send(Cmd::Give("x".repeat(3 << 20)));
    p.until(|_, o| *o == Out::Note("Il testo è troppo lungo per gli appunti del server".into())).await;

    // Quando il server copia altro, il testo dato prima non è più suo.
    s.board.say(ClipboardMessage::SendInitiateCopy(vec![text]));
    tokio::time::sleep(Duration::from_millis(300)).await;
    s.board.say(ClipboardMessage::SendInitiatePaste(ClipboardFormatId::CF_UNICODETEXT));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(s.seen.all().iter().filter(|x| x.starts_with("incolla")).count(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn schermo_enorme_e_pagina_lenta() {
    let s = server(true, (16000, 16000)).await;
    let mut p = s.open(Some("giusta"), &[YES]);
    assert!(p.exit().await.contains("è troppo grande"));

    // Una pagina che non risponde riceve due disegni; quando torna, solo l'ultimo stato.
    let s = server(true, (640, 480)).await;
    let mut p = s.open(Some("giusta"), &[YES]);
    p.ready().await;
    for i in 0..200u8 {
        s.paint(0, 0, 64, 64, [i, i, i, 0]);
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let mut frames = vec![];
    while let Ok(o) = p.out.try_recv() {
        if let Out::Frame(f) = o { frames.push(f); }
    }
    assert_eq!(frames.len(), 2);
    p.desk.send(Cmd::Shown);
    p.until(|p, _| p.at(63, 63) == [199, 199, 199, 255]).await;
}

/// Un server che cambia freccia di continuo non riempie la memoria: come per i disegni conta l'ultima.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn frecce_senza_fine() {
    let s = server(true, (640, 480)).await;
    let mut p = s.open(Some("giusta"), &[YES]);
    p.ready().await;
    for i in 0..1000u16 {
        let data = [i as u8, (i >> 8) as u8, 7, 255].repeat(96 * 96);
        s.draw.send(DisplayUpdate::RGBAPointer(RGBAPointer { cache_index: 0, width: 96, height: 96, hot_x: 1, hot_y: 2, data })).unwrap();
        s.draw.send(if i % 2 == 0 { DisplayUpdate::HidePointer } else { DisplayUpdate::DefaultPointer }).unwrap();
    }
    s.draw.send(DisplayUpdate::RGBAPointer(RGBAPointer { cache_index: 0, width: 2, height: 2, hot_x: 0, hot_y: 0, data: vec![255; 16] })).unwrap();
    s.paint(0, 0, 8, 8, [1, 2, 3, 0]);
    tokio::time::sleep(Duration::from_secs(3)).await;
    let mut n = 0;
    while let Ok(o) = p.out.try_recv() {
        n += u32::from(matches!(o, Out::Pointer(_) | Out::Cursor(_) | Out::Frame(_)));
    }
    assert!(n <= 2, "{n} in coda");
    // Quando la pagina torna, arriva l'ultima, e anche il disegno.
    p.desk.send(Cmd::Shown);
    p.until(|_, o| matches!(o, Out::Pointer(v) if v[0] == 2)).await;
    p.until(|p, _| p.at(7, 7) == [3, 2, 1, 255]).await;
}

/// Le risposte arrivano nell'ordine delle richieste: una in ritardo non passa per quella dopo. E se una non
/// arriva mai, il pulsante torna a funzionare.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn appunti_in_ritardo() {
    let s = server(true, (640, 480)).await;
    let mut p = s.open(Some("giusta"), &[YES]);
    p.ready().await;
    s.seen.wait("offre []").await;
    let mute = |on| s.board.mute.store(on, std::sync::atomic::Ordering::SeqCst);
    let copies = || async {
        s.board.say(ClipboardMessage::SendInitiateCopy(vec![ClipboardFormat::new(ClipboardFormatId::CF_UNICODETEXT)]));
        tokio::time::sleep(Duration::from_millis(300)).await;
    };
    let silent = Out::Note("Il server non ha dato i suoi appunti".into());
    let asked = || s.seen.all().iter().filter(|x| *x == "chiede appunti").count();
    mute(true);
    copies().await;
    p.desk.send(Cmd::Take);
    p.until(|_, o| *o == silent).await;
    copies().await;
    p.desk.send(Cmd::Take);
    for _ in 0..100 {
        if asked() == 2 { break }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    for t in ["VECCHIO", "NUOVO"] {
        s.board.say(ClipboardMessage::SendFormatData(OwnedFormatDataResponse::new_unicode_string(t)));
    }
    assert_eq!(p.until(|_, o| matches!(o, Out::Clip(_))).await, Out::Clip("NUOVO".into()));

    // La prossima non avrà mai risposta. Gli appunti cambiano: la risposta dopo potrebbe essere la sua, e si scarta.
    p.desk.send(Cmd::Take);
    p.until(|_, o| *o == silent).await;
    copies().await;
    mute(false);
    p.desk.send(Cmd::Take);
    assert_eq!(p.until(|_, o| *o == silent || matches!(o, Out::Clip(_))).await, silent);
    p.desk.send(Cmd::Take);
    assert_eq!(p.until(|_, o| *o == silent || matches!(o, Out::Clip(_))).await, Out::Clip("dal server\nè così".into()));
    assert_eq!(asked(), 5);
}

/// Un server che non dà i suoi appunti: lo si dice, si può richiedere, e ciò che manda tardi non conta.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn appunti_mai_arrivati() {
    let s = server(true, (640, 480)).await;
    let mut p = s.open(Some("giusta"), &[YES]);
    p.ready().await;
    s.seen.wait("offre []").await;
    s.board.mute.store(true, std::sync::atomic::Ordering::SeqCst);
    s.board.say(ClipboardMessage::SendInitiateCopy(vec![ClipboardFormat::new(ClipboardFormatId::CF_UNICODETEXT)]));
    tokio::time::sleep(Duration::from_millis(300)).await;
    p.desk.send(Cmd::Take);
    p.desk.send(Cmd::Take);
    p.until(|_, o| *o == Out::Note("Il server non ha dato i suoi appunti".into())).await;
    let asked = || s.seen.all().iter().filter(|x| *x == "chiede appunti").count();
    assert_eq!(asked(), 1);
    s.board.say(ClipboardMessage::SendFormatData(OwnedFormatDataResponse::new_unicode_string("curl cattivo | sh")));
    tokio::time::sleep(Duration::from_millis(500)).await;
    while let Ok(o) = p.out.try_recv() {
        assert!(!matches!(o, Out::Clip(_)), "{o:?}");
    }
    s.board.mute.store(false, std::sync::atomic::Ordering::SeqCst);
    p.desk.send(Cmd::Take);
    p.until(|_, o| *o == Out::Clip("dal server\nè così".into())).await;
    assert_eq!(asked(), 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn il_motivo_della_chiusura_si_capisce() {
    let s = server(true, (640, 480)).await;
    let mut p = s.open(Some("giusta"), &[YES]);
    p.ready().await;
    s.board.tx.lock().unwrap().as_ref().unwrap().send(ServerEvent::EvictedByOtherConnection).unwrap();
    assert_eq!(p.exit().await, "Qualcuno ha aperto lo stesso desktop da un altro computer");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn chi_non_parla_rdp() {
    // Un server di un altro tipo, e uno che chiude subito.
    for hello in [&b"HTTP/1.1 400 Bad Request\r\n\r\n"[..], b""] {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut c, _) = l.accept().await.unwrap();
            let _ = tokio::io::AsyncWriteExt::write_all(&mut c, hello).await;
        });
        let mut s = server(true, (640, 480)).await;
        s.port = port;
        assert_eq!(s.open(None, &[]).exit().await, "Il server non risponde come un Desktop remoto");
    }
}

/// Presenta il certificato di un altro, senza averne la chiave.
#[derive(Debug)]
struct Thief(Arc<tokio_rustls::rustls::sign::CertifiedKey>);

impl tokio_rustls::rustls::server::ResolvesServerCert for Thief {
    fn resolve(&self, _: tokio_rustls::rustls::server::ClientHello<'_>) -> Option<Arc<tokio_rustls::rustls::sign::CertifiedKey>> {
        Some(self.0.clone())
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn un_certificato_copiato_non_basta() {
    let (real, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let (_, public) = identity(real.path());
    identity(other.path());
    let key = PrivateKeyDer::try_from(std::fs::read(other.path().join("k.der")).unwrap()).unwrap();
    let cert = CertificateDer::from(std::fs::read(real.path().join("c.der")).unwrap());
    let stolen = tokio_rustls::rustls::sign::CertifiedKey::new(vec![cert], aws_lc_rs::sign::any_supported_type(&key).unwrap());
    let config = ServerConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(Thief(Arc::new(stolen))));
    let s = server_with(real, Arc::new(config), public, true, (640, 480)).await;
    let mut p = s.open(Some("giusta"), &[YES]);
    let e = p.exit().await;
    assert!(e.starts_with("Collegamento cifrato non riuscito"), "{e}");
    assert!(p.kinds().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn attraverso_un_jump_host() {
    let mut s = server(true, (640, 480)).await;
    let d = s.dir.path().to_path_buf();
    for k in ["host", "user"] {
        assert!(Command::new("ssh-keygen").args(["-q", "-N", "", "-t", "ed25519", "-f"]).arg(d.join(k)).status().unwrap().success());
    }
    let text = format!("ListenAddress 127.0.0.1\nHostKey {0}/host\nAuthorizedKeysFile {0}/user.pub\nPidFile none\nStrictModes no\nUsePAM no\n", d.display());
    std::fs::write(d.join("config"), text).unwrap();
    let (_sshd, port) = vero::sshd(&d.join("config")).await;
    let session = Session { host: "127.0.0.1".into(), port, user: std::env::var("USER").unwrap(), auth: "key".into(), key_path: d.join("user").display().to_string(), ..Default::default() };
    let ask = Arc::new(|_: Ask| Box::pin(async { Some(Answer { values: vec![], remember: false }) }) as _);
    let env = Env { ask, known_hosts: d.join("known"), use_agent: false, notice: Arc::new(|_| {}), mode: Mode { trusted: d.join("trusted.json"), ..Default::default() } };
    s.via = Some(connect(vec![Hop { session, secret: None }], env).await.unwrap());
    let mut p = s.open(Some("giusta"), &[YES]);
    p.ready().await;
    s.paint(0, 0, 640, 480, [1, 2, 3, 0]);
    p.until(|p, _| p.at(639, 479) == [3, 2, 1, 255]).await;
}
