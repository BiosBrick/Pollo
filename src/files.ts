import { Channel, invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { point } from "./access";
import { adminHooks, banner, enter, isAdmin, leave, sure } from "./admin";
import { bytes, isMac, isPlace, isSsh, label, uid, write, type Clash, type Entry, type Progress, type Report } from "./api";
import { dragEntries, folderAt, isOwnCopy, mark } from "./drag";
import { activate, active, applySettings, inUse, openTab, tabOf, type Tab } from "./terminal";
import { settings } from "./settings";
import { quote, safePath } from "./folder";
import { confirm, dialog, fail, h, icon, iconButton, menu, toast } from "./ui";
import { Rows } from "./rows";
import { openPast } from "./past";
import { diff, diffRows } from "./story";
import { engine, locale, tr } from "./i18n";

export const join = (d: string, n: string) => (d.endsWith("/") ? d + n : `${d}/${n}`);
export const parent = (p: string) => p.replace(/\/[^/]*\/?$/, "") || "/";
export const baseName = (p: string) => p.split(/[\\/]/).filter(Boolean).pop() ?? p;

let shown: { tab: Tab; connId: string } | null = null;
let entries: Entry[] = [];
let selected = new Set<string>();
let anchor = 0;
/** Voce su cui si trova la tastiera. */
let cursor = 0;
let request = 0;
const root = h("div", { className: "files" });
const pathInput = h("input", { className: "path", spellcheck: false, "aria-label": tr("Percorso remoto") });
const list = h("div", { className: "list", tabIndex: 0, role: "listbox", "aria-multiselectable": "true", "aria-label": tr("File del server") });
const admin = () => !!shown && isAdmin(shown.connId);
const adminButton = iconButton("shield", tr("Modalità amministratore"), () => void setAdmin(!admin()).catch(fail));
const adminRow = banner(() => void setAdmin(false).catch(fail));
const rows = new Rows(list);
const bar = h(
  "div",
  { className: "bar" },
  iconButton("up", tr("Cartella superiore"), () => shown && load(parent(shown.tab.path))),
  pathInput,
  iconButton("refresh", tr("Aggiorna"), () => load()),
  iconButton("upload", tr("Carica file"), (e) =>
    menu(e, [
      ...(admin() ? [] : [[tr("Carica file…"), () => pickUpload(false)], [tr("Carica cartella…"), () => pickUpload(true)], null] as [string, () => void][]),
      [tr("Nuova cartella…"), mkdir],
      [tr("Nuovo file…"), mkfile],
    ]),
  ),
  iconButton("term", tr("Terminale in questa cartella"), (e) => shown?.tab.path && menu(e, terminalItems(shown.tab.path))),
  adminButton,
);
const followBox = h("input", { type: "checkbox", className: "switch", role: "switch", onchange: () => {
  settings.follow = followBox.checked;
  applySettings();
  if (!shown) return;
  followed.delete(shown.tab);
  // Accenderlo è una richiesta: se la shell non dice nulla, la si interroga subito.
  if (settings.follow && shown.tab.current?.live && shown.tab.current.folder === null) shown.tab.current.askFolder();
  followShell();
} });
const followNote = h("small", { role: "status" });
const followAsk = h("button", { type: "button", title: tr("Aggiunge alla shell aperta una funzione che dice la cartella. Vale solo per questa sessione. Con zsh la riga resta nella cronologia dei comandi."), onclick: () => shown?.tab.current?.askFolder() }, tr("Chiedi alla shell"));
const followRow = h("div", { className: "follow" }, h("label", {}, followBox, tr("Segui il terminale")), followNote, followAsk);
root.append(bar, adminRow, followRow, list);
pathInput.onkeydown = (e) => { if (e.key === "Enter") void load(pathInput.value.trim()); };

export function filesView(): HTMLElement {
  // Con un file aperto resta la cartella da cui viene.
  const t = active?.host;
  if (!t || !isSsh(t.session)) {
    shown = null;
    return h("p", { className: "empty" }, isPlace(t?.session) ? tr("I file di questa connessione sono già nella sua scheda.") : tr("Apri una sessione SSH per vedere i suoi file."));
  }
  if (!t.connected) {
    shown = null;
    return h("p", { className: "empty" }, tr("In attesa della connessione…"));
  }
  if (shown?.tab !== t || shown.connId !== t.connId) {
    shown = { tab: t, connId: t.connId };
    rows.fill(0);
    void load();
  }
  paintAdmin();
  followShell();
  return root;
}

function paintAdmin() {
  adminRow.hidden = !admin();
  adminButton.setAttribute("aria-pressed", String(admin()));
}
// Il gestore file può accenderla o spegnerla sulla stessa connessione.
adminHooks.push(paintAdmin);

/** Accende o spegne la modalità amministratore. Se la password non arriva si resta con il proprio utente. */
async function setAdmin(on: boolean) {
  if (!shown?.tab.path) return;
  const { tab, connId } = shown;
  if (on && !(await enter(tab.session, connId))) return;
  if (!on) leave(connId);
  paintAdmin();
  if (!(await load()) && on) {
    leave(connId);
    paintAdmin();
  }
}

// ---- segui il terminale ----

/** Ultima cartella presa dal terminale: se poi ci si sposta a mano, si riparte dal prossimo `cd`. */
const followed = new WeakMap<Tab, string>();
let refused = "";
let later = 0;

/** Chi sta lavorando nel pannello non deve vederselo cambiare sotto le mani. */
const working = () => list.contains(document.activeElement) || document.activeElement === pathInput || !!document.querySelector(".menu, dialog[open]");

function followShell() {
  clearTimeout(later);
  const pane = shown?.tab.current;
  followRow.hidden = !pane;
  followBox.checked = settings.follow;
  const dir = pane?.folder ?? null;
  const on = settings.follow && !!pane?.live;
  followAsk.hidden = !on || dir !== null;
  let note = on && dir === null ? tr("Non so in quale cartella si trova il terminale.") : on && dir === refused ? tr`Non posso aprire ${dir}` : "";
  if (on && dir !== null && shown && followed.get(shown.tab) !== dir) {
    if (working()) {
      note = tr("In attesa: stai usando il pannello.");
      later = window.setTimeout(() => { if (root.isConnected) followShell(); }, 700);
    } else {
      followed.set(shown.tab, dir);
      refused = note = "";
      if (dir !== shown.tab.path) void load(dir, true);
    }
  }
  followNote.textContent = followNote.title = note;
}

/** Porta davanti la scheda del pannello: può essere coperta da un file aperto o dall'elenco delle connessioni. */
const front = (t: Tab) => { if (!t.el.getClientRects().length) activate(t); };

const terminalItems = (path: string): [string, () => unknown][] => [
  [tr("Apri un terminale qui"), () => openHere(path)],
  ...(shown?.tab.current?.live ? [[tr("Vai qui nel terminale"), () => goHere(path)] as [string, () => unknown]] : []),
];

function goHere(path: string) {
  const t = shown?.tab;
  if (!t?.current) return;
  front(t);
  return t.current.go(path);
}

function openHere(path: string) {
  const t = shown?.tab;
  if (!t) return;
  if (!safePath(path)) return fail(tr("Il nome contiene caratteri che nel terminale non sono sicuri."));
  front(t);
  // Un pannello accanto usa la connessione già aperta.
  if (t.current) t.split(t.current, "row", `cd ${quote(path)}`);
  else openTab(t.session, `cd ${quote(path)}`);
}

/** `following`: la cartella viene dal terminale, un rifiuto si dice nel pannello senza avvisi. `true` se l'ha letta. */
async function load(path?: string, following = false): Promise<boolean> {
  if (!shown) return false;
  const { tab, connId } = shown;
  const mine = ++request;
  list.classList.add("busy");
  try {
    const r = await invoke<{ path: string; entries: Entry[] }>(isAdmin(connId) ? "admin_list" : "sftp_list", { connId, path: path ?? tab.path });
    if (mine !== request) return true;
    if (r.path !== tab.path) list.scrollTop = 0;
    if (following) refused = "";
    tab.path = r.path;
    entries = r.entries;
    selected.clear();
    render();
    return true;
  } catch (e) {
    if (mine !== request) return true;
    if (!following) fail(e);
    else {
      refused = path!;
      followShell();
      // Appena aperto il pannello non c'è ancora nulla da mostrare.
      if (!tab.path) return load();
    }
    return false;
  } finally {
    if (mine === request) {
      pathInput.value = tab.path;
      list.classList.remove("busy");
    }
  }
}

function render() {
  const fmt = new Intl.DateTimeFormat(locale, { day: "2-digit", month: "short", year: "2-digit" });
  rows.fill(
    entries.length,
    (i) => {
      const e = entries[i];
      const row = h(
        "div",
        { className: "row", role: "option", title: `${e.path}\n${e.perms}` },
        icon(e.isDir ? "folder" : "file"),
        h("span", { className: e.isLink ? "name link" : "name" }, e.name),
        h("small", {}, e.isDir ? "" : bytes(e.size)),
        h("small", {}, e.mtime ? fmt.format(e.mtime * 1000) : ""),
      );
      row.onclick = (ev) => select(i, ev);
      row.onpointerdown = (ev) => {
        const connId = shown?.connId;
        if (connId) dragEntries(ev, {
          connId,
          begin: () => {
            if (!selected.has(e.path)) select(i, ev, true);
            return entries.filter((x) => selected.has(x.path));
          },
        });
      };
      row.ondblclick = () => openEntry(e);
      row.oncontextmenu = (ev) => {
        if (!selected.has(e.path)) select(i, ev, true);
        context(ev);
      };
      return row;
    },
    (row, i) => row.setAttribute("aria-selected", String(selected.has(entries[i].path))),
  );
  if (!entries.length) list.append(h("p", { className: "empty" }, tr("Cartella vuota. Trascina qui i file da caricare.")));
  paint();
}

function paint() {
  point(list, rows.paint(selected.size ? cursor : -1));
}

function select(i: number, ev: Pick<MouseEvent, "shiftKey" | "metaKey" | "ctrlKey">, only = false) {
  cursor = i;
  if (!only && ev.shiftKey) {
    selected = new Set(entries.slice(Math.min(i, anchor), Math.max(i, anchor) + 1).map((e) => e.path));
  } else {
    const p = entries[i].path;
    if (!only && (isMac ? ev.metaKey : ev.ctrlKey)) selected.has(p) ? selected.delete(p) : selected.add(p);
    else selected = new Set([p]);
    anchor = i;
  }
  paint();
}

list.onkeydown = (e) => {
  const picked = entries.filter((x) => selected.has(x.path));
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    if (!entries.length) return;
    const at = selected.size ? cursor + (e.key === "ArrowDown" ? 1 : -1) : 0;
    select(Math.min(entries.length - 1, Math.max(0, at)), e, !e.shiftKey);
    rows.show(cursor);
  } else if (e.key === "Enter" && picked.length === 1) openEntry(picked[0]);
  else if (e.key === "Backspace" && shown) void load(parent(shown.tab.path));
  else if (e.key === "Delete" && picked.length) void remove(picked);
  else if (e.key === "a" && (isMac ? e.metaKey : e.ctrlKey)) {
    selected = new Set(entries.map((x) => x.path));
    paint();
  } else if (e.key === "F2" && picked.length === 1) void rename(picked[0]);
  else return;
  e.preventDefault();
};

function openEntry(e: Entry) {
  if (e.isDir) void load(e.path);
  else if (shown) edit(shown.tab, e.path, load, 0, admin()).catch(fail);
}

function context(ev: MouseEvent) {
  const picked = entries.filter((e) => selected.has(e.path));
  const one = picked.length === 1 ? picked[0] : null;
  menu(ev, [
    ...(one ? [[one.isDir ? tr("Apri") : tr("Modifica"), () => openEntry(one)] as [string, () => void]] : []),
    // Il proprio editor e i trasferimenti lavorano con il proprio utente.
    ...(one && !one.isDir && shown && !admin() ? [[tr("Apri come amministratore"), () => edit(shown!.tab, one.path, load, 0, true)], [tr("Modifica con il tuo editor"), () => editOutside(shown!.connId, one.path, load)]] as [string, () => void][] : []),
    ...(one && !one.isDir && shown ? [[tr("Versioni precedenti…"), () => past(shown!.tab, one.path, load, admin())]] as [string, () => void][] : []),
    ...(one?.isDir ? terminalItems(one.path) : []),
    ...(admin() ? [] : [[tr("Scarica…"), () => download(picked.map((e) => e.path))] as [string, () => void]]),
    ...(one
      ? ([
          null,
          [tr("Copia percorso"), () => writeText(one.path)],
          [tr("Inserisci nel terminale"), () => insert(one.path)],
          [tr("Rinomina…"), () => rename(one)],
          [tr("Permessi…"), () => chmod(one)],
        ] as [string, () => void][])
      : []),
    null,
    [tr("Elimina…"), () => remove(picked)],
  ]);
}

/** Un carattere di controllo nel nome, scelto da chi ha creato il file, nel terminale varrebbe come un tasto. */
function insert(path: string) {
  const p = shown?.tab.current;
  if (!safePath(path)) return fail(tr("Il nome contiene caratteri che nel terminale non sono sicuri."));
  if (p?.live) {
    front(p.tab);
    void write([p.id], quote(path));
    p.term.focus();
  }
}

/** Le versioni di un file, dalla connessione della scheda in quel momento. */
export const past = (tab: Tab, path: string, onRestored: () => unknown, admin = false) => openPast(() => tab.connId, path, onRestored, admin ? tab : null).catch(fail);

/** Un cambiamento nel pannello, con l'utente o come amministratore. */
export const change = (connId: string, what: "mkdir" | "rename" | "chmod" | "delete", args: { path: string; to?: string; mode?: number }) =>
  isAdmin(connId) ? invoke("admin_change", { connId, what, ...args }) : invoke(`sftp_${what}`, { connId, from: args.path, ...args });

async function act(what: "mkdir" | "rename" | "chmod", args: { path: string; to?: string; mode?: number }) {
  if (!shown) return;
  const { tab, connId } = shown;
  if (isAdmin(connId) && !(await sure(tab.session, tr`Modificare ${args.path} come amministratore?`))) return;
  try {
    await change(connId, what, args);
  } catch (e) {
    fail(e);
  }
  await load();
}

export async function askName(title: string, value = "") {
  const r = await dialog({ title, fields: [{ name: "n", label: tr("Nome"), value, required: true }] });
  const n = r?.n.trim();
  if (n && (n.includes("/") || n === "." || n === "..")) {
    fail(tr("Il nome non può contenere /"));
    return null;
  }
  return n || null;
}

async function mkdir() {
  const dir = shown?.tab.path;
  const n = await askName(tr("Nuova cartella"));
  if (n && dir) await act("mkdir", { path: join(dir, n) });
}

async function mkfile() {
  const dir = shown?.tab.path;
  const n = await askName(tr("Nuovo file"));
  if (!n || !dir) return;
  if (entries.some((e) => e.name === n)) return fail(tr`${n} esiste già`);
  if (admin() && !(await sure(shown!.tab.session, tr`Modificare ${join(dir, n)} come amministratore?`))) return;
  await createFile(shown!.connId, join(dir, n)).catch(fail);
  await load();
}

async function rename(e: Entry) {
  const n = await askName(tr("Rinomina"), e.name);
  if (n && n !== e.name) await act("rename", { path: e.path, to: join(parent(e.path), n) });
}

async function chmod(e: Entry) {
  const r = await dialog({
    title: tr("Permessi"),
    message: e.path,
    fields: [{ name: "m", label: tr("Valore ottale"), value: (e.mode ?? 0o644).toString(8), required: true, hint: tr("Es. 644 per i file, 755 per cartelle ed eseguibili") }],
  });
  if (!r) return;
  if (!/^[0-7]{3,4}$/.test(r.m)) return fail(tr("Servono 3 o 4 cifre da 0 a 7"));
  await act("chmod", { path: e.path, mode: parseInt(r.m, 8) });
}

async function remove(items: Entry[]) {
  const what = items.length === 1 ? items[0].name : tr`${items.length} elementi`;
  const dirs = items.some((e) => e.isDir && !e.isLink) ? tr(" Le cartelle vengono eliminate con tutto il contenuto.") : "";
  if (!shown) return;
  const { tab, connId } = shown;
  if (!(await confirm(tr`Eliminare ${what}?`, tr`L'eliminazione dal server è definitiva.${dirs}`, tr("Elimina")))) return;
  if (isAdmin(connId) && !(await sure(tab.session, tr`Eliminare ${what} come amministratore?`))) return;
  for (const e of items) {
    try {
      await change(connId, "delete", { path: e.path });
    } catch (x) {
      fail(x);
      break;
    }
  }
  await load();
}

// ---- trasferimenti ----

/** Elenco breve per una finestra. */
export const some = (list: string[]) => list.slice(0, 12).join("\n") + (list.length > 12 ? `\n${tr`e altri ${list.length - 12}`}` : "");

/** Consenso a sovrascrivere file che questo server non sa sostituire in modo sicuro. */
export const askDirect = (paths: string[]) => confirm(
  tr("Sovrascrivere senza protezione?"),
  tr`Per questi file il server permette solo di scrivere sopra quello esistente. Se la linea cade a metà restano incompleti, e il contenuto di prima è perso.\n\n${some(paths)}`,
  tr("Sovrascrivi"),
);

/** Trasferimenti non ancora finiti, con le connessioni che usano. */
const running = new Map<string, (Tab | undefined)[]>();
export const transferCount = () => running.size;
/** La scheda ha un trasferimento a metà, forse fermo ad aspettare la linea. */
export const moving = (tab: Tab) => [...running.values()].some((l) => l.includes(tab));

/** Aspetta che la scheda si riconnetta. */
async function lineBack(tab: Tab, dead: string, stopped: () => boolean) {
  for (const since = Date.now(); !stopped() && inUse(tab); await new Promise((ok) => setTimeout(ok, 500))) {
    if (tab.connected && tab.connId !== dead) return true;
    // I terminali vanno ma i file non rispondono: riconnettere da soli chiuderebbe i programmi aperti.
    if (tab.live && tab.connId === dead && Date.now() - since > 120_000) break;
  }
  return false;
}

const what = (cross: boolean): [string, string][] => [["replace", tr("Sostituisci")], ["newer", cross ? tr("Sostituisci solo se quello da copiare è più recente") : tr("Sostituisci solo se il mio è più recente")], ["both", tr("Tieni entrambi, con un altro nome")], ["skip", tr("Salta")]];

/** Cosa fare dei file che sul server ci sono già; `null` se si rinuncia. `into`: nome del server, copiando tra due. */
async function askExisting(list: Clash[], into?: string) {
  const when = (t: number | null) => (t ? new Date(t * 1000).toLocaleString(locale, { dateStyle: "medium", timeStyle: "short" }) : "?");
  const each: Record<string, string> = {};
  for (const [i, c] of list.entries()) {
    const left = list.length - i - 1;
    const r = await dialog({
      title: tr("Il file esiste già"),
      message: tr`${into ? `${into}: ${c.path}` : c.path}\n\nDa copiare: ${bytes(c.size)}, ${when(c.mtime)}\nSul server: ${bytes(c.oldSize)}, ${when(c.oldMtime)}`,
      fields: [
        { name: "what", label: tr("Che cosa fare"), type: "select", value: "replace", options: what(!!into) },
        ...(left ? [{ name: "all", label: tr`Fai lo stesso per gli altri (${left})`, type: "checkbox" as const, value: "1" }] : []),
      ],
      ok: tr("Continua"),
      danger: true,
    });
    if (!r) return null;
    each[c.path] = r.what;
    if (r.all) return { each, rest: r.what };
  }
  return { each };
}

const STATES = { waiting: tr("In attesa"), copying: tr("In copia"), done: tr("Copiato"), skipped: tr("Saltato"), failed: tr("Non riuscito") };

/** Stato di ogni file, aggiornato finché la finestra è aperta. */
function details(id: string, name: string) {
  const list = h("div", { className: "list sync-list", tabIndex: 0 });
  const paint = async () => {
    const files = await invoke<{ path: string; size: number; state: keyof typeof STATES; reason: string }[]>("transfer_files", { id });
    // A copia finita resta l'ultimo stato visto.
    if (!files.length) return;
    const at = list.scrollTop;
    list.replaceChildren(...files.map((f) => h("div", { className: "row", title: f.path },
      h("span", { className: "name" }, f.reason ? `${f.path}: ${engine(f.reason)}` : f.path), h("small", {}, STATES[f.state]), h("small", {}, bytes(f.size)))));
    list.scrollTop = at;
  };
  const close = h("button", { type: "button", onclick: () => d.close() }, tr("Chiudi"));
  const d = h("dialog", { className: "sync" }, h("h2", {}, name), h("p", {}, tr("Prima i file non riusciti e quelli in copia. Se sono tanti si vedono i primi 500.")), list, h("menu", {}, close));
  const timer = setInterval(() => void paint().catch(() => {}), 1000);
  d.onclose = () => { clearInterval(timer); d.remove(); };
  document.body.append(d);
  d.showModal();
  void paint().catch(fail);
}

/**
 * Segue un trasferimento fino in fondo: avanzamento, pausa, domande, cadute della linea.
 * `start` lo comincia; `null` se non è arrivato alla fine. `quiet`: niente finestre alla fine.
 * `from`: il server da cui si legge, copiando tra due.
 */
export async function follow(tab: Tab, name: string, start: (id: string, onProgress: Channel<Progress>) => Promise<Report>, quiet = false, from?: Tab): Promise<Report | null> {
  const id = uid();
  let stopped = false;
  let held = false;
  /** Da qui si misura la velocità: riparte dopo una pausa o una caduta. */
  let since: { done: number; at: number } | null = null;
  const meter = h("progress", { max: 1 });
  const info = h("small", { role: "status" }, tr("Preparazione…"));
  const pause = iconButton("pause", tr("Metti in pausa"), () => {
    held = !held;
    since = null;
    void invoke("transfer_pause", { id, on: held });
    pause.replaceChildren(icon(held ? "play" : "pause"));
    pause.title = held ? tr("Riprendi") : tr("Metti in pausa");
    pause.setAttribute("aria-label", pause.title);
    info.textContent = held ? tr("In pausa") : tr("Preparazione…");
  });
  const row = h("div", { className: "transfer" },
    h("span", { className: "name", title: name }, name),
    h("span", { className: "acts" },
      iconButton("info", tr("Stato dei file"), () => details(id, name)), pause,
      iconButton("close", tr("Annulla trasferimento"), () => { stopped = true; void invoke("transfer_cancel", { id }); })),
    meter, info);
  document.getElementById("transfers")!.append(row);
  const onProgress = new Channel<Progress>();
  onProgress.onmessage = (p) => {
    meter.value = p.total ? p.done / p.total : 1;
    if (held) return;
    const now = performance.now();
    since ??= { done: p.done, at: now };
    const speed = Math.max(0, p.done - since.done) / Math.max(0.5, (now - since.at) / 1000);
    info.textContent = `${p.files > 1 ? tr`${p.copied} di ${p.files} file, ` : ""}${tr`${bytes(p.done)} di ${bytes(p.total)}, ${bytes(speed)}/s`}`;
  };
  running.set(id, [tab, from]);
  try {
    await invoke("transfer_speed", { max: settings.maxSpeed * 1024 });
    let next = () => start(id, onProgress);
    const again = (answer: object) => () => invoke<Report>("sftp_transfer", { connId: tab.connId, from: from?.connId ?? null, id, order: null, answer, onProgress });
    for (;;) {
      since = null;
      const [used, usedFrom] = [tab.connId, from?.connId ?? ""];
      const r = await next();
      // Annullato proprio mentre finiva: se manca ancora qualcosa ci si ferma qui.
      if (stopped && (r.lost || r.clash.length || r.ask.length)) throw "Trasferimento annullato";
      if (r.lost) {
        info.textContent = tr("Linea caduta: riprende da solo appena torna la connessione");
        if (!(await (from && r.lostFrom ? lineBack(from, usedFrom, () => stopped) : lineBack(tab, used, () => stopped)))) throw stopped ? "Trasferimento annullato" : tr("Trasferimento interrotto: la connessione non è tornata");
        info.textContent = held ? tr("In pausa") : tr("Controllo quello che c'è già…");
        next = again({});
      } else if (r.clash.length) {
        const answer = await askExisting(r.clash, from && titleOf(tab));
        if (!answer) return null;
        next = again(answer);
      } else if (r.ask.length && (await askDirect(r.ask))) next = again({ direct: r.ask });
      else if (!r.late) return null;
      else if (r.failed.length && !quiet) {
        const retry = await dialog({
          title: tr("Alcuni file non sono stati copiati"),
          message: tr`Copiati: ${r.copied}. Non riusciti: ${r.failed.length}.\n\n${some(r.failed.map((f) => `${f.path}: ${engine(f.reason)}`))}`,
          ok: tr("Riprova"), cancel: tr("Chiudi"),
        });
        if (!retry) return r;
        next = again({ retry: true });
      } else return r;
    }
  } catch (e) {
    fail(e);
    return null;
  } finally {
    running.delete(id);
    row.remove();
    void invoke("transfer_end", { connId: tab.connId, id }).catch(() => {});
  }
}

const titleOf = (t: Tab) => (t.session ? label(t.session) : t.title);

/** Copia da un server a un altro: i dati passano da qui senza essere salvati. */
export const between = (from: Tab, to: Tab, paths: string[], dest: string) => transfer(to.connId, true, paths, dest, false, from);

/** Trasferisce con avanzamento e annullamento; `null` se non è riuscito. */
export async function transfer(connId: string, upload: boolean, paths: string[], dest: string, quiet = false, from?: Tab): Promise<Report | null> {
  const tab = tabOf(connId);
  if (!paths.length || !tab) return null;
  const name = paths.length === 1 ? baseName(paths[0]) : tr`${paths.length} elementi`;
  const r = await follow(tab, from ? `${titleOf(from)} → ${titleOf(tab)}: ${name}` : `${upload ? "↑" : "↓"} ${name}`, (id, onProgress) =>
    invoke("sftp_transfer", { connId, from: from?.connId ?? null, id, order: { upload, paths, dest, keep: settings.keepMeta }, answer: {}, onProgress }), quiet, from);
  if (!r) return null;
  const { missed, renamed } = r;
  const skipped = r.skipped ? tr` ${r.skipped} elementi saltati (link o file speciali).` : "";
  const kept = r.kept ? tr` Lasciati com'erano: ${r.kept}.` : "";
  const other = renamed.length === 1 ? tr` ${baseName(renamed[0][0])} è stato salvato come ${renamed[0][1]}.` : renamed.length ? tr` ${renamed.length} elementi salvati con un altro nome.` : "";
  if (quiet && r.failed.length) fail(tr`Non copiati:\n${some(r.failed.map((f) => `${f.path}: ${engine(f.reason)}`))}`);
  // Una cartella vuota è riuscita anche se non c'erano file da copiare.
  if ((!quiet || skipped || other) && (r.copied || !(r.failed.length || missed.length || r.ask.length))) toast(tr`${from ? tr("Copiato") : upload ? tr("Caricato") : tr("Scaricato")} in ${from ? `${titleOf(tab)}, ` : ""}${baseName(dest) || dest}: ${name}, ${bytes(r.done)}.${skipped}${kept}${other}`);
  if (missed.length) fail(tr`Non copiati, perché nel frattempo sono apparsi sul server:\n${some(missed)}`);
  // Trascinando fuori dalla finestra un avviso da chiudere sarebbe d'intralcio.
  if (!quiet && renamed.length > 1) void dialog({
    title: tr("Alcuni nomi sono cambiati"),
    message: tr`Su questo computer quei nomi erano già usati o non sono ammessi:\n\n${some(renamed.map(([a, b]) => `${a} → ${b}`))}`,
    cancel: tr("Chiudi"),
  });
  return r;
}

async function download(paths: string[]) {
  const dest = await open({ directory: true, title: tr("Scarica in") });
  if (dest && shown) await transfer(shown.connId, false, paths, dest);
}

async function pickUpload(directory: boolean) {
  const p = await open({ multiple: true, directory, title: tr("Carica sul server") });
  if (p) await upload(p);
}

export const hover = (x?: number, y?: number) => mark(list, entries, x, y);

export async function upload(paths: string[], x = -1, y = -1) {
  if (isOwnCopy(paths)) return;
  if (!shown) return;
  const { tab, connId } = shown;
  if (isAdmin(connId)) return fail(tr("I trasferimenti usano il tuo utente: esci dalla modalità amministratore per caricare."));
  if (!tab.path) return fail(tr("Attendi che la cartella del server sia caricata"));
  const dest = folderAt(list, entries, x, y)?.folder?.path ?? tab.path;
  // Se un file c'è già lo chiede la coda, anche dentro le cartelle.
  await transfer(connId, true, paths, dest);
  if (shown?.tab === tab && tab.path === dest) await load();
}

export const canDrop = () => !!shown && root.isConnected;

// ---- editor esterno ----

/** Apre il file nell'editor dell'utente e ricarica sul server ogni salvataggio. */
export async function editOutside(connId: string, path: string, onSaved: () => void) {
  const id = uid();
  const info = h("small", {}, tr("Apertura…"));
  /** Chiuso dall'utente, non dalla connessione. */
  let mine = false;
  const force = h("button", { type: "button", hidden: true }, tr("Sostituisci sul server"));
  force.onclick = () => {
    force.hidden = true;
    void invoke("edit_force", { id });
  };
  const row = h("div", { className: "transfer" },
    h("span", { className: "name", title: path }, `✎ ${baseName(path)}`),
    iconButton("close", tr("Smetti di seguire il file"), () => { mine = true; void invoke("transfer_cancel", { id }); }),
    info, force);
  document.getElementById("transfers")!.append(row);
  const onEvent = new Channel<{ state: "open" | "saved" | "conflict" | "gone" | "direct" | "error" | "closed"; detail: string }>();
  onEvent.onmessage = ({ state, detail }) => {
    force.hidden = !["conflict", "gone", "direct", "error"].includes(state);
    force.textContent = state === "gone" ? tr("Crea di nuovo") : state === "direct" ? tr("Sovrascrivi") : state === "error" ? tr("Riprova") : tr("Sostituisci sul server");
    if (state === "open") info.textContent = tr("Ogni salvataggio va sul server");
    else if (state === "saved") {
      info.textContent = tr`Salvato sul server alle ${new Date().toLocaleTimeString(locale)}`;
      onSaved();
    } else if (state === "conflict" || state === "gone" || state === "direct") {
      info.textContent = tr`${engine(detail)}. La tua versione non è stata inviata.`;
      toast(`${baseName(path)}: ${engine(detail)}`, true);
    } else if (detail) {
      info.textContent = engine(detail);
      fail(detail);
    } else if (!mine) fail(tr`${baseName(path)} non è più collegato al server: i prossimi salvataggi restano su questo computer.`);
  };
  try {
    await invoke("edit_external", { connId, id, path, editor: settings.editor, onEvent });
  } catch (e) {
    fail(e);
  } finally {
    row.remove();
  }
}

// ---- editor ----

/** Crea un file vuoto, solo se il nome è libero. */
export async function createFile(connId: string, path: string) {
  const r = await invoke<Saved>(isAdmin(connId) ? "admin_write_text" : "sftp_write_text", { connId, path, text: "", encoding: "utf-8", base: "", mode: null, direct: false });
  if (r.state === "exists") throw tr`${baseName(path)} esiste già`;
}

export interface Saved {
  state: "saved" | "changed" | "gone" | "exists" | "direct";
  mark: string;
  text: string | null;
}

/** Il file sul server non è più quello aperto: mostra le differenze e chiede cosa fare. */
export function clash(path: string, theirs: string | null, mine: string, gone: boolean): Promise<"" | "other" | "reload" | "force"> {
  return new Promise((resolve) => {
    const d = theirs === null ? null : diff(theirs.replace(/\r\n/g, "\n").split("\n"), mine.split("\n"));
    const end = (value: string) => () => w.close(value);
    const back = h("button", { type: "button", onclick: end("") }, tr("Torna al testo"));
    const w = h("dialog", { className: "compare" },
      h("h2", {}, gone ? tr("Il file non è più sul server") : tr("Il file sul server non è più quello che avevi aperto")),
      h("code", {}, path),
      h("p", { className: "summary" }, gone ? tr("È stato eliminato o rinominato. Il tuo testo non è stato salvato.")
        : d ? tr("Il tuo testo non è stato salvato. In rosso le righe che ci sono solo sul server, in verde quelle che ci sono solo nel tuo testo.")
        : tr("Il tuo testo non è stato salvato. Le differenze non si possono mostrare: il file è troppo lungo o non è più un testo.")),
      gone ? null : h("div", { className: "lines", tabIndex: 0 }, ...(d ? diffRows(d) : [])),
      h("menu", {}, back,
        h("button", { type: "button", onclick: end("other") }, tr("Salva con un altro nome…")),
        gone ? null : h("button", { type: "button", onclick: end("reload") }, tr("Scarta il mio e ricarica")),
        h("button", { type: "button", className: "danger", onclick: end("force") }, gone ? tr("Crea di nuovo") : tr("Salva comunque"))));
    if (gone) w.style.height = "auto";
    w.onclose = () => { w.remove(); resolve(w.returnValue as "" | "other" | "reload" | "force"); };
    document.body.append(w);
    w.showModal();
    back.focus();
  });
}

/** Apre il file in una scheda, con la riga `line` selezionata. L'editor si carica solo ora. */
export async function edit(tab: Tab, path: string, onSaved: () => void, line = 0, admin = false) {
  await (await import("./code")).openFile(tab, path, onSaved, line, admin);
}
