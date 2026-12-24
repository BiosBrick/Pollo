import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { address, emptySession, ENVS, isSsh, label, parseTarget, PORTS, protocol, uid, type Protocol, type Session, type TunnelSpec } from "./api";
import { active, openHooks, openSession, openTab, tabs } from "./terminal";
import { confirm, dialog, fail, h, icon, iconButton, menu, toast, type MenuItem } from "./ui";
import { engine, tr } from "./i18n";

let sessions: Session[] = [];
/** Avvisati a ogni cambiamento del catalogo. */
export const changeHooks: (() => void)[] = [];

export let usage: Record<string, { last: number; count: number }> = {};
export async function loadUsage() {
  usage = (await invoke<typeof usage | null>("data_load", { name: "usage" })) ?? {};
  changeHooks.forEach((f) => f());
}
openHooks.push((s) => {
  if (!s.id) return;
  usage[s.id] = { last: Date.now(), count: (usage[s.id]?.count ?? 0) + 1 };
  invoke("data_save", { name: "usage", value: usage }).catch(fail);
});

/** Salva più sessioni insieme. */
export async function updateSessions(list: Session[]) {
  await invoke("sessions_update", { sessions: list });
  await reload();
}
const closedFolders = new Set<string>(JSON.parse(localStorage.closedFolders ?? "[]"));
const search = h("input", {
  type: "search", placeholder: tr("Cerca o utente@host"), spellcheck: false, "aria-label": tr("Cerca sessioni o connetti"),
});
const listEl = h("div", { className: "list" });
const view = h(
  "div",
  { className: "sessions" },
  h(
    "div",
    { className: "bar" },
    search,
    iconButton("plus", tr("Aggiungi"), (e) =>
      menu(e, [
        [tr("Nuova sessione…"), () => editSession()],
        [tr("Importa da ~/.ssh/config"), importConfig],
      ]),
    ),
  ),
  listEl,
);

export const sessionsView = () => view;
export const allSessions = () => sessions;

export async function reload() {
  sessions = await invoke<Session[]>("sessions_list");
  render();
  changeHooks.forEach((f) => f());
}

/** Testo in cui cercare: anche tag, ambiente e note. */
export const haystack = (s: Session) =>
  `${s.name} ${s.folder} ${address(s)} ${s.tags.join(" ")} ${ENVS[s.env] ?? ""} ${s.notes}`.toLowerCase();

function matches(): Session[] {
  const q = search.value.trim().toLowerCase();
  return sessions.filter((s) => haystack(s).includes(q));
}

function render() {
  const found = matches();
  const quick = parseTarget(search.value);
  const folders = new Map<string, Session[]>();
  for (const s of [...found].sort((a, b) => label(a).localeCompare(label(b)))) {
    folders.set(s.folder, [...(folders.get(s.folder) ?? []), s]);
  }
  const out: Node[] = [];
  if (quick) {
    out.push(
      h("button", { className: "quick", type: "button", onclick: () => connectQuick(quick) },
        tr`Connetti a ${address(quick)}`),
    );
  }
  // "Clienti/Acme" diventa una cartella dentro l'altra.
  const branches = new Map<string, HTMLElement>();
  const branch = (path: string): HTMLElement => {
    const known = branches.get(path);
    if (known) return known;
    const cut = path.lastIndexOf("/");
    const det = h("details", { open: !!search.value || !closedFolders.has(path) }, h("summary", {}, path.slice(cut + 1)));
    det.ontoggle = () => {
      if (search.value) return;
      det.open ? closedFolders.delete(path) : closedFolders.add(path);
      localStorage.closedFolders = JSON.stringify([...closedFolders]);
    };
    branches.set(path, det);
    if (cut < 0) out.push(det);
    else branch(path.slice(0, cut)).append(det);
    return det;
  };
  for (const [name, items] of [...folders].sort(([a], [b]) => a.localeCompare(b))) {
    if (name) branch(name).append(...items.map(row));
    else out.push(...items.map(row));
  }
  if (!sessions.length && !quick) {
    out.push(h("p", { className: "empty" }, tr("Nessuna sessione salvata. Scrivi utente@host qui sopra per connetterti subito.")));
  } else if (!out.length) {
    out.push(h("p", { className: "empty" }, tr("Nessun risultato.")));
  }
  listEl.replaceChildren(...out);
}

function row(s: Session) {
  const el = h(
    "div",
    { className: "row", tabIndex: 0, role: "button", title: address(s) },
    icon(["vnc", "rdp"].includes(protocol(s)) ? "screen" : "term"),
    h("span", { className: "name" }, label(s)),
    iconButton("edit", tr`Modifica ${label(s)}`, (e) => { e.stopPropagation(); void editSession(s); }),
  );
  el.ondblclick = () => openSession(s);
  el.onkeydown = (e) => { if (e.key === "Enter" && e.target === el) openSession(s); };
  el.oncontextmenu = (e) => sessionMenu(e, s);
  if (s.env) el.dataset.env = s.env;
  return el;
}

/** Voci in più aggiunte da altri moduli, es. file e cruscotto. */
export const menuExtras: ((s: Session) => MenuItem[])[] = [];

export function sessionMenu(e: MouseEvent, s: Session) {
  menu(e, [
      [tr("Connetti"), () => openTab(s)],
      ...menuExtras.flatMap((f) => f(s)),
      null,
      [s.favorite ? tr("Togli dai preferiti") : tr("Aggiungi ai preferiti"), () => updateSessions([{ ...s, favorite: !s.favorite }])],
      [tr("Modifica…"), () => editSession(s)],
      [tr("Duplica…"), () => editSession({ ...structuredClone(s), id: "", name: tr`${label(s)} (copia)` })],
      null,
      [tr("Elimina…"), () => removeSessions([s])],
  ]);
}

function connectQuick(s: Session) {
  search.value = "";
  render();
  openTab(s);
}

search.oninput = render;
search.onkeydown = (e) => {
  if (e.key !== "Enter") return;
  const quick = parseTarget(search.value);
  const found = matches();
  if (quick) connectQuick(quick);
  else if (search.value && found.length === 1) openSession(found[0]);
};

export async function importConfig() {
  try {
    const n = await invoke<number>("import_ssh_config");
    await reload();
    toast(n ? tr`Sessioni importate: ${n}` : tr("Nessun nuovo host da importare"));
  } catch (e) {
    fail(e);
  }
}

export async function removeSessions(list: Session[]) {
  const what = list.length === 1 ? label(list[0]) : tr`${list.length} connessioni`;
  if (!(await confirm(tr`Eliminare ${what}?`, tr("Vengono rimosse dal catalogo, insieme alle password salvate. I server non vengono toccati."), tr("Elimina")))) return;
  const errors = new Set<string>();
  for (const s of list) await invoke("session_delete", { id: s.id }).catch((e) => errors.add(engine(e)));
  errors.forEach(fail);
  await reload();
}

export const folders = () => [...new Set(sessions.map((s) => s.folder).filter(Boolean))].sort();
export const allTags = () => [...new Set(sessions.flatMap((s) => s.tags))].sort((a, b) => a.localeCompare(b));
export const parseTags = (t: string) => [...new Set(t.split(",").map((x) => x.trim()).filter(Boolean))];
/** Toglie spazi e barre superflue: " Clienti / Acme/" diventa "Clienti/Acme". */
export const cleanFolder = (t: string) => t.split("/").map((x) => x.trim()).filter(Boolean).join("/");

/** Salva nel catalogo la connessione rapida di una scheda, senza interromperla. */
export async function saveTab(tab: NonNullable<typeof active>) {
  const saved = tab.session && (await editSession(tab.session));
  if (!saved) return;
  tab.session = structuredClone(saved);
  usage[saved.id] = { last: Date.now(), count: 1 };
  await invoke("data_save", { name: "usage", value: usage }).catch(fail);
  tab.changed();
  toast(tr("Connessione salvata nel catalogo"));
}

export async function editSession(s: Session = emptySession()): Promise<Session | null> {
  const kind = protocol(s);
  const ports = await invoke<string[]>("serial_ports").catch(() => [] as string[]);
  if (kind === "serial" && s.host && !ports.includes(s.host)) ports.unshift(s.host);
  type Values = Record<string, string>;
  const ssh = (v: Values) => v.protocol === "ssh";
  const net = (v: Values) => v.protocol !== "serial";
  const r = await dialog({
    title: s.id ? tr("Modifica connessione") : tr("Salva una connessione"),
    ok: tr("Salva"),
    fields: [
      {
        name: "protocol", label: tr("Tipo"), type: "select", value: kind,
        options: [["ssh", "SSH"], ["vnc", tr("Desktop VNC")], ["rdp", tr("Desktop remoto (RDP)")], ["telnet", tr("Telnet, non cifrato")], ["serial", tr("Porta seriale")]],
      },
      { name: "host", label: "Host", value: kind === "serial" ? "" : s.host, required: true, placeholder: tr("server.esempio.it"), when: net },
      {
        name: "port", label: tr("Porta"), value: s.id || s.port !== PORTS[kind] ? String(s.port) : "", type: "number", when: net,
        placeholder: tr("Predefinita"), hint: tr("Vuota = quella standard del tipo scelto"),
      },
      {
        name: "device", label: tr("Porta seriale"), type: "select", value: kind === "serial" ? s.host : ports[0], required: true,
        when: (v) => !net(v), options: ports.length ? ports.map((p) => [p, p] as [string, string]) : [["", tr("Nessuna porta trovata")]],
      },
      {
        name: "baud", label: tr("Velocità"), type: "select", value: String(s.baud || 115200), when: (v) => !net(v),
        options: [...new Set([300, 1200, 2400, 4800, 9600, 19200, 38400, 57600, 115200, 230400, 460800, 921600, s.baud || 115200])]
          .sort((a, b) => a - b).map((b) => [String(b), `${b} baud`] as [string, string]),
      },
      { name: "user", label: tr("Utente"), value: s.user, required: true, when: ssh },
      { name: "user2", label: tr("Utente"), value: s.user, placeholder: tr("Facoltativo"), when: (v) => v.protocol === "rdp" || v.protocol === "vnc" },
      { name: "name", label: tr("Nome"), value: s.name, placeholder: tr("Facoltativo") },
      {
        name: "auth", label: tr("Accesso"), type: "select", value: s.auth, when: ssh,
        options: [["auto", tr("Automatico (agent, chiavi, password)")], ["password", "Password"], ["key", tr("File di chiave")]],
      },
      {
        name: "keyPath", label: tr("Chiave privata"), value: s.keyPath, required: true, when: (v) => ssh(v) && v.auth === "key",
        pick: { label: tr("Sfoglia"), run: () => open({ title: tr("Chiave privata") }) },
      },
      {
        name: "secret", label: tr("Password o passphrase"), type: "password", when: (v) => ssh(v) || v.protocol === "vnc",
        placeholder: s.id ? tr("Lascia vuoto per non cambiarla") : tr("Facoltativa"),
        hint: tr("Salvata nel portachiavi del sistema, mai su file."),
      },
      { name: "forget", label: tr("Dimentica quella salvata"), type: "checkbox", when: (v) => !!s.id && (ssh(v) || v.protocol === "vnc") },
      { name: "folder", label: tr("Cartella"), value: s.folder, placeholder: tr("Clienti/Acme"), suggest: folders(), group: tr("+Catalogo"), hint: tr("Usa / per creare sottocartelle") },
      {
        name: "env", label: tr("Ambiente"), type: "select", value: s.env, group: tr("+Catalogo"),
        options: [["", tr("Non indicato")], ...Object.entries(ENVS)],
        hint: tr("In Produzione l'app chiede conferma prima delle operazioni rischiose."),
      },
      { name: "tags", label: tr("Etichette"), value: s.tags.join(", "), placeholder: "web, database", group: tr("+Catalogo"), hint: allTags().length ? tr`Separate da virgola. Già usate: ${allTags().slice(0, 12).join(", ")}` : tr("Separate da virgola") },
      { name: "favorite", label: tr("Tra i preferiti"), type: "checkbox", value: s.favorite ? "1" : "", group: tr("+Catalogo") },
      { name: "notes", label: tr("Note"), type: "area", value: s.notes, placeholder: tr("Referente, scadenze, istruzioni. Non scrivere qui le password."), group: tr("+Catalogo") },
      {
        name: "openWith", label: tr("Quando la apri mostra"), type: "select", value: s.openWith || "terminal", when: ssh, group: tr("Avanzate"),
        options: [["terminal", tr("Terminale")], ["files", tr("Gestore file")], ["server", tr("Cruscotto del server")]],
      },
      { name: "startCommand", label: tr("Comando iniziale"), value: s.startCommand, placeholder: "cd /var/www", when: ssh, group: tr("Avanzate") },
      { name: "x11", group: tr("Avanzate"), label: tr("Mostra qui le finestre grafiche (X11)"), type: "checkbox", value: s.x11 ? "1" : "", when: ssh, hint: tr("Attivalo solo per server fidati.") },
      { name: "agentForward", group: tr("Avanzate"), label: tr("Inoltra ssh-agent"), type: "checkbox", value: s.agentForward ? "1" : "", when: ssh, hint: tr("Il server potrà usare le tue chiavi finché sei connesso.") },
      {
        name: "jump", group: tr("Avanzate"), label: tr("Passa da (jump host)"), type: "select", value: s.jump, when: net,
        options: [["", tr("Connessione diretta")], ...sessions.filter((x) => isSsh(x) && x.id !== s.id).map((x) => [x.id, label(x)] as [string, string])],
      },
    ],
  });
  if (!r) return null;
  const type = r.protocol as Protocol;
  const serial = type === "serial";
  if (serial && !r.device) return fail(tr("Collega un dispositivo seriale e riprova")), null;
  const port = r.port ? +r.port : PORTS[type];
  if (!serial && (!Number.isInteger(port) || port < 1 || port > 65535)) return fail(tr("La porta deve essere tra 1 e 65535")), null;
  const session: Session = {
    ...s,
    protocol: type, baud: +r.baud, x11: !!r.x11, agentForward: !!r.agentForward,
    host: serial ? r.device : r.host.trim(), port: serial ? 0 : port,
    user: type === "ssh" ? r.user.trim() : type === "rdp" || type === "vnc" ? r.user2.trim() : "", name: r.name.trim(), folder: cleanFolder(r.folder),
    env: r.env as Session["env"], tags: parseTags(r.tags), favorite: !!r.favorite, notes: r.notes.trim(),
    startCommand: r.startCommand.trim(), openWith: r.openWith as Session["openWith"],
    auth: r.auth as Session["auth"], keyPath: r.keyPath.trim(), jump: serial ? "" : r.jump,
  };
  return saveSession(session, r.secret ? r.secret : r.forget ? "" : null);
}

export async function saveSession(session: Session, secret: string | null): Promise<Session | null> {
  const id = session.id || uid();
  try {
    return await invoke<Session>("session_save", { session: { ...session, id }, secret });
  } catch (e) {
    fail(e);
    // Se manca solo il portachiavi la connessione è comunque salvata.
    await reload();
    return sessions.find((x) => x.id === id) ?? null;
  } finally {
    await reload();
  }
}

// ---- tunnel ----

const KINDS: Record<TunnelSpec["kind"], string> = { local: tr("Locale"), remote: tr("Remoto"), dynamic: "SOCKS5" };

function describe(t: TunnelSpec, port?: number) {
  const listen = port ?? (t.listenPort || "auto");
  if (t.kind === "dynamic") return tr`Proxy su localhost:${listen}`;
  const side = t.kind === "remote" ? "server" : "localhost";
  return `${side}:${listen} → ${t.targetHost}:${t.targetPort}`;
}

export function tunnelsView(): HTMLElement {
  const tab = active;
  if (!tab || tab.extra || !isSsh(tab.session)) return h("p", { className: "empty" }, tr("Apri una sessione SSH per gestire i suoi tunnel."));
  const s = tab.session;
  const persist = async () => {
    for (const x of tabs) if (s.id && x.session?.id === s.id && x !== tab) x.session.tunnels = structuredClone(s.tunnels);
    if (!s.id) return;
    // Solo i tunnel: il resto della sessione può essere cambiato nel frattempo.
    const saved = sessions.find((x) => x.id === s.id);
    if (saved) await invoke("session_save", { session: { ...saved, tunnels: s.tunnels }, secret: null });
    await reload();
  };
  const add = async () => {
    const r = await dialog({
      title: tr("Nuovo tunnel"),
      ok: tr("Avvia"),
      fields: [
        {
          name: "kind", label: tr("Tipo"), type: "select", value: "local",
          options: [
            ["local", tr("Locale: raggiungi un servizio del server")],
            ["remote", tr("Remoto: esponi al server un servizio tuo")],
            ["dynamic", tr("SOCKS5: naviga attraverso il server")],
          ],
        },
        { name: "listen", label: tr("Porta in ascolto"), type: "number", value: "0", required: true, hint: tr("0 = scelta automaticamente") },
        { name: "host", label: tr("Host di destinazione"), value: "localhost", required: true, when: (v) => v.kind !== "dynamic" },
        { name: "port", label: tr("Porta di destinazione"), type: "number", required: true, when: (v) => v.kind !== "dynamic" },
      ],
    });
    if (!r) return;
    const t: TunnelSpec = {
      id: uid(), kind: r.kind as TunnelSpec["kind"], listenPort: +r.listen,
      targetHost: r.host.trim(), targetPort: +r.port,
    };
    const valid = (n: number, min: number) => Number.isInteger(n) && n >= min && n <= 65535;
    if (!valid(t.listenPort, 0) || (t.kind !== "dynamic" && !valid(t.targetPort, 1))) return fail(tr("Porta non valida"));
    await tab.startTunnel(t);
    s.tunnels.push(t);
    await persist();
  };
  return h(
    "div",
    { className: "tunnels" },
    ...s.tunnels.map((t) => {
      const port = tab.runningTunnels.get(t.id);
      const toggle = h("input", { type: "checkbox", checked: port !== undefined, disabled: !tab.connected, "aria-label": tr("Attivo") });
      toggle.onchange = () => void (toggle.checked ? tab.startTunnel(t) : tab.stopTunnel(t.id)).catch((e) => {
        toggle.checked = !toggle.checked;
        fail(e);
      });
      const del = async () => {
        if (port !== undefined) await tab.stopTunnel(t.id);
        s.tunnels = s.tunnels.filter((x) => x.id !== t.id);
        await persist();
      };
      return h(
        "div",
        { className: "tunnel" },
        toggle,
        h("div", {}, h("strong", {}, KINDS[t.kind]), h("small", {}, describe(t, port))),
        iconButton("close", tr("Rimuovi tunnel"), () => void del().catch(fail)),
      );
    }),
    !s.tunnels.length && h("p", { className: "empty" }, tr("Nessun tunnel.")),
    h("button", { type: "button", disabled: !tab.connected, onclick: () => void add().catch(fail) }, tr("Nuovo tunnel…")),
    s.id && h("small", { className: "note" }, tr("I tunnel si riaprono da soli a ogni connessione.")),
  );
}
