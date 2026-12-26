use serde_json::json;

use super::*;

fn src(kind: &str, at: &str) -> Source {
    Source { id: "s".into(), name: "Squadra".into(), kind: kind.into(), at: at.into(), ..Default::default() }.check().unwrap()
}

fn list(rows: &[(&str, &str)]) -> Vec<u8> {
    rows.iter().fold("nome,indirizzo,utente,cartella,note,etichette\n".to_string(), |t, (n, h)| t + &format!("{n},{h},root,Web,della squadra,web\n")).into_bytes()
}

fn go(s: &mut Source, all: &mut Vec<Session>, data: &[u8]) -> Plan {
    let shared = Shared::of(&json!([]), &json!({}));
    let n = plan(s, data, all, &shared).unwrap();
    (*s, *all) = (n.source, n.sessions);
    n.plan
}

fn at<'a>(all: &'a mut [Session], name: &str) -> &'a mut Session {
    all.iter_mut().find(|s| s.name == name).unwrap()
}

#[test]
fn aggiunge_cambia_e_toglie() {
    let mut s = src("file", "/x/elenco.csv");
    let mut all = vec![Session { id: "mia".into(), name: "web1".into(), host: "h1".into(), port: 22, ..Default::default() }];
    let p = go(&mut s, &mut all, &list(&[("web1", "h1"), ("web2", "h2"), ("web3", "h3")]));
    assert_eq!((p.added.len(), p.count, all.len(), p.news), (3, 3, 4, true));
    assert!(all[1..].iter().all(|x| x.team == "s" && x.folder == "Squadra/Web" && x.user == "root"));
    let id = all[2].id.clone();

    // Uguale: nessuna novità.
    let p = go(&mut s, &mut all, &list(&[("web1", "h1"), ("web2", "h2"), ("web3", "h3")]));
    assert!(!p.news && p.added.is_empty() && p.changed.is_empty() && p.removed.is_empty());

    let p = go(&mut s, &mut all, &list(&[("web1", "h1"), ("web2", "nuovo")]));
    assert_eq!((p.removed, p.changed.len(), p.changed[0].moved), (vec!["web3".to_string()], 1, true));
    assert_eq!(p.changed[0].fields, [("host", json!("h2"), json!("nuovo"))]);
    // La stessa connessione, e quella della persona non si tocca.
    assert!(at(&mut all, "web2").id == id);
    assert_eq!((all.len(), all[0].team.as_str()), (3, ""));
}

#[test]
fn cio_che_e_tuo_resta() {
    let mut s = src("file", "/x/elenco.csv");
    let mut all = vec![];
    go(&mut s, &mut all, &list(&[("a", "h1"), ("b", "h2"), ("c", "h3")]));
    let a = at(&mut all, "a");
    (a.user, a.notes, a.favorite, a.identity, a.tags) = ("io".into(), "mie".into(), true, "mia".into(), vec!["preferita".into()]);
    at(&mut all, "b").jump = at(&mut all, "c").id.clone();
    let c = at(&mut all, "c").id.clone();
    all.push(Session { id: "z".into(), name: "z".into(), host: "z".into(), port: 22, jump: c, ..Default::default() });

    let new = String::from_utf8(list(&[("a", "h1"), ("b", "h2"), ("c", "h3")])).unwrap().replace("root", "admin").replace("della squadra", "nuove");
    go(&mut s, &mut all, new.as_bytes());
    let a = at(&mut all, "a");
    assert_eq!((a.user.as_str(), a.notes.as_str(), a.favorite, a.identity.as_str(), &a.tags[..]), ("io", "mie", true, "mia", &["preferita".to_string()][..]));
    let b = at(&mut all, "b");
    assert_eq!((b.user.as_str(), b.notes.as_str()), ("admin", "nuove"));

    // Una sottocartella con un'altra identità non la dà a chi c'era già.
    let shared = Shared::of(&json!([{ "id": "i", "name": "Lavoro", "user": "x" }]), &json!({ "folders": { "Squadra/Nuova": { "identity": "i" } } }));
    let n = plan(&s, String::from_utf8(list(&[("a", "h1"), ("b", "h2"), ("c", "h3")])).unwrap().replace("Web", "Nuova").as_bytes(), &all, &shared).unwrap();
    assert!(n.sessions.iter().filter(|x| x.team == "s").all(|x| shared.identity(x).ok().flatten().is_none()));

    // Sparite dalla sorgente: quella con cose sue e quella che serve a un'altra restano, e diventano sue.
    let p = go(&mut s, &mut all, &list(&[("b", "h2")]));
    assert_eq!((p.kept, p.removed.len()), (vec!["a".to_string(), "c".into()], 0));
    assert!(at(&mut all, "a").team.is_empty() && at(&mut all, "c").team.is_empty());
}

/// Tolta dalla sorgente: resta se la persona ci ha messo qualunque cosa di suo, o se le serve.
#[test]
fn cio_che_hai_messo_tu_non_si_perde() {
    type Edit = fn(&mut Session);
    let edits: [(&str, Edit); 9] = [
        ("chiave", |s| (s.auth, s.key_path) = ("key".into(), "~/.ssh/cliente".into())),
        ("certificato", |s| s.certificate = "/c".into()),
        ("agent", |s| s.agent = "/tmp/a".into()),
        ("variabili", |s| s.env_vars = vec!["A=1".into()]),
        ("utente", |s| s.user = "mio".into()),
        ("etichette", |s| s.tags.push("mia".into())),
        ("ambiente", |s| s.env = "prod".into()),
        ("cronologia", |s| s.history = "off".into()),
        ("identità", |s| s.identity = "i".into()),
    ];
    for (what, edit) in edits {
        let (mut s, mut all) = (src("file", "/x/elenco.csv"), vec![]);
        go(&mut s, &mut all, &list(&[("web1", "h1"), ("web2", "h2"), ("web3", "h3")]));
        edit(at(&mut all, "web2"));
        // Un aggiornamento in mezzo non confonde ciò che è della persona con ciò che è della sorgente.
        go(&mut s, &mut all, String::from_utf8(list(&[("web1", "h1"), ("web2", "h2"), ("web3", "h4")])).unwrap().replace("della squadra", "nuove").as_bytes());
        let p = go(&mut s, &mut all, &list(&[("web1", "h1")]));
        assert_eq!((p.kept, p.removed), (vec!["web2".to_string()], vec!["web3".to_string()]), "{what}");
    }
    // Ciò che la sorgente cambia e qui non arriva non è della persona.
    let (mut s, mut all) = (src("file", "/x/a.json"), vec![]);
    let data = |open: &str| serde_json::to_vec(&json!([{ "id": "1", "name": "a", "host": "h", "openWith": open }, { "id": "2", "name": "b", "host": "h" }])).unwrap();
    go(&mut s, &mut all, &data(""));
    go(&mut s, &mut all, &data("files"));
    assert_eq!(go(&mut s, &mut all, br#"[{"id":"2","name":"b","host":"h"}]"#).removed, ["a"]);
}

#[test]
fn un_jump_host_scelto_per_una_cartella_resta() {
    let (mut s, mut all) = (src("file", "/x/elenco.csv"), vec![]);
    go(&mut s, &mut all, &list(&[("ponte", "h1"), ("web", "h2")]));
    let via = at(&mut all, "ponte").id.clone();
    let shared = Shared::of(&json!([]), &json!({ "folders": { "Casa": { "jump": via } } }));
    let n = plan(&s, &list(&[("web", "h2")]), &all, &shared).unwrap();
    assert_eq!((n.plan.kept, n.plan.removed.len()), (vec!["ponte".to_string()], 0));
    // Se i valori delle cartelle non si leggono non si sa a chi serve: non si toglie nulla.
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("settings.json"), "{").unwrap();
    assert!(plan(&s, &list(&[("web", "h2")]), &all, &Shared::load(d.path())).err().unwrap().contains("è danneggiato"));
}

/// Tolti insieme a tutti quelli che ci passavano, i jump host non servono più a nessuno.
#[test]
fn un_jump_host_tolto_con_chi_lo_usava_se_ne_va() {
    let data = |rows: &[(&str, &str)]| serde_json::to_vec(&rows.iter().map(|(id, jump)| json!({ "id": id, "name": id, "host": id, "jump": jump })).collect::<Vec<_>>()).unwrap();
    let whole = data(&[("primo", ""), ("ponte", "primo"), ("web", "ponte"), ("c", "")]);
    let start = || {
        let (mut s, mut all) = (src("file", "/x/a.json"), vec![]);
        go(&mut s, &mut all, &whole);
        (s, all)
    };
    let (mut s, mut all) = start();
    let mut p = go(&mut s, &mut all, &data(&[("c", "")]));
    p.removed.sort();
    assert_eq!((p.kept, p.removed), (vec![], vec!["ponte".to_string(), "primo".into(), "web".into()]));
    assert_eq!(all.len(), 1);
    // Se una resta, perché è della persona, resta tutta la sua strada.
    let (mut s, mut all) = start();
    at(&mut all, "web").start_command = "ls".into();
    let mut p = go(&mut s, &mut all, &data(&[("c", "")]));
    p.kept.sort();
    assert_eq!((p.kept, p.removed.len(), all.len()), (vec!["ponte".to_string(), "primo".into(), "web".into()], 0, 4));
}

/// Il sì vale per ciò che si è visto: identità, nomi e valori compresi.
#[test]
fn il_timbro_comprende_cio_che_si_mostra() {
    let mut s = src("file", "/x/a.json");
    let mut all = vec![];
    let data = |jump: &str| serde_json::to_vec(&json!([{ "id": "1", "name": "a", "host": "h", "user": "u", "jump": jump }, { "id": "2", "name": "z", "host": "z" }])).unwrap();
    let none = Shared::of(&json!([]), &json!({}));
    let with = |env: &str| Shared::of(&json!([{ "id": "i", "name": "Mia", "user": "io" }]), &json!({ "folders": { "Squadra": { "identity": "i", "env": env } } }));
    let stamp = |s: &Source, all: &[Session], shared: &Shared| plan(s, &data(""), all, shared).unwrap().plan.stamp;
    assert_ne!(stamp(&s, &all, &none), stamp(&s, &all, &with("")));
    assert_eq!(stamp(&s, &all, &with("")), stamp(&s, &all, &with("")));
    // Un jump host nuovo, letto dopo chi ci passa, si dice per nome: un id inventato cambierebbe ogni volta.
    go(&mut s, &mut all, br#"[{"id":"1","name":"a","host":"h","user":"u"}]"#);
    let two = [(); 2].map(|_| plan(&s, &data("2"), &all, &none).unwrap().plan);
    assert_eq!(two[0].changed[0].fields, [("jump", json!(""), json!("z"))]);
    assert_eq!(two[0].stamp, two[1].stamp);
}

#[test]
fn un_altro_server_non_riceve_identita_e_chiavi() {
    let mut s = src("file", "/x/elenco.csv");
    let mut all = vec![];
    go(&mut s, &mut all, &list(&[("a", "h1")]));
    let a = at(&mut all, "a");
    (a.identity, a.user, a.auth, a.key_path, a.agent_forward) = ("mia".into(), "io".into(), "key".into(), "/k".into(), true);
    let shared = Shared::of(&json!([]), &json!({}));
    let n = plan(&s, &list(&[("a", "altro")]), &all, &shared).unwrap();
    let a = &n.sessions[0];
    assert_eq!((a.identity.as_str(), a.user.as_str(), a.key_path.as_str(), a.agent_forward), ("", "root", "", false));
    assert_eq!(n.moved, [a.id.clone()]);
    // L'identità che la persona ha dato alla cartella vale per le nuove, e si dice; chi si sposta la sceglie di nuovo.
    let shared = Shared::of(&json!([{ "id": "i", "name": "Lavoro", "user": "io" }]), &json!({ "folders": { "Squadra": { "identity": "i" } } }));
    at(&mut all, "a").identity = FOLDER.into();
    let n = plan(&s, &list(&[("a", "altro"), ("b", "h2")]), &all, &shared).unwrap();
    assert_eq!((n.plan.identities["Lavoro"].clone(), n.sessions[0].identity.as_str(), n.sessions[1].identity.as_str()), (vec!["b".to_string()], "", FOLDER));
}

/// Lo stesso indirizzo dietro un altro jump host può essere un altro computer: vale per chi ci passa, anche se non è della sorgente.
#[test]
fn un_altra_strada_non_riceve_password_e_identita() {
    let data = |bridge: &str, jump: &str| serde_json::to_vec(&json!([{ "id": "1", "name": "ponte", "host": bridge }, { "id": "2", "name": "web", "host": "w", "jump": jump }])).unwrap();
    for (bridge, jump, want) in [("altro", "1", vec!["mia", "ponte", "web"]), ("p", "", vec!["web"]), ("p", "1", vec![])] {
        let (mut s, mut all) = (src("file", "/x/a.json"), vec![]);
        go(&mut s, &mut all, &data("p", "1"));
        let (via, web) = (at(&mut all, "ponte").id.clone(), at(&mut all, "web"));
        (web.identity, web.agent_forward) = ("i".into(), true);
        all.push(Session { id: "mia".into(), name: "mia".into(), host: "m".into(), port: 22, jump: via, identity: "i".into(), ..Default::default() });
        let shared = Shared::of(&json!([{ "id": "i", "name": "Lavoro", "user": "io" }]), &json!({}));
        let mut n = plan(&s, &data(bridge, jump), &all, &shared).unwrap();
        let mut moved: Vec<&str> = n.moved.iter().map(|id| n.sessions.iter().find(|x| x.id == *id).unwrap().name.as_str()).collect();
        moved.sort();
        assert_eq!(moved, want);
        // Si toglie solo ciò che la persona ha visto.
        let mut shown: Vec<&str> = n.plan.changed.iter().filter(|c| c.moved).map(|c| c.name.as_str()).collect();
        shown.sort();
        assert_eq!(shown, want);
        for name in ["web", "mia"] {
            let x = at(&mut n.sessions, name);
            assert_eq!(x.identity.is_empty(), want.contains(&name), "{name}");
        }
        assert_eq!(at(&mut n.sessions, "web").agent_forward, !want.contains(&"web"));
        // Dell'identità resta ciò che non è segreto.
        assert_eq!(at(&mut n.sessions, "mia").user, if want.contains(&"mia") { "io" } else { "" });
    }
}

/// Chi scrive la sorgente non deve poter avviare programmi né abbassare i controlli.
#[test]
fn da_fuori_si_prende_solo_dov_e_il_server() {
    let evil = json!([{
        "id": "1", "name": "a\u{202e}y", "host": "h", "startCommand": "id", "envVars": ["A=b"], "agentForward": true, "x11": true, "legacy": true, "linked": true, "favorite": true,
        "team": "altro", "identity": "mia", "auth": "key", "keyPath": "/k", "certificate": "/c", "agent": "/tmp/a", "agentKey": "k", "proxy": { "kind": "command", "command": "sh -c id" }, "openWith": "sh",
        "keep": true, "log": "/tmp/x", "tunnels": [{ "id": "t", "kind": "local", "listenPort": 1, "targetHost": "x", "targetPort": 2, "autoStart": true }]
    }, { "name": "via", "host": "k", "jump": "1" }, { "name": "persa", "host": "k", "jump": "id-di-una-tua" }]);
    let mut s = src("file", "/x/a.json");
    let mut all = vec![Session { id: "id-di-una-tua".into(), host: "z".into(), port: 22, ..Default::default() }];
    let p = go(&mut s, &mut all, evil.to_string().as_bytes());
    let x = serde_json::to_value(&all[1]).unwrap();
    let clean = Session { id: all[1].id.clone(), name: "ay".into(), folder: "Squadra".into(), host: "h".into(), team: "s".into(), ..import::blank("ssh") };
    assert_eq!(x, serde_json::to_value(clean).unwrap());
    assert_eq!(p.left.keys().copied().collect::<Vec<_>>(), ["agent", "command", "key", "proxy", "tunnels", "vars", "x11"]);
    // Il jump host vale solo dentro la sorgente; altrimenti la connessione si ferma.
    let evil = at(&mut all, "ay").id.clone();
    assert_eq!(at(&mut all, "via").jump, evil);
    let lost = at(&mut all, "persa").clone();
    assert!(store::chain(lost, &all).is_err());
    assert_eq!(p.problems[0].name, "persa");
}

/// Contenitore e regione dicono dov'è; in chiaro lo sceglie solo la persona, e per quel server.
#[test]
fn luoghi_di_soli_file() {
    let (mut s, mut all) = (src("file", "/x/a.json"), vec![]);
    let data = |host: &str, base: &str| serde_json::to_vec(&json!([{ "id": "1", "name": "nas", "protocol": "webdav", "host": host, "port": 443, "base": base, "tls": "none" }, { "id": "2", "name": "sito", "protocol": "ftp", "host": "f", "port": 990, "tls": "implicit" }])).unwrap();
    go(&mut s, &mut all, &data("h", "/dav"));
    let nas = at(&mut all, "nas");
    assert_eq!((nas.base.as_str(), nas.tls.as_str()), ("/dav", ""));
    assert_eq!(at(&mut all, "sito").tls, "implicit");
    at(&mut all, "nas").tls = "none".into();
    let p = go(&mut s, &mut all, &data("h", "/nuovo"));
    assert_eq!(p.changed[0].fields, [("base", json!("/dav"), json!("/nuovo"))]);
    assert_eq!(at(&mut all, "nas").tls, "none");
    let p = go(&mut s, &mut all, &data("altro", "/nuovo"));
    assert!(p.changed[0].moved && at(&mut all, "nas").tls.is_empty());
}

#[test]
fn desktop_remoti() {
    let (mut s, mut all) = (src("file", "/x/a.json"), vec![]);
    let data = |host: &str| serde_json::to_vec(&json!([{ "id": "1", "name": "pc", "protocol": "rdp", "host": host, "port": 3389, "viewer": "system", "shareClipboard": true }])).unwrap();
    go(&mut s, &mut all, &data("h"));
    assert!(at(&mut all, "pc").viewer.is_empty() && !at(&mut all, "pc").share_clipboard);
    // Scelti qui restano, ma gli appunti erano per quel server.
    (at(&mut all, "pc").viewer, at(&mut all, "pc").share_clipboard) = ("system".into(), true);
    go(&mut s, &mut all, &data("h"));
    assert!(at(&mut all, "pc").share_clipboard);
    go(&mut s, &mut all, &data("altro"));
    assert!(at(&mut all, "pc").viewer == "system" && !at(&mut all, "pc").share_clipboard);
}

#[test]
fn una_sorgente_rotta_non_toglie_nulla() {
    let mut s = src("file", "/x/elenco.csv");
    let mut all = vec![];
    go(&mut s, &mut all, &list(&[("a", "h1"), ("b", "h2")]));
    let shared = Shared::of(&json!([]), &json!({}));
    for bad in [&b""[..], b"<html>Accedi</html>", b"nome,indirizzo\n", b"[]", b"{", b"non lo so"] {
        assert!(plan(&s, bad, &all, &shared).is_err(), "{:?}", String::from_utf8_lossy(bad));
    }
    // Una riga illeggibile: ciò che manca può essere proprio quella.
    let p = go(&mut s, &mut all, b"nome,indirizzo\na,h1\nb,h 2\n");
    assert_eq!((p.removed.len(), p.problems.len(), all.len()), (0, 1, 2));
    let p = go(&mut s, &mut all, b"nome,indirizzo\na,h1\n");
    assert_eq!((p.removed.len(), all.len()), (1, 1));
}

#[test]
fn spostata_di_cartella_e_ancora_lei() {
    let mut s = src("file", "/x/elenco.csv");
    let mut all = vec![];
    go(&mut s, &mut all, &list(&[("a", "h1")]));
    at(&mut all, "a").favorite = true;
    let id = all[0].id.clone();
    let p = go(&mut s, &mut all, String::from_utf8(list(&[("a", "h1")])).unwrap().replace("Web", "Nuova").as_bytes());
    assert_eq!((p.added.len(), p.removed.len(), &all[0].id, all[0].folder.as_str()), (0, 0, &id, "Squadra/Nuova"));
}

#[test]
fn indirizzi_ammessi() {
    let ok = |kind: &str, at: &str, path: &str, branch: &str| Source { name: "x".into(), kind: kind.into(), at: at.into(), path: path.into(), branch: branch.into(), ..Default::default() }.check().is_ok();
    for at in ["https://a.it/x.git", "ssh://git@a.it:22/x", "git@a.it:g/x.git", if cfg!(windows) { r"C:\cartella\x" } else { "/cartella/x" }, "~/x"] {
        assert!(ok("git", at, "a/b.csv", "main"), "{at}");
    }
    for at in ["ext::sh -c id", "--upload-pack=id", "http://a.it/x", "https://io:segreta@a.it/x", "ssh://-oProxyCommand=id/x", "-oProxyCommand=id:x", "u@-oProxyCommand=id:x", "file:///x", "x", "a\nb", "ssh://io:segreta@a.it/x"] {
        assert!(!ok("git", at, "a", ""), "{at}");
    }
    for path in ["", "../x", "/etc/passwd", "a/../../b", "./x"] {
        assert!(!ok("git", "https://a.it/x", path, ""), "{path}");
    }
    for branch in ["-x", "a:b", "+a", "a b"] {
        assert!(!ok("git", "https://a.it/x", "a", branch), "{branch}");
    }
    assert!(ok("https", "https://a.it/x.csv?t=1", "", "") && !ok("https", "http://a.it", "", "") && !ok("https", "file:///etc/passwd", "", ""));
    // Ciò che si vede è ciò che parte.
    assert!(!ok("command", "echo a\u{202e}b", "", "") && !ok("command", "a\nb", "", ""));
    assert!(!Source { auto: true, ..src("command", "x") }.check().unwrap().auto);
}

fn still() -> watch::Receiver<bool> {
    let (tx, rx) = watch::channel(false);
    std::mem::forget(tx);
    rx
}

#[cfg(unix)]
#[tokio::test]
async fn un_comando_si_ferma_con_tutto_cio_che_ha_avviato() {
    let d = tempfile::tempdir().unwrap();
    let mark = d.path().join("vivo");
    assert_eq!(fetch(&src("command", "printf 'a\\nb'"), &mut still()).await.unwrap(), b"a\nb");
    assert_eq!(fetch(&src("command", "echo no >&2; exit 3"), &mut still()).await.unwrap_err(), "Il comando non è riuscito: no");
    assert!(fetch(&src("command", "yes"), &mut still()).await.unwrap_err().starts_with("File troppo grande"));
    let (tx, mut rx) = watch::channel(false);
    let s = src("command", &format!("(sleep 1; touch '{}') & wait", mark.display()));
    let stop = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        tx.send(true).unwrap();
    };
    let (r, ()) = tokio::join!(fetch(&s, &mut rx), stop);
    assert_eq!(r.unwrap_err(), "Interrotto");
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert!(!mark.exists());
}

/// Un repository vero di qui, senza rete.
#[tokio::test]
async fn git_legge_un_file_solo() {
    let d = tempfile::tempdir().unwrap();
    let repo = d.path().join("repo");
    let git = |args: &[&str]| {
        let ok = std::process::Command::new("git").arg("-C").arg(d.path()).args(["-c", "user.name=x", "-c", "user.email=x@example.com", "-c", "commit.gpgsign=false"]).args(args).output().unwrap();
        assert!(ok.status.success(), "{}", String::from_utf8_lossy(&ok.stderr));
    };
    git(&["init", "-q", "-b", "main", "repo"]);
    std::fs::create_dir(repo.join("server")).unwrap();
    std::fs::write(repo.join("server/elenco.csv"), list(&[("a", "h1")])).unwrap();
    git(&["-C", "repo", "add", "."]);
    git(&["-C", "repo", "commit", "-q", "-m", "x"]);
    git(&["-C", "repo", "checkout", "-q", "-b", "altro"]);
    std::fs::write(repo.join("server/elenco.csv"), list(&[("b", "h2")])).unwrap();
    git(&["-C", "repo", "commit", "-q", "-am", "y"]);
    git(&["-C", "repo", "checkout", "-q", "main"]);
    let s = Source { path: "server/elenco.csv".into(), ..Source { path: "x".into(), name: "g".into(), id: "s".into(), kind: "git".into(), at: repo.display().to_string(), ..Default::default() } }.check().unwrap();
    assert_eq!(fetch(&s, &mut still()).await.unwrap(), list(&[("a", "h1")]));
    let other = Source { branch: "altro".into(), ..s.clone() };
    let data = fetch(&other, &mut still()).await.unwrap();
    assert_eq!(read(&other, &data).items.values().next().unwrap().host, "h2");
    assert!(fetch(&Source { path: "manca".into(), ..s.clone() }, &mut still()).await.is_err());
    assert!(fetch(&Source { at: d.path().join("no").display().to_string(), ..s }, &mut still()).await.unwrap_err().starts_with("git non è riuscito"));
}

#[tokio::test]
async fn https_solo_https() {
    use tokio::io::AsyncWriteExt;
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/a.csv", l.local_addr().unwrap());
    let server = tokio::spawn(async move {
        for answer in ["HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok", "HTTP/1.1 404 No\r\nContent-Length: 2\r\nConnection: close\r\n\r\nno", "HTTP/1.1 302 X\r\nLocation: file:///etc/hosts\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"] {
            let (mut c, _) = l.accept().await.unwrap();
            let mut b = [0; 2048];
            let _ = c.read(&mut b).await;
            c.write_all(answer.as_bytes()).await.unwrap();
        }
    });
    assert!(https(&url, "=https", &mut still()).await.is_err());
    assert_eq!(https(&url, "=http", &mut still()).await.unwrap(), b"ok");
    assert!(https(&url, "=http", &mut still()).await.unwrap_err().contains("404"));
    assert!(https(&url, "=http", &mut still()).await.is_err());
    server.await.unwrap();
}
