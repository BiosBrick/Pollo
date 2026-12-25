//! Agent SSH: quali ci sono su questo computer, che chiavi hanno e come raggiungerli.

use std::path::PathBuf;
use std::time::Duration;

use russh::keys::agent::client::{AgentClient, AgentStream};
use russh::keys::agent::AgentIdentity;
use russh::keys::{Algorithm, HashAlg};
use russh::AgentAuthError;
use serde::Serialize;

#[cfg(unix)]
use crate::ssh::expand_home;
use crate::ssh::Mode;

pub type Stream = Box<dyn AgentStream + Send + Unpin>;
pub type Agent = AgentClient<Stream>;

#[derive(Serialize)]
pub struct Key {
    /// Commento della chiave: di solito è il nome dato dal gestore di password.
    pub name: String,
    pub kind: String,
    pub fingerprint: String,
}

#[derive(Serialize)]
pub struct Info {
    /// Ciò che si salva nella connessione; vuoto per quello del sistema.
    pub id: String,
    pub name: String,
    pub keys: Vec<Key>,
}

/// Percorsi noti dei programmi che fanno da agent. Chi apre l'app dal desktop
/// spesso non ha `SSH_AUTH_SOCK`, che si imposta nella shell.
#[cfg(unix)]
fn known() -> Vec<(&'static str, PathBuf)> {
    let mut v: Vec<(&str, PathBuf)> = [
        ("1Password", "~/.1password/agent.sock"),
        #[cfg(target_os = "macos")]
        ("1Password", "~/Library/Group Containers/2BUA8C4S2C.com.1password/t/agent.sock"),
        ("Bitwarden", "~/.bitwarden-ssh-agent.sock"),
        #[cfg(target_os = "macos")]
        ("Bitwarden", "~/Library/Containers/com.bitwarden.desktop/Data/.bitwarden-ssh-agent.sock"),
        #[cfg(not(target_os = "macos"))]
        ("Bitwarden", "~/.var/app/com.bitwarden.desktop/data/.bitwarden-ssh-agent.sock"),
        #[cfg(not(target_os = "macos"))]
        ("Bitwarden", "~/snap/bitwarden/current/.bitwarden-ssh-agent.sock"),
        ("Proton Pass", "~/.ssh/proton-pass-agent.sock"),
        #[cfg(target_os = "macos")]
        ("Secretive", "~/Library/Containers/com.maxgoedjen.Secretive.SecretAgent/Data/socket.ssh"),
        ("GnuPG", "~/.gnupg/S.gpg-agent.ssh"),
    ]
    .into_iter()
    .map(|(n, p)| (n, expand_home(p)))
    .collect();
    if let Some(run) = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from) {
        for (n, p) in [("OpenSSH", "ssh-agent.socket"), ("GNOME", "gcr/ssh"), ("GNOME", "keyring/ssh"), ("GnuPG", "gnupg/S.gpg-agent.ssh")] {
            v.push((n, run.join(p)));
        }
    }
    v.retain(|(_, p)| p.exists());
    v
}

/// Su Windows 1Password e Bitwarden usano lo stesso canale di OpenSSH.
#[cfg(windows)]
fn known() -> Vec<(&'static str, PathBuf)> {
    vec![("Pageant", "pageant".into())]
}

/// Quelli da provare quando non se ne è scelto uno: prima quello del sistema.
fn all() -> Vec<(String, String)> {
    let mut v = vec![(String::new(), String::new())];
    for (name, path) in known() {
        let id = path.display().to_string();
        if !v.iter().any(|(n, _)| n == name) && Some(path.as_os_str()) != std::env::var_os("SSH_AUTH_SOCK").as_deref() {
            v.push((name.into(), id));
        }
    }
    v
}

/// `which` come `IdentityAgent`: vuoto o "SSH_AUTH_SOCK" è quello del sistema,
/// "$NOME" una variabile, altrimenti un percorso.
#[cfg(unix)]
pub async fn stream(which: &str) -> Option<Stream> {
    let path = match which {
        "none" => return None,
        "" | "SSH_AUTH_SOCK" => std::env::var_os("SSH_AUTH_SOCK")?.into(),
        w => match w.strip_prefix('$') {
            Some(name) => std::env::var_os(name.trim_matches(['{', '}']))?.into(),
            None => expand_home(w),
        },
    };
    Some(AgentClient::connect_uds(path).await.ok()?.into_inner())
}

#[cfg(windows)]
pub async fn stream(which: &str) -> Option<Stream> {
    let pipe = match which {
        "none" => return None,
        "" | "SSH_AUTH_SOCK" => r"\\.\pipe\openssh-ssh-agent",
        "pageant" => return Some(AgentClient::connect_pageant().await.ok()?.into_inner()),
        w => w,
    };
    Some(AgentClient::connect_named_pipe(pipe).await.ok()?.into_inner())
}

/// Un agent bloccato, o che aspetta di essere aperto, non deve fermare tutto.
async fn ask(which: &str, wait: u64) -> Option<(Agent, Vec<AgentIdentity>)> {
    tokio::time::timeout(Duration::from_secs(wait), async {
        let mut a = AgentClient::connect(stream(which).await?);
        let ids = a.request_identities().await.ok()?;
        Some((a, ids))
    })
    .await
    .ok()?
}

/// Agent da usare, con le sue chiavi oppure con quella sola di impronta `only`.
/// Senza una scelta è il primo che ne ha; il primo valore dice quale.
pub async fn open(which: &str, only: &str) -> Option<(String, Agent, Vec<AgentIdentity>)> {
    // Un agent scelto può aver bisogno del tempo per sbloccarlo.
    let (list, wait) = if which.is_empty() { (all().into_iter().map(|(_, id)| id).collect(), 5) } else { (vec![which.to_string()], 60) };
    for id in list {
        let Some((agent, mut ids)) = ask(&id, wait).await else { continue };
        ids.retain(|i| only.is_empty() || fingerprint(i) == only);
        // Il certificato, se c'è, prima della chiave nuda.
        ids.sort_by_key(|i| !only.is_empty() && matches!(i, AgentIdentity::PublicKey { .. }));
        if !ids.is_empty() {
            return Some((id, agent, ids));
        }
    }
    None
}

pub fn comment(id: &AgentIdentity) -> &str {
    match id {
        AgentIdentity::PublicKey { comment, .. } | AgentIdentity::Certificate { comment, .. } => comment,
    }
}

pub fn fingerprint(id: &AgentIdentity) -> String {
    id.public_key().fingerprint(HashAlg::Sha256).to_string()
}

/// La chiave sta in un dispositivo di sicurezza (FIDO2), che firma solo se lo si tocca.
pub fn on_device(a: &Algorithm) -> bool {
    matches!(a, Algorithm::SkEd25519 | Algorithm::SkEcdsaSha2NistP256)
}

/// Il dispositivo non c'è, non è stato toccato in tempo, o non ha ricevuto il PIN: l'agent non dice quale.
pub const UNSIGNED: &str = "Il dispositivo di sicurezza non ha firmato: controlla che sia collegato, riprova e toccalo quando lampeggia";
/// L'agent ha detto di no, ed è pronto per un'altra domanda. Dopo un'attesa scaduta invece
/// potrebbe rispondere ancora a quella di prima.
pub fn declined(e: &AgentAuthError) -> bool {
    matches!(e, AgentAuthError::Key(russh::keys::Error::AgentFailure))
}

/// Più di quanto aspettano i dispositivi, che dopo circa mezzo minuto rinunciano da soli.
const TOUCH: Duration = Duration::from_secs(90);

/// Fa firmare all'agent; se serve toccare un dispositivo lo dice, e solo mentre aspetta davvero.
pub struct Signer<'a> {
    pub agent: &'a mut Agent,
    pub mode: &'a Mode,
    pub who: String,
    pub device: bool,
}

/// Toglie l'avviso anche se la connessione viene annullata a metà.
struct Waiting<'a>(&'a Mode, &'a str);

impl Waiting<'_> {
    fn say(&self, on: bool) {
        if let Some(f) = &self.0.touch {
            f(self.1, on);
        }
    }
}

impl Drop for Waiting<'_> {
    fn drop(&mut self) {
        self.say(false);
    }
}

impl russh::Signer for Signer<'_> {
    type Error = AgentAuthError;

    async fn auth_sign(&mut self, key: &AgentIdentity, hash: Option<HashAlg>, data: Vec<u8>) -> Result<Vec<u8>, AgentAuthError> {
        if !self.device {
            return self.agent.auth_sign(key, hash, data).await;
        }
        // Si aspetta una persona, non il server.
        let _pause = self.mode.pause();
        let waiting = Waiting(self.mode, &self.who);
        waiting.say(true);
        tokio::time::timeout(TOUCH, self.agent.auth_sign(key, hash, data)).await.unwrap_or(Err(russh::keys::Error::AgentProtocolError.into()))
    }
}

/// Le chiavi di un agent, se risponde.
pub async fn describe(name: String, id: String) -> Option<Info> {
    let (_, ids) = ask(&id, 20).await?;
    let mut keys: Vec<Key> = vec![];
    for i in &ids {
        let fingerprint = fingerprint(i);
        // Una chiave e il suo certificato hanno la stessa impronta.
        if !keys.iter().any(|k| k.fingerprint == fingerprint) {
            keys.push(Key { name: comment(i).into(), kind: i.public_key().algorithm().to_string(), fingerprint });
        }
    }
    Some(Info { id, name, keys })
}

/// Agent raggiungibili, per sceglierne uno; `extra`: quello già scelto.
pub async fn list(extra: &str) -> Vec<Info> {
    let mut found = all();
    if !extra.is_empty() && extra != "none" && !found.iter().any(|(_, id)| id == extra) {
        found.push((extra.into(), extra.into()));
    }
    let mut out = vec![];
    for (name, id) in found {
        out.extend(describe(name, id).await);
    }
    out
}
