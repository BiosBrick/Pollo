// "Nuovo": crea una connessione in pochi passi, senza conoscere i termini tecnici.
import { invoke } from "@tauri-apps/api/core";
import { address, emptySession, explain, isPlace, label, parseTarget, PORTS, type Port, type Protocol, type Session } from "./api";
import { importConfig, importFiles } from "./import";
import { editSession, saveSession } from "./sessions";
import { jumpOf } from "./defaults";
import { proxyOf } from "./proxy";
import { openSession, openTab } from "./terminal";
import { fail, h, icon, iconButton, toast, type IconName } from "./ui";
import { staysNote } from "./secrets";
import { tr } from "./i18n";

export type Goal = "files" | "terminal" | "desktop" | "cable";
type Base = Partial<Session> & { example: string };
interface Tile<T> { icon: IconName; tone: string; title: string; text: string; value: T }

export const GOALS: Tile<Goal>[] = [
  { icon: "term", tone: "blue", title: tr("Comandare un server"), text: tr("Scrivere comandi in un terminale."), value: "terminal" },
  { icon: "folder", tone: "yellow", title: tr("Gestire file"), text: tr("Copiare documenti da e verso un sito, un server o un NAS."), value: "files" },
  { icon: "screen", tone: "violet", title: tr("Vedere un altro schermo"), text: tr("Usare a distanza il desktop di un computer."), value: "desktop" },
  { icon: "cable", tone: "green", title: tr("Collegare un dispositivo con un cavo"), text: tr("Router, schede elettroniche e apparati seriali."), value: "cable" },
];

const MACHINES: Tile<Base>[] = [
  { icon: "fleet", tone: "blue", title: tr("Server o VPS a noleggio"), text: tr("Indirizzo e utente sono nell'email del fornitore."), value: { user: "root", example: "203.0.113.10" } },
  { icon: "globe", tone: "yellow", title: tr("Spazio web o hosting"), text: tr("Cerca \"accesso SSH\" o \"SFTP\" nel pannello del fornitore."), value: { example: tr("miosito.it") } },
  { icon: "chip", tone: "pink", title: "Raspberry Pi", text: tr("Deve essere acceso, nella tua stessa rete e con SSH attivo."), value: { host: "raspberrypi.local", user: "pi", example: "raspberrypi.local" } },
  { icon: "disks", tone: "green", title: tr("NAS di casa o ufficio"), text: tr("Attiva SSH nelle impostazioni del NAS."), value: { user: "admin", example: "192.168.1.20" } },
  { icon: "screen", tone: "violet", title: tr("Un altro computer"), text: tr("Un Mac o un PC Linux con l'accesso remoto attivo."), value: { example: "192.168.1.30" } },
];

/** Luoghi di soli file: servono dati diversi, che si scrivono nella finestra completa. */
const STORES: Tile<Base>[] = [
  { icon: "globe", tone: "violet", title: tr("Cloud con WebDAV"), text: tr("Per esempio un Nextcloud: l'indirizzo è nelle sue impostazioni."), value: { protocol: "webdav", example: "" } },
  { icon: "disks", tone: "blue", title: tr("Archivio S3"), text: tr("Di Amazon o compatibile: servono chiave di accesso e chiave segreta."), value: { protocol: "s3", example: "" } },
  { icon: "folder", tone: "pink", title: tr("Hosting con FTP"), text: tr("Se SSH non c'è. La connessione è protetta con TLS."), value: { protocol: "ftp", example: "" } },
];

const DESKTOPS: Tile<Base>[] = [
  { icon: "screen", tone: "blue", title: "Windows", text: tr("Serve un'edizione Pro con \"Desktop remoto\" attivo nelle impostazioni."), value: { protocol: "rdp", example: "192.168.1.30" } },
  { icon: "screen", tone: "violet", title: tr("Mac o Linux"), text: tr("Sul Mac attiva \"Condivisione schermo\" e la password per i visori VNC."), value: { protocol: "vnc", example: "192.168.1.30" } },
];

const DEVICES: Tile<Base>[] = [
  { icon: "fleet", tone: "blue", title: tr("Router, switch o firewall"), text: tr("Usa la porta \"console\" con il suo cavo. Di solito va a 9600 baud."), value: { baud: 9600, example: "" } },
  { icon: "chip", tone: "pink", title: tr("Scheda elettronica"), text: tr("Arduino, ESP32 e simili via USB. Di solito vanno a 115200 baud."), value: { baud: 115200, example: "" } },
  { icon: "term", tone: "green", title: tr("Mini computer senza schermo"), text: tr("Un Raspberry Pi o simili, con un adattatore USB seriale."), value: { baud: 115200, example: "" } },
  { icon: "cable", tone: "violet", title: tr("Altro dispositivo"), text: tr("La velocità è scritta nel manuale: puoi sceglierla al prossimo passo."), value: { baud: 9600, example: "" } },
];

export function tiles<T>(list: Tile<T>[], pick: (t: Tile<T>) => void) {
  return h("div", { className: "tiles-pick" }, ...list.map((t) =>
    h("button", { type: "button", className: "pick", "data-tone": t.tone, onclick: () => pick(t) },
      h("span", { className: "badge" }, icon(t.icon)), h("strong", {}, t.title), h("small", {}, t.text))));
}

export function guide(from?: Goal) {
  if (document.querySelector("dialog[open]")) return;
  let goal: Goal | undefined;
  let machine: Tile<Base> | undefined;
  let step = 0;
  const title = h("h2", {});
  const progress = h("ol", { className: "steps", "aria-hidden": "true" }, h("li"), h("li"), h("li"));
  const body = h("div", { className: "stage" });
  const back = h("button", { type: "button", className: "quiet", onclick: () => show(step - 1) }, icon("back"), tr("Indietro"));
  const d = h("dialog", { className: "wizard" },
    h("header", {}, back, title, iconButton("close", tr("Chiudi"), () => d.close())), progress, body);
  d.onclose = () => d.remove();

  const expert = (s: Session) => {
    d.close();
    return editSession(s, tr("Salva e connetti"), true);
  };
  const choose = (g: Goal) => {
    goal = g;
    show(1);
  };

  function show(n: number) {
    step = n;
    back.hidden = n === 0;
    [...progress.children].forEach((li, i) => li.classList.toggle("done", i <= n));
    if (n === 0) {
      title.textContent = tr("Cosa vuoi fare?");
      const link = (name: IconName, text: string, run: () => unknown) =>
        h("button", { type: "button", className: "quiet", onclick: () => void (async () => run())().catch(fail) }, icon(name), text);
      body.replaceChildren(tiles(GOALS, (t) => choose(t.value)),
        h("footer", {},
          link("term", tr("Terminale locale"), () => { d.close(); openTab(null); }),
          link("upload", tr("Importa da ~/.ssh/config"), () => { d.close(); return importConfig(); }),
          link("upload", tr("Importa da altri programmi…"), () => { d.close(); return importFiles(); }),
          link("edit", tr("Ho già tutti i dati"), () => expert(emptySession()))));
    } else if (n === 1) {
      title.textContent = goal === "desktop" ? tr("Che computer è?") : tr("A cosa ti colleghi?");
      body.replaceChildren(tiles(goal === "desktop" ? DESKTOPS : goal === "cable" ? DEVICES : goal === "files" ? [...MACHINES, ...STORES] : MACHINES, (t) => {
        const s = { ...emptySession(), protocol: t.value.protocol ?? "ssh", port: PORTS[t.value.protocol || "ssh"], favorite: true };
        if (isPlace(s)) return void expert(s).catch(fail);
        machine = t;
        show(2);
      }));
    } else {
      title.textContent = tr("Ultimi dettagli");
      body.replaceChildren(goal === "cable" ? wired(machine!, () => d.close()) : details(goal!, machine!, () => d.close()));
    }
    body.querySelector<HTMLElement>("input, select, button")?.focus();
  }

  document.body.append(d);
  d.showModal();
  goal = from;
  show(from ? 1 : 0);
}

export const field = (text: string, input: HTMLElement, hint = "") =>
  h("label", { className: "field" }, h("span", {}, text), input, hint && h("small", {}, hint));

/** Riga di stato con il pallino colorato. */
function reach() {
  const el = h("div", { className: "reach", role: "status" });
  const say = (cls: string, text: string, hint = "") => {
    el.className = `reach ${cls}`;
    el.replaceChildren(h("i"), h("span", {}, text, hint && h("small", {}, hint)));
  };
  return { el, say };
}

/** Prova dal vivo: dice se l'indirizzo che si sta scrivendo risponde. */
export function tester(make: () => Session, onResult = () => {}) {
  const { el, say } = reach();
  let tested: { key: string; ms: number | null } | null = null;
  let timer = 0;
  const key = (s: Session) => `${s.host}:${s.port}`;
  const plausible = (s: Session) => /^[^\s@]+$/.test(s.host) && (/[.:]/.test(s.host) || s.host === "localhost") && !/[.:]$/.test(s.host) && s.port > 0 && s.port < 65536;
  const skip = (s: Session) => s.protocol === "serial" || !!jumpOf(s) || !!proxyOf(s);
  const outcome = () => {
    if (!tested) return;
    if (tested.ms !== null) say("good", tr`Risponde, ${tested.ms} ms`);
    else say("bad", tr("Non risponde"), explain(tr("Il computer non risponde.")).split("\n")[1]);
  };
  async function test() {
    clearTimeout(timer);
    const s = make();
    // Cavo e passaggio da un altro server o da un proxy non si provano da qui.
    if (skip(s) || tested?.key === key(s)) return;
    say("wait", tr("Verifica in corso…"));
    const r = await invoke<Record<string, number | null>>("probe", { targets: [{ id: "x", host: s.host, port: s.port }] }).catch(() => null);
    // Nel frattempo l'indirizzo può essere cambiato, o non servire più.
    if (key(make()) !== key(s) || skip(make())) return;
    if (!r) return say("", tr("La prova si fa al momento di connettersi"));
    tested = { key: key(s), ms: r.x ?? null };
    outcome();
    onResult();
  }
  return {
    el, say, test,
    /** Millisecondi, `null` se non risponde, assente se non ancora provato. */
    get result() { return tested?.key === key(make()) ? tested.ms : undefined; },
    paint() {
      const s = make();
      clearTimeout(timer);
      if (tested?.key === key(s)) return outcome();
      say("", tr("Scrivi l'indirizzo: controllo subito se risponde"));
      if (plausible(s)) timer = window.setTimeout(() => void test(), 700);
    },
  };
}

export const BAUDS = [300, 1200, 2400, 4800, 9600, 19200, 38400, 57600, 115200, 230400, 460800, 921600];

/** Elenco delle porte seriali, sempre aggiornato: chi si collega viene scelto da solo. */
export function portPicker(current: string, onChange: () => void) {
  const el = h("select", {});
  // Le porte di sistema (Bluetooth, diagnostica) ci sono sempre: non sono un cavo.
  const cable = (p: string) => /usb|acm|wch|slab|^com\d/i.test(p);
  let known: string[] | null = null;
  const names = new Map<string, string>();
  const fill = (list: string[], value: string) => {
    // Una porta già salvata resta scelta anche a cavo staccato.
    const all = current && !list.includes(current) ? [current, ...list] : list;
    el.replaceChildren(...(all.length ? all.map((p) => h("option", { value: p }, names.get(p) ? `${names.get(p)} (${p})` : p)) : [h("option", { value: "" }, tr("Nessuna porta trovata"))]));
    el.value = value;
  };
  let shown = false;
  const look = async () => {
    // Chiusa la finestra, la ricerca si ferma.
    if (shown && !el.isConnected) return clearInterval(timer);
    shown = el.isConnected;
    const ports = await invoke<Port[]>("serial_ports").catch(() => [] as Port[]);
    for (const p of ports) names.set(p.path, p.name);
    const list = ports.map((p) => p.path);
    if (known && known.join() === list.join()) return;
    const fresh = known && list.find((p) => !known!.includes(p));
    const keep = el.value && (list.includes(el.value) || el.value === current) ? el.value : "";
    known = list;
    fill(list, fresh || keep || list.find(cable) || list[0] || "");
    onChange();
  };
  fill([], current);
  const timer = setInterval(() => void look(), 1500);
  void look();
  return {
    el,
    get value() { return el.value; },
    get plugged() { return cable(el.value) && !!known?.includes(el.value); },
  };
}

/** Ultimo passo per i dispositivi via cavo: la porta compare appena lo si collega. */
function wired(machine: Tile<Base>, close: () => void) {
  const baud = h("select", {}, ...BAUDS.map((b) => h("option", { value: String(b) }, `${b} baud`)));
  baud.value = String(machine.value.baud);
  const name = h("input", { placeholder: machine.title });
  const shown = h("strong", { className: "name" });
  const where = h("small", { className: "name" });
  const state = reach();
  const save = h("button", { type: "submit", className: "primary" }, tr("Salva e connetti"));
  const paint = () => {
    shown.textContent = name.value.trim() || machine.title;
    where.textContent = port.value ? `${port.value}, ${baud.value} baud` : `${baud.value} baud`;
    save.disabled = !port.value;
    if (port.plugged) state.say("good", tr("Dispositivo collegato"));
    else state.say("wait", tr("Collega il cavo: compare qui da solo"));
  };
  const port = portPicker("", paint);

  const form = h("form", { className: "details" },
    h("div", {},
      field(tr("Porta seriale"), port.el, tr("Se ne vedi più di una, scollega e ricollega il cavo: scelgo quella giusta.")),
      field(tr("Velocità"), baud, tr("Se vedi caratteri strani, prova un'altra velocità.")),
      field(tr("Come vuoi chiamarla?"), name)),
    h("aside", { "data-tone": machine.tone },
      h("div", { className: "ticket" }, h("span", { className: "badge" }, icon(machine.icon)), h("div", {}, shown, where)),
      state.el, h("p", {}, machine.text)),
    h("footer", {}, save));
  form.oninput = paint;
  form.onsubmit = async (e) => {
    e.preventDefault();
    if (!port.value) return;
    save.disabled = true;
    const saved = await saveSession({ ...emptySession(), protocol: "serial", host: port.value, port: 0, baud: +baud.value, name: name.value.trim() || machine.title, favorite: true }, null);
    if (!saved) return paint();
    close();
    openSession(saved);
  };
  paint();
  return form;
}

/** Ultimo passo: i dati, con la scheda che prende forma mentre si scrive. */
function details(goal: Goal, machine: Tile<Base>, close: () => void) {
  const base = machine.value;
  const kind: Protocol = base.protocol || "ssh";
  const ssh = kind === "ssh";
  const host = h("input", { value: base.host ?? "", placeholder: base.example, required: true });
  const user = h("input", { value: base.user ?? "", required: ssh });
  const secret = h("input", { type: "password" });
  const name = h("input", { placeholder: tr("Il mio sito") });
  const port = h("input", { type: "number", min: "1", max: "65535", placeholder: String(PORTS[kind]) });
  const more = h("details", {}, h("summary", {}, tr("Porta diversa da quella standard")), h("label", { className: "field" }, h("span", {}, tr("Porta")), port));

  const make = (): Session => ({
    ...emptySession(),
    protocol: kind,
    host: host.value.trim().replace(/^[a-z]+:\/\//i, "").replace(/\/.*$/, ""),
    port: port.value ? +port.value : PORTS[kind],
    user: kind === "vnc" ? "" : user.value.trim(),
    name: name.value.trim(),
    openWith: goal === "files" ? "files" : "",
    favorite: true,
  });

  // ---- anteprima e prova dal vivo ----
  const shown = h("strong", { className: "name" });
  const where = h("small", { className: "name" });
  const save = h("button", { type: "submit", className: "primary" }, tr("Salva e connetti"));
  const live = tester(make, () => paint());

  function paint() {
    const s = make();
    shown.textContent = s.name || s.host || tr("La tua connessione");
    where.textContent = s.host ? address(s) : base.example;
    save.textContent = live.result === null ? tr("Salva lo stesso") : tr("Salva e connetti");
    live.paint();
  }

  /** Incollare "ssh utente@host -p 2222" riempie tutti i campi. */
  const spread = () => {
    const t = ssh && parseTarget(host.value);
    if (!t) return;
    host.value = t.host;
    user.value = t.user;
    if (t.port !== PORTS.ssh) {
      port.value = String(t.port);
      more.open = true;
    }
    paint();
  };
  host.onchange = spread;
  host.onpaste = () => setTimeout(spread);

  const form = h("form", { className: "details" },
    h("div", {},
      field(tr("Indirizzo"), host, ssh ? tr("Un nome o dei numeri. Puoi anche incollare un comando ssh intero.") : tr("Un nome come miosito.it oppure numeri come 192.168.1.20")),
      kind !== "vnc" && field(tr("Nome utente"), user),
      field("Password", secret, staysNote()),
      field(tr("Come vuoi chiamarla?"), name),
      more),
    h("aside", { "data-tone": machine.tone },
      h("div", { className: "ticket" }, h("span", { className: "badge" }, icon(machine.icon)), h("div", {}, shown, where)),
      live.el,
      h("p", {}, machine.text)),
    h("footer", {}, save));
  form.oninput = paint;
  form.onsubmit = async (e) => {
    e.preventDefault();
    spread();
    const s = make();
    const warned = live.result === null;
    save.disabled = true;
    try {
      // Meglio scoprire subito un indirizzo sbagliato, ma senza impedire di salvare.
      if (!warned) {
        await live.test();
        if (live.result === null) return;
      }
      const saved = await saveSession(s, secret.value || null);
      if (!saved) return;
      close();
      if (warned) toast(tr`${label(saved)} è nel catalogo: aprila quando il computer sarà raggiungibile`);
      else openSession(saved);
    } finally {
      save.disabled = false;
    }
  };
  paint();
  return form;
}
