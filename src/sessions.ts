import { invoke } from "@tauri-apps/api/core";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { address, ENVS, isSsh, label, parseTarget, protocol, uid, type Session, type TunnelSpec } from "./api";
import { active, openHooks, openSession, openTab, tabs } from "./terminal";
import { confirm, fail, h, icon, iconButton, menu, toast, type MenuItem } from "./ui";
import { editSession, newTunnel } from "./editor";
import { guide } from "./wizard";
export { editSession };
import { engine, locale, tr } from "./i18n";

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
    iconButton("plus", tr("Nuovo"), () => guide()),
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

export const ago = (t: number) => {
  const m = Math.round((Date.now() - t) / 60000);
  const rel = new Intl.RelativeTimeFormat(locale, { numeric: "auto" });
  if (m < 60) return m < 1 ? tr("adesso") : rel.format(-m, "minute");
  if (m < 60 * 24) return rel.format(-Math.round(m / 60), "hour");
  return rel.format(-Math.round(m / 1440), "day");
};

/** Stessa cartella, stesso colore: i gruppi si riconoscono a colpo d'occhio. Il rosso è solo per la produzione. */
export function tone(s: Session) {
  if (s.env === "prod") return "red";
  const tones = ["blue", "green", "violet", "yellow", "pink"];
  let n = 0;
  for (const c of s.folder) n = (n * 31 + c.charCodeAt(0)) >>> 0;
  return tones[n % tones.length];
}

/** Comando equivalente da usare in un altro terminale. */
export async function copySsh(s: Session) {
  const target = (x: Session, sep: string) => `${x.user}@${x.host}${sep}`;
  const word = (t: string) => (/^[\w@%+=:,./~-]+$/.test(t) ? t : `'${t.replace(/'/g, `'\\''`)}'`);
  const hops: string[] = [];
  const seen = new Set([s.id]);
  for (let j = allSessions().find((x) => x.id === s.jump); j && !seen.has(j.id); j = allSessions().find((x) => x.id === j!.jump)) {
    seen.add(j.id);
    hops.unshift(target(j, `:${j.port}`));
  }
  const parts = ["ssh"];
  if (hops.length) parts.push("-J", word(hops.join(",")));
  if (s.auth === "key" && s.keyPath) parts.push("-i", word(s.keyPath));
  if (s.port !== 22) parts.push("-p", String(s.port));
  await writeText([...parts, word(target(s, ""))].join(" "));
  toast(tr("Comando copiato"));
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
    const t = await newTunnel(tab.title);
    if (!t) return;
    await tab.startTunnel(t);
    s.tunnels.push(t);
    await persist();
    tab.changed();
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
        tab.changed();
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
