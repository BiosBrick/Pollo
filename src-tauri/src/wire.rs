//! La strada verso i luoghi che non sono SSH (S3, WebDAV, FTP): diretta, da un jump host o da un
//! proxy, e protetta da TLS. Ciò che TLS non garantisce passa solo con un sì della persona, che
//! vale per quel server e resta su questo computer.

use std::collections::{BTreeMap, HashSet};
use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::WebPkiServerVerifier;
use rustls::crypto::{verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite};
use zeroize::Zeroizing;

use crate::disk;
use crate::place::{Fail, Got};
use crate::proxy;
use crate::ssh::{err, line_of_place, Ask, Conn, Env, Field, Held, Link, Recall, Res};
use crate::store::Session;

pub(crate) trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}
pub(crate) type Pipe = Box<dyn Stream>;

/// Un certificato che non si è potuto accettare.
struct Bad {
    print: String,
    why: &'static str,
    /// Nemmeno la persona può accettarlo.
    never: bool,
}

#[derive(Debug)]
struct Check {
    /// Assente se questo computer non ha autorità di cui fidarsi.
    known: Option<Arc<WebPkiServerVerifier>>,
    crypto: Arc<CryptoProvider>,
    /// Impronta che la persona ha accettato per questo server.
    pin: Mutex<Option<String>>,
    bad: Mutex<Option<Bad>>,
}

impl std::fmt::Debug for Bad {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.why)
    }
}

fn why(e: &rustls::Error) -> (&'static str, bool) {
    use CertificateError as C;
    match e {
        rustls::Error::InvalidCertificate(c) => match c {
            C::Expired | C::ExpiredContext { .. } => ("È scaduto.", false),
            C::NotValidYet | C::NotValidYetContext { .. } => ("Non è ancora valido: controlla anche l'orologio di questo computer.", false),
            C::NotValidForName | C::NotValidForNameContext { .. } => ("È di un altro indirizzo.", false),
            C::Revoked => ("È stato revocato.", true),
            C::BadEncoding | C::BadSignature => ("È danneggiato o falsificato.", true),
            _ => ("Non è firmato da un'autorità che questo computer conosce.", false),
        },
        _ => ("Non si può controllare.", true),
    }
}

impl ServerCertVerifier for Check {
    fn verify_server_cert(&self, cert: &CertificateDer<'_>, chain: &[CertificateDer<'_>], name: &ServerName<'_>, ocsp: &[u8], now: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        let print = hex(&Sha256::digest(cert));
        if self.pin.lock().unwrap().as_ref() == Some(&print) {
            return Ok(ServerCertVerified::assertion());
        }
        let unknown = || Err(rustls::Error::InvalidCertificate(CertificateError::UnknownIssuer));
        let r = self.known.as_ref().map_or_else(unknown, |k| k.verify_server_cert(cert, chain, name, ocsp, now));
        if let Err(e) = &r {
            let (why, never) = why(e);
            *self.bad.lock().unwrap() = Some(Bad { print, why, never });
        }
        r
    }

    // Anche con un certificato accettato a mano il server deve dimostrare di averne la chiave.
    fn verify_tls12_signature(&self, m: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(m, cert, dss, &self.crypto.signature_verification_algorithms)
    }

    fn verify_tls13_signature(&self, m: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(m, cert, dss, &self.crypto.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.crypto.signature_verification_algorithms.supported_schemes()
    }
}

/// Un'impronta come si legge e si confronta.
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":")
}

/// I sì dati a mano: a un certificato (la sua impronta) o a una connessione senza cifratura.
/// Non entrano nelle esportazioni e non si possono importare.
pub(crate) struct Consents(pub PathBuf);

impl Consents {
    /// Un elenco che non si legge è un errore: trattarlo come vuoto farebbe sembrare nuovo un
    /// server che ha cambiato certificato, e il sì dopo cancellerebbe tutti gli altri.
    fn all(&self) -> Res<BTreeMap<String, String>> {
        match std::fs::read(&self.0) {
            Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("{} è danneggiato: {e}", self.0.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(BTreeMap::new()),
            Err(e) => Err(format!("{}: {e}", self.0.display())),
        }
    }

    pub fn get(&self, key: &str) -> Res<Option<String>> {
        Ok(self.all()?.remove(key))
    }

    pub fn set(&self, key: &str, value: &str) -> Res<()> {
        static TURN: LazyLock<Mutex<()>> = LazyLock::new(Default::default);
        if self.0.as_os_str().is_empty() {
            return Ok(());
        }
        let _turn = TURN.lock().unwrap();
        let mut all = self.all()?;
        all.insert(key.into(), value.into());
        disk::write(&self.0, &serde_json::to_vec_pretty(&all).map_err(err)?)
    }
}

pub(crate) struct Wire {
    pub session: Session,
    pub env: Env,
    pub parent: Option<Arc<Conn>>,
    pub link: Arc<Link>,
    held: Arc<Held>,
    /// Password chieste lungo la strada, da ricordare se la persona lo ha voluto. Assente a luogo aperto.
    keep: Mutex<Option<Vec<(String, String)>>>,
    /// L'ultimo motivo per cui la linea non c'era.
    last: Mutex<String>,
    /// Cartelle di cui si è già detto che qualche nome manca.
    told: Mutex<HashSet<String>>,
    check: Arc<Check>,
    tls: Arc<ClientConfig>,
    consents: Consents,
}

impl Wire {
    pub async fn new(session: Session, parent: Option<Arc<Conn>>, mut env: Env) -> Res<Self> {
        if parent.is_none() && session.proxy.kind == "command" {
            return Err("Un programma come proxy funziona solo con SSH: per questa connessione scegli SOCKS5, HTTP o un jump host".into());
        }
        let roots = match env.mode.roots.clone() {
            Some(r) => r,
            // Il sistema può metterci un po': fuori dal runtime.
            None => tokio::task::spawn_blocking(|| {
                let mut store = RootCertStore::empty();
                store.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
                Arc::new(store)
            })
            .await
            .map_err(err)?,
        };
        let crypto = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let known = if roots.is_empty() { None } else { Some(WebPkiServerVerifier::builder_with_provider(roots, crypto.clone()).build().map_err(err)?) };
        let consents = Consents(if env.mode.trusted.as_os_str().is_empty() { PathBuf::new() } else { env.mode.trusted.with_file_name("places.json") });
        let check = Arc::new(Check { known, crypto: crypto.clone(), pin: Mutex::new(None), bad: Mutex::new(None) });
        let tls = ClientConfig::builder_with_provider(crypto).with_safe_default_protocol_versions().map_err(err)?
            .dangerous().with_custom_certificate_verifier(check.clone()).with_no_client_auth();
        // Il proxy può volere la password a ogni collegamento: basta scriverla una volta.
        env.mode.again = true;
        let held = env.mode.typed.hold();
        let w = Wire { session, env, parent, held, link: line_of_place(), keep: Mutex::new(Some(vec![])), last: Mutex::default(), told: Mutex::default(), check, tls: Arc::new(tls), consents };
        *w.check.pin.lock().unwrap() = w.consents.get(&w.key("cert"))?;
        Ok(w)
    }

    fn key(&self, what: &str) -> String {
        format!("{what} {}:{}", self.session.host.to_lowercase(), self.session.port)
    }

    pub fn open(&self) -> bool {
        self.session.tls == "none"
    }

    /// Ciò che viaggia senza cifratura si dice prima, e si ricorda solo per questo server e per `way`,
    /// la strada: per un'altra lo stesso indirizzo può essere un altro computer, su una rete di cui non fidarsi.
    pub async fn consent(&self, way: &str, message: &str) -> Res<()> {
        let key = format!("open {} {way}", self.session.protocol);
        if !self.open() || self.consents.get(&key)?.is_some() {
            return Ok(());
        }
        self.env.ask(Ask {
            kind: "open",
            title: format!("{}:{} non è protetto", self.session.host, self.session.port),
            message: message.into(),
            fields: vec![],
            can_remember: false,
            change: None,
        })
        .await
        .ok_or("Connessione senza protezione non accettata")?;
        self.consents.set(&key, "yes")
    }

    /// Un certificato che non convince: decide la persona. Con un sì si può riprovare, altrimenti
    /// resta l'errore `e`.
    pub async fn trust(&self, e: String) -> Res<()> {
        let Some(bad) = self.check.bad.lock().unwrap().take() else { return Err(e) };
        let old = self.check.pin.lock().unwrap().clone();
        let refused = |more: &str| format!("Il certificato del server non è valido. {}{more}", bad.why);
        if bad.never {
            return Err(refused(""));
        }
        if self.env.mode.automatic {
            return Err(refused(" Connessione rifiutata: per decidere, apri tu la connessione."));
        }
        let first = if old.is_some() {
            "ATTENZIONE: non è il certificato che avevi accettato. Il server può averlo rinnovato, oppure qualcuno sta intercettando la connessione."
        } else {
            "Il certificato non garantisce che questo sia davvero il tuo server."
        };
        self.env.ask(Ask {
            kind: "certificate",
            title: format!("Verifica {}:{}", self.session.host, self.session.port),
            message: format!("{first}\n\n{}\n\nImpronta SHA-256:\n{}\n\nAccettalo solo se l'impronta è quella che ti ha dato chi gestisce il server. Vale solo per questo server.", bad.why, bad.print),
            fields: vec![],
            can_remember: false,
            change: None,
        })
        .await
        .ok_or("Certificato del server non accettato")?;
        self.consents.set(&self.key("cert"), &bad.print)?;
        *self.check.pin.lock().unwrap() = Some(bad.print);
        Ok(())
    }

    /// Chiede la password, o la chiave segreta, di questa connessione. `true`: da ricordare.
    async fn secret(&self, wrong: bool, can_remember: bool) -> Res<(String, bool)> {
        let s = &self.session;
        let label = if s.protocol == "s3" { "Chiave segreta" } else { "Password" };
        let who = if s.user.is_empty() { String::new() } else { format!("{}@", s.user) };
        let a = self.env.ask(Ask {
            kind: "secret",
            title: format!("{who}{}:{}", s.host, s.port),
            message: if wrong { "Password non accettata, riprova.".into() } else { String::new() },
            fields: vec![Field { label: label.into(), echo: false }],
            can_remember: can_remember && !s.id.is_empty(),
            change: None,
        })
        .await
        .ok_or("Accesso annullato")?;
        Ok((a.values.into_iter().next().unwrap_or_default(), a.remember))
    }

    /// La password di adesso. Se intanto la cassaforte si è bloccata si rilegge, o si chiede di nuovo:
    /// chi sta copiando aspetta. Rinunciare chiude il luogo, altrimenti ogni richiesta la richiederebbe.
    pub async fn password(&self) -> Got<Zeroizing<String>> {
        let find = async {
            if let Some(p) = self.held.get() {
                return Ok(p);
            }
            let _turn = self.held.turn.lock().await;
            // Chi era prima in fila può aver rinunciato.
            if self.link.is_closed() {
                return Err(Fail::Lost);
            }
            if let Some(p) = self.held.get() {
                return Ok(p);
            }
            let times = self.held.times();
            let found = match self.env.saved(&self.session.secret_id()).await {
                Some(p) => Ok(p),
                None => self.secret(false, false).await.map(|a| a.0),
            };
            match found {
                Ok(p) => {
                    self.held.set(times, &p);
                    Ok(p.into())
                }
                Err(e) => {
                    *self.last.lock().unwrap() = e;
                    self.link.shut();
                    Err(Fail::Lost)
                }
            }
        };
        self.guard(find).await?
    }

    /// La password che è già in memoria, senza chiedere né leggere altro.
    pub fn known(&self) -> Option<Zeroizing<String>> {
        self.held.get()
    }

    /// Il luogo è aperto: ciò che la persona ha voluto ricordare finora.
    pub fn kept(&self) -> Vec<(String, String)> {
        self.keep.lock().unwrap().take().unwrap_or_default()
    }

    /// Il server non accetta la password. Se è stata ripresa dopo un blocco può essere scritta male:
    /// la prossima volta si prende di nuovo.
    pub fn refused(&self) -> bool {
        let again = self.held.times() > 0;
        if again {
            self.held.forget();
        }
        again
    }

    /// Un collegamento nuovo, ancora in chiaro.
    pub async fn tcp(&self, port: u16) -> Res<Pipe> {
        let s = &self.session;
        let r = async {
            if let Some(p) = &self.parent {
                let ch = p.handle.channel_open_direct_tcpip(s.host.clone(), port.into(), "127.0.0.1", 0);
                let ch = tokio::time::timeout(Duration::from_secs(20), ch).await.map_err(|_| "Tempo scaduto: il server non risponde")?;
                return Ok(Box::new(ch.map_err(|e| format!("Il jump host non riesce a raggiungerlo: {e}"))?.into_stream()) as Pipe);
            }
            if matches!(s.proxy.kind.as_str(), "socks5" | "http") {
                let (tcp, keep) = proxy::dial(&s.proxy, &s.host, port, &self.env).await?;
                match self.keep.lock().unwrap().as_mut() {
                    Some(all) => all.extend(keep),
                    // Si conserva solo connettendosi: spuntarlo dopo non deve sembrare riuscito.
                    None if keep.is_some() => (self.env.notice)("Password del proxy non salvata: riapri la connessione per salvarla".into()),
                    None => {}
                }
                return Ok(Box::new(tcp) as Pipe);
            }
            let tcp = tokio::time::timeout(Duration::from_secs(15), self.env.mode.net.dial(&s.host, port))
                .await
                .map_err(|_| "Tempo scaduto: il server non risponde")?
                .map_err(err)?;
            let _ = tcp.set_nodelay(true);
            Ok::<_, String>(Box::new(tcp) as Pipe)
        };
        r.await.inspect_err(|e| *self.last.lock().unwrap() = e.clone())
    }

    /// Lo stesso collegamento, da qui in poi cifrato.
    pub async fn secure(&self, pipe: Pipe) -> Res<Pipe> {
        let name = ServerName::try_from(self.session.host.clone()).map_err(|_| "Indirizzo non valido")?;
        let tls = tokio_rustls::TlsConnector::from(self.tls.clone()).connect(name, pipe);
        let tls = tokio::time::timeout(Duration::from_secs(20), tls).await.map_err(|_| "Tempo scaduto: il server non risponde".to_string())
            .and_then(|r| r.map_err(|e| format!("Il server non accetta una connessione protetta (TLS): {e}")));
        Ok(Box::new(tls.inspect_err(|e| *self.last.lock().unwrap() = e.clone())?))
    }

    /// Fa qualcosa finché il luogo è aperto: chiudendo la scheda si ferma tutto.
    pub async fn guard<T>(&self, act: impl Future<Output = T>) -> Got<T> {
        tokio::select! {
            r = act => Ok(r),
            _ = self.link.ended() => Err(Fail::Lost),
        }
    }

    /// Una richiesta è andata a vuoto: è la linea, o soltanto questa richiesta?
    pub async fn blame(&self, e: impl std::fmt::Display) -> Fail {
        *self.last.lock().unwrap() = e.to_string();
        let s = &self.session;
        // Un collegamento che si apre e poi tace, per esempio dietro un proxy, non è un server che risponde.
        let knock = async {
            let mut pipe = self.tcp(s.port).await?;
            if s.protocol == "ftp" && s.tls != "implicit" {
                let hello = tokio::time::timeout(Duration::from_secs(10), pipe.read_u8()).await;
                hello.map_err(err)?.map_err(err).map(drop)
            } else if self.open() { Ok(()) } else { self.secure(pipe).await.map(drop) }
        };
        match self.guard(knock).await {
            Ok(Ok(())) => Fail::Said(russh_sftp::protocol::StatusCode::Failure, format!("Il server ha interrotto la richiesta: {e}")),
            _ => Fail::Lost,
        }
    }

    /// `n` nomi di una cartella non si possono mostrare: si dice, una volta sola.
    pub fn odd(&self, path: &str, n: usize, first: &str) {
        if n > 0 && self.told.lock().unwrap().insert(path.into()) {
            (self.env.notice)(format!("In {path} ci sono nomi che qui non si possono mostrare: {n}. Il primo è {first}"));
        }
    }

    pub fn say(&self, text: String) {
        (self.env.notice)(text);
    }

    /// Il motivo, detto a parole, quando si è ancora all'inizio.
    pub fn told(&self, f: Fail) -> String {
        match f {
            Fail::Said(code, why) if why.is_empty() => code.to_string(),
            Fail::Said(_, why) => why,
            Fail::Lost => std::mem::take(&mut *self.last.lock().unwrap()),
        }
    }
}

/// La password da provare: quella salvata, quella già scritta in questa finestra, infine una nuova.
pub(crate) struct Keys<'a> {
    wire: &'a Wire,
    saved: Option<String>,
    /// Dove leggere quella salvata, una volta sola.
    id: Option<String>,
    /// L'ultima l'ha scritta la persona.
    typed: bool,
    recall: Recall,
    asked: u8,
    wrong: bool,
}

impl<'a> Keys<'a> {
    /// `way`: la strada fino al server. Dietro a un altro proxy lo stesso indirizzo può essere un altro computer.
    pub fn new(wire: &'a Wire, way: &str, env: &Env, saved: Option<String>) -> Self {
        let s = &wire.session;
        let recall = env.recall(format!("{} {way}", s.protocol));
        let id = saved.is_none().then(|| s.secret_id());
        Keys { wire, saved, id, typed: false, recall, asked: 0, wrong: false }
    }

    /// `true`: la persona vuole che si ricordi.
    pub async fn next(&mut self) -> Res<(String, bool)> {
        let times = self.wire.held.times();
        let found = self.find().await?;
        self.wire.held.set(times, &found.0);
        Ok(found)
    }

    async fn find(&mut self) -> Res<(String, bool)> {
        let saved = match (self.saved.take(), self.id.take()) {
            (None, Some(id)) => self.wire.env.saved(&id).await,
            (s, _) => s,
        };
        if let Some(p) = saved {
            return Ok((p, false));
        }
        self.typed = true;
        if let Some(p) = self.recall.next().await {
            return Ok((p, false));
        }
        self.asked += 1;
        self.wire.secret(self.wrong, true).await
    }

    /// Era sbagliata: se ne può provare un'altra?
    pub fn again(&mut self) -> bool {
        self.wrong = true;
        self.asked < 3
    }

    /// Era giusta. Restituisce ciò che va conservato.
    pub fn accepted(self, secret: &str, keep: bool) -> Vec<(String, String)> {
        // Quella salvata si rilegge ogni volta che ci si connette.
        if self.typed {
            self.recall.accepted(secret);
        }
        let mut out = self.wire.kept();
        out.extend(keep.then(|| (self.wire.session.secret_id().to_string(), secret.to_string())));
        out
    }
}

/// I secondi dal 1970 di una data nel calendario civile, sempre in UTC.
pub(crate) fn epoch(y: i64, m: i64, d: i64, hh: i64, mm: i64, ss: i64) -> Option<u32> {
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || !(0..24).contains(&hh) || !(0..60).contains(&mm) || !(0..=60).contains(&ss) || !(1900..3000).contains(&y) {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let days = y.div_euclid(400) * 146_097 + y.rem_euclid(400) * 365 + y.rem_euclid(400) / 4 - y.rem_euclid(400) / 100 + doy - 719_468;
    u32::try_from(days * 86_400 + hh * 3600 + mm * 60 + ss).ok()
}

pub(crate) const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];

pub(crate) fn month(name: &str) -> Option<i64> {
    MONTHS.iter().position(|m| m.eq_ignore_ascii_case(name)).map(|i| i as i64 + 1)
}

/// Le tre forme in cui arrivano le date: "Wed, 12 Oct 2009 17:50:00 GMT", "2009-10-12T17:50:30.000Z"
/// e "20091012175030".
pub(crate) fn date(text: &str) -> Option<u32> {
    let t = text.trim();
    if t.contains('T') && t.as_bytes().get(4) == Some(&b'-') || t.len() >= 14 && t.as_bytes()[..14].iter().all(u8::is_ascii_digit) {
        let n: String = t.split('.').next()?.chars().filter(char::is_ascii_digit).take(14).collect();
        let at = |a: usize, b: usize| n.get(a..b)?.parse::<i64>().ok();
        return epoch(at(0, 4)?, at(4, 6)?, at(6, 8)?, at(8, 10)?, at(10, 12)?, at(12, 14)?);
    }
    let mut w = t.split_once(", ")?.1.split_whitespace();
    let (d, m, y) = (w.next()?.parse().ok()?, month(w.next()?)?, w.next()?.parse().ok()?);
    let mut h = w.next()?.split(':').map(|n| n.parse::<i64>().ok());
    epoch(y, m, d, h.next()??, h.next()??, h.next()??)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_dei_server() {
        for t in ["Mon, 12 Oct 2009 17:50:30 GMT", "2009-10-12T17:50:30.000Z", "2009-10-12T17:50:30Z", "20091012175030", "20091012175030.123"] {
            assert_eq!(date(t), Some(1_255_369_830), "{t}");
        }
        assert_eq!(date("Thu, 29 Feb 2024 00:00:00 GMT"), Some(1_709_164_800));
        assert_eq!(epoch(1970, 1, 1, 0, 0, 0), Some(0));
        for t in ["", "ieri", "Mon, 12 Oct", "2009-13-12T17:50:30Z", "00000000000000", "Mon, x y z", "1é34567890T12-"] {
            assert_eq!(date(t), None, "{t}");
        }
    }
}
