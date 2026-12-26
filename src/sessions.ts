import { redraw } from "./access";
import { invoke } from "@tauri-apps/api/core";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { address, ENVS, isPlace, isSsh, label, parseTarget, protocol, uid, type Session, type TunnelSpec } from "./api";
import { load, save } from "./data";
import { active, openHooks, openSession, openTab, tabs } from "./terminal";
import { confirm, fail, h, icon, iconButton, menu, toast, type MenuItem } from "./ui";
import { lazily } from "./rows";
import { editSession, newTunnel } from "./editor";
import { catalog, COLORS, envOf, folderColor, hopsOf, identityOf, userOf, type Identity } from "./defaults";
import { editFolder } from "./identity";
import { openCheckup } from "./checkup";
import { quote } from "./folder";
import { proxyOf } from "./proxy";
import { openTunnels } from "./tunnels";
import { guide } from "./wizard";
export { editSession };
import { locale, tr } from "./i18n";

let sessions: Session[] = [];
/** Avvisati a ogni cambiamento del catalogo. */
export const changeHooks: (() => void)[] = [];

export let usage: Record<string, { last: number; count: number }> = {};
export async function loadUsage() {
  usage = (await load<typeof usage>("usage")) ?? {};
  changeHooks.forEach((f) => f());
}
openHooks.push((s) => {
  if (!s.id) return;
  usage[s.id] = { last: Date.now(), count: (usage[s.id]?.count ?? 0) + 1 };
  save("usage", usage).catch(fail);
});

/** Salva più sessioni insieme. */
export async function updateSessions(list: Session[]) {
  const ids = new Set(list.map((s) => s.id));
  await invoke("sessions_update", { sessions: list, base: sessions.filter((s) => ids.has(s.id)) });
  await reload();
}
const closedFolders = new Set<string>(JSON.parse(localStorage.closedFolders ?? "[]"));
const search = h("input", {
  type: "search", placeholder: tr("Cerca o utente@host"), spellcheck: false, "aria-label": tr("Cerca sessioni o connetti"),
});
const listEl = h("div", { className: "list" });
const lazy = lazily(listEl);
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
  // Con le identità illeggibili il catalogo si apre lo stesso.
  const [all, identities] = await Promise.all([invoke<Session[]>("sessions_list"), invoke<Identity[]>("identities_list").catch((e) => { fail(e); return catalog.identities; })]);
  sessions = all;
  Object.assign(catalog, { sessions, identities });
  render();
  changeHooks.forEach((f) => f());
}

/** Testo in cui cercare: anche tag, ambiente e note. */
export const haystack = (s: Session) =>
  `${s.name} ${s.folder} ${address(s)} ${s.tags.join(" ")} ${ENVS[envOf(s)] ?? ""} ${identityOf(s)?.name ?? ""} ${s.notes}`.toLowerCase();

function matches(): Session[] {
  const q = search.value.trim().toLowerCase();
  return sessions.filter((s) => haystack(s).includes(q));
}

/** Righe ancora da disegnare intere, vedi `lazy`. */
let first = 0;

function render() {
  const found = matches();
  first = 60;
  const quick = parseTarget(search.value);
  const folders = new Map<string, Session[]>();
  const { compare } = new Intl.Collator();
  for (const s of [...found].sort((a, b) => compare(label(a), label(b)))) folders.get(s.folder)?.push(s) ?? folders.set(s.folder, [s]);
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
    const head = h("summary", { oncontextmenu: (e: MouseEvent) => menu(e, [[tr("Apri tutte le connessioni"), () => openFolder(path)], [tr("Controlla i server…"), () => openCheckup(allSessions().filter((x) => isSsh(x) && (x.folder === path || x.folder.startsWith(`${path}/`))).map((x) => x.id))], [tr("Valori della cartella…"), () => editFolder(path)]]) }, path.slice(cut + 1));
    const det = h("details", { open: !!search.value || !closedFolders.has(path) }, head);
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
  redraw(listEl, () => listEl.replaceChildren(...out));
}

function row(s: Session) {
  const el = h(
    "div",
    { className: "row", title: address(s), "data-key": s.id },
    // Con la tastiera o un lettore di schermo si apre da qui; con il mouse serve il doppio clic.
    h("button", { type: "button", className: "name open", onclick: (e: MouseEvent) => { if (!e.detail) openSession(s); } }, label(s)),
  );
  lazy(el, first-- > 0, () => {
    el.prepend(icon(["vnc", "rdp"].includes(protocol(s)) ? "screen" : isPlace(s) ? "folder" : "term"));
    el.append(iconButton("edit", tr`Modifica ${label(s)}`, (e) => { e.stopPropagation(); void editSession(s); }));
  });
  el.ondblclick = () => openSession(s);
  el.oncontextmenu = (e) => sessionMenu(e, s);
  const env = envOf(s);
  if (env) el.dataset.env = env;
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

export async function removeSessions(list: Session[]) {
  const what = list.length === 1 ? label(list[0]) : tr`${list.length} connessioni`;
  if (!(await confirm(tr`Eliminare ${what}?`, [tr("Vengono rimosse dal catalogo, insieme alle password salvate. I server non vengono toccati."), list.some((s) => s.linked) && tr("Quelle che seguono ~/.ssh/config tornano finché restano nel file."), list.some((s) => s.team) && tr("Quelle del catalogo della squadra tornano al prossimo aggiornamento.")].filter(Boolean).join(" "), tr("Elimina")))) return;
  await invoke("sessions_delete", { ids: list.map((s) => s.id) }).catch(fail);
  await reload();
  // Se il file non si è potuto scrivere sono ancora tutte qui.
  if (list.some((s) => sessions.some((x) => x.id === s.id))) return;
  toast(tr`Eliminata: ${what}`, false, [tr("Annulla"), async () => {
    await invoke("sessions_undo", { ids: list.map((s) => s.id) }).finally(reload);
    toast(tr("Di nuovo nel catalogo, con la sua password se era salvata"));
  }]);
}

/** Apre insieme le connessioni di una cartella, comprese quelle nelle sottocartelle. */
export async function openFolder(path: string) {
  const list = sessions.filter((s) => s.folder === path || s.folder.startsWith(`${path}/`)).sort((a, b) => label(a).localeCompare(label(b)));
  if (list.length > 10 && !(await confirm(tr`Aprire ${list.length} connessioni insieme?`, tr`Sono tutte quelle della cartella ${path}.`, tr("Apri"), false))) return;
  list.forEach(openSession);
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
  await save("usage", usage).catch(fail);
  tab.changed();
  toast(tr("Connessione salvata nel catalogo"));
}

/** `base`: la connessione com'era prima della modifica. */
export async function saveSession(session: Session, secret: string | null, base: Session | null = null): Promise<Session | null> {
  const id = session.id || uid();
  try {
    return await invoke<Session>("session_save", { session: { ...session, id }, base, secret });
  } catch (e) {
    fail(e);
    // Se manca solo il portachiavi la connessione è comunque salvata. Una che c'era già lo è solo se ha preso le modifiche.
    await reload();
    const now = sessions.find((x) => x.id === id);
    const text = (x: unknown): string => (x && typeof x === "object" ? JSON.stringify(Object.entries(x).map(([k, v]) => [k, text(v)]).sort()) : String(x || ""));
    const changed = base && (Object.keys(session) as (keyof Session)[]).filter((k) => text(session[k]) !== text(base[k]));
    return now && (!changed || (changed.length && changed.every((k) => text(now[k]) === text(session[k])))) ? now : null;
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
  if (envOf(s) === "prod") return "red";
  const chosen = folderColor(s.folder);
  if (chosen) return chosen;
  let n = 0;
  for (const c of s.folder) n = (n * 31 + c.charCodeAt(0)) >>> 0;
  return COLORS[n % COLORS.length];
}

/** Comando equivalente da usare in un altro terminale. */
export async function copySsh(s: Session) {
  const target = (x: Session, sep: string) => `${userOf(x)}@${x.host}${sep}`;
  const word = (t: string) => (/^[\w@%+=:,./~-]+$/.test(t) ? t : quote(t));
  const hops = hopsOf(s).map((j) => target(j, `:${j.port}`)).reverse();
  const { auth, keyPath } = identityOf(s) ?? s;
  const parts = ["ssh"];
  if (hops.length) parts.push("-J", word(hops.join(",")));
  if (auth === "key" && keyPath) parts.push("-i", word(keyPath));
  const via = proxyOf(s);
  if (via?.kind === "command") parts.push("-o", word(`ProxyCommand=${via.command}`));
  if (s.port !== 22) parts.push("-p", String(s.port));
  await writeText([...parts, word(target(s, ""))].join(" "));
  toast(tr("Comando copiato"));
}
// ---- tunnel ----

export const KINDS: Record<TunnelSpec["kind"], string> = { local: tr("Locale"), remote: tr("Remoto"), dynamic: "SOCKS5" };

export function describeTunnel(t: TunnelSpec, port?: number) {
  const listen = port || t.listenPort || "auto";
  if (t.kind === "dynamic") return tr`Proxy su localhost:${listen}`;
  const side = t.kind === "remote" ? "server" : "localhost";
  return `${side}:${listen} → ${t.targetHost}${t.targetHost.startsWith("/") ? "" : `:${t.targetPort}`}`;
}

/** Solo i tunnel: il resto della sessione può essere cambiato nel frattempo. */
export async function saveTunnels(id: string, tunnels: TunnelSpec[]) {
  for (const x of tabs) if (x.session?.id === id) x.session.tunnels = structuredClone(tunnels);
  const saved = sessions.find((x) => x.id === id);
  if (saved) await invoke("session_save", { session: { ...saved, tunnels }, base: saved, secret: null });
  await reload();
}

const allTunnels = () => h("button", { type: "button", onclick: openTunnels }, tr("Tutti i tunnel"));

export function tunnelsView(): HTMLElement {
  const tab = active;
  if (!tab || tab.extra || !isSsh(tab.session)) return h("div", { className: "tunnels" }, h("p", { className: "empty" }, tr("Apri una sessione SSH per gestire i suoi tunnel.")), allTunnels());
  const s = tab.session;
  const persist = async () => { if (s.id) await saveTunnels(s.id, s.tunnels); };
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
        h("div", {}, h("strong", {}, KINDS[t.kind]), h("small", {}, describeTunnel(t, port))),
        iconButton("close", tr("Rimuovi tunnel"), () => void del().catch(fail)),
      );
    }),
    !s.tunnels.length && h("p", { className: "empty" }, tr("Nessun tunnel.")),
    h("button", { type: "button", disabled: !tab.connected, onclick: () => void add().catch(fail) }, tr("Nuovo tunnel…")),
    allTunnels(),
    s.id && h("small", { className: "note" }, tr("I tunnel si riaprono da soli a ogni connessione.")),
  );
}
