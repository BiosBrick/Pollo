// Gestore file a due pannelli: a sinistra questo computer, a destra il server.
import { invoke } from "@tauri-apps/api/core";
import { address, bytes, explain, isMac, type Entry, type Session } from "./api";
import { dragEntries, folderAt, isOwnCopy, mark } from "./drag";
import { edit, editOutside, transfer, uploadTo } from "./files";
import { openPalette } from "./palette";
import { settings } from "./settings";
import { syncDialog } from "./sync";
import { openers, openExtra, type Tab, type View } from "./terminal";
import { confirm, dialog, fail, h, icon, iconButton, menu, toast, type MenuItem } from "./ui";
import { locale, tr } from "./i18n";

interface Listing {
  path: string;
  parent?: string | null;
  entries: Entry[];
}

const remoteJoin = (d: string, n: string) => (d.endsWith("/") ? d + n : `${d}/${n}`);
const remoteParent = (p: string) => (p === "/" ? null : p.replace(/\/[^/]*\/?$/, "") || "/");

/** Un elenco di file con selezione, ordinamento e filtro. */
class Side {
  path = "";
  all: Entry[] = [];
  private up: string | null = null;
  private shown: Entry[] = [];
  private selected = new Set<string>();
  private anchor = 0;
  private request = 0;
  private order: "name" | "size" | "mtime" = "name";
  private back = false;
  private input = h("input", { spellcheck: false });
  private filter = h("input", { type: "search", placeholder: tr("Filtra"), className: "filter" });
  private heads = h("div", { className: "row heads" });
  list = h("div", { className: "list", tabIndex: 0, role: "listbox", "aria-multiselectable": "true" });
  private more = iconButton("more", tr("Altre azioni sui file selezionati"), (e) => menu(e, this.onMenu(this.picked)));
  private foot = h("small", { className: "foot" });
  el: HTMLElement;
  onOpen: (e: Entry) => void = () => {};
  /** Senza `dest` vale la cartella aperta nell'altro pannello. */
  onSend: (dest?: string) => void = () => {};
  /** Solo per i file di un server. */
  connId?: () => string;
  onMenu: (picked: Entry[]) => MenuItem[] = () => [];
  onKey: (key: string, picked: Entry[]) => boolean = () => false;
  onSelect: () => void = () => {};
  /** L'altro pannello, dove si possono trascinare i file. */
  other?: Side;

  constructor(title: string, private read: (path: string) => Promise<Listing>, ...extra: Node[]) {
    this.input.setAttribute("aria-label", tr`Percorso: ${title}`);
    this.filter.setAttribute("aria-label", tr`Filtra: ${title}`);
    this.list.setAttribute("aria-label", title);
    this.input.onkeydown = (e) => { if (e.key === "Enter") void this.load(this.input.value.trim()); };
    this.filter.oninput = () => this.render();
    this.list.onkeydown = (e) => this.key(e);
    this.el = h(
      "section",
      { className: "side" },
      h("div", { className: "bar" }, h("strong", { className: "name grow" }, title), this.filter, ...extra, this.more),
      h("div", { className: "bar" },
        iconButton("up", tr("Cartella superiore"), () => this.goUp()),
        this.input,
        iconButton("refresh", tr("Aggiorna"), () => void this.load())),
      this.heads, this.list, this.foot,
    );
  }

  get picked() {
    return this.shown.filter((e) => this.selected.has(e.path));
  }

  goUp() {
    if (this.up) void this.load(this.up);
  }

  async load(path = this.path): Promise<boolean> {
    const mine = ++this.request;
    this.list.classList.add("busy");
    try {
      const r = await this.read(path);
      if (mine !== this.request) return false;
      const moved = r.path !== this.path;
      this.path = r.path;
      this.up = r.parent ?? null;
      this.all = r.entries;
      this.selected.clear();
      this.anchor = 0;
      if (moved) this.filter.value = "";
      this.render();
      if (moved) this.list.scrollTop = 0;
      return true;
    } catch (e) {
      if (mine === this.request) fail(explain(e));
      return false;
    } finally {
      if (mine === this.request) {
        this.input.value = this.path;
        this.list.classList.remove("busy");
      }
    }
  }

  private render() {
    const q = this.filter.value.trim().toLowerCase();
    const by = {
      name: (a: Entry, b: Entry) => a.name.localeCompare(b.name, undefined, { numeric: true }),
      size: (a: Entry, b: Entry) => a.size - b.size,
      mtime: (a: Entry, b: Entry) => (a.mtime ?? 0) - (b.mtime ?? 0),
    }[this.order];
    this.shown = this.all
      .filter((e) => e.name.toLowerCase().includes(q))
      // Le cartelle restano in cima con qualunque ordine.
      .sort((a, b) => +b.isDir - +a.isDir || (this.back ? -1 : 1) * by(a, b));
    const head = (key: typeof this.order, text: string) =>
      h("button", {
        type: "button", className: key,
        onclick: () => { this.back = this.order === key && !this.back; this.order = key; this.render(); },
      }, `${text}${this.order === key ? (this.back ? " ↓" : " ↑") : ""}`);
    this.heads.replaceChildren(head("name", tr("Nome")), head("size", tr("Dimensione")), head("mtime", tr("Modificato")));
    const fmt = new Intl.DateTimeFormat(locale, { day: "2-digit", month: "short", year: "2-digit", hour: "2-digit", minute: "2-digit" });
    this.list.replaceChildren(
      ...this.shown.map((e, i) => {
        const row = h("div", { className: "row", role: "option", title: e.perms ? `${e.path}\n${e.perms}` : e.path },
          icon(e.isDir ? "folder" : "file"),
          h("span", { className: e.isLink ? "name link" : "name" }, e.name),
          h("small", { className: "size" }, e.isDir ? "" : bytes(e.size)),
          h("small", { className: "mtime" }, e.mtime ? fmt.format(e.mtime * 1000) : ""));
        row.onclick = (ev) => this.select(i, ev);
        row.onpointerdown = (ev) => this.grab(ev, i);
        row.ondblclick = () => this.open(e);
        row.oncontextmenu = (ev) => {
          if (!this.selected.has(e.path)) this.select(i);
          menu(ev, this.onMenu(this.picked));
        };
        return row;
      }),
    );
    if (!this.shown.length) this.list.append(h("p", { className: "empty" }, q ? tr("Nessun file corrisponde al filtro.") : tr("Cartella vuota.")));
    this.paint();
  }

  private paint() {
    this.shown.forEach((e, i) => this.list.children[i]?.setAttribute("aria-selected", String(this.selected.has(e.path))));
    const p = this.picked;
    const size = p.reduce((n, e) => n + (e.isDir ? 0 : e.size), 0);
    this.foot.textContent = p.length ? tr`${p.length} selezionati, ${bytes(size)}` : tr`${this.shown.length} elementi`;
    this.more.disabled = !p.length;
    this.onSelect();
  }

  private select(i: number, ev?: MouseEvent) {
    if (ev?.shiftKey) {
      this.selected = new Set(this.shown.slice(Math.min(i, this.anchor), Math.max(i, this.anchor) + 1).map((e) => e.path));
    } else {
      const p = this.shown[i].path;
      if (ev && (isMac ? ev.metaKey : ev.ctrlKey)) this.selected.has(p) ? this.selected.delete(p) : this.selected.add(p);
      else this.selected = new Set([p]);
      this.anchor = i;
    }
    this.paint();
  }

  /** Cartella su cui cadono i file in quel punto; `undefined` se è fuori dall'elenco. */
  destAt(x: number, y: number): string | undefined {
    const to = folderAt(this.list, this.shown, x, y);
    return to ? to.folder?.path ?? this.path : undefined;
  }

  mark(x?: number, y?: number) {
    mark(this.list, this.shown, x, y);
  }

  private grab(start: PointerEvent, i: number) {
    dragEntries(start, {
      connId: this.connId?.(),
      begin: () => {
        if (!this.selected.has(this.shown[i]?.path)) this.select(i);
        return this.picked;
      },
      over: (x, y) => this.other?.mark(x, y),
      clear: () => this.other?.mark(),
      drop: (x, y) => {
        const dest = this.other?.destAt(x, y);
        if (dest !== undefined) this.onSend(dest);
      },
    });
  }

  private open(e: Entry) {
    if (e.isDir) void this.load(e.path);
    else this.onOpen(e);
  }

  private key(e: KeyboardEvent) {
    const p = this.picked;
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      if (this.shown.length) {
        const at = p.length ? this.anchor + (e.key === "ArrowDown" ? 1 : -1) : 0;
        this.select(Math.min(this.shown.length - 1, Math.max(0, at)));
        this.list.children[this.anchor].scrollIntoView({ block: "nearest" });
      }
    } else if (e.key === "Enter" && p.length === 1) this.open(p[0]);
    else if (e.key === "Backspace") this.goUp();
    else if (e.key === "F5") this.onSend();
    else if (e.key === "a" && (isMac ? e.metaKey : e.ctrlKey)) {
      this.selected = new Set(this.shown.map((x) => x.path));
      this.paint();
    } else if (!this.onKey(e.key, p)) return;
    e.preventDefault();
  }
}

function commander(tab: Tab): View {
  let running = 0;
  let disposed = false;
  const local = new Side(tr("Questo computer"), (path) => invoke<Listing>("local_list", { path }));
  const again = h("button", { type: "button", hidden: true, onclick: () => void connect(true) }, tr("Riconnetti"));
  const more = iconButton("plus", tr("Nuovo"), (e) => menu(e, [[tr("Nuova cartella…"), mkdir], [tr("Nuovo file…"), mkfile]]));
  const find = iconButton("search", tr("Cerca nelle sottocartelle"), () => void search().catch(fail));
  const remote = new Side("Server", async (path) => {
    const r = await invoke<Listing>("sftp_list", { connId: tab.connId, path });
    return { ...r, parent: remoteParent(r.path) };
  }, find, more, again);
  local.other = remote;
  remote.other = local;
  const status = h("p", { className: "center-note", role: "status" });
  const send = h("button", { type: "button", className: "primary" }, tr("Carica →"));
  const both = h("button", { type: "button", onclick: () => syncDialog(tab.connId, address(tab.session!), local.path, remote.path, tab.session?.env === "prod", (up) => void (up ? remote : local).load()) }, tr("Sincronizza…"));
  const get = h("button", { type: "button", className: "primary" }, tr("← Scarica"));
  const buttons = () => {
    both.disabled = !tab.connected || !local.path || !remote.path;
    send.disabled = !local.picked.length || !tab.connected || !remote.path;
    more.disabled = find.disabled = !remote.path;
    get.disabled = !remote.picked.length || !tab.connected;
  };

  async function busy(job: () => Promise<unknown>) {
    running++;
    view.busy = true;
    try {
      await job();
    } catch (e) {
      fail(explain(e));
    } finally {
      view.busy = --running > 0;
    }
  }

  const put = (paths: string[], into?: string) => busy(async () => {
    if (!paths.length || !tab.connected) return;
    // Senza una cartella già letta il file finirebbe nella radice del server.
    if (!remote.path) return fail(tr("Attendi che la cartella del server sia caricata"));
    const dest = into || remote.path;
    const there = dest === remote.path ? remote.all : (await invoke<Listing>("sftp_list", { connId: tab.connId, path: dest })).entries;
    await uploadTo(tab.connId, paths, dest, there.map((e) => e.name));
    if (remote.path === dest) await remote.load();
  });

  const fetchAll = (into?: string) => busy(async () => {
    const items = remote.picked;
    if (!items.length) return;
    const dest = into || local.path;
    // Chi ha già lo stesso nome non viene toccato: si salva una copia "nome (1)".
    await transfer(tab.connId, false, items.map((e) => e.path), dest);
    if (local.path === dest) await local.load();
  });

  async function name(title: string, value = "") {
    const r = await dialog({ title, fields: [{ name: "n", label: tr("Nome"), value, required: true }] });
    const n = r?.n.trim();
    if (n && (n.includes("/") || n === "." || n === "..")) return fail(tr("Il nome non può contenere /")), null;
    return n || null;
  }
  async function act(cmd: string, args: object) {
    await invoke(cmd, { connId: tab.connId, ...args }).catch(fail);
    await remote.load();
  }
  async function search() {
    const dir = remote.path;
    const r = await dialog({ title: tr("Cerca nelle sottocartelle"), message: dir, ok: tr("Cerca"), fields: [{ name: "q", label: tr("Parte del nome"), required: true }] });
    if (!r) return;
    toast(tr("Ricerca in corso…"));
    const found = await invoke<string[]>("server_find", { connId: tab.connId, path: dir, text: r.q });
    if (!found.length) return toast(tr`Nessun file contiene "${r.q}" nel nome`);
    openPalette(
      found.map((p) => ({ title: p.slice(dir === "/" ? 1 : dir.length + 1) || p, run: () => remote.load(remoteParent(p) ?? "/") })),
      undefined, tr`${found.length === 1 ? tr("1 risultato") : tr`${found.length === 500 ? tr("Primi 500") : found.length} risultati`}. Scrivi per filtrare, Invio per aprire la cartella`);
  }
  async function mkdir() {
    const dir = remote.path;
    if (!dir) return;
    const n = await name(tr("Nuova cartella"));
    if (n) await act("sftp_mkdir", { path: remoteJoin(dir, n) });
  }
  async function mkfile() {
    const dir = remote.path;
    if (!dir) return;
    const taken = new Set(remote.all.map((e) => e.name));
    const n = await name(tr("Nuovo file"));
    if (!n) return;
    if (taken.has(n)) return fail(tr`${n} esiste già`);
    await act("sftp_write_text", { path: remoteJoin(dir, n), text: "" });
  }
  async function rename(e: Entry) {
    const n = await name(tr("Rinomina"), e.name);
    if (n && n !== e.name) await act("sftp_rename", { from: e.path, to: remoteJoin(remoteParent(e.path) ?? "/", n) });
  }
  async function remove(items: Entry[]) {
    const what = items.length === 1 ? items[0].name : tr`${items.length} elementi`;
    const dirs = items.some((e) => e.isDir && !e.isLink) ? tr(" Le cartelle vengono eliminate con tutto il contenuto.") : "";
    const prod = tab.session?.env === "prod" ? tr("\n\nAttenzione: questo server è in produzione.") : "";
    if (!(await confirm(tr`Eliminare ${what}?`, tr`L'eliminazione dal server è definitiva.${dirs}${prod}`, tr("Elimina")))) return;
    for (const e of items) {
      try {
        await invoke("sftp_delete", { connId: tab.connId, path: e.path });
      } catch (x) {
        fail(x);
        break;
      }
    }
    await remote.load();
  }

  // Un doppio clic non carica: sarebbe troppo facile farlo per sbaglio.
  local.onSend = (dest) => void put(local.picked.map((e) => e.path), dest);
  remote.connId = () => tab.connId;
  local.onMenu = (p) => [[tr("Carica sul server"), () => put(p.map((e) => e.path))]];
  local.onSelect = remote.onSelect = buttons;
  remote.onOpen = (e) => void edit(tab.connId, e.path, () => void remote.load()).catch(fail);
  remote.onSend = (dest) => void fetchAll(dest);
  remote.onMenu = (p) => [
    [tr("Scarica su questo computer"), () => fetchAll()],
    ...(p.length === 1
      ? ([
          ...(p[0].isDir ? [] : [[tr("Modifica"), () => remote.onOpen(p[0])], [tr("Modifica con il tuo editor"), () => busy(() => editOutside(tab.connId, p[0].path, () => void remote.load()))]] as MenuItem[]),
          [tr("Rinomina…"), () => rename(p[0])],
        ] as MenuItem[])
      : []),
    null,
    [tr("Elimina…"), () => remove(p)],
  ];
  remote.onKey = (key, p) => {
    if (key === "Delete" && p.length) void remove(p);
    else if (key === "F2" && p.length === 1) void rename(p[0]);
    else if (key === "F7") void mkdir();
    else return false;
    return true;
  };
  send.onclick = () => local.onSend();
  get.onclick = () => remote.onSend();

  async function connect(force = false) {
    again.hidden = true;
    status.textContent = tr("Connessione in corso…");
    try {
      await tab.connect(force);
      view.live = true;
      status.textContent = tr`Connesso a ${address(tab.session!)}`;
      await remote.load(remote.path);
    } catch (e) {
      view.live = false;
      status.textContent = explain(e);
    }
    again.hidden = false;
    buttons();
    tab.changed();
  }

  const view: View = {
    el: h("div", { className: "view commander" },
      status,
      h("div", { className: "sides" }, local.el, h("div", { className: "between" }, send, get, both), remote.el)),
    live: false,
    start: () => {
      void local.load(localStorage.localPath ?? "").then((ok) => ok || local.load(""));
      void connect();
      buttons();
    },
    focus: () => (tab.connected ? remote : local).list.focus(),
    hover: (x, y) => remote.mark(x, y),
    drop: (paths, x, y) => {
      const here = local.destAt(x, y);
      // File del server usciti dalla finestra e poi rientrati.
      if (isOwnCopy(paths)) return void (here !== undefined && fetchAll(here));
      if (here !== undefined) return toast(tr("Per caricarli, rilascia i file sul pannello Server."));
      void put(paths, remote.destAt(x, y));
    },
    lost: () => {
      view.live = false;
      status.textContent = settings.reconnect ? tr("Connessione interrotta. Riconnessione…") : tr("Connessione interrotta.");
      tab.changed();
      if (settings.reconnect) setTimeout(() => { if (!disposed && !view.live) void connect(true); }, 2000);
    },
    dispose: () => { disposed = true; localStorage.localPath = local.path; },
  };
  return view;
}

export const openFiles = (s: Session) => openExtra(s, "File", commander);
openers.files = openFiles;
