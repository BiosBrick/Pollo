//! Sessioni salvate (JSON). I segreti passano da `secrets.rs`.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::disk;
use crate::proxy::Proxy;
use crate::ssh::{err, Res};
use crate::tunnel::TunnelSpec;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Session {
    /// "ssh" (anche se vuoto), "telnet", "serial", "vnc", "rdp", "s3", "webdav" oppure "ftp"
    pub protocol: String,
    /// Vuoto per le connessioni rapide non salvate.
    pub id: String,
    pub name: String,
    pub folder: String,
    pub host: String,
    pub port: u16,
    pub user: String,
    /// "auto", "password", "key" oppure "agent"
    pub auth: String,
    pub key_path: String,
    /// Certificato OpenSSH della chiave; vuoto = quello accanto al file, se c'è.
    pub certificate: String,
    /// Agent da usare: vuoto = il primo che ha chiavi, "none" = nessuno, oppure il suo percorso.
    pub agent: String,
    /// Impronta dell'unica chiave dell'agent da offrire.
    pub agent_key: String,
    /// Id di un'identità: utente e accesso sono i suoi. Vuoto = quelli scritti qui, "folder" = come la cartella.
    pub identity: String,
    /// Id della sessione da usare come jump host; vuoto = come la cartella, "none" = nessuno.
    pub jump: String,
    /// Vale per il primo salto: dietro un jump host non serve.
    pub proxy: Proxy,
    /// Accetta anche i metodi vecchi e deboli. Solo per questa connessione.
    pub legacy: bool,
    /// Segue il file di configurazione di OpenSSH.
    pub linked: bool,
    /// Id del catalogo di squadra da cui arriva; vuoto = è di questo computer.
    pub team: String,
    pub tunnels: Vec<TunnelSpec>,
    pub x11: bool,
    pub agent_forward: bool,
    /// Secondi tra un controllo della linea e l'altro; 0 = predefinito.
    pub keepalive: u32,
    /// Protezione di S3, WebDAV e FTP: "" = TLS, "implicit" = TLS dal primo byte (solo FTP), "none" = in chiaro.
    pub tls: String,
    /// Cartella di partenza di un luogo di soli file; per S3 comincia dal contenitore (bucket).
    pub base: String,
    /// Regione di S3; vuota = ricavata dall'indirizzo.
    pub region: String,
    /// Velocità della porta seriale (il percorso è in `host`).
    pub baud: u32,
    /// Da 5 a 8; zero (sessioni vecchie) vale 8.
    pub data_bits: u8,
    /// "" (nessuna), "even" oppure "odd"
    pub parity: String,
    /// 1 (anche se zero) oppure 2
    pub stop_bits: u8,
    /// Controllo di flusso: "" (nessuno), "xonxoff" oppure "rtscts"
    pub flow: String,
    /// Millisecondi di pausa tra le righe incollate.
    pub paste_delay: u32,
    // Catalogo
    pub tags: Vec<String>,
    /// "" (come la cartella), "none", "dev", "test" oppure "prod"
    pub env: String,
    pub favorite: bool,
    pub notes: String,
    /// Comando scritto nella shell appena aperta.
    pub start_command: String,
    /// "terminal" (anche se vuoto), "files" oppure "server"
    pub open_with: String,
    /// Schema di colori del terminale; vuoto = quello delle impostazioni.
    pub scheme: String,
    /// Tipo di terminale dichiarato al server; vuoto = "xterm-256color".
    pub term_type: String,
    /// Variabili d'ambiente, una per voce: "NOME=valore".
    pub env_vars: Vec<String>,
    /// Registro automatico: "" segue la cartella, "on" sempre, "off" mai.
    pub log: String,
    /// "off" non conserva le versioni precedenti dei file cambiati su questo server.
    pub versions: String,
    /// Cronologia dei comandi: "" come le impostazioni, "on" oppure "off".
    pub history: String,
    /// Il terminale continua sul server quando cade la linea (serve tmux).
    pub keep: bool,
    // Desktop remoto
    /// "" si apre nella scheda, "system" con il programma del sistema.
    pub viewer: String,
    /// Disposizione dei tasti, come la numera Windows ("00000410"); vuota = si scrive con la tastiera di qui.
    pub keyboard: String,
    /// Il programma del sistema può scambiare gli appunti con il server.
    pub share_clipboard: bool,
}

impl Session {
    pub fn is_ssh(&self) -> bool {
        self.protocol.is_empty() || self.protocol == "ssh"
    }

    /// Un luogo di soli file, senza terminale.
    pub fn is_place(&self) -> bool {
        matches!(self.protocol.as_str(), "s3" | "webdav" | "ftp")
    }

    /// La apre il motore, che sa passare anche da un proxy.
    pub fn is_ours(&self) -> bool {
        self.is_ssh() || self.is_place()
    }

    /// Nome, cartella e indirizzo arrivano da fuori: qui non si cambiano.
    pub fn fixed(&self) -> bool {
        self.linked || !self.team.is_empty()
    }

    /// Lo stesso indirizzo di prima. La strada per arrivarci conta quanto l'indirizzo: per decidere
    /// di una password vale [`crate::identity::Shared::places`].
    pub fn same_place(&self, o: &Session) -> bool {
        let kind = |s: &Session| if s.is_ssh() { String::new() } else { s.protocol.clone() };
        kind(self) == kind(o) && self.host.eq_ignore_ascii_case(&o.host) && self.port == o.port
    }

    /// Il nome del suo segreto: quello di un'identità è uno solo per tutti.
    /// Vale per una connessione passata da [`crate::identity::Shared::dress`].
    pub fn secret_id(&self) -> String {
        if self.identity.is_empty() { self.id.clone() } else { crate::identity::secret_id(&self.identity) }
    }

    pub fn terminal(&self) -> &str {
        if self.term_type.is_empty() { "xterm-256color" } else { &self.term_type }
    }
}

/// "NOME=valore" con un nome che ogni shell accetta. Vale anche per ciò che arriva da un
/// file: in un comando una voce diversa sarebbe un'opzione, non una variabile.
pub fn is_var(text: &str) -> bool {
    text.split_once('=').is_some_and(|(name, value)| {
        name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            && !value.contains(['\n', '\r', '\0'])
    })
}

pub fn dir() -> Res<PathBuf> {
    Ok(dirs::config_dir().ok_or("Cartella di configurazione non trovata")?.join("Shellhen"))
}

pub fn file() -> Res<PathBuf> {
    Ok(dir()?.join("sessions.json"))
}

pub fn load(path: &Path) -> Res<Vec<Session>> {
    match std::fs::read(path) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("{} è danneggiato: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(err(e)),
    }
}

pub fn save(path: &Path, sessions: &[Session]) -> Res<()> {
    disk::write(path, &serde_json::to_vec_pretty(sessions).map_err(err)?)
}

/// Catena di sessioni dal primo jump host alla destinazione.
pub fn chain(target: Session, all: &[Session]) -> Res<Vec<Session>> {
    let mut hops = vec![target];
    loop {
        let jump = &hops[hops.len() - 1].jump;
        if jump.is_empty() {
            hops.reverse();
            return Ok(hops);
        }
        if hops.iter().any(|h| &h.id == jump) {
            return Err("I jump host formano un ciclo".into());
        }
        let next = all.iter().find(|s| &s.id == jump).ok_or("Il jump host non esiste più")?;
        if !next.is_ssh() {
            return Err("Un jump host deve essere una sessione SSH".into());
        }
        hops.push(next.clone());
    }
}

// ---- connessioni eliminate ----

/// Di queste resta da togliere ciò che si conserva qui. Sta sul disco: l'app può chiudersi prima.
fn removed(dir: &Path) -> Res<BTreeSet<String>> {
    match std::fs::read(dir.join("removed.json")) {
        Ok(b) => serde_json::from_slice(&b).map_err(err),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
        Err(e) => Err(err(e)),
    }
}

fn write_removed(dir: &Path, ids: &BTreeSet<String>) -> Res<()> {
    disk::write(&dir.join("removed.json"), &serde_json::to_vec(ids).map_err(err)?)
}

/// Prima di togliere delle connessioni dal catalogo. Si chiama tenendo [`crate::backup::lock`].
pub fn removing(dir: &Path, ids: &[String]) -> Res<()> {
    // Un elenco rovinato non deve impedire di eliminare.
    let mut all = removed(dir).unwrap_or_default();
    all.extend(ids.iter().filter(|id| !id.is_empty()).cloned());
    write_removed(dir, &all)
}

/// Fa dimenticare a `forget` le connessioni eliminate che sceglie `pick`. Quelle tornate nel
/// catalogo restano; ciò che non riesce si riprova al prossimo avvio, o quando si sblocca la cassaforte.
pub fn sweep(dir: &Path, pick: impl Fn(&str) -> bool, forget: impl Fn(&str) -> Res<()>) -> Res<()> {
    let gone: Vec<String> = {
        let _guard = crate::backup::lock(dir)?;
        let mut left = removed(dir)?;
        if left.is_empty() {
            return Ok(());
        }
        let all = load(&dir.join("sessions.json"))?;
        let gone = left.iter().filter(|id| pick(id) && !all.iter().any(|s| s.id == **id)).cloned().collect();
        left.retain(|id| !all.iter().any(|s| s.id == *id));
        write_removed(dir, &left)?;
        gone
    };
    let mut result = Ok(());
    for id in gone {
        if let Err(e) = forget(&id) {
            result = Err(e);
            continue;
        }
        let _guard = crate::backup::lock(dir)?;
        let mut left = removed(dir)?;
        left.remove(&id);
        write_removed(dir, &left)?;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn importate_senza_avvio_ne_metodi_vecchi() {
        let t = TunnelSpec { auto_start: true, ..Default::default() };
        let mut all = vec![];
        let session = Session { host: "h".into(), port: 22, tunnels: vec![t], legacy: true, linked: true, team: "t".into(), share_clipboard: true, viewer: "system".into(), history: "on".into(), log: "on".into(), versions: "off".into(), ..Default::default() };
        crate::import::apply(&mut all, vec![crate::import::Pick { session, into: None }], &crate::identity::Shared::of(&Default::default(), &Default::default())).unwrap();
        assert!(!all[0].tunnels[0].auto_start && !all[0].legacy && !all[0].fixed());
        assert!(!all[0].share_clipboard && all[0].viewer.is_empty());
        assert_eq!([&all[0].history, &all[0].log, &all[0].versions], ["", "", ""]);
    }

    #[test]
    fn cio_che_resta_di_una_connessione_eliminata_se_ne_va_al_prossimo_avvio() {
        let d = tempfile::tempdir().unwrap();
        let key = || Ok([7; 32]);
        let drop_all = |id: &str| crate::checkup::forget(d.path(), id);
        for id in ["resta", "tolta", "tornata"] {
            crate::checkup::save(d.path(), id, 1, &serde_json::json!({}), key).unwrap();
        }
        let one = |id: &str| Session { id: id.into(), ..Default::default() };
        // Eliminate, poi l'app si chiude prima di aver tolto il resto; una torna con Annulla.
        removing(d.path(), &["tolta".into(), "tornata".into()]).unwrap();
        // Con un catalogo illeggibile non si tocca nulla.
        std::fs::write(d.path().join("sessions.json"), "{rotto").unwrap();
        assert!(sweep(d.path(), |_| true, drop_all).is_err());
        save(&d.path().join("sessions.json"), &[one("resta"), one("tornata")]).unwrap();
        assert!(sweep(d.path(), |_| true, |_| Err("portachiavi chiuso".into())).is_err());
        assert_eq!(crate::checkup::list(d.path()).unwrap().len(), 3);
        sweep(d.path(), |id| id == "altra", |_| panic!("non chiesta")).unwrap();
        sweep(d.path(), |_| true, drop_all).unwrap();
        assert_eq!(crate::checkup::list(d.path()).unwrap().into_keys().collect::<Vec<_>>(), ["resta", "tornata"]);
        // Fatto una volta, non c'è altro da togliere.
        sweep(d.path(), |_| true, |_| panic!("già fatto")).unwrap();
        assert!(removed(d.path()).unwrap().is_empty());
    }

    #[test]
    fn ciclo_di_jump() {
        let a = Session { id: "a".into(), jump: "b".into(), ..Default::default() };
        let b = Session { id: "b".into(), jump: "a".into(), ..Default::default() };
        assert!(chain(a.clone(), &[a, b]).is_err());
    }

    #[test]
    fn salva_e_ricarica() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("x/s.json");
        assert!(load(&f).unwrap().is_empty());
        save(&f, &[Session { name: "a".into(), ..Default::default() }]).unwrap();
        assert_eq!(load(&f).unwrap()[0].name, "a");
        // I cataloghi delle versioni precedenti non hanno le voci nuove.
        assert_eq!(load(&f).unwrap()[0].terminal(), "xterm-256color");
        std::fs::write(&f, r#"[{"name":"b","termType":"vt100","envVars":["A=1"]}]"#).unwrap();
        let b = &load(&f).unwrap()[0];
        assert_eq!((b.terminal(), b.env_vars[0].as_str()), ("vt100", "A=1"));
        std::fs::write(&f, "{rotto").unwrap();
        assert!(load(&f).is_err());
    }
}
