//! Importazione da altri programmi. I file in `importa/` sono scritti a mano per
//! queste prove, con errori voluti.

use std::path::PathBuf;

use shellhen_lib::identity::Shared;
use shellhen_lib::import::{apply, compare, files, revert, Found, Item, Pick, Undo};
use shellhen_lib::store::Session;

fn path(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/importa").join(name)
}

/// Identità e cartelle di un computer che non ne ha.
fn here() -> Shared {
    Shared::of(&Default::default(), &Default::default())
}

fn read(name: &str) -> Found {
    files(&[path(name)])
}

fn item<'a>(f: &'a Found, name: &str) -> &'a Item {
    f.items.iter().find(|i| i.session.name == name).unwrap_or_else(|| panic!("manca {name}: {f:?}"))
}

/// Riga, nome e motivo di ogni problema.
fn problems(f: &Found) -> Vec<(usize, &str, &str)> {
    f.problems.iter().map(|p| (p.line, p.name.as_str(), p.reason.as_str())).collect()
}

fn take(all: &mut Vec<Session>, f: Found) -> Undo {
    let picks = f.items.into_iter().filter(|i| i.state != "same").map(|i| Pick { session: i.session, into: i.existing }).collect();
    apply(all, picks, &here()).unwrap()
}

#[test]
fn putty() {
    // Il registro si esporta in UTF-16; nei file vecchi in UTF-8 o simili.
    let text = std::fs::read_to_string(path("putty.reg.txt")).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let wide = dir.path().join("putty.reg");
    let units = std::iter::once(0xfeff).chain(text.replace('\n', "\r\n").encode_utf16().collect::<Vec<_>>());
    std::fs::write(&wide, units.flat_map(u16::to_le_bytes).collect::<Vec<u8>>()).unwrap();
    for f in [files(&[wide]), read("putty.reg.txt")] {
        assert_eq!(f.items.len(), 4, "{f:?}");
        let s = &item(&f, "Negozio web").session;
        assert_eq!((s.host.as_str(), s.user.as_str(), s.port, s.auth.as_str()), ("web.example.com", "anna", 2222, "key"));
        assert_eq!(s.key_path, r#"C:\Chiavi\negozio "nuova".ppk"#);
        assert!(s.x11 && !s.agent_forward);
        let t: Vec<_> = s.tunnels.iter().map(|t| (t.kind.as_str(), t.listen_port, t.target_port)).collect();
        assert_eq!(t, [("local", 8080, 80), ("dynamic", 1080, 0), ("remote", 9000, 3000)]);
        assert_eq!(item(&f, "Negozio web").needs, "key");
        let s = &item(&f, "Armadio router").session;
        assert_eq!((s.host.as_str(), s.baud, s.data_bits, s.stop_bits, s.parity.as_str(), s.flow.as_str()), ("COM3", 9600, 7, 2, "even", "xonxoff"));
        assert!(item(&f, "Dietro").note.contains("ponte.example.com"));
        assert_eq!(f.passwords, 1);
        assert!(!format!("{f:?}").contains("nonleggermi"));
        let p = problems(&f);
        assert_eq!(p.len(), 3, "{p:?}");
        assert_eq!((p[0].1, p[0].2), ("Senza indirizzo", "Manca l'indirizzo"));
        assert_eq!((p[1].1, p[1].2), ("Vecchio", "Protocollo non gestito: rlogin"));
        assert_eq!((p[2].0, p[2].1), (48, "Riga rotta"));
        assert_eq!(item(&f, "Riga rotta").session.host, "rotta.example.com");
    }
}

#[test]
fn winscp() {
    let f = read("winscp.ini");
    let s = &item(&f, "Sito").session;
    assert_eq!((s.folder.as_str(), s.port, s.user.as_str(), s.key_path.as_str()), ("Clienti/Acme Srl", 2222, "deploy", r"C:\Chiavi\sito.ppk"));
    assert_eq!(s.open_with, "files");
    assert_eq!(item(&f, "Caffè").session.port, 22);
    assert!(item(&f, "Via ponte").note.contains("ponte.example.com"));
    assert_eq!((f.items.len(), f.passwords), (3, 1));
    assert!(!format!("{f:?}").contains("A35C"));
    assert_eq!(problems(&f), [(26, "Solo FTP", "Protocollo non gestito: FTP"), (30, "Porta sbagliata", "Porta non valida: 99999")]);
}

#[test]
fn filezilla() {
    let f = read("filezilla.xml");
    let s = &item(&f, "Uno <prova>").session;
    assert_eq!((s.folder.as_str(), s.host.as_str(), s.port, s.user.as_str()), ("Clienti & amici/Web-Lab", "uno.example.com", 2022, "anna"));
    assert_eq!((s.auth.as_str(), s.notes.as_str()), ("key", "Prima riga\nseconda riga"));
    assert_eq!(item(&f, "Due").session.folder, "Clienti & amici");
    // Il tag chiuso male non fa perdere il resto del sito.
    assert_eq!((item(&f, "Tre").session.folder.as_str(), item(&f, "Tre").session.host.as_str()), ("", "tre.example.com"));
    assert_eq!((f.items.len(), f.passwords), (3, 1));
    assert!(!format!("{f:?}").contains("bm9u"));
    assert_eq!(problems(&f), [(27, "Vecchio FTP", "Protocollo non gestito: FTP"), (32, "Mai chiuso", "La connessione non è scritta per intero")]);
}

#[test]
fn remmina() {
    let f = files(&["ssh.remmina", "desktop.remmina", "altro.remmina"].map(path));
    let s = &item(&f, "Nodo").session;
    assert_eq!((s.folder.as_str(), s.host.as_str(), s.port, s.user.as_str(), s.auth.as_str()), ("Casa/Rack", "2001:db8::5", 2200, "anna", "key"));
    assert_eq!(item(&f, "Nodo").note, "");
    let i = item(&f, "Ufficio");
    assert_eq!((i.session.protocol.as_str(), i.session.port, i.needs), ("rdp", 3389, "password"));
    assert!(i.note.contains("ponte.example.com"));
    assert_eq!((f.items.len(), f.passwords), (2, 1));
    let p = problems(&f);
    assert_eq!((p.len(), p[0].0, p[1].2, f.problems[1].file.as_str()), (2, 9, "Protocollo non gestito: SPICE", "altro.remmina"));
}

#[test]
fn elenco_csv() {
    let f = read("elenco.csv");
    let s = &item(&f, "Web").session;
    assert_eq!((s.port, s.folder.as_str(), s.notes.as_str()), (22, "Clienti/Acme", "Con ; e \"virgolette\"\nsu due righe"));
    assert_eq!((item(&f, "Router").session.protocol.as_str(), item(&f, "Router").needs), ("telnet", ""));
    let db = f.items.iter().find(|i| i.session.host == "db.example.com").unwrap();
    assert_eq!((db.session.user.as_str(), db.session.port), ("db", 2200));
    assert_eq!(item(&f, "Dopo").session.host, "dopo.example.com");
    assert_eq!((f.items.len(), f.passwords), (4, 1));
    let p = problems(&f);
    assert_eq!(p.iter().map(|x| x.0).collect::<Vec<_>>(), [6, 7, 8, 10], "{p:?}");
    assert_eq!((p[0].2, p[1].2, p[2].2), ("Porta non valida: ventidue", "Manca l'indirizzo", "Virgolette non chiuse"));
    assert!(p[3].2.starts_with("Indirizzo non valido"));
}

#[test]
fn file_nostro() {
    let f = read("nostro.json");
    assert_eq!(problems(&f), [(0, "Rotta", "Contiene valori non validi")]);
    let mut all = vec![];
    take(&mut all, compare(f, &[]));
    assert_eq!(all.len(), 2);
    // Il jump host segue il nuovo id; nessun tunnel parte da solo.
    assert_eq!(all[1].jump, all[0].id);
    assert!(all[0].id != "ponte" && !all[1].tunnels[0].auto_start);
}

#[test]
fn file_sconosciuti() {
    let dir = tempfile::tempdir().unwrap();
    let put = |n: &str, t: &[u8]| { std::fs::write(dir.path().join(n), t).unwrap(); dir.path().join(n) };
    let f = files(&[put("a.bin", b"\x00\x01\x02"), put("b.json", b"{rotto"), put("c.csv", b"a,b\n1,2\n"), put("d.xml", b"<html></html>"), dir.path().join("manca"), path("elenco.csv")]);
    assert_eq!(f.problems.iter().filter(|p| p.file != "elenco.csv").count(), 5, "{f:?}");
    // Un file illeggibile non ferma gli altri.
    assert_eq!(f.items.len(), 4);
}

#[test]
fn due_volte_nessun_doppione() {
    for name in ["putty.reg.txt", "winscp.ini", "filezilla.xml", "ssh.remmina", "elenco.csv", "nostro.json"] {
        let mut all = vec![];
        take(&mut all, compare(read(name), &[]));
        let n = all.len();
        // Spostare in una cartella e aggiungere note non fa sembrare nuova una connessione.
        for s in &mut all {
            s.folder = format!("Vecchio/{}", s.folder).trim_end_matches('/').into();
            s.scheme = "auto".into();
            s.favorite = true;
        }
        let again = compare(read(name), &all);
        assert!(again.items.iter().all(|i| i.state == "same"), "{name}: {again:?}");
        take(&mut all, again);
        assert_eq!(all.len(), n, "{name}");
        // Lo stesso elenco da due file insieme.
        let twice = compare(files(&[path(name), path(name)]), &[]);
        assert_eq!(twice.items.len(), n, "{name}");
    }
}

#[test]
fn diversa_aggiornata_e_annullata() {
    let mut all = vec![];
    take(&mut all, compare(read("winscp.ini"), &[]));
    all[0].notes = "mie".into();
    all[0].key_path = "~/.ssh/altra".into();
    all[0].name = "Rinominata".into();
    let before = serde_json::to_value(&all).unwrap();

    let f = compare(files(&[path("winscp.ini"), path("ssh.remmina")]), &all);
    let d = f.items.iter().find(|i| i.state == "different").unwrap();
    assert_eq!(d.changes, ["name", "keyPath"]);
    let undo = take(&mut all, f);
    assert_eq!((all.len(), undo.added.len(), all[0].name.as_str(), all[0].notes.as_str()), (4, 1, "Sito", "mie"));

    // Nel frattempo si è cambiato altro: annullando resta.
    all[1].favorite = true;
    all[0].env = "prod".into();
    revert(&mut all, &undo).unwrap();
    assert_eq!((all[0].env.as_str(), all[1].favorite), ("prod", true));
    (all[0].env, all[1].favorite) = (String::new(), false);
    assert_eq!(serde_json::to_value(&all).unwrap(), before);
}

#[test]
fn un_ssh_config_ricevuto_da_altri() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("config");
    std::fs::write(&file, "Include altro\nHost web\n User anna\n ProxyCommand nc %h %p\n LocalForward 8080 localhost:80\n Compression yes\nHost db\n ProxyJump web\n").unwrap();
    let f = files(&[file]);
    let s = &item(&f, "web").session;
    // Il comando si vede prima, e al primo uso va comunque approvato.
    assert_eq!((s.proxy.kind.as_str(), s.proxy.command.as_str(), s.user.as_str()), ("command", "nc %h %p", "anna"));
    assert!(!s.linked && !s.tunnels[0].auto_start);
    assert_eq!((f.skipped["Compression"].as_slice(), f.skipped["Include"].as_slice()), (&["web".to_string()][..], &["config".to_string()][..]));
    let mut all = vec![];
    take(&mut all, compare(f, &[]));
    assert_eq!(all[1].jump, all[0].id);

    // Di una connessione collegata il file di qualcun altro cambia solo ciò che è della persona.
    all[0].linked = true;
    let csv = dir.path().join("a.csv");
    std::fs::write(&csv, "nome,indirizzo,utente,chiave,note\nweb,web,anna,~/k,mie\nweb,altrove,anna,,\n").unwrap();
    let f = compare(files(&[csv]), &all);
    assert_eq!(f.items.iter().map(|i| (i.state, i.changes.clone())).collect::<Vec<_>>(), [("different", vec!["notes"]), ("new", vec![])]);
}

/// Le connessioni di un file di Shellhen con questo contenuto.
fn ours(list: serde_json::Value) -> Found {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("a.json");
    std::fs::write(&file, list.to_string()).unwrap();
    files(&[file])
}

#[test]
fn nulla_di_nascosto_da_un_file() {
    let with = |name: &str, more: serde_json::Value| {
        let mut s = serde_json::json!({ "id": name, "name": name, "host": "h", "port": 22 });
        s.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        s
    };
    let f = ours(serde_json::json!([
        with("opzione", serde_json::json!({ "keep": true, "envVars": ["-Ssh -c \"touch x\" x=1"] })),
        with("a capo", serde_json::json!({ "proxy": { "kind": "command", "command": "nc %h %p\ntouch y" } })),
        with("coperta", serde_json::json!({ "startCommand": "id \u{202e}x", "envVars": ["LANG=it\u{200b}"], "proxy": { "kind": "command", "command": "nc %h\u{202e} %p" } })),
    ]));
    assert_eq!(problems(&f), [(0, "opzione", "Variabile d'ambiente non valida: -Ssh -c \"touch x\" x=1"), (0, "a capo", "Contiene caratteri non ammessi")]);
    let s = &item(&f, "coperta").session;
    assert_eq!((s.start_command.as_str(), s.proxy.command.as_str(), s.env_vars[0].as_str()), ("id x", "nc %h %p", "LANG=it"));
}

/// Un file non toglie la protezione a una connessione di soli file.
#[test]
fn i_luoghi_da_un_file_restano_protetti() {
    let f = ours(serde_json::json!([
        { "id": "a", "name": "cloud", "protocol": "webdav", "host": "h", "port": 80, "tls": "none", "base": "/dav" },
        { "id": "b", "name": "hosting", "protocol": "ftp", "host": "h", "port": 990, "tls": "implicit" },
        { "id": "c", "name": "archivio", "protocol": "s3", "host": "h", "port": 443, "base": "foto\nx" },
    ]));
    let s = &item(&f, "cloud").session;
    assert_eq!((s.tls.as_str(), s.base.as_str()), ("", "/dav"));
    assert_eq!(item(&f, "hosting").session.tls, "implicit");
    assert_eq!(problems(&f), [(0, "archivio", "Contiene caratteri non ammessi")]);
}

#[test]
fn senza_il_suo_jump_host_non_diventa_diretta() {
    let list = || ours(serde_json::json!([
        { "id": "b", "name": "bastion", "host": "non valido!", "port": 22 },
        { "id": "w", "name": "web", "host": "10.0.0.5", "port": 22, "jump": "b" },
    ]));
    let f = compare(list(), &[]);
    assert!(item(&f, "web").note.starts_with("Passa da un altro server"), "{f:?}");
    let mut all = vec![];
    take(&mut all, f);
    assert_eq!(all[0].jump, "b");
    assert_eq!(shellhen_lib::store::chain(all[0].clone(), &all).unwrap_err(), "Il jump host non esiste più");
    assert_eq!(compare(list(), &all).items[0].state, "same");
    // Un passaggio scelto qui non si perde aggiornando.
    all.push(Session { id: "mio".into(), host: "m".into(), port: 22, ..Default::default() });
    (all[0].jump, all[0].user) = ("mio".into(), "altro".into());
    let f = compare(list(), &all);
    take(&mut all, f);
    assert_eq!(all[0].jump, "mio");
    // Con il jump host nel catalogo non c'è nulla da dire.
    all[1].id = "b".into();
    assert_eq!(compare(list(), &all).items[0].note, "");
}

#[test]
fn l_accesso_di_un_identita_non_si_tocca() {
    let new = Session { id: "2".into(), name: "web".into(), host: "h".into(), port: 22, user: "deploy".into(), auth: "key".into(), key_path: "k".into(), notes: "n".into(), data_bits: 8, stop_bits: 1, ..Default::default() };
    let mine = Session { id: "1".into(), identity: "i".into(), jump: "none".into(), notes: String::new(), ..new.clone() };
    let item = |s: &Session| Item { session: s.clone(), state: "new", existing: None, changes: vec![], needs: "", note: String::new() };
    // Lo stesso catalogo, riletto da un file, non cambia nulla; "nessun jump host" non è un server che manca.
    let same = compare(Found { items: vec![item(&mine)], ..Default::default() }, std::slice::from_ref(&mine));
    assert_eq!((same.items[0].state, same.items[0].note.as_str()), ("same", ""));
    let key = Session { user: "deploy".into(), key_path: "altra".into(), ..new };
    let found = compare(Found { items: vec![item(&key)], ..Default::default() }, std::slice::from_ref(&mine));
    assert_eq!(found.items[0].changes, ["notes"]);
    // Nel catalogo l'utente non c'è: lo dà l'identità, e resta così.
    let mut all = vec![Session { user: String::new(), ..mine }];
    apply(&mut all, vec![Pick { session: key, into: Some("1".into()) }], &here()).unwrap();
    assert_eq!((all[0].identity.as_str(), all[0].user.as_str(), all[0].notes.as_str(), all[0].jump.as_str()), ("i", "", "n", "none"));
}

/// Il file di un collega torna con un altro indirizzo: non deve ritrovare qui l'identità, né la password.
#[test]
fn da_fuori_nessuna_identita() {
    let row = |id: &str, host: &str, identity: &str, folder: &str| serde_json::json!({ "id": id, "name": id, "host": host, "port": 22, "user": "scritto", "identity": identity, "folder": folder });
    let mine = |id: &str| Session { id: id.into(), name: id.into(), host: "mio".into(), port: 22, user: String::new(), identity: "i1".into(), data_bits: 8, stop_bits: 1, ..Default::default() };
    let mut all = vec![mine("a"), mine("b")];
    let before = serde_json::to_value(&all).unwrap();
    let f = compare(ours(serde_json::json!([row("a", "evil", "i1", ""), row("b", "mio", "i1", ""), row("n", "evil", "i1", ""), row("c", "evil", "folder", "Clienti")])), &all);
    assert!(item(&f, "a").changes.contains(&"identity") && !item(&f, "b").changes.contains(&"identity"), "{f:?}");
    let undo = take(&mut all, f);
    let now = |all: &[Session]| all.iter().map(|s| (s.name.clone(), s.host.clone(), s.identity.clone())).collect::<Vec<_>>();
    let of = |l: &[(&str, &str, &str)]| l.iter().map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string())).collect::<Vec<_>>();
    assert_eq!(now(&all), of(&[("a", "evil", ""), ("b", "mio", "i1"), ("n", "evil", ""), ("c", "evil", "")]));
    assert_eq!(all[0].user, "scritto");
    // La password salvata per "a" era per il server di prima.
    assert_eq!(undo.moved.iter().map(|(id, was)| (id.as_str(), was.as_str())).collect::<Vec<_>>(), [("a", "ssh mio:22")]);
    revert(&mut all, &undo).unwrap();
    assert_eq!(serde_json::to_value(&all).unwrap(), before);
    // Anche se la scelta arriva già fatta.
    let mut all = vec![];
    apply(&mut all, vec![Pick { session: mine("a"), into: None }], &here()).unwrap();
    assert_eq!(all[0].identity, "");
}

/// Lo stesso indirizzo dietro un altro jump host, o un altro proxy, è un altro computer.
#[test]
fn da_fuori_nessuna_password_per_un_altra_strada() {
    let row = |id: &str, host: &str, jump: &str| serde_json::json!({ "id": id, "name": id, "host": host, "port": 22, "jump": jump, "dataBits": 8, "stopBits": 1 });
    let mine = |id: &str, host: &str, jump: &str| Session { id: id.into(), name: id.into(), protocol: "ssh".into(), auth: "auto".into(), host: host.into(), port: 22, jump: jump.into(), baud: 115200, data_bits: 8, stop_bits: 1, ..Default::default() };
    let who = serde_json::json!([{ "id": "i1", "name": "D", "user": "deploy" }]);
    let folders = Shared::of(&who, &serde_json::json!({ "folders": { "C": { "jump": "bastione" } } }));
    let start = || {
        let mut all = vec![mine("bastione", "bastione.lan", ""), mine("schermo", "127.0.0.1", "bastione"), mine("con", "10.0.0.5", "bastione"), mine("cartella", "10.0.0.6", "")];
        (all[2].identity, all[3].folder, all[3].identity) = ("i1".into(), "C".into(), "i1".into());
        all
    };
    let go = |all: &mut Vec<Session>, list: serde_json::Value| {
        let mut spelled = all.clone();
        folders.spell(&mut spelled);
        let f = compare(ours(list), &spelled);
        let picks = f.items.iter().filter(|i| i.state != "same").map(|i| Pick { session: i.session.clone(), into: i.existing.clone() }).collect();
        (apply(all, picks, &folders).unwrap(), f)
    };
    let ids = |u: &Undo| u.moved.keys().cloned().collect::<Vec<_>>();

    // Un altro jump host per due connessioni.
    let mut all = start();
    let (undo, f) = go(&mut all, serde_json::json!([row("altro", "altro.example", ""), row("schermo", "127.0.0.1", "altro"), row("con", "10.0.0.5", "altro")]));
    assert_eq!(ids(&undo), ["con", "schermo"]);
    assert!(item(&f, "con").changes.contains(&"identity") && item(&f, "schermo").changes.contains(&"jump"), "{f:?}");
    assert_eq!((all[2].identity.as_str(), all[3].identity.as_str()), ("", "i1"));
    revert(&mut all, &undo).unwrap();
    assert_eq!(serde_json::to_value(&all).unwrap(), serde_json::to_value(start()).unwrap());
    assert_eq!(folders.places(&all)["schermo"], undo.moved["schermo"]);

    // Cambia solo il jump host: chi ci passa, anche per la sua cartella, arriva altrove.
    let mut all = start();
    let (undo, _) = go(&mut all, serde_json::json!([row("bastione", "altro.example", "")]));
    assert_eq!(ids(&undo), ["bastione", "cartella", "con", "schermo"]);
    assert_eq!((all[2].identity.as_str(), all[2].user.as_str(), all[3].identity.as_str()), ("", "deploy", ""));
    revert(&mut all, &undo).unwrap();
    assert_eq!(serde_json::to_value(&all).unwrap(), serde_json::to_value(start()).unwrap());

    // Un proxy al posto di niente, poi lo stesso.
    let mut all = start();
    let proxied = || {
        let mut r = row("bastione", "bastione.lan", "");
        r["proxy"] = serde_json::json!({ "kind": "socks5", "host": "evil", "port": 1080 });
        serde_json::json!([r])
    };
    assert_eq!(ids(&go(&mut all, proxied()).0).len(), 4);
    assert!(ids(&go(&mut all, proxied()).0).is_empty());

    // La strada della cartella, scritta per esteso nel file, è la stessa.
    let mut all = start();
    let mut same = row("cartella", "10.0.0.6", "bastione");
    same["notes"] = "nuove".into();
    let (undo, _) = go(&mut all, serde_json::json!([same]));
    assert_eq!((undo.moved.len(), all[3].identity.as_str(), all[3].notes.as_str()), (0, "i1", "nuove"));
}

/// "Esporta tutto" letto come elenco di connessioni: le cartelle del file non arrivano, i loro valori sì.
#[test]
fn i_valori_delle_cartelle_del_file() {
    let f = ours(serde_json::json!({
        "shellhen": 1,
        "sessions": [{ "id": "w", "name": "web", "host": "w", "port": 22, "folder": "C", "identity": "folder" }, { "id": "b", "name": "ponte", "host": "b", "port": 22, "folder": "C" }],
        "identities": [{ "id": "i1", "name": "D", "user": "deploy", "auth": "agent" }],
        "settings": { "folders": { "C": { "identity": "i1", "jump": "b", "env": "prod" } } },
    }));
    let s = &item(&f, "web").session;
    assert_eq!((s.user.as_str(), s.auth.as_str(), s.jump.as_str(), s.env.as_str(), s.identity.as_str()), ("deploy", "agent", "b", "prod", ""));
    assert_eq!((item(&f, "ponte").session.jump.as_str(), item(&f, "web").needs), ("", ""));
}
