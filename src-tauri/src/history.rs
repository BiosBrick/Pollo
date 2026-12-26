//! Comandi dati sui server, da ritrovare anche dopo mesi. Spenta finché la persona non la accende.
//!
//! Arrivano dalla pagina, che li ha letti dallo schermo e ha già coperto i segreti riconosciuti:
//! i file del server, come la cronologia della shell, non si leggono mai. Restano su questo
//! computer, cifrati come le versioni dei file (vedi `past.rs`) e con la stessa chiave nel
//! portachiavi. Un file al giorno, `history/<giorni dal 1970>`: così scadono senza aprirli.
//! In ognuno, uno dopo l'altro: lunghezza e blocco cifrato.

use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::backup;
use crate::disk;
use crate::past::{private_dir, seal, unseal, Key};
use crate::ssh::{err, Res};

const DAY: u64 = 86_400_000;
/// Un comando più lungo è un testo incollato: non si conserva.
const LONG: usize = 20_000;
/// Risultati mandati alla pagina: il resto si trova restringendo la ricerca.
const SHOWN: usize = 200;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Done {
    pub at: u64,
    /// Id della connessione, e il nome che aveva allora.
    pub server: String,
    pub name: String,
    pub cmd: String,
    /// Assente se la shell non lo ha detto.
    pub code: Option<i64>,
    /// Millisecondi.
    pub took: Option<u64>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
pub struct Query {
    pub text: String,
    pub server: String,
    pub from: Option<u64>,
    pub to: Option<u64>,
    /// "" (tutti), "ok", "failed" oppure "unknown"
    pub result: String,
}

#[derive(Serialize, Debug)]
pub struct Hit {
    #[serde(flatten)]
    pub done: Done,
    /// Quante volte, sullo stesso server.
    pub times: usize,
}

#[derive(Serialize, Debug, Default)]
pub struct Found {
    pub hits: Vec<Hit>,
    /// Comandi diversi trovati, anche oltre quelli mandati.
    pub total: usize,
    /// Tutti i server che hanno comandi conservati, con l'ultimo nome.
    pub servers: BTreeMap<String, String>,
    /// Gruppi di comandi sul disco che non si possono leggere.
    pub unread: usize,
}

/// Che cosa eliminare.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum What {
    Command { cmd: String, server: String },
    Server { server: String },
    All,
}

struct Row {
    done: Done,
    /// In minuscolo, per cercare in fretta.
    low: String,
}

#[derive(Default)]
struct Page {
    /// Byte letti: se il file è lungo diverso l'ha cambiato un'altra copia dell'app.
    len: u64,
    rows: Vec<Row>,
    bad: usize,
}

/// I comandi già letti, un gruppo per giorno.
#[derive(Default)]
pub struct Book(Mutex<BTreeMap<u64, Page>>);

fn root(dir: &Path) -> PathBuf {
    dir.join("history")
}

fn row(done: Done) -> Row {
    Row { low: done.cmd.to_lowercase(), done }
}

/// Accesa, e per quanti giorni; 0 = per sempre.
fn chosen(dir: &Path) -> (bool, u64) {
    // Se le impostazioni non si leggono, nel dubbio non si scrive e non si elimina nulla.
    let Some(v) = backup::load(dir, "settings").ok().flatten() else { return (false, 0) };
    (v["history"].as_bool().unwrap_or(false), v["historyDays"].as_u64().unwrap_or(90))
}

/// Blocchi interi di un file, e dove finiscono: l'ultimo può essere rimasto a metà.
fn blocks(data: &[u8]) -> (Vec<&[u8]>, usize) {
    let (mut out, mut at) = (vec![], 0);
    while let Some((head, rest)) = data[at..].split_at_checked(4) {
        let len = u32::from_le_bytes(head.try_into().unwrap()) as usize;
        let Some(b) = rest.get(..len) else { break };
        out.push(b);
        at += 4 + len;
    }
    (out, at)
}

fn place(day: u64) -> String {
    format!("history/{day}")
}

fn block(key: &Key, day: u64, list: &[&Done]) -> Res<Vec<u8>> {
    let sealed = seal(key, &place(day), &serde_json::to_vec(list).map_err(err)?)?;
    Ok([&(sealed.len() as u32).to_le_bytes()[..], &sealed].concat())
}

fn open(key: &Key, day: u64, block: &[u8]) -> Option<Vec<Done>> {
    serde_json::from_slice(&unseal(key, &place(day), block).ok()?).ok()
}

fn read(path: &Path, key: &Key, day: u64) -> Res<Page> {
    let data = std::fs::read(path).map_err(err)?;
    let mut page = Page { len: data.len() as u64, ..Default::default() };
    for b in blocks(&data).0 {
        match open(key, day, b) {
            Some(list) => page.rows.extend(list.into_iter().map(row)),
            None => page.bad += 1,
        }
    }
    Ok(page)
}

/// I giorni conservati e i loro byte. Vuoto vuol dire che non ce ne sono, non che la cartella non si apre.
fn files(dir: &Path) -> Res<Vec<(u64, u64)>> {
    let all = match std::fs::read_dir(root(dir)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(vec![]),
        r => r.and_then(Iterator::collect::<std::io::Result<Vec<_>>>).map_err(unreadable)?,
    };
    let days = all.into_iter().filter_map(|e| Some((e.file_name().to_str()?.parse().ok()?, e)));
    days.map(|(day, e)| Ok((day, e.metadata().map_err(unreadable)?.len()))).collect()
}

fn unreadable(e: std::io::Error) -> String {
    format!("La cartella della cronologia dei comandi non si può leggere: {e}")
}

/// Elimina i giorni scaduti: non serve la chiave.
pub fn expire(dir: &Path) {
    let days = chosen(dir).1;
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64) / DAY;
    for (day, _) in files(dir).unwrap_or_default() {
        if days > 0 && day + days < now {
            let _ = std::fs::remove_file(root(dir).join(day.to_string()));
        }
    }
}

/// Legge ciò che è cambiato sul disco.
fn sync(pages: &mut BTreeMap<u64, Page>, dir: &Path, key: &Key) -> Res<()> {
    let found: BTreeMap<u64, u64> = files(dir)?.into_iter().collect();
    pages.retain(|d, _| found.contains_key(d));
    for (&day, &len) in &found {
        if pages.get(&day).is_none_or(|p| p.len != len) {
            pages.insert(day, read(&root(dir).join(day.to_string()), key, day)?);
        }
    }
    if pages.values().any(|p| p.bad > 0) && pages.values().all(|p| p.rows.is_empty()) {
        return Err("La cronologia dei comandi non si può leggere: la chiave nel portachiavi è cambiata. Per ricominciare eliminala dalle Impostazioni".into());
    }
    Ok(())
}

impl Book {
    /// Con la cassaforte bloccata i comandi già letti non restano in memoria.
    pub fn close(&self) {
        self.0.lock().unwrap().clear();
    }

    /// Aggiunge comandi appena finiti. Se la cronologia è spenta non scrive nulla.
    pub fn add(&self, dir: &Path, key: impl Fn() -> Res<Key>, list: Vec<Done>) -> Res<()> {
        let list: Vec<Done> = list.into_iter().filter(|d| !d.server.is_empty() && !d.cmd.trim().is_empty() && d.cmd.len() <= LONG).collect();
        if list.is_empty() || !chosen(dir).0 {
            return Ok(());
        }
        let key = key()?;
        let mut pages = self.0.lock().unwrap();
        let _guard = backup::lock(dir)?;
        expire(dir);
        private_dir(&root(dir))?;
        let mut days: BTreeMap<u64, Vec<Done>> = BTreeMap::new();
        for d in list {
            days.entry(d.at / DAY).or_default().push(d);
        }
        for (day, list) in days {
            let path = root(dir).join(day.to_string());
            let old = std::fs::read(&path).unwrap_or_default();
            let end = blocks(&old).1 as u64;
            let mut o = std::fs::OpenOptions::new();
            o.append(true).create(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
            // Un blocco rimasto a metà nasconderebbe quelli dopo. Windows non accorcia un file aperto solo per aggiungere.
            if end < old.len() as u64 {
                std::fs::OpenOptions::new().write(true).open(&path).and_then(|f| f.set_len(end)).map_err(err)?;
            }
            let mut f = o.open(&path).map_err(err)?;
            let data = block(&key, day, &list.iter().collect::<Vec<_>>())?;
            f.write_all(&data).map_err(err)?;
            match pages.get_mut(&day) {
                Some(p) if p.len == end => {
                    p.len += data.len() as u64;
                    p.rows.extend(list.into_iter().map(row));
                }
                // Si rileggerà alla prossima ricerca.
                _ => drop(pages.remove(&day)),
            }
        }
        Ok(())
    }

    /// I più recenti per primi. Un comando ripetuto sullo stesso server compare una volta.
    pub fn find(&self, dir: &Path, key: impl Fn() -> Res<Key>, q: &Query) -> Res<Found> {
        if files(dir)?.is_empty() {
            return Ok(Found::default());
        }
        let key = key()?;
        let mut pages = self.0.lock().unwrap();
        let guard = backup::lock(dir)?;
        expire(dir);
        sync(&mut pages, dir, &key)?;
        drop(guard);
        let text = q.text.to_lowercase();
        let words: Vec<&str> = text.split_whitespace().collect();
        let mut out = Found { unread: pages.values().map(|p| p.bad).sum(), ..Default::default() };
        let mut seen: HashMap<(&str, &str), usize> = HashMap::new();
        for Row { done: d, low } in pages.values().rev().flat_map(|p| p.rows.iter().rev()) {
            if !out.servers.contains_key(&d.server) {
                out.servers.insert(d.server.clone(), d.name.clone());
            }
            let result = match d.code {
                None => "unknown",
                Some(0) => "ok",
                Some(_) => "failed",
            };
            let fits = (q.server.is_empty() || q.server == d.server) && (q.result.is_empty() || q.result == result)
                && q.from.is_none_or(|f| d.at >= f) && q.to.is_none_or(|t| d.at < t) && words.iter().all(|w| low.contains(w));
            if !fits {
                continue;
            }
            let n = seen.len();
            let i = *seen.entry((&d.server, &d.cmd)).or_insert(n);
            if let Some(h) = out.hits.get_mut(i) {
                h.times += 1;
            } else if i < SHOWN {
                out.hits.push(Hit { done: d.clone(), times: 1 });
            }
        }
        out.total = seen.len();
        Ok(out)
    }

    pub fn forget(&self, dir: &Path, key: impl Fn() -> Res<Key>, what: &What) -> Res<()> {
        // Senza comandi non serve nemmeno chiedere la chiave. Prima del blocco del catalogo: serve anche a lei.
        let key = if matches!(what, What::All) || files(dir)?.is_empty() { None } else { Some(key()?) };
        let mut pages = self.0.lock().unwrap();
        let _guard = backup::lock(dir)?;
        if let What::All = what {
            pages.clear();
            return match std::fs::remove_dir_all(root(dir)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(err(e)),
                _ => Ok(()),
            };
        }
        let Some(key) = key else { return Ok(()) };
        sync(&mut pages, dir, &key)?;
        let gone = |d: &Done| match what {
            What::Command { cmd, server } => d.cmd == *cmd && d.server == *server,
            What::Server { server } => d.server == *server,
            What::All => true,
        };
        for (day, p) in pages.iter_mut() {
            if !p.rows.iter().any(|r| gone(&r.done)) {
                continue;
            }
            let path = root(dir).join(day.to_string());
            let left: Vec<&Done> = p.rows.iter().map(|r| &r.done).filter(|d| !gone(d)).collect();
            // Ciò che non si legge può essere di un'altra chiave, che forse torna: resta com'è.
            let old = std::fs::read(&path).map_err(err)?;
            let bad = blocks(&old).0.into_iter().filter(|b| open(&key, *day, b).is_none());
            let mut data: Vec<u8> = bad.flat_map(|b| [&(b.len() as u32).to_le_bytes()[..], b].concat()).collect();
            // Il file nuovo prende il posto del vecchio solo quando è completo.
            if !left.is_empty() {
                data.extend(block(&key, *day, &left)?);
            }
            if data.is_empty() { std::fs::remove_file(&path).map_err(err)? } else { disk::write(&path, &data)? }
            p.len = data.len() as u64;
            p.rows.retain(|r| !gone(&r.done));
        }
        Ok(())
    }
}

/// Byte occupati, dopo aver tolto ciò che è scaduto.
pub fn usage(dir: &Path) -> Res<u64> {
    expire(dir);
    Ok(files(dir)?.iter().map(|f| f.1).sum())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> u64 {
        SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64
    }
    fn key() -> Res<Key> {
        Ok([7; 32])
    }
    fn on(dir: &Path, days: u64) {
        std::fs::write(dir.join("settings.json"), format!(r#"{{"history":true,"historyDays":{days}}}"#)).unwrap();
    }
    fn done(at: u64, server: &str, cmd: &str, code: Option<i64>) -> Done {
        Done { at, server: server.into(), name: format!("nome-{server}"), cmd: cmd.into(), code, took: Some(5) }
    }
    fn cmds(b: &Book, dir: &Path, q: Query) -> Vec<String> {
        b.find(dir, key, &q).unwrap().hits.into_iter().map(|h| h.done.cmd).collect()
    }
    fn text(t: &str) -> Query {
        Query { text: t.into(), ..Default::default() }
    }

    #[test]
    fn spenta_non_scrive_e_non_chiede_la_chiave() {
        let d = tempfile::tempdir().unwrap();
        let never = || panic!("chiave non necessaria");
        for settings in ["", "{}", r#"{"history":false}"#, "rotto"] {
            std::fs::write(d.path().join("settings.json"), settings).unwrap();
            Book::default().add(d.path(), never, vec![done(now(), "a", "ls", None)]).unwrap();
        }
        assert!(!root(d.path()).exists());
        assert_eq!(Book::default().find(d.path(), never, &text("")).unwrap().total, 0);
        Book::default().forget(d.path(), never, &What::Server { server: "a".into() }).unwrap();
        on(d.path(), 90);
        // Una connessione rapida non ha un posto dove ritrovarla.
        Book::default().add(d.path(), never, vec![done(now(), "", "ls", None), done(now(), "a", "  ", None)]).unwrap();
    }

    #[test]
    fn cifrata_e_privata() {
        let d = tempfile::tempdir().unwrap();
        on(d.path(), 90);
        Book::default().add(d.path(), key, vec![done(now(), "server-1", "systemctl restart nginx", Some(0))]).unwrap();
        let f = std::fs::read_dir(root(d.path())).unwrap().next().unwrap().unwrap().path();
        let raw = std::fs::read(&f).unwrap();
        for word in ["nginx", "server-1", "nome", "cmd"] {
            assert!(!String::from_utf8_lossy(&raw).contains(word), "{word}");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |p: &Path| p.metadata().unwrap().permissions().mode() & 0o777;
            assert_eq!((mode(&f), mode(&root(d.path()))), (0o600, 0o700));
        }
        assert!(Book::default().find(d.path(), || Ok([8; 32]), &text("")).unwrap_err().contains("chiave"));
        // Spostato in un altro giorno non vale più.
        std::fs::rename(&f, root(d.path()).join("99999")).unwrap();
        assert!(Book::default().find(d.path(), key, &text("")).is_err());
    }

    #[test]
    fn cerca_per_testo_server_data_ed_esito() {
        let d = tempfile::tempdir().unwrap();
        on(d.path(), 0);
        let b = Book::default();
        let t = now() - 40 * DAY;
        b.add(d.path(), key, vec![done(t, "a", "tar czf Copia.tgz /srv", Some(0)), done(t + 1, "a", "nginx -t", Some(1))]).unwrap();
        b.add(d.path(), key, vec![done(now(), "b", "nginx -t", None), done(now(), "a", "nginx -t", Some(0))]).unwrap();
        assert_eq!(cmds(&b, d.path(), text("copia TAR")), ["tar czf Copia.tgz /srv"]);
        let all = b.find(d.path(), key, &text("nginx")).unwrap();
        assert_eq!((all.total, all.hits[0].times, all.hits[0].done.code, all.servers.len()), (2, 2, Some(0), 2));
        assert_eq!(cmds(&b, d.path(), Query { server: "b".into(), ..Default::default() }), ["nginx -t"]);
        assert_eq!(cmds(&b, d.path(), Query { to: Some(now() - DAY), ..Default::default() }), ["nginx -t", "tar czf Copia.tgz /srv"]);
        assert!(cmds(&b, d.path(), Query { from: Some(now() - DAY), text: "tar".into(), ..Default::default() }).is_empty());
        for (r, n) in [("ok", 2), ("failed", 1), ("unknown", 1)] {
            assert_eq!(cmds(&b, d.path(), Query { result: r.into(), ..Default::default() }).len(), n, "{r}");
        }
        // Anche riaprendo l'app.
        assert_eq!(Book::default().find(d.path(), key, &text("")).unwrap().total, 3);
    }

    #[test]
    fn elimina_un_comando_un_server_o_tutto() {
        let d = tempfile::tempdir().unwrap();
        on(d.path(), 0);
        let b = Book::default();
        let t = now() - 3 * DAY;
        b.add(d.path(), key, vec![done(t, "a", "uno", None), done(t, "b", "uno", None), done(now(), "a", "uno", None), done(now(), "a", "due", None)]).unwrap();
        b.forget(d.path(), key, &What::Command { cmd: "uno".into(), server: "a".into() }).unwrap();
        assert_eq!(cmds(&b, d.path(), text("")), ["due", "uno"]);
        b.forget(d.path(), key, &What::Server { server: "b".into() }).unwrap();
        for b in [&b, &Book::default()] {
            assert_eq!(cmds(b, d.path(), text("")), ["due"]);
        }
        assert_eq!(files(d.path()).unwrap().len(), 1);
        // Tutto si elimina anche se la chiave non c'è più.
        b.forget(d.path(), || Err("no".into()), &What::All).unwrap();
        assert_eq!((usage(d.path()).unwrap(), root(d.path()).exists()), (0, false));
    }

    #[test]
    fn eliminando_un_comando_restano_quelli_che_non_si_leggono() {
        let d = tempfile::tempdir().unwrap();
        on(d.path(), 0);
        let (other, t) = (|| Ok([9; 32]), now());
        Book::default().add(d.path(), key, vec![done(t - 9 * DAY, "a", "vecchio", None), done(t, "a", "oggi", None)]).unwrap();
        Book::default().add(d.path(), other, vec![done(t, "a", "nuovo", None), done(t, "b", "resta", None)]).unwrap();
        let b = Book::default();
        b.forget(d.path(), other, &What::Command { cmd: "nuovo".into(), server: "a".into() }).unwrap();
        b.forget(d.path(), other, &What::Server { server: "b".into() }).unwrap();
        // Con la chiave di prima si ritrova tutto il resto, anche nello stesso giorno.
        assert_eq!(cmds(&Book::default(), d.path(), text("")), ["oggi", "vecchio"]);
        Book::default().forget(d.path(), key, &What::Server { server: "a".into() }).unwrap();
        assert!(files(d.path()).unwrap().is_empty());
    }

    #[test]
    fn cio_che_non_si_legge_si_dice() {
        let d = tempfile::tempdir().unwrap();
        on(d.path(), 0);
        Book::default().add(d.path(), key, vec![done(now() - 9 * DAY, "a", "vecchio", None), done(now(), "a", "oggi", None)]).unwrap();
        assert_eq!(Book::default().find(d.path(), key, &text("")).unwrap().unread, 0);
        let other = || Ok([9; 32]);
        Book::default().add(d.path(), other, vec![done(now(), "a", "nuovo", None)]).unwrap();
        let f = Book::default().find(d.path(), other, &text("")).unwrap();
        assert_eq!((f.total, f.unread), (1, 2));
        // Una cartella che non si apre non è una cronologia vuota.
        std::fs::remove_dir_all(root(d.path())).unwrap();
        std::fs::write(root(d.path()), "").unwrap();
        assert!(Book::default().find(d.path(), key, &text("")).is_err() && usage(d.path()).is_err());
        assert!(Book::default().forget(d.path(), key, &What::Server { server: "a".into() }).is_err());
    }

    #[test]
    fn scade_da_sola() {
        let d = tempfile::tempdir().unwrap();
        on(d.path(), 0);
        let b = Book::default();
        b.add(d.path(), key, vec![done(now() - 100 * DAY, "a", "vecchio", None), done(now() - 5 * DAY, "a", "nuovo", None)]).unwrap();
        assert_eq!(b.find(d.path(), key, &text("")).unwrap().total, 2);
        on(d.path(), 30);
        assert!(usage(d.path()).unwrap() > 0);
        assert_eq!(cmds(&b, d.path(), text("")), ["nuovo"]);
    }

    #[test]
    fn un_blocco_a_meta_non_nasconde_gli_altri() {
        let d = tempfile::tempdir().unwrap();
        on(d.path(), 0);
        let at = now();
        Book::default().add(d.path(), key, vec![done(at, "a", "prima", None)]).unwrap();
        let f = root(d.path()).join((at / DAY).to_string());
        let good = std::fs::read(&f).unwrap();
        for tail in [&[9u8][..], &[200, 0, 0, 0, 1, 2], &[255; 9]] {
            std::fs::write(&f, [&good[..], tail].concat()).unwrap();
            let b = Book::default();
            assert_eq!(cmds(&b, d.path(), text("")), ["prima"]);
            b.add(d.path(), key, vec![done(at, "a", "dopo", None)]).unwrap();
            assert_eq!(cmds(&b, d.path(), text("")), ["dopo", "prima"]);
        }
        // Un'altra copia dell'app aggiunge: qui si vede subito.
        let b = Book::default();
        assert_eq!(cmds(&b, d.path(), text("")).len(), 2);
        Book::default().add(d.path(), key, vec![done(at, "a", "altrove", None)]).unwrap();
        assert_eq!(cmds(&b, d.path(), text(""))[0], "altrove");
    }

    #[test]
    fn centomila_comandi() {
        let d = tempfile::tempdir().unwrap();
        on(d.path(), 0);
        let b = Book::default();
        let start = now() - 300 * DAY;
        // Come nella vita vera: 300 giorni, ogni comando aggiunto per conto suo è un blocco; qui a gruppi.
        for day in 0..300u64 {
            let list = (0..334).map(|i| done(start + day * DAY + i, &format!("s{}", i % 40), &format!("journalctl -u servizio-{} --since '{day} days ago' | grep -i richiesta-{i}", i % 90), Some((i % 5) as i64))).collect();
            b.add(d.path(), key, list).unwrap();
        }
        let book = Book::default();
        let t = std::time::Instant::now();
        assert_eq!(book.find(d.path(), key, &text("")).unwrap().total, 100_200);
        println!("prima lettura: {:?}", t.elapsed());
        for q in ["", "j", "RICHIESTA-333 '299", "non c'è"] {
            let t = std::time::Instant::now();
            let n = book.find(d.path(), key, &text(q)).unwrap().total;
            println!("{q:?}: {n} in {:?}", t.elapsed());
            // Largo anche per le macchine lente della CI, senza ottimizzazioni.
            assert!(t.elapsed().as_millis() < 1500, "{q}: {:?}", t.elapsed());
        }
    }
}
