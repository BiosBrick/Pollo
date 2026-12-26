// Finestre "Modifica connessione" e "Nuovo tunnel", con lo stile di "Nuovo".
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { address, emptySession, ENVS, isSsh, label, parsePlace, parseTarget, PLACES, protocol, usualPort, uid, type Protocol, type Proxy, type Session, type TunnelSpec } from "./api";
import { ago, allSessions, allTags, cleanFolder, copySsh, folders, parseTags, removeSessions, saveSession, tone, usage } from "./sessions";
import { parts, tidy, variables, type Recipe } from "./recipe-format";
import { envOf, findIdentity, folderEnv, folderIdentity, folderProxy, hopsOf, identityOf, jumpOf, userOf, catalog } from "./defaults";
import { openIdentities, wayOf } from "./identity";
import { COMMAND_HINT, proxyKinds, proxyName, proxyOf, tidyProxy } from "./proxy";
import { LAYOUTS } from "./rdp-keys";
import { allSchemes } from "./settings";
import { openSession } from "./terminal";
import { openGraphics } from "./graphics";
import { confirm, fail, h, icon, iconButton, type IconName } from "./ui";
import { BAUDS, field, portPicker, tester } from "./wizard";
import { managerPicker, savedNote } from "./secrets";
import { tr } from "./i18n";

let groups = 0;
/** Scelta tra poche voci con icona: pulsanti di opzione veri, usabili da tastiera. */
export function segs<T extends string>(name: string, list: [value: T, text: string, icon?: IconName][], value: T, cls = "") {
  const group = `segs-${++groups}`;
  const inputs = list.map(([v]) => h("input", { type: "radio", name: group, value: v, checked: v === value }));
  const el = h("div", { className: `segs ${cls}`, role: "radiogroup", "aria-label": name },
    ...list.map(([v, text, ic], i) => h("label", { "data-value": v }, inputs[i], h("span", {}, ic && icon(ic), text))));
  return {
    el,
    get value() { return inputs.find((i) => i.checked)!.value as T; },
    set value(v: T) { for (const i of inputs) i.checked = i.value === v; },
    /** Cambia il testo di una voce; senza testo la nasconde. */
    name(v: T, text: string | null) {
      const at = list.findIndex(([x]) => x === v);
      inputs[at].parentElement!.hidden = text === null;
      if (text !== null) inputs[at].nextElementSibling!.textContent = text;
    },
  };
}

/** Interruttore con spiegazione. */
export function toggle(text: string, hint: string, on: boolean) {
  const input = h("input", { type: "checkbox", className: "switch", role: "switch", checked: on });
  return { input, el: h("label", { className: "flip" }, h("span", {}, h("strong", {}, text), hint && h("small", {}, hint)), input) };
}

/** Etichette come gettoni: Invio o virgola aggiunge, Canc toglie l'ultima. */
function tagInput(start: string[], onChange: () => void) {
  let list = [...start];
  const input = h("input", { placeholder: tr("Scrivi e premi Invio"), "aria-label": tr("Etichette") });
  const box = h("div", { className: "tokens" });
  const more = h("div", { className: "chips" });
  const paint = () => {
    box.replaceChildren(...list.map((t) => h("span", { className: "token" }, t, iconButton("close", tr`Togli ${t}`, () => { list = list.filter((x) => x !== t); changed(); }))), input);
    more.replaceChildren(...allTags().filter((t) => !list.includes(t)).slice(0, 8).map((t) => h("button", { type: "button", className: "chip", onclick: () => { list.push(t); changed(); } }, `+ ${t}`)));
  };
  const changed = () => { paint(); onChange(); };
  const commit = () => {
    const found = parseTags(input.value);
    input.value = "";
    if (!found.length) return;
    list = [...new Set([...list, ...found])];
    changed();
    input.focus();
  };
  input.onkeydown = (e) => {
    if ((e.key === "Enter" && input.value.trim()) || e.key === ",") { e.preventDefault(); commit(); }
    else if (e.key === "Backspace" && !input.value && list.length) { list.pop(); changed(); input.focus(); }
  };
  paint();
  // Ciò che è scritto ma non ancora confermato vale lo stesso.
  return { el: h("div", {}, box, more), get value() { return [...new Set([...list, ...parseTags(input.value)])]; } };
}

interface Agent { id: string; name: string; keys: { name: string; kind: string; fingerprint: string }[] }

/** Chiave dell'agent, scelta tra quelle che ci sono adesso. Il valore è [agent, impronta]. */
export function agentPicker(agent: string, key: string, onChange: () => void) {
  const pick = h("select", { "aria-label": tr("Chiave dell'agent"), onchange: onChange });
  const note = h("small", { className: "kind-note" });
  const again = h("button", { type: "button", onclick: () => void find() }, tr("Cerca di nuovo"));
  const code = (a: string, k: string) => JSON.stringify([a, k]);
  let started = false;
  const fill = (found: Agent[]) => {
    const now = pick.value || code(agent, key);
    pick.replaceChildren(
      h("option", { value: code("", "") }, tr("Tutte le chiavi, una alla volta")),
      ...found.map((a) => h("optgroup", { label: a.name || tr("Agent del sistema") },
        a.id && h("option", { value: code(a.id, "") }, tr`Tutte quelle di ${a.name}`),
        ...a.keys.map((k) => h("option", { value: code(a.id, k.fingerprint) }, `${k.name || k.kind}, ${k.fingerprint}`)))));
    pick.value = now;
    // Resta la scelta fatta, anche se adesso il suo agent è chiuso.
    if (pick.selectedIndex < 0) {
      const [a, k] = JSON.parse(now) as [string, string];
      pick.append(h("option", { value: now }, tr`${k || a} (ora non si trova)`));
      pick.value = now;
    }
  };
  async function find() {
    started = true;
    again.disabled = true;
    note.textContent = tr("Cerco gli agent su questo computer…");
    const found = await invoke<Agent[]>("agents_list", { extra: agent }).catch(() => []);
    fill(found);
    again.disabled = false;
    note.textContent = found.some((a) => a.keys.length)
      ? tr("Con una chiave precisa il server riceve solo quella: utile se chiude dopo pochi tentativi.")
      : tr("Nessuna chiave trovata. Apri il gestore di password, sbloccalo e attiva il suo agent SSH.");
    onChange();
  }
  fill([]);
  return {
    el: h("div", { className: "field" }, h("span", {}, tr("Chiave dell'agent")), h("div", { className: "picker" }, pick, again), note),
    get value() { return JSON.parse(pick.value) as [agent: string, key: string]; },
    /** Solo quando serve: il gestore di password può chiedere di sbloccarlo. */
    need: () => { if (!started) void find(); },
  };
}

/** Percorso disegnato: da questo computer fino alla destinazione. */
function route(stops: [IconName, string][]) {
  return h("ol", { className: "route" }, ...stops.map(([i, t]) => h("li", {}, icon(i), h("span", {}, t))));
}

/** Mostra o nasconde un blocco; nascosto non conta per i controlli del modulo. */
export const show = (el: HTMLElement, on: boolean) => {
  el.hidden = !on;
  for (const i of el.querySelectorAll<HTMLInputElement>("input, select, textarea")) i.disabled = !on;
};

const glyph = (p: Protocol): IconName => (p === "vnc" || p === "rdp" ? "screen" : p === "serial" ? "cable" : p === "telnet" || p === "webdav" ? "globe" : p === "s3" ? "disks" : p === "ftp" ? "folder" : "term");

/** Restituisce la connessione com'è nel catalogo, anche se poi si rinuncia al resto. `connect`: salvata tutta, la apre. */
export function editSession(s: Session = emptySession(), ok = tr("Salva"), connect = false): Promise<Session | null> {
  // Una copia non è nel file: si cambia tutta da qui.
  if (!s.id) s = { ...s, linked: false, team: "" };
  return new Promise((resolve) => {
    let result: Session | null = null;
    const start = protocol(s);
    const quiet = (name: IconName, text: string, run: () => unknown, cls = "") =>
      h("button", { type: "button", className: `quiet ${cls}`, onclick: () => void (async () => run())().catch(fail) }, icon(name), text);

    // ---- connessione ----
    const kind = segs<Protocol>(tr("Tipo"), [["ssh", "SSH", "term"], ["ftp", "FTP", "folder"], ["webdav", "WebDAV", "globe"], ["s3", "S3", "disks"], ["vnc", "VNC", "screen"], ["rdp", "RDP", "screen"], ["telnet", "Telnet", "globe"], ["serial", tr("Cavo"), "cable"]], start, "kinds");
    const about = h("small", { className: "kind-note" });
    const host = h("input", { value: start === "serial" ? "" : s.host, required: true, placeholder: tr("server.esempio.it") });
    const port = h("input", { type: "number", min: "1", max: "65535", value: s.port !== usualPort(start, s.tls) || s.id ? String(s.port || "") : "" });
    const user = h("input", { value: s.user });
    const name = h("input", { value: s.name, placeholder: tr("Il mio sito") });
    const device = portPicker(start === "serial" ? s.host : "", () => paint());
    const baud = h("select", {}, ...[...new Set([...BAUDS, s.baud || 115200])].sort((a, b) => a - b).map((b) => h("option", { value: String(b) }, `${b} baud`)));
    baud.value = String(s.baud || 115200);

    const pickOne = (list: [string, string][], value: string) => {
      const e = h("select", {}, ...list.map(([v, t]) => h("option", { value: v }, t)));
      e.value = value;
      return e;
    };
    const bits = pickOne(["8", "7", "6", "5"].map((n) => [n, n]), String(s.dataBits || 8));
    const parity = pickOne([["", tr("Nessuna")], ["even", tr("Pari")], ["odd", tr("Dispari")]], s.parity);
    const stop = pickOne([["1", "1"], ["2", "2"]], String(s.stopBits || 1));
    const flow = pickOne([["", tr("Nessuno")], ["rtscts", "RTS/CTS"], ["xonxoff", "XON/XOFF"]], s.flow);
    const delay = pickOne([...new Set([0, 50, 100, 250, 500, 1000, s.pasteDelay])].sort((a, b) => a - b).map((n) => [String(n), n ? `${n} ms` : tr("Nessuna")]), String(s.pasteDelay));

    // ---- luoghi di soli file ----
    const safe = pickOne([["", tr("Sì, con TLS")], ["implicit", tr("Sì, con TLS dal primo istante")], ["none", tr("No, in chiaro")]], s.tls ?? "");
    const base = h("input", { value: s.base ?? "" });
    const region = h("input", { value: s.region ?? "", placeholder: tr("Automatica") });

    // ---- accesso ----
    const identity = h("select", { "aria-label": tr("Identità") });
    const identityNote = h("small", {});
    /** Chi la sceglie, o ha già un accesso suo, non prende quella della cartella. */
    let picked = !!(s.id || s.user || s.identity);
    /** L'ultima identità trovata nella cartella: spostandosi altrove resta quella. */
    let fromFolder = s.identity === "folder" ? folderIdentity(s.folder) : "";
    const identities = (value = identity.value) => {
      const here = findIdentity(folderIdentity(cleanFolder(folder.value)));
      if (here) fromFolder = here.id;
      if (!picked && !user.value) value = here ? "folder" : "";
      else if (value === "folder" && !here && fromFolder) value = picked ? fromFolder : "";
      const list: [string, string][] = [["", tr("Solo per questa connessione")], ...(here || value === "folder" ? [["folder", here ? tr`Come la cartella: ${here.name}` : tr("Come la cartella")] as [string, string]] : []),
        ...catalog.identities.map((i) => [i.id, i.name] as [string, string])];
      // Resta visibile: scegliere qualcos'altro tocca alla persona.
      if (!list.some(([v]) => v === value)) list.push([value, tr("Un'identità che non c'è più")]);
      const text = JSON.stringify(list);
      if (identity.dataset.list !== text) identity.replaceChildren(...list.map(([v, t]) => h("option", { value: v }, t)));
      identity.dataset.list = text;
      identity.value = value;
    };
    identity.onchange = () => { picked = true; paint(); };
    const manage = async () => {
      await openIdentities();
      // Se l'ha appena eliminata, il motore le ha lasciato utente e chiave.
      const now = allSessions().find((x) => x.id === s.id);
      if (now && !now.identity && identity.value && identity.value !== "folder" && !findIdentity(identity.value)) {
        [user.value, auth.value, keyPath.value, certificate.value] = [now.user, now.auth, now.keyPath, now.certificate];
        identities("");
      }
      paint();
    };
    const auth = segs<Session["auth"]>(tr("Accesso"), [["auto", tr("Automatico"), "star"], ["password", "Password", "keys"], ["key", tr("File di chiave"), "key"], ["agent", "Agent", "chip"]], s.auth);
    const authNote = h("small", { className: "kind-note" });
    const keyPath = h("input", { value: s.keyPath, required: true, placeholder: "~/.ssh/id_ed25519" });
    const browse = async () => {
      const p = await open({ title: tr("Chiave privata") });
      if (typeof p === "string") { keyPath.value = p; paint(); }
    };
    const certificate = h("input", { value: s.certificate, placeholder: tr("Facoltativo") });
    const agentKey = agentPicker(s.agent, s.agentKey, () => paint());
    const secret = h("input", { type: "password", placeholder: s.id ? tr("Lascia vuoto per non cambiarla") : tr("Facoltativa") });
    const manager = managerPicker(s.id, secret);
    const forget = toggle(tr("Dimentica quella salvata"), tr("Ti verrà chiesta alla prossima connessione"), false);

    // ---- catalogo ----
    const folder = h("input", { value: s.folder, placeholder: tr("Clienti/Acme") });
    const known = h("div", { className: "chips" }, ...folders().slice(0, 8).map((f) => h("button", { type: "button", className: "chip", onclick: () => { folder.value = f; paint(); } }, f)));
    const env = segs<Session["env"]>(tr("Ambiente"), [["", tr("Nessuno")], ["dev", ENVS.dev], ["test", ENVS.test], ["prod", ENVS.prod], ["none", tr("Nessuno")]], s.env, "envs");
    const tags = tagInput(s.tags, () => paint());
    const favorite = toggle(tr("Tra i preferiti"), tr("In cima alla schermata iniziale"), s.favorite);
    const notes = h("textarea", { rows: 3, value: s.notes, placeholder: tr("Referente, scadenze, istruzioni. Non scrivere qui le password.") });

    // ---- avanzate ----
    const openWith = segs<string>(tr("Quando la apri mostra"), [["terminal", tr("Terminale"), "term"], ["files", tr("File"), "folder"], ["server", tr("Cruscotto"), "pulse"]], s.openWith || "terminal");
    const command = h("input", { value: s.startCommand, placeholder: "cd /var/www" });
    const jumpDefault = h("option", { value: "" });
    const direct = h("option", { value: "none" }, tr("Connessione diretta"));
    const jump = h("select", {}, jumpDefault, direct,
      ...allSessions().filter((x) => isSsh(x) && x.id !== s.id).map((x) => h("option", { value: x.id }, label(x))));
    // Resta tra le scelte: altrimenti salvando la connessione diventerebbe diretta.
    if (s.jump && s.jump !== "none" && !allSessions().some((x) => x.id === s.jump)) jump.append(h("option", { value: s.jump }, tr("Un server che non c'è più")));
    jump.value = s.jump;
    const via = h("select", {}, ...proxyKinds(tr("Come la cartella")).map(([v, t]) => h("option", { value: v }, t)));
    via.value = s.proxy.kind;
    const viaHost = h("input", { value: s.proxy.host, required: true, placeholder: tr("proxy.esempio.it") });
    const viaPort = h("input", { type: "number", min: "1", max: "65535", required: true, value: String(s.proxy.port || "") });
    const viaUser = h("input", { value: s.proxy.user, placeholder: tr("Facoltativo") });
    const viaCommand = h("input", { value: s.proxy.command, required: true, spellcheck: false, placeholder: "cloudflared access ssh --hostname %h" });
    const old = toggle(tr("Compatibilità con i dispositivi vecchi"), tr("Per switch, NAS e server che non si possono aggiornare. Accende, solo per questa connessione, SHA-1, i cifrari CBC e 3DES e i gruppi Diffie-Hellman corti: chi controlla la rete potrebbe leggere o cambiare ciò che passa."), s.legacy);
    const log = segs<Session["log"]>(tr("Registro automatico"), [["", tr("Come la cartella")], ["on", tr("Sempre")], ["off", tr("Mai")]], s.log ?? "");
    const stay = toggle(tr("Tieni in esecuzione"), tr("Se cade la linea o chiudi Shellhen, i programmi continuano sul server e li ritrovi quando torni. Serve tmux sul server; la sua configurazione non viene toccata."), !!s.keep);
    const x11 = toggle(tr("Mostra qui le finestre grafiche (X11)"), tr("Attivalo solo per server fidati."), s.x11);
    const x11Try = h("button", { type: "button", className: "graphics-try", onclick: () => void openGraphics() }, tr("Prova le finestre grafiche…"));
    const agent = toggle(tr("Inoltra ssh-agent"), tr("Il server potrà usare le tue chiavi finché sei connesso."), s.agentForward);

    const history = segs<Session["history"]>(tr("Cronologia dei comandi"), [["", tr("Come le impostazioni")], ["on", tr("Sempre")], ["off", tr("Mai")]], s.history ?? "");
    const versions = toggle(tr("Conserva le versioni precedenti dei file"), tr("Quando cambi un file di questo server resta qui, cifrata, la versione di prima."), s.versions !== "off");

    // Un valore arrivato da un file importato resta tra le scelte.
    const keep = h("select", {}, h("option", { value: "0" }, tr("Ogni 10 secondi, consigliato")),
      ...[...new Set([5, 30, 60, 120, s.keepalive || 5])].filter((n) => n !== 10).sort((a, b) => a - b).map((n) => h("option", { value: String(n) }, tr`Ogni ${n} secondi`)));
    keep.value = String(s.keepalive === 10 ? 0 : s.keepalive || 0);

    const scheme = h("select", {}, h("option", { value: "" }, tr("Come nelle impostazioni")), h("option", { value: "auto" }, tr("Automatico")),
      ...allSchemes().map(([id, x, own]) => h("option", { value: id }, own ? x.name : tr(x.name))));
    scheme.value = s.scheme;
    // Lo schema può essere stato eliminato: vale quello generale.
    if (scheme.selectedIndex < 0) scheme.value = "";
    const termType = h("input", { value: s.termType, placeholder: "xterm-256color", pattern: "[A-Za-z0-9][A-Za-z0-9+._\\-]*" });
    termType.setAttribute("list", "term-types");
    const termTypes = h("datalist", { id: "term-types" }, ...["xterm-256color", "xterm", "screen-256color", "tmux-256color", "linux", "vt220", "vt100", "ansi"].map((value) => h("option", { value })));
    const envVars = h("textarea", { rows: 3, value: s.envVars.join("\n"), placeholder: tr("LANG=it_IT.UTF-8\nLC_TIME=C") });
    const viewer = segs<Session["viewer"]>(tr("Dove si apre"), [["", tr("In una scheda"), "screen"], ["system", tr("Programma del sistema"), "gear"]], s.viewer ?? "");
    const keyboard = pickOne([["", tr("Quella di questo computer, consigliata")], ...LAYOUTS.map(([id, text]) => [id, text] as [string, string]), ...(s.keyboard && !LAYOUTS.some(([id]) => id === s.keyboard) ? [[s.keyboard, s.keyboard] as [string, string]] : [])], s.keyboard ?? "");
    const share = toggle(tr("Condividi gli appunti"), tr("Ciò che copi qui si legge anche sul server, e viceversa, finché il programma resta aperto."), !!s.shareClipboard);
    const varLines = () => envVars.value.split("\n").map((l) => l.trim()).filter(Boolean);

    const tlsOf = (): Session["tls"] => (!PLACES.includes(kind.value) || (safe.value === "implicit" && kind.value !== "ftp") ? "" : safe.value as Session["tls"]);
    const make = (): Session => {
      const type = kind.value;
      const serial = type === "serial";
      return {
        ...s,
        protocol: type, baud: +baud.value, dataBits: +bits.value, parity: parity.value as Session["parity"], stopBits: +stop.value,
        flow: flow.value as Session["flow"], pasteDelay: +delay.value, x11: x11.input.checked, agentForward: agent.input.checked, keepalive: +keep.value,
        host: serial ? device.value : host.value.trim(), port: serial ? 0 : port.value ? +port.value : usualPort(type, tlsOf()),
        tls: tlsOf(), base: PLACES.includes(type) ? base.value.trim() : "", region: type === "s3" ? region.value.trim() : "",
        user: ["ssh", "rdp", "vnc", ...PLACES].includes(type) ? user.value.trim() : "", name: name.value.trim(), folder: cleanFolder(folder.value),
        env: env.value, tags: tags.value, favorite: favorite.input.checked, notes: notes.value.trim(),
        startCommand: command.value.trim(), openWith: openWith.value as Session["openWith"], log: log.value, history: history.value,
        identity: type === "ssh" ? identity.value : "",
        auth: auth.value, keyPath: keyPath.value.trim(), certificate: certificate.value.trim(), jump: serial ? "" : jump.value,
        ...(auth.value === "agent" ? { agent: agentKey.value[0], agentKey: agentKey.value[1] } : {}),
        proxy: tidyProxy({ kind: via.value as Proxy["kind"], host: viaHost.value, port: +viaPort.value, user: viaUser.value, command: viaCommand.value }),
        legacy: type === "ssh" && old.input.checked,
        scheme: scheme.value, termType: termType.value.trim(), envVars: varLines(), versions: versions.input.checked ? "" : "off", keep: stay.input.checked,
        viewer: viewer.value, keyboard: keyboard.value, shareClipboard: share.input.checked,
      };
    };

    // ---- scheda a lato ----
    const badge = h("span", { className: "badge" });
    const shown = h("strong", { className: "name" });
    const where = h("small", { className: "name" });
    const pills = h("div", { className: "meta" });
    const path = h("div", {});
    const live = tester(make);
    const u = usage[s.id];
    const copy = quiet("copy", tr("Copia comando ssh"), () => copySsh(make()));
    const aside = h("aside", {},
      h("div", { className: "ticket" }, badge, h("div", {}, shown, where)), pills, live.el, path,
      u && h("p", {}, u.count === 1 ? tr`Aperta una volta, ${ago(u.last)}` : tr`Aperta ${u.count} volte, l'ultima ${ago(u.last)}`),
      copy);

    const fHost = field(tr("Indirizzo"), host);
    const fPort = field(tr("Porta"), port);
    const fUser = field(tr("Nome utente"), user);
    const safeNote = h("small", { role: "status" });
    const fSafe = h("label", { className: "field" }, h("span", {}, tr("Connessione protetta")), safe, safeNote);
    const baseNote = h("small", {});
    const baseName = h("span", {});
    const fBase = h("label", { className: "field" }, baseName, base, baseNote);
    const fRegion = field(tr("Regione"), region, tr("Di solito si trova da sola. Scrivila se il servizio te ne ha data una."));
    const fDevice = field(tr("Porta seriale"), device.el, tr("Se ne vedi più di una, scollega e ricollega il cavo: scelgo quella giusta."));
    const fBaud = field(tr("Velocità"), baud, tr("Se vedi caratteri strani, prova un'altra velocità."));
    const fIdentity = h("div", { className: "field" }, h("span", {}, tr("Identità")), h("div", { className: "picker" }, identity, h("button", { type: "button", onclick: () => void manage().catch(fail) }, tr("Gestisci…"))), identityNote);
    const fAuth = h("div", { className: "field" }, h("span", {}, tr("Come entri")), auth.el, authNote);
    const fKey = h("div", { className: "field" }, h("span", {}, tr("Chiave privata")), h("div", { className: "picker" }, keyPath, h("button", { type: "button", onclick: () => void browse().catch(fail) }, tr("Sfoglia…"))));
    const fCert = field(tr("Certificato"), certificate, tr("Serve solo se ti hanno dato un file che finisce in -cert.pub. Accanto alla chiave si trova da solo."));
    const fSecret = field(tr("Password o passphrase"), secret, savedNote());
    const noAccess = h("p", { className: "empty" }, tr("Per questo tipo di connessione non serve altro: se occorre una password ti verrà chiesta."));
    const fOpen = h("div", { className: "field" }, h("span", {}, tr("Quando la apri mostra")), openWith.el);
    const fCommand = field(tr("Comando iniziale"), command, tr("Scritto da solo nel terminale appena si apre"));
    const fJump = field(tr("Passa da (jump host)"), jump, tr("Per i server raggiungibili solo attraverso un altro"));
    const viaNote = h("small", {});
    const fVia = h("label", { className: "field" }, h("span", {}, "Proxy"), via, viaNote);
    const fViaNet = h("div", {}, h("div", { className: "pair" }, field(tr("Indirizzo del proxy"), viaHost), field(tr("Porta"), viaPort)),
      field(tr("Nome utente"), viaUser, tr("Solo se il proxy lo chiede. La password la scrivi alla prima connessione.")));
    const fViaCommand = field(tr("Comando"), viaCommand, COMMAND_HINT);
    const fKeep = field(tr("Controlla la linea"), keep, tr("Più è breve, prima ti accorgi che è caduta. Allungalo sulle linee a consumo."));
    const fScheme = field(tr("Colori del terminale"), scheme);
    const fTerm = field(tr("Tipo di terminale"), termType, tr("Cambialo solo se il server non riconosce quello predefinito"));
    fTerm.append(termTypes);
    const fVars = field(tr("Variabili d'ambiente"), envVars, tr("Una per riga, NOME=valore. Il server accetta solo quelle permesse da AcceptEnv. Non scrivere qui le password."));
    const fHistory = h("div", { className: "field" }, h("span", {}, tr("Cronologia dei comandi")), history.el, h("small", {}, tr("I comandi che dai qui, da ritrovare anche dopo mesi. Si conserva solo se la accendi nelle Impostazioni.")));
    const fLog = h("div", { className: "field" }, h("span", {}, tr("Registro automatico")), log.el, h("small", {}, tr("Scrive in un file di testo ciò che appare nel terminale, dalla prossima apertura. Cartelle e durata si scelgono nelle Impostazioni.")));
    const fLine = h("div", {}, h("div", { className: "pair even" }, field(tr("Bit di dati"), bits), field(tr("Parità"), parity), field(tr("Bit di stop"), stop)),
      field(tr("Controllo di flusso"), flow, tr("Quasi tutti i dispositivi usano 8 bit, nessuna parità, 1 stop e nessun controllo: cambiali solo se lo dice il manuale.")),
      field(tr("Pausa tra le righe incollate"), delay, tr("Per i dispositivi lenti che perdono pezzi quando incolli una configurazione.")));

    const fViewer = h("div", { className: "field" }, h("span", {}, tr("Dove si apre")), viewer.el, h("small", {}, tr("Il programma del sistema serve se la scheda non basta, per esempio per l'audio o per accessi particolari.")));
    const fKeyboard = field(tr("Tastiera"), keyboard, tr("Scegline una solo se sul server qualche tasto non scrive ciò che ti aspetti: dev'essere la stessa impostata lì."));

    const pages: [IconName, string, HTMLElement][] = [
      ["cable", tr("Connessione"), h("section", {}, h("div", { className: "field" }, h("span", {}, tr("Tipo")), kind.el, about), h("div", { className: "pair" }, fHost, fPort), fDevice, fBaud, fUser, fBase, fRegion, fSafe, field(tr("Nome"), name))],
      ["key", tr("Accesso"), h("section", {}, fIdentity, fAuth, fKey, fCert, agentKey.el, fSecret, manager.el, forget.el, noAccess)],
      ["star", tr("Catalogo"), h("section", {}, field(tr("Cartella"), folder, tr("Usa / per creare sottocartelle")), known,
        h("div", { className: "field" }, h("span", {}, tr("Ambiente")), env.el, h("small", {}, tr("In Produzione l'app chiede conferma prima delle operazioni rischiose."))),
        h("div", { className: "field" }, h("span", {}, tr("Etichette")), tags.el), favorite.el, field(tr("Note"), notes))],
      ["gear", tr("Avanzate"), h("section", {}, fViewer, fKeyboard, share.el, stay.el, fOpen, fCommand, fJump, fVia, fViaNet, fViaCommand, fKeep, fScheme, fTerm, fVars, fLog, fHistory, versions.el, x11.el, x11Try, agent.el, old.el, fLine)],
    ];
    const tabs = pages.map(([i, text], n) => h("button", { type: "button", role: "tab", onclick: () => go(n) }, icon(i), text));
    const go = (n: number) => {
      pages.forEach(([, , el], i) => { el.hidden = i !== n; });
      tabs.forEach((t, i) => t.setAttribute("aria-selected", String(i === n)));
    };

    const NOTES: Record<Protocol, string> = {
      ssh: tr("Terminale, file e cruscotto di un server."), vnc: tr("Il desktop di un Mac o di un PC Linux."), rdp: tr("Il desktop di un PC Windows."),
      telnet: tr("Per apparati vecchi: il traffico non è cifrato."), serial: tr("Router, schede elettroniche e apparati seriali."),
      ftp: tr("I file di un hosting che non offre SSH."), webdav: tr("I file di un cloud come Nextcloud, o di un NAS."), s3: tr("I file di un archivio S3, di Amazon o compatibile."),
    };
    const HOSTS: Partial<Record<Protocol, string>> = { ftp: tr("ftp.esempio.it"), webdav: tr("cloud.esempio.it"), s3: tr("s3.esempio.it") };
    const AUTH: Record<Session["auth"], string> = {
      auto: tr("Prova le chiavi del computer e poi la password."), password: tr("Usa solo la password."), key: tr("Usa una chiave precisa. Sotto puoi scrivere la sua passphrase."), agent: tr("Usa le chiavi conservate da un altro programma, come 1Password, Bitwarden o ssh-agent."),
    };

    /** Ciò che decide ~/.ssh/config: qui si vede e basta. */
    const fromFile = s.linked ? [kind.el, fHost, fPort, fUser, name, fIdentity, fAuth, fKey, fCert, agentKey.el, folder, known, fJump, fVia, fViaNet, fViaCommand, fKeep, fTerm, fVars, x11.el, agent.el] : s.team ? [kind.el, fHost, fPort, fBase, fRegion, name, folder, known, fJump, fVia, fViaNet, fViaCommand] : [];
    const linkedNote = s.linked && h("p", { className: "linked" }, icon("file"), tr("Segue ~/.ssh/config: ciò che è spento si cambia in quel file.")) || s.team && h("p", { className: "linked" }, icon("file"), tr("Arriva dal catalogo della squadra: ciò che è spento si cambia lì. Accesso, note, preferiti e tunnel sono tuoi."));

    function paint() {
      const type = kind.value;
      const ssh = type === "ssh";
      const serial = type === "serial";
      show(fHost, !serial);
      show(fPort, !serial);
      show(fDevice, serial);
      show(fBaud, serial);
      identities();
      const shared = identityOf(make());
      const alone = ssh && !identity.value;
      const store = PLACES.includes(type);
      show(fUser, alone || store || type === "rdp" || type === "vnc");
      fUser.firstElementChild!.textContent = type === "s3" ? tr("Chiave di accesso") : tr("Nome utente");
      user.required = alone || type === "s3";
      host.placeholder = HOSTS[type] ?? tr("server.esempio.it");
      show(fBase, store);
      show(fRegion, type === "s3");
      show(fSafe, store);
      safe.options[1].hidden = type !== "ftp";
      safe.value = store ? tlsOf() : safe.value;
      safeNote.textContent = safe.value !== "none" ? "" : type === "s3" ? tr("Attenzione: chi è sulla stessa rete può leggere e cambiare i file.") : tr("Attenzione: chi è sulla stessa rete può leggere la password e i file.");
      safeNote.className = safeNote.textContent ? "bad" : "";
      baseName.textContent = type === "s3" ? tr("Contenitore (bucket)") : tr("Cartella di partenza");
      base.placeholder = type === "s3" ? tr("foto/2027") : type === "webdav" ? "/remote.php/dav/files/mario" : tr("Facoltativa");
      baseNote.textContent = type === "s3" ? tr("Anche con una cartella. Vuoto li mostra tutti, se la chiave lo permette.") : type === "webdav" ? tr("La parte dell'indirizzo dopo il nome del server. Puoi incollare l'indirizzo intero qui sopra.") : tr("Vuota apre quella che decide il server.");
      user.placeholder = ssh ? "root" : type === "s3" ? "" : tr("Facoltativo");
      port.placeholder = String(usualPort(type, tlsOf()));
      about.textContent = NOTES[type];
      show(fIdentity, ssh);
      identityNote.textContent = shared ? tr`Entra come ${shared.user}. ${wayOf(shared)}.` : tr("Per usare lo stesso accesso con più connessioni e cambiarlo in un posto solo.");
      show(fAuth, alone);
      show(fKey, alone && auth.value === "key");
      show(fCert, alone && auth.value === "key");
      show(agentKey.el, alone && auth.value === "agent");
      if (alone && auth.value === "agent") agentKey.need();
      const desktop = type === "vnc" || type === "rdp";
      show(fSecret, (alone && auth.value !== "agent") || store || desktop);
      secret.disabled ||= manager.given();
      fSecret.firstElementChild!.textContent = type === "s3" ? tr("Chiave segreta") : store || type === "rdp" ? "Password" : tr("Password o passphrase");
      show(manager.el, alone || store || desktop);
      show(forget.el, !!s.id && (alone || store || desktop));
      noAccess.hidden = ssh || store || desktop;
      show(fViewer, type === "rdp");
      show(fKeyboard, type === "rdp" && !viewer.value);
      show(share.el, type === "rdp" && viewer.value === "system");
      authNote.textContent = AUTH[auth.value];
      show(fOpen, ssh);
      show(stay.el, ssh);
      show(fCommand, ssh);
      show(fJump, !serial);
      const from = folderEnv(cleanFolder(folder.value));
      env.name("", from ? tr`Cartella: ${ENVS[from]}` : tr("Nessuno"));
      env.name("none", from || env.value === "none" ? tr("Nessuno") : null);
      // Il valore della cartella si vede anche quando qui se ne sceglie un altro.
      const above = allSessions().find((x) => x.id === jumpOf({ ...make(), jump: "", proxy: { ...s.proxy, kind: "" } }));
      jumpDefault.textContent = above ? tr`Come la cartella: ${label(above)}` : tr("Connessione diretta");
      if (above || jump.value === "none") jumpDefault.after(direct);
      else direct.remove();
      const around = (ssh || store) && !jumpOf(make());
      // Un programma sa portare solo SSH: a FTP servono più collegamenti.
      for (const o of via.options) if (o.value === "command") o.hidden = store;
      show(fVia, around);
      show(fViaNet, around && (via.value === "socks5" || via.value === "http"));
      show(fViaCommand, around && via.value === "command");
      const near = folderProxy(cleanFolder(folder.value));
      const inherited = near?.kind === "none" ? null : near;
      viaNote.textContent = via.value ? tr("Per una cartella intera: clic destro sul suo nome nell'elenco delle sessioni.")
        : inherited ? tr`Dalla cartella: ${proxyName(inherited)}` : tr("La cartella non ne ha uno: connessione diretta. Si sceglie con un clic destro sul suo nome nell'elenco.");
      show(old.el, ssh);
      show(fKeep, ssh);
      show(versions.el, ssh || store);
      show(x11.el, ssh);
      show(x11Try, ssh);
      show(agent.el, ssh);
      show(fScheme, ssh || serial || type === "telnet");
      show(fTerm, ssh || type === "telnet");
      show(fVars, ssh);
      envVars.setCustomValidity(varLines().every((l) => /^[A-Za-z_]\w*=/.test(l)) ? "" : tr("Scrivi una variabile per riga, per esempio LANG=it_IT.UTF-8"));
      show(fLog, ssh || serial || type === "telnet");
      show(fLine, serial);
      for (const el of fromFile) for (const i of el.matches("input") ? [el as HTMLInputElement] : el.querySelectorAll<HTMLInputElement>("input, select, textarea, button")) i.disabled = true;

      const now = make();
      aside.dataset.tone = tone(now);
      badge.replaceChildren(icon(ssh && now.openWith === "files" ? "folder" : glyph(type)));
      shown.textContent = now.name || now.host || tr("La tua connessione");
      where.textContent = now.host ? address(now) : tr("server.esempio.it");
      pills.replaceChildren(...(envOf(now) ? [h("span", { className: `env ${envOf(now)}` }, ENVS[envOf(now)])] : []), ...now.tags.map((t) => h("span", { className: "tag" }, t)));
      copy.hidden = !ssh || !now.host || !userOf(now);

      // Il percorso segue tutti i passaggi, anche quelli del jump host.
      const servers = hopsOf(now).reverse();
      const hops: [IconName, string][] = servers.map((j) => ["fleet", label(j)]);
      const proxy = proxyOf(servers[0] ?? now);
      if (proxy) hops.unshift([proxy.kind === "command" ? "term" : "globe", proxyName(proxy)]);
      path.replaceChildren(...(hops.length ? [route([["screen", tr("Questo computer")], ...hops, [glyph(type), now.name || now.host || "…"]])] : []));
      if (serial) device.plugged ? live.say("good", tr("Dispositivo collegato")) : live.say("wait", tr("Collega il cavo: compare qui da solo"));
      else if (hops.length) live.say("", jumpOf(now) ? tr("Passa da un altro server: la prova si fa al momento di connettersi") : tr("Passa da un proxy: la prova si fa al momento di connettersi"));
      else live.paint();
    }

    const spread = () => {
      const p = parsePlace(host.value, kind.value);
      if (p) {
        kind.value = p.protocol as Protocol;
        host.value = p.host!;
        safe.value = p.tls!;
        port.value = p.port === usualPort(kind.value, p.tls) ? "" : String(p.port);
        if (p.base) base.value = p.base;
        if (p.user) user.value = p.user;
        return paint();
      }
      const t = parseTarget(host.value);
      if (!t) return;
      kind.value = protocol(t);
      host.value = t.host;
      if (t.user) user.value = t.user;
      port.value = t.port === usualPort(protocol(t)) ? "" : String(t.port);
      paint();
    };
    host.onchange = spread;
    host.onpaste = () => setTimeout(spread);

    // ---- finestra ----
    const save = h("button", { type: "submit", className: "primary" }, ok);
    const both = h("button", { type: "submit" }, tr("Salva e connetti"));
    const form = h("form", { className: "details", noValidate: true },
      h("div", { className: "pages-body" }, linkedNote, ...pages.map(([, , el]) => el)), aside,
      h("footer", {},
        s.id && quiet("copy", tr("Duplica"), async () => { if (await leave()) void editSession({ ...structuredClone(s), id: "", name: tr`${label(s)} (copia)` }).catch(fail); }),
        s.id && quiet("trash", tr("Elimina"), async () => { await removeSessions([s]); if (!allSessions().some((x) => x.id === s.id)) d.close(); }, "bad"),
        h("span", { className: "grow" }), s.id && both, save));
    const d = h("dialog", { className: "wizard edit" },
      h("header", {}, h("h2", {}, s.id ? tr("Modifica connessione") : tr("Nuova connessione")), iconButton("close", tr("Chiudi"), () => void leave())),
      h("nav", { role: "tablist" }, ...tabs), h("div", { className: "stage" }, form));

    identities(s.identity);
    let first = JSON.stringify(make());
    /** Com'è nel catalogo: riprovando si cambia quella, non se ne crea un'altra uguale. */
    let saved = s.id ? s : null;
    /** Della connessione è già tutto salvato, tranne la voce del gestore. */
    let half = false;
    const leave = async () => {
      const same = JSON.stringify(make()) === first;
      const dirty = !same || secret.value || forget.input.checked || manager.dirty();
      if (dirty && !(await confirm(tr("Scartare le modifiche?"), half && same ? tr("La connessione è già nel catalogo: manca solo la scelta del gestore di password.") : tr("Quello che hai cambiato non è stato salvato."), tr("Scarta")))) return false;
      d.close();
      return true;
    };
    d.oncancel = (e) => { if (e.target === d) { e.preventDefault(); void leave(); } };
    d.onclose = (e) => {
      if (e.target !== d) return;
      d.remove();
      // Senza la voce del gestore è comunque salvata, se intanto non è stata eliminata.
      resolve(result ?? (half ? allSessions().find((x) => x.id === saved!.id) ?? null : null));
    };
    form.oninput = paint;
    form.onsubmit = async (e) => {
      e.preventDefault();
      spread();
      // Il campo da correggere può stare in un'altra sezione.
      const wrong = [...form.querySelectorAll<HTMLInputElement>("input, select, textarea")].find((i) => !i.checkValidity());
      if (wrong) {
        go(pages.findIndex(([, , el]) => el.contains(wrong)));
        wrong.reportValidity();
        return;
      }
      if (kind.value === "serial" && !device.value) return fail(tr("Collega un dispositivo seriale e riprova"));
      const button = e.submitter === both ? both : save;
      save.disabled = both.disabled = true;
      const now = await saveSession({ ...make(), id: saved?.id ?? "" }, identity.value && kind.value === "ssh" ? null : secret.value ? secret.value : forget.input.checked ? "" : null, saved);
      if (now) [saved, first, half] = [now, JSON.stringify(make()), true];
      // Con un'identità vale il gestore di quella.
      const done = now && (manager.el.hidden || (await manager.save(now.id).then(() => true, (e) => void fail(e))));
      save.disabled = both.disabled = false;
      if (!done) {
        // Un pulsante spento perde il fuoco.
        if (!d.contains(document.activeElement)) button.focus();
        return;
      }
      result = now;
      d.close();
      if (connect || button === both) openSession(now);
    };
    go(0);
    paint();
    document.body.append(d);
    d.showModal();
    (s.id ? name : host).focus();
  });
}

/** Chiede i dati di un tunnel, mostrando la strada che faranno. */
export function newTunnel(server: string): Promise<TunnelSpec | null> {
  return new Promise((resolve) => {
    let result: TunnelSpec | null = null;
    const kind = segs<TunnelSpec["kind"]>(tr("Tipo"), [["local", tr("Verso il server")], ["remote", tr("Verso di me")], ["dynamic", tr("Tutto il traffico")]], "local");
    const note = h("small", { className: "kind-note" });
    const listen = h("input", { type: "number", min: "0", max: "65535", placeholder: tr("Automatica") });
    const host = h("input", { value: "localhost", required: true });
    const port = h("input", { type: "number", min: "1", max: "65535", required: true, placeholder: "80" });
    const ready = h("div", { className: "chips" }, ...([["Web", 80], ["PostgreSQL", 5432], ["MySQL", 3306], ["Redis", 6379], ["Grafana", 3000]] as const).map(([t, n]) =>
      h("button", { type: "button", className: "chip", onclick: () => { port.value = String(n); if (host.value.startsWith("/")) host.value = "localhost"; paint(); } }, `${t} ${n}`)));
    // Servizi raggiungibili solo da un socket Unix, cioè da un percorso del server.
    const sockets = [["Docker", "/var/run/docker.sock"], ["PostgreSQL", "/var/run/postgresql/.s.PGSQL.5432"]].map(([t, p]) =>
      h("button", { type: "button", className: "chip", title: p, onclick: () => { host.value = p; paint(); } }, `${t}, socket`));
    ready.append(...sockets);
    const portField = field(tr("Porta"), port);
    const target = h("div", {}, h("div", { className: "pair" }, field(tr("Host di destinazione"), host, tr("Anche il percorso di un socket Unix, es. /var/run/docker.sock")), portField), ready);
    const way = h("div", {});
    const sum = h("p", {});
    const NOTES = {
      local: tr("Apri sul tuo computer un servizio che gira sul server, per esempio un database."),
      remote: tr("Fai raggiungere al server un servizio che gira sul tuo computer."),
      dynamic: tr("Naviga attraverso il server con un proxy SOCKS5."),
    };
    function paint() {
      const k = kind.value;
      const at = listen.value && listen.value !== "0" ? listen.value : tr("porta automatica");
      const socket = k === "local" && host.value.trim().startsWith("/");
      const to = socket ? host.value.trim() : `${host.value || "…"}:${port.value || "…"}`;
      sockets.forEach((b) => { b.hidden = k !== "local"; });
      host.setCustomValidity(k === "remote" && host.value.trim().startsWith("/") ? tr("I socket Unix funzionano solo nei tunnel verso il server") : "");
      show(target, k !== "dynamic");
      // Dopo la riga sopra, che riattiva tutti i campi.
      show(portField, k !== "dynamic" && !socket);
      note.textContent = NOTES[k];
      const me: [IconName, string] = ["screen", k === "remote" ? to : `localhost, ${at}`];
      const srv: [IconName, string] = ["fleet", k === "remote" ? `${server}, ${at}` : server];
      way.replaceChildren(route(k === "remote" ? [srv, me] : k === "local" ? [me, srv, ["cable", to]] : [me, srv, ["globe", tr("Internet, visto dal server")]]));
      sum.textContent = k === "remote" ? tr("Chi si collega a quella porta del server arriva al tuo computer.") : socket ? tr("Attenzione: sul server lo usa solo chi ha il permesso, qui potrà usarlo ogni programma di questo computer.") : k === "local" ? tr("Il traffico viaggia cifrato dentro la connessione SSH.") : tr("Imposta il proxy nel browser con l'indirizzo che vedrai nell'elenco.");
    }
    const form = h("form", { className: "details" },
      h("div", {}, h("div", { className: "field" }, h("span", {}, tr("Direzione")), kind.el, note), target,
        field(tr("Porta in ascolto"), listen, tr("Vuota = scelta automaticamente"))),
      h("aside", { "data-tone": "green" }, h("div", { className: "ticket" }, h("span", { className: "badge" }, icon("cable")), h("div", {}, h("strong", { className: "name" }, tr("La strada dei dati")), h("small", { className: "name" }, server))), way, sum),
      h("footer", {}, h("button", { type: "submit", className: "primary" }, tr("Avvia"))));
    const d = h("dialog", { className: "wizard" },
      h("header", {}, h("h2", {}, tr("Nuovo tunnel")), iconButton("close", tr("Chiudi"), () => d.close())), h("div", { className: "stage" }, form));
    form.oninput = paint;
    form.onsubmit = (e) => {
      e.preventDefault();
      result = { id: uid(), kind: kind.value, listenPort: +listen.value || 0, targetHost: host.value.trim(), targetPort: host.value.trim().startsWith("/") ? 0 : +port.value || 0 };
      d.close();
    };
    d.onclose = () => { d.remove(); resolve(result); };
    paint();
    document.body.append(d);
    d.showModal();
    port.focus();
  });
}

/** Crea o modifica una ricetta, mostrando subito che cosa verrà chiesto. */
export function editRecipe(r?: Recipe, groups: string[] = []): Promise<Recipe | null> {
  return new Promise((resolve) => {
    let result: Recipe | null = null;
    const name = h("input", { value: r?.name ?? "", required: true, placeholder: tr("Log del servizio") });
    const command = h("textarea", { rows: 5, spellcheck: false, className: "code", value: r?.command ?? "", required: true, placeholder: tr("journalctl -u {{servizio}} -n 100") });
    const group = h("input", { value: r?.group ?? "", placeholder: tr("Facoltativo") });
    group.setAttribute("list", "recipe-groups");
    const note = h("input", { value: r?.note ?? "", placeholder: tr("A che cosa serve") });
    const run = toggle(tr("Esegui subito, senza aspettare Invio"), tr("Altrimenti il comando viene solo scritto nel terminale"), !!r?.run);
    const shown = h("strong", { className: "name" });
    const mode = h("small", { className: "name" });
    const preview = h("pre", { className: "recipe" });
    const asks = h("p", {});
    const paint = () => {
      shown.textContent = name.value.trim() || tr("La tua ricetta");
      mode.textContent = run.input.checked ? tr("Parte subito") : tr("Aspetta il tuo Invio");
      const text = command.value || command.placeholder;
      preview.replaceChildren(...parts(text).map((p) => (typeof p === "string" ? p : h("mark", {}, p.name))));
      const names = variables(text).map((v) => (v.secret ? tr`${v.name} (nascosta)` : v.options.length ? tr`${v.name} (${v.options.length} scelte)` : v.value ? `${v.name} (${v.value})` : v.name));
      asks.textContent = names.length ? tr`Ti chiederò: ${names.join(", ")}` : tr("Non chiede nulla: il comando è sempre lo stesso.");
    };
    /** Inserisce una variabile al posto del testo selezionato e ne seleziona il nome. */
    const variable = (text: string, name: string, before = "", after = "") => h("button", { type: "button", className: "chip", onclick: () => {
      const word = command.value.slice(command.selectionStart, command.selectionEnd) || name;
      const at = command.selectionStart + 2 + before.length;
      command.setRangeText(`{{${before}${word}${after}}}`);
      command.focus();
      command.setSelectionRange(at, at + word.length);
      paint();
    } }, text);
    const form = h("form", { className: "details" },
      h("div", {}, field(tr("Nome"), name), field(tr("Comando"), command, tr("{{nome}} diventa una domanda al momento dell'uso.")),
        h("div", { className: "chips" }, variable(tr("+ Parte che cambia"), tr("nome")), variable(tr("+ Con valore iniziale"), tr("ambiente"), "", "=staging"),
          variable(tr("+ Scelta"), tr("ambiente"), "", "=staging|test"), variable("+ Password", "password", "!")),
        h("div", { className: "pair even" }, field(tr("Gruppo"), group), field(tr("Descrizione"), note)), h("datalist", { id: "recipe-groups" }, ...groups.map((g) => h("option", { value: g }))), run.el),
      h("aside", { "data-tone": "violet" }, h("div", { className: "ticket" }, h("span", { className: "badge" }, icon("play")), h("div", {}, shown, mode)), preview, asks),
      h("footer", {}, h("button", { type: "submit", className: "primary" }, tr("Salva"))));
    const d = h("dialog", { className: "wizard" },
      h("header", {}, h("h2", {}, r ? tr("Modifica ricetta") : tr("Nuova ricetta")), iconButton("close", tr("Chiudi"), () => d.close())), h("div", { className: "stage" }, form));
    form.oninput = paint;
    form.onsubmit = (e) => {
      e.preventDefault();
      const extra = { group: group.value.trim() || undefined, note: note.value.trim() || undefined };
      result = { ...r, id: r?.id ?? uid(), name: name.value.trim(), command: tidy(command.value.trimEnd()), run: run.input.checked, ...extra };
      d.close();
    };
    d.onclose = () => { d.remove(); resolve(result); };
    paint();
    document.body.append(d);
    d.showModal();
    name.focus();
  });
}
