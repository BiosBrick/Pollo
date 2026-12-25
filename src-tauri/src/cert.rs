//! Certificati OpenSSH: chi li ha firmati, per chi valgono e fino a quando.
//! Le stesse regole di OpenSSH, con un motivo leggibile quando non vanno bene.

use russh::keys::ssh_key::certificate::CertType;
use russh::keys::{Algorithm, Certificate, HashAlg, PublicKey};
use serde::Serialize;

use crate::diary::stamp;
use crate::known::glob;
use crate::ssh::Res;

/// Ciò che si mostra di un certificato nei dettagli della connessione.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Signed {
    /// Nome dato da chi lo ha firmato.
    pub id: String,
    /// Impronta della chiave che lo ha firmato.
    pub authority: String,
    /// Server o utenti per cui vale.
    pub names: Vec<String>,
    /// Secondi dal 1970; assente = senza scadenza.
    pub until: Option<u64>,
}

pub fn authority(c: &Certificate) -> PublicKey {
    PublicKey::from(c.signature_key().clone())
}

pub fn describe(c: &Certificate) -> Signed {
    Signed {
        id: c.key_id().into(),
        authority: authority(c).fingerprint(HashAlg::Sha256).to_string(),
        names: c.valid_principals().to_vec(),
        until: Some(c.valid_before()).filter(|t| *t != u64::MAX),
    }
}

pub fn now() -> u64 {
    std::time::UNIX_EPOCH.elapsed().map_or(0, |d| d.as_secs())
}

/// Un nome scritto da altri finisce in un messaggio: niente caratteri che lo falsino.
fn names(c: &Certificate) -> String {
    crate::backup::clean(&c.valid_principals().join(", ")).replace('\n', " ").chars().take(200).collect()
}

/// Vale adesso?
fn dates(c: &Certificate, now: u64) -> Res<()> {
    let day = |t: u64| stamp(t).replace('Z', " UTC");
    if now < c.valid_after() {
        return Err(match c.valid_after() {
            u64::MAX => "Il certificato non vale mai".into(),
            t => format!("Il certificato non vale ancora: comincia il {}", day(t)),
        });
    }
    if now >= c.valid_before() {
        return Err(format!("Il certificato è scaduto il {}", day(c.valid_before())));
    }
    Ok(())
}

/// Il certificato di un server, firmato da un'autorità già riconosciuta, vale per `host`?
pub fn host(c: &Certificate, host: &str, now: u64) -> Res<()> {
    if c.verify_signature().is_err() {
        return Err("La firma del certificato non è valida".into());
    }
    if c.cert_type() != CertType::Host {
        return Err("Il certificato è per una persona, non per un server".into());
    }
    dates(c, now)?;
    let host = host.to_lowercase();
    if c.valid_principals().is_empty() {
        return Err("Il certificato non dice per quali server vale".into());
    }
    if !c.valid_principals().iter().any(|p| glob(p.as_bytes(), host.as_bytes())) {
        return Err(format!("Il certificato vale per {}, non per {host}", names(c)));
    }
    if !c.critical_options().is_empty() {
        return Err("Il certificato ha condizioni che Shellhen non conosce".into());
    }
    if matches!(c.signature().algorithm(), Algorithm::Dsa | Algorithm::Rsa { hash: None }) {
        return Err("Il certificato è firmato con un metodo vecchio e debole".into());
    }
    Ok(())
}

/// Il certificato di una persona si può presentare per la chiave `key`?
pub fn user(c: &Certificate, key: &PublicKey, now: u64) -> Res<()> {
    if c.public_key() != key.key_data() {
        return Err("Il certificato è di un'altra chiave".into());
    }
    if c.cert_type() != CertType::User {
        return Err("Il certificato è per un server, non per una persona".into());
    }
    dates(c, now)
}

/// Perché il server può averlo rifiutato: non è detto, i nomi li decide lui.
pub fn refused(c: &Certificate, user: &str) -> String {
    if c.valid_principals().is_empty() || c.valid_principals().iter().any(|p| p == user) {
        return "Il server non ha accettato il certificato: forse non riconosce chi lo ha firmato".into();
    }
    format!("Il server non ha accettato il certificato: vale per {}, non per {user}", names(c))
}
