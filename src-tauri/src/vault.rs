//! Il file della cassaforte: segreti cifrati con una password principale. Vedi docs/segreti.md.
//!
//! Dalla password Argon2id ricava la chiave, AES-256-GCM cifra tutto insieme: nemmeno i nomi delle
//! voci si leggono. L'intestazione è in chiaro ma autenticata, e dice versione e costi: potranno
//! cambiare senza perdere i file vecchi.

use std::collections::BTreeMap;
use std::path::Path;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use argon2::{Algorithm, Argon2, Block, Params, Version};
use serde::{Deserialize, Serialize};
use zeroize::{Zeroize, Zeroizing};

use crate::disk;
use crate::past::{hex, unhex};
use crate::ssh::{err, Res};

pub const VERSION: u32 = 1;
/// La cassaforte si scrive da sola: bastano poche parole, ma non una.
pub const SHORT: usize = 12;
/// Un'altra copia dell'app ha cambiato la password principale.
pub const CHANGED: &str = "La password principale è cambiata: sblocca di nuovo la cassaforte";
const BROKEN: &str = "La cassaforte è danneggiata: il file non si può leggere";

pub type Entries = BTreeMap<String, Zeroizing<String>>;

/// Quanto costa provare una password: memoria in KiB, passaggi e corsie.
#[derive(Clone, Copy, Debug)]
pub struct Cost(pub u32, pub u32, pub u32);
/// Il secondo consiglio della RFC 9106: 64 MiB, per i computer con poca memoria.
pub const COST: Cost = Cost(64 * 1024, 3, 4);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Head {
    version: u32,
    kdf: String,
    memory: u32,
    passes: u32,
    lanes: u32,
    salt: String,
}

impl Head {
    fn new(Cost(memory, passes, lanes): Cost) -> Self {
        Head { version: VERSION, kdf: "argon2id".into(), memory, passes, lanes, salt: hex(&rand::random::<[u8; 16]>()) }
    }

    /// Entra nella cifratura: un'intestazione cambiata non apre più nulla.
    fn mark(&self) -> String {
        format!("shellhen-vault/{}/{}/{}/{}/{}/{}", self.version, self.kdf, self.memory, self.passes, self.lanes, self.salt)
    }
}

#[derive(Serialize, Deserialize)]
struct Sealed {
    #[serde(flatten)]
    head: Head,
    nonce: String,
    data: String,
}

/// Una cassaforte aperta: solo la chiave, i segreti restano nel file. Sparendo si cancella dalla memoria.
pub struct Open {
    key: Zeroizing<[u8; 32]>,
    head: Head,
}

fn derive(password: &str, head: &Head) -> Res<Open> {
    // I costi li dice il file: uno rovinato non deve occupare tutta la memoria.
    if head.kdf != "argon2id" || head.memory > 1024 * 1024 || head.passes > 64 || head.lanes > 64 {
        return Err(BROKEN.into());
    }
    let params = Params::new(head.memory, head.passes, head.lanes, Some(32)).map_err(|_| BROKEN)?;
    let salt = unhex(&head.salt).ok_or(BROKEN)?;
    let mut memory = vec![Block::default(); params.block_count()];
    let mut key = Zeroizing::new([0; 32]);
    let done = Argon2::new(Algorithm::Argon2id, Version::V0x13, params).hash_password_into_with_memory(password.as_bytes(), &salt, &mut key[..], &mut memory);
    memory.iter_mut().for_each(Zeroize::zeroize);
    done.map_err(|_| BROKEN)?;
    Ok(Open { key, head: head.clone() })
}

/// Lunghezza e testo, uno dopo l'altro: un formato più ricco lascerebbe copie in memoria.
fn pack(all: &Entries) -> Zeroizing<Vec<u8>> {
    let size = all.iter().map(|(k, v)| 8 + k.len() + v.len()).sum();
    let mut out = Zeroizing::new(Vec::with_capacity(size));
    for text in all.iter().flat_map(|(k, v)| [k.as_str(), v.as_str()]) {
        out.extend((text.len() as u32).to_le_bytes());
        out.extend(text.as_bytes());
    }
    out
}

fn unpack(mut data: &[u8]) -> Option<Entries> {
    fn next(data: &mut &[u8]) -> Option<String> {
        let (len, rest) = data.split_first_chunk::<4>()?;
        let (text, rest) = rest.split_at_checked(u32::from_le_bytes(*len) as usize)?;
        *data = rest;
        std::str::from_utf8(text).ok().map(String::from)
    }
    let mut all = Entries::new();
    while !data.is_empty() {
        all.insert(next(&mut data)?, Zeroizing::new(next(&mut data)?));
    }
    Some(all)
}

fn load(path: &Path) -> Res<Sealed> {
    let data = std::fs::read(path).map_err(|e| format!("La cassaforte non si può leggere: {e}"))?;
    let v: serde_json::Value = serde_json::from_slice(&data).map_err(|_| BROKEN)?;
    if v["version"].as_u64().is_some_and(|n| n > VERSION as u64) {
        return Err("La cassaforte è stata creata da una versione più recente di Shellhen: aggiorna l'app".into());
    }
    serde_json::from_value(v).map_err(|_| BROKEN.into())
}

fn decrypt(f: &Sealed, open: &Open) -> Res<Option<Entries>> {
    let nonce = unhex(&f.nonce).and_then(|n| <[u8; 12]>::try_from(n).ok()).ok_or(BROKEN)?;
    let data = unhex(&f.data).ok_or(BROKEN)?;
    let cipher = Aes256Gcm::new(&(*open.key).into());
    let Ok(plain) = cipher.decrypt(&Nonce::from(nonce), Payload { msg: &data, aad: f.head.mark().as_bytes() }) else { return Ok(None) };
    unpack(&Zeroizing::new(plain)).map(Some).ok_or_else(|| BROKEN.into())
}

pub fn unlock(path: &Path, password: &str) -> Res<Open> {
    let f = load(path)?;
    let open = derive(password, &f.head)?;
    // La cifratura non distingue i due casi.
    decrypt(&f, &open)?.ok_or("Password principale sbagliata, oppure la cassaforte è danneggiata")?;
    Ok(open)
}

pub fn read(path: &Path, open: &Open) -> Res<Entries> {
    let f = load(path)?;
    if f.head != open.head {
        return Err(CHANGED.into());
    }
    decrypt(&f, open)?.ok_or_else(|| BROKEN.into())
}

/// Sostituisce il file tutto insieme: un'interruzione lascia quello di prima.
pub fn write(path: &Path, open: &Open, all: &Entries) -> Res<()> {
    let nonce: [u8; 12] = rand::random();
    let cipher = Aes256Gcm::new(&(*open.key).into());
    let data = cipher.encrypt(&Nonce::from(nonce), Payload { msg: &pack(all), aad: open.head.mark().as_bytes() }).map_err(|_| "Cifratura non riuscita")?;
    let f = Sealed { head: open.head.clone(), nonce: hex(&nonce), data: hex(&data) };
    disk::write(path, &serde_json::to_vec_pretty(&f).map_err(err)?)?;
    synced(path)
}

/// Il nome nuovo deve reggere a un blackout: subito dopo può sparire la copia nell'altro posto.
fn synced(_path: &Path) -> Res<()> {
    #[cfg(unix)]
    std::fs::File::open(_path.parent().ok_or("Percorso non valido")?).and_then(|d| d.sync_all()).map_err(err)?;
    Ok(())
}

/// Scrive tutto con una password nuova, poi riapre il file con quella e confronta.
pub fn create(path: &Path, password: &str, cost: Cost, all: &Entries) -> Res<Open> {
    if password.chars().count() < SHORT {
        return Err("La password principale deve avere almeno 12 caratteri".into());
    }
    // Quello di prima resta finché il nuovo non è stato riletto.
    let draft = path.with_extension("nuovo");
    let checked = || {
        write(&draft, &derive(password, &Head::new(cost))?, all)?;
        let open = unlock(&draft, password)?;
        if read(&draft, &open)? != *all {
            return Err(BROKEN.into());
        }
        std::fs::rename(&draft, path).map_err(err)?;
        synced(path)?;
        Ok(open)
    };
    checked().inspect_err(|_| drop(std::fs::remove_file(&draft)))
}

/// Per le prove: una password si prova in un istante.
#[cfg(test)]
pub(crate) const FAST: Cost = Cost(32, 1, 4);

#[cfg(test)]
mod tests {
    use super::*;

    const PW: &str = "quattro parole a caso";

    fn some() -> Entries {
        [("s1", "segreta"), ("proxy:a@b:1", "città ✓"), ("vuota", "")].map(|(k, v)| (k.to_string(), Zeroizing::new(v.to_string()))).into()
    }

    #[test]
    fn si_apre_solo_con_la_sua_password() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("vault.json");
        let open = create(&f, PW, FAST, &some()).unwrap();
        assert_eq!(read(&f, &open).unwrap(), some());
        assert_eq!(read(&f, &unlock(&f, PW).unwrap()).unwrap(), some());
        assert!(unlock(&f, "quattro parole a cas0").is_err());
        assert!(create(&f, "corta", FAST, &some()).is_err());
        // Né segreti né nomi, e lo legge solo chi l'ha creato.
        let text = std::fs::read_to_string(&f).unwrap();
        assert!(!text.contains("segreta") && !text.contains("proxy") && !text.contains(&hex(b"segreta")));
        #[cfg(unix)]
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(&f).unwrap().permissions()) & 0o777, 0o600);
    }

    #[test]
    fn stessa_password_file_diversi() {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (d.path().join("a"), d.path().join("b"));
        let open = create(&a, PW, FAST, &some()).unwrap();
        create(&b, PW, FAST, &some()).unwrap();
        let (x, y) = (load(&a).unwrap(), load(&b).unwrap());
        assert!(x.head.salt != y.head.salt && x.data != y.data);
        write(&a, &open, &some()).unwrap();
        assert_ne!(load(&a).unwrap().nonce, x.nonce);
    }

    #[test]
    fn un_byte_cambiato_si_vede() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("vault.json");
        let open = create(&f, PW, FAST, &some()).unwrap();
        let good = std::fs::read_to_string(&f).unwrap();
        let with = |k: &str, v: serde_json::Value| {
            let mut j: serde_json::Value = serde_json::from_str(&good).unwrap();
            j[k] = v;
            std::fs::write(&f, j.to_string()).unwrap();
            (unlock(&f, PW).err(), read(&f, &open).err())
        };
        for (k, v) in [("memory", 33.into()), ("passes", 2.into()), ("salt", "00".repeat(16).into()), ("nonce", "00".repeat(12).into()), ("data", "00".repeat(40).into()), ("data", "zz".into()), ("kdf", "altro".into()), ("memory", u32::MAX.into())] {
            let (a, b) = with(k, v);
            assert!(a.is_some() && b.is_some(), "{k}");
        }
        assert!(with("version", 2.into()).0.unwrap().contains("più recente"));
        for cut in [0, 10, good.len() / 2] {
            std::fs::write(&f, &good[..cut]).unwrap();
            assert!(read(&f, &open).is_err() && unlock(&f, PW).is_err());
        }
        std::fs::remove_file(&f).unwrap();
        assert!(read(&f, &open).is_err());
    }

    #[test]
    #[ignore = "scrive il file di formato_uno: serve solo a una versione nuova del formato"]
    fn scrivi_formato() {
        create(Path::new("tests/cassaforte-1.json"), PW, FAST, &some()).unwrap();
    }

    /// Un file già in giro deve restare leggibile dalle versioni che verranno.
    #[test]
    fn formato_uno() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("vault.json");
        std::fs::write(&f, include_str!("../tests/cassaforte-1.json")).unwrap();
        assert_eq!(read(&f, &unlock(&f, PW).unwrap()).unwrap(), some());
    }

    /// Il vettore della RFC 9106 usa anche dati che qui non servono: si confronta
    /// con quello dell'implementazione di riferimento (t=2, m=64 MiB, p=1).
    #[test]
    fn argon2id_di_riferimento() {
        let head = Head { version: 1, kdf: "argon2id".into(), memory: 65536, passes: 2, lanes: 1, salt: hex(b"somesalt") };
        assert_eq!(hex(&derive("password", &head).unwrap().key[..]), "09316115d5cf24ed5a15a31a3ba326e5cf32edc24702987c02b6566f61913cf7");
    }

    #[test]
    fn dati_a_caso() {
        assert_eq!(unpack(&pack(&some())).unwrap(), some());
        for bad in [&[1u8][..], &[9, 0, 0, 0, 1], &[1, 0, 0, 0, b'a'], &[1, 0, 0, 0, 0xff], &[255; 9]] {
            assert!(unpack(bad).is_none(), "{bad:?}");
        }
    }
}
