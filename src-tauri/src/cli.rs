//! Riga di comando e collegamenti `ssh://`. Qui si legge soltanto: un
//! collegamento arriva all'interfaccia come indirizzo, mai come opzioni o comandi.

use std::io::Write;

use serde::Serialize;

use crate::identity::Shared;
use crate::ssh::Res;
use crate::store::{self, Session};

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Address {
    pub user: String,
    pub host: String,
    pub port: u16,
}

/// Che cosa deve aprire la finestra.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Request {
    /// Sessione salvata, scelta da chi ha scritto il comando.
    Session { id: String },
    /// `utente@host` scritto da chi usa il terminale.
    Target { address: Address },
    /// Da un sito o da un altro programma: si chiede sempre conferma.
    Link { scheme: String, address: Address, path: String },
    /// Collegamento scartato, con il motivo.
    Refused { message: String },
}

#[derive(Debug, PartialEq)]
enum Command {
    Window,
    Help,
    Version,
    List { json: bool },
    /// Il connettore per gli agenti AI, su stdin e stdout.
    Mcp,
    Open(String),
    Ask(Request),
}

/// `utente@host:porta`, senza null'altro. Solo caratteri ASCII: lettere che si
/// somigliano non devono far sembrare noto un indirizzo diverso.
pub fn address(text: &str) -> Res<Address> {
    let bad = || "Indirizzo non valido".to_string();
    let (user, rest) = text.rsplit_once('@').unwrap_or(("", text));
    if user.contains(':') {
        return Err("Un indirizzo non può contenere una password".into());
    }
    let user = decode(user).ok_or_else(bad)?;
    let (host, port) = match rest.strip_prefix('[') {
        Some(r) => {
            let (ip, after) = r.split_once(']').ok_or_else(bad)?;
            ip.parse::<std::net::Ipv6Addr>().map_err(|_| bad())?;
            (ip, if after.is_empty() { None } else { Some(after.strip_prefix(':').ok_or_else(bad)?) })
        }
        None => {
            let (h, p) = rest.split_once(':').map_or((rest, None), |(h, p)| (h, Some(p)));
            if h.is_empty() || !h.chars().all(|c| c.is_ascii_alphanumeric() || ".-_".contains(c)) {
                return Err(bad());
            }
            (h, p)
        }
    };
    let port = match port {
        None => 22,
        Some(p) if p.chars().all(|c| c.is_ascii_digit()) => p.parse().ok().filter(|p| *p != 0).ok_or_else(bad)?,
        Some(_) => return Err(bad()),
    };
    // Un trattino iniziale verrebbe letto come opzione da altri programmi.
    if user.starts_with('-') || host.starts_with('-') || !user.chars().all(|c| c.is_ascii_alphanumeric() || "._-+@\\$".contains(c)) {
        return Err(bad());
    }
    Ok(Address { user, host: host.into(), port })
}

/// Toglie i `%40`; il risultato passa dagli stessi controlli del resto.
fn decode(text: &str) -> Option<String> {
    let mut out = vec![];
    let mut bytes = text.bytes();
    while let Some(b) = bytes.next() {
        out.push(match b {
            b'%' => {
                let hex = [bytes.next()?, bytes.next()?];
                u8::from_str_radix(std::str::from_utf8(&hex).ok().filter(|h| !h.starts_with('+'))?, 16).ok()?
            }
            b => b,
        });
    }
    String::from_utf8(out).ok()
}

/// Legge un collegamento `ssh://` o `sftp://`; tutto ciò che non è indirizzo lo fa scartare.
pub fn link(url: &str) -> Request {
    let read = || -> Res<Request> {
        let bad = || "Indirizzo non valido".to_string();
        let (scheme, rest) = url.split_once("://").ok_or_else(bad)?;
        let scheme = scheme.to_ascii_lowercase();
        if url.len() > 1000 || !matches!(scheme.as_str(), "ssh" | "sftp") || !url.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(bad());
        }
        let (place, path) = rest.find('/').map_or((rest, ""), |i| rest.split_at(i));
        if rest.contains(['?', '#', ';']) || (scheme == "ssh" && path.len() > 1) {
            return Err("Il collegamento contiene altro oltre all'indirizzo".into());
        }
        Ok(Request::Link { address: address(place)?, path: if path == "/" { String::new() } else { path.into() }, scheme })
    };
    read().unwrap_or_else(|message| Request::Refused { message })
}

fn parse(args: &[String]) -> Option<Command> {
    let words: Vec<&str> = args.iter().map(String::as_str).filter(|a| *a != DETACHED && !a.starts_with("-psn_")).collect();
    Some(match words[..] {
        [] => Command::Window,
        // Dopo --link vale una sola parola: virgolette nel collegamento non possono aggiungerne altre.
        ["--link", url] => Command::Ask(link(url)),
        ["--link", ..] => Command::Ask(link("")),
        ["--help" | "-h" | "help"] => Command::Help,
        ["--version" | "-V"] => Command::Version,
        ["list"] => Command::List { json: false },
        ["list", "--json"] => Command::List { json: true },
        ["mcp"] => Command::Mcp,
        ["open", name] if !name.starts_with('-') => Command::Open(name.into()),
        [url] if url.contains("://") => Command::Ask(link(url)),
        [target] if target.contains('@') => Command::Ask(Request::Target { address: address(target).ok()? }),
        _ => return None,
    })
}

/// Che cosa aprire, da argomenti già controllati dal processo che li ha ricevuti.
pub fn request(args: &[String]) -> Option<Request> {
    match parse(args)? {
        Command::Ask(r) => Some(r),
        Command::Open(name) => find(&store::load(&store::file().ok()?).ok()?, &name).ok().map(|id| Request::Session { id }),
        _ => None,
    }
}

/// Per nome, per `cartella/nome` oppure per id.
fn find(all: &[Session], name: &str) -> Result<String, usize> {
    let full = |s: &Session| format!("{}/{}", s.folder, s.name);
    let exact: Vec<_> = all.iter().filter(|s| s.id == name || s.name == name || full(s) == name).collect();
    let found = if exact.is_empty() {
        all.iter().filter(|s| s.name.to_lowercase() == name.to_lowercase()).collect()
    } else {
        exact
    };
    match found[..] {
        [s] => Ok(s.id.clone()),
        _ => Err(found.len()),
    }
}

/// Le sole voci pubblicate: note, comandi, chiavi e tunnel possono contenere segreti.
#[derive(Serialize)]
struct Item<'a> {
    id: &'a str,
    name: &'a str,
    folder: &'a str,
    protocol: &'a str,
    user: &'a str,
    host: &'a str,
    port: u16,
    env: &'a str,
    tags: &'a [String],
}

/// Con utente e ambiente che valgono davvero, anche se li dà un'identità o la cartella.
fn shown(mut all: Vec<Session>) -> Vec<Session> {
    let Ok(shared) = store::dir().map(|d| Shared::load(&d)) else { return all };
    for s in &mut all {
        let _ = shared.fill(s);
        s.env = shared.env(s);
    }
    all
}

fn list(all: &[Session], json: bool) -> Res<String> {
    let items: Vec<Item> = all
        .iter()
        .map(|s| Item {
            id: &s.id,
            name: &s.name,
            folder: &s.folder,
            protocol: if s.is_ssh() { "ssh" } else { &s.protocol },
            user: &s.user,
            host: &s.host,
            port: s.port,
            env: &s.env,
            tags: &s.tags,
        })
        .collect();
    if json {
        return serde_json::to_string_pretty(&items).map(|t| t + "\n").map_err(crate::ssh::err);
    }
    let line = |i: &Item| {
        let user = if i.user.is_empty() { String::new() } else { format!("{}@", i.user) };
        let folder = if i.folder.is_empty() { String::new() } else { format!("{}/", i.folder) };
        let port = if i.port == 0 { String::new() } else { format!(":{}", i.port) };
        format!("{folder}{}\t{}\t{user}{}{port}\n", i.name, i.protocol, i.host)
    };
    Ok(items.iter().map(line).collect())
}

fn italian() -> bool {
    let set = |k| std::env::var(k).ok().filter(|v| !v.is_empty());
    set("LC_ALL").or_else(|| set("LC_MESSAGES")).or_else(|| set("LANG")).is_some_and(|l| l.starts_with("it"))
}

fn t(it: &'static str, en: &'static str) -> &'static str {
    if italian() { it } else { en }
}

fn help() -> &'static str {
    t("Uso:\n  shellhen                  apre l'app\n  shellhen open NOME        apre una connessione salvata\n  shellhen UTENTE@HOST      si collega (anche UTENTE@HOST:PORTA)\n  shellhen list [--json]    elenca le connessioni salvate, senza segreti\n  shellhen mcp              connettore per agenti AI, avviato dal loro programma\n", "Usage:\n  shellhen                  open the app\n  shellhen open NAME        open a saved connection\n  shellhen USER@HOST        connect (also USER@HOST:PORT)\n  shellhen list [--json]    list the saved connections, without secrets\n  shellhen mcp              connector for AI agents, started by their program\n")
}

/// Il programma di Windows non ha una console propria: usa quella di chi lo chiama.
#[cfg(windows)]
fn console() {
    use std::os::windows::io::AsRawHandle;
    #[link(name = "kernel32")]
    extern "system" {
        fn AttachConsole(process: u32) -> i32;
    }
    // Se l'uscita va in un file o in un altro programma è già pronta.
    if std::io::stdout().as_raw_handle().is_null() {
        unsafe { AttachConsole(u32::MAX) };
    }
}

const DETACHED: &str = "--detached";

/// Esegue i comandi che non richiedono la finestra. `Err` = il programma finisce qui.
pub fn start(args: &[String]) -> Result<(), i32> {
    let command = parse(args);
    if matches!(command, Some(Command::Window)) || args.iter().any(|a| a == DETACHED || a == "--link") {
        return Ok(());
    }
    // Il connettore ha già i canali di chi lo avvia: una console non serve.
    if matches!(command, Some(Command::Mcp)) {
        return Err(crate::mcp::start());
    }
    #[cfg(windows)]
    console();
    let load = || store::load(&store::file()?);
    let out = |text: &str| {
        let _ = std::io::stdout().write_all(text.as_bytes());
        Err(0)
    };
    let bad = |text: &str, code| {
        let _ = writeln!(std::io::stderr(), "shellhen: {text}");
        Err(code)
    };
    match command {
        Some(Command::Help) => out(help()),
        Some(Command::Version) => out(concat!("shellhen ", env!("CARGO_PKG_VERSION"), "\n")),
        Some(Command::List { json }) => match load().and_then(|all| list(&shown(all), json)) {
            Ok(text) => out(&text),
            Err(e) => bad(&e, 1),
        },
        Some(Command::Open(name)) => match load().map(|all| find(&all, &name)) {
            Ok(Ok(_)) => detach(args),
            Ok(Err(0)) => bad(t("nessuna connessione con questo nome. Prova: shellhen list", "no connection with this name. Try: shellhen list"), 1),
            Ok(Err(_)) => bad(t("più connessioni con questo nome: scrivi cartella/nome", "several connections with this name: write folder/name"), 1),
            Err(e) => bad(&e, 1),
        },
        Some(_) => detach(args),
        None => {
            let _ = std::io::stderr().write_all(help().as_bytes());
            Err(2)
        }
    }
}

/// Lascia libero il terminale: la finestra continua in un altro processo.
fn detach(args: &[String]) -> Result<(), i32> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};
        // Il percorso vero: su macOS da un link simbolico l'app non troverebbe le sue risorse.
        let exe = std::env::current_exe().and_then(|p| p.canonicalize());
        let child = exe.and_then(|exe| {
            Command::new(exe)
                .arg(DETACHED)
                .args(args)
                .process_group(0)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
        });
        if child.is_ok() {
            return Err(0);
        }
    }
    let _ = args;
    Ok(())
}

// ---- registrazione nel sistema ----

const SCHEMES: [&str; 2] = ["ssh", "sftp"];

/// Accende o spegne l'apertura di `ssh://` e `sftp://` con Shellhen, solo per questo utente.
#[cfg(target_os = "macos")]
pub fn register(on: bool) -> Res<()> {
    use objc2_foundation::NSString;
    use std::ffi::c_void;
    // Le stringhe Foundation e CoreFoundation sono lo stesso oggetto.
    #[link(name = "CoreServices", kind = "framework")]
    extern "C" {
        fn LSSetDefaultHandlerForURLScheme(scheme: *const c_void, handler: *const c_void) -> i32;
    }
    // macOS non permette di togliere un programma, solo di sceglierne un altro:
    // per ssh torna Terminale; per sftp non c'è, e Shellhen rifiuta i collegamenti.
    let choices: &[(&str, &str)] =
        if on { &[(SCHEMES[0], "app.shellhen.client"), (SCHEMES[1], "app.shellhen.client")] } else { &[(SCHEMES[0], "com.apple.Terminal")] };
    for (scheme, app) in choices {
        let (scheme, app) = (NSString::from_str(scheme), NSString::from_str(app));
        let code = unsafe { LSSetDefaultHandlerForURLScheme((&*scheme as *const NSString).cast(), (&*app as *const NSString).cast()) };
        if code != 0 {
            return Err(format!("Il sistema non ha accettato la scelta (errore {code})"));
        }
    }
    Ok(())
}

#[cfg(windows)]
pub fn register(on: bool) -> Res<()> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let reg = |args: &[&str]| {
        let out = std::process::Command::new("reg").args(args).creation_flags(CREATE_NO_WINDOW).output();
        out.map_err(crate::ssh::err).map(|o| (o.status.success(), String::from_utf8_lossy(&o.stdout).into_owned()))
    };
    let exe = std::env::current_exe().map_err(crate::ssh::err)?.display().to_string();
    for scheme in SCHEMES {
        let key = format!(r"HKCU\Software\Classes\{scheme}");
        let run = format!(r"{key}\shell\open\command");
        if on {
            let call = format!("\"{exe}\" --link \"%1\"");
            for args in [
                vec!["add", &key, "/ve", "/d", "URL:Shellhen", "/f"],
                vec!["add", &key, "/v", r"URL Protocol", "/d", "", "/f"],
                vec!["add", &run, "/ve", "/d", &call, "/f"],
            ] {
                if !reg(&args)?.0 {
                    return Err("Il registro di Windows non accetta la modifica".into());
                }
            }
        } else if reg(&["query", &run, "/ve"])?.1.contains(&exe) {
            // Solo se è ancora nostro: un altro programma può averlo preso nel frattempo.
            reg(&["delete", &key, "/f"])?;
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub fn register(on: bool) -> Res<()> {
    use crate::ssh::err;
    const FILE: &str = "shellhen-link.desktop";
    let dir = dirs::data_dir().ok_or("Cartella delle applicazioni non trovata")?.join("applications");
    if !on {
        return match std::fs::remove_file(dir.join(FILE)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(err(e)),
            _ => Ok(()),
        };
    }
    // Un'AppImage vive in una cartella provvisoria: conta il file da cui è partita.
    let exe = std::env::var("APPIMAGE").ok().map_or_else(|| std::env::current_exe().map(|p| p.display().to_string()), Ok).map_err(err)?;
    std::fs::create_dir_all(&dir).map_err(err)?;
    std::fs::write(dir.join(FILE), desktop_entry(&exe)).map_err(err)?;
    let mut set = std::process::Command::new("xdg-mime");
    set.args(["default", FILE]).args(SCHEMES.map(|s| format!("x-scheme-handler/{s}")));
    match set.status() {
        Ok(s) if s.success() => Ok(()),
        _ => Err("Il sistema non ha accettato la scelta: manca xdg-mime".into()),
    }
}

#[cfg(any(target_os = "linux", test))]
fn desktop_entry(exe: &str) -> String {
    // Due livelli: prima le virgolette di Exec, poi le barre del formato .desktop.
    let mut quoted = String::new();
    for c in exe.chars() {
        if "\"`$\\".contains(c) {
            quoted.push('\\');
        }
        quoted.push(c);
    }
    let exe = quoted.replace('\\', "\\\\").replace('%', "%%");
    let types: String = SCHEMES.iter().map(|s| format!("x-scheme-handler/{s};")).collect();
    format!("[Desktop Entry]\nType=Application\nName=Shellhen\nExec=\"{exe}\" --link %u\nNoDisplay=true\nMimeType={types}\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(t: &[&str]) -> Vec<String> {
        t.iter().map(|s| s.to_string()).collect()
    }

    fn at(user: &str, host: &str, port: u16) -> Address {
        Address { user: user.into(), host: host.into(), port }
    }

    #[test]
    fn collegamenti_validi() {
        let ok = |url: &str, scheme: &str, address, path: &str| {
            assert_eq!(link(url), Request::Link { scheme: scheme.into(), address, path: path.into() }, "{url}");
        };
        ok("ssh://anna@web.example.com", "ssh", at("anna", "web.example.com", 22), "");
        ok("SSH://anna@web:2222/", "ssh", at("anna", "web", 2222), "");
        ok("ssh://web", "ssh", at("", "web", 22), "");
        ok("ssh://a%40dominio@[::1]:22", "ssh", at("a@dominio", "::1", 22), "");
        ok("sftp://anna@web/srv/www", "sftp", at("anna", "web", 22), "/srv/www");
    }

    #[test]
    fn un_collegamento_non_aggiunge_nulla() {
        for url in [
            "", "ssh://", "ssh://@", "http://web", "file:///etc/passwd", "ssh:web", "ssh://-oProxyCommand=id@web", "ssh://-oProxyCommand=id",
            "ssh://%2doProxyCommand@web", "ssh://anna:segreta@web", "ssh://anna%3Asegreta@web", "ssh://anna@web?cmd=id", "ssh://anna@web#x",
            "ssh://anna;key=x@web", "ssh://anna@web/id", "ssh://anna@web -i chiave", "ssh://anna@web%20-i", "ssh://anna@web\nid", "ssh://anna%0aid@web",
            "ssh://anna@web:0", "ssh://anna@web:70000", "ssh://anna@web:+22", "ssh://anna@web:22:23", "ssh://anna@wéb", "ssh://anna@[::1", "ssh://$(id)@web",
            "ssh://anna@[::1%25en0]", "ssh://an%zz@web", "ssh://an%+1@web", "sftp://web/a?b", "ssh://a\"b@web",
        ] {
            assert!(matches!(link(url), Request::Refused { .. }), "{url}");
        }
    }

    #[test]
    fn virgolette_nel_collegamento() {
        // Su Windows `ssh://a" open "prod` diventerebbe tre argomenti.
        let r = request(&args(&["--link", "ssh://a", "open", "prod"]));
        assert!(matches!(r, Some(Request::Refused { .. })));
        assert!(matches!(request(&args(&["--link", "open"])), Some(Request::Refused { .. })));
        assert!(matches!(request(&args(&["ssh://anna@web"])), Some(Request::Link { .. })));
    }

    #[test]
    fn comandi() {
        assert_eq!(parse(&args(&[])), Some(Command::Window));
        assert_eq!(parse(&args(&["-psn_0_1"])), Some(Command::Window));
        assert_eq!(parse(&args(&["open", "web-1"])), Some(Command::Open("web-1".into())));
        assert_eq!(parse(&args(&["--detached", "anna@web:23"])), Some(Command::Ask(Request::Target { address: at("anna", "web", 23) })));
        assert_eq!(parse(&args(&["list", "--json"])), Some(Command::List { json: true }));
        for a in [vec!["open"], vec!["open", "--x"], vec!["open", "a", "b"], vec!["web"], vec!["-i", "k", "a@b"], vec!["a@b", "id"], vec!["-x@b"]] {
            assert_eq!(parse(&args(&a)), None, "{a:?}");
        }
    }

    #[test]
    fn cerca_per_nome() {
        let s = |id: &str, folder: &str, name: &str| Session { id: id.into(), folder: folder.into(), name: name.into(), ..Default::default() };
        let all = [s("1", "A", "web"), s("2", "B", "web"), s("3", "", "Db")];
        assert_eq!(find(&all, "web"), Err(2));
        assert_eq!(find(&all, "B/web"), Ok("2".into()));
        assert_eq!(find(&all, "db"), Ok("3".into()));
        assert_eq!(find(&all, "x"), Err(0));
    }

    #[test]
    fn elenco_senza_segreti() {
        let s = Session {
            name: "web".into(), host: "h".into(), port: 22, notes: "SEGRETO".into(), start_command: "SEGRETO".into(), key_path: "SEGRETO".into(),
            jump: "SEGRETO".into(), tunnels: vec![crate::tunnel::TunnelSpec { target_host: "SEGRETO".into(), ..Default::default() }],
            ..Default::default()
        };
        let text = list(&[s.clone()], true).unwrap();
        assert!(!text.contains("SEGRETO") && !list(&[s], false).unwrap().contains("SEGRETO"));
        let v: serde_json::Value = serde_json::from_str(&text).unwrap();
        // Sono le voci documentate nel README.
        let keys: Vec<_> = v[0].as_object().unwrap().keys().map(String::as_str).collect();
        let mut documented = vec!["id", "name", "folder", "protocol", "user", "host", "port", "env", "tags"];
        documented.sort();
        let mut keys = keys;
        keys.sort();
        assert_eq!(keys, documented);
        assert_eq!(v[0]["protocol"], "ssh");
    }

    #[test]
    fn file_desktop() {
        let d = desktop_entry("/opt/Shell $hen/100%/shellhen");
        assert!(d.contains("Exec=\"/opt/Shell \\\\$hen/100%%/shellhen\" --link %u\n"), "{d}");
        assert!(d.contains("MimeType=x-scheme-handler/ssh;x-scheme-handler/sftp;\n"));
    }
}
