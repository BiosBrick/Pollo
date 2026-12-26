// Gestore file a due pannelli: ognuno mostra questo computer o un server. Si parte con il computer a sinistra.
import { point } from "./access";
import { invoke } from "@tauri-apps/api/core";
import { adminHooks, banner, enter, isAdmin, leave, sure } from "./admin";
import { address, bytes, explain, isMac, label, PLACES, type Entry, type Session } from "./api";
import { envOf } from "./defaults";
import { dragEntries, folderAt, isOwnCopy, mark } from "./drag";
import { between, change, createFile, edit, editOutside, moving, past, transfer } from "./files";
import { openPalette } from "./palette";
import { Rows } from "./rows";
import { allSessions } from "./sessions";
import { settings } from "./settings";
import { arrow, choices, keyOf } from "./sides";
import { syncDialog } from "./sync";
import { closeHooks, guests, inUse, openers, openExtra, PERSONAL, Tab, tabs, viewFor, type View } from "./terminal";
import { confirm, dialog, fail, h, helpButton, icon, iconButton, menu, toast, type MenuItem } from "./ui";
import { locale, tr } from "./i18n";

/** Uno solo: crearlo a ogni confronto rende lentissime le cartelle grandi. */
const names = new Intl.Collator(undefined, { numeric: true });

interface Listing {
  path: string;
  parent?: string | null;
  entries: Entry[];
}

const remoteJoin = (d: string, n: string) => (d.endsWith("/") ? d + n : `${d}/${n}`);
const remoteParent = (p: string) => (p === "/" ? null : p.replace(/\/[^/]*\/?$/, "") || "/");

/** Un elenco di file con selezione, ordinamento e filtro. */
class Side {
  /** Il server mostrato; `null` è questo computer. */
  tab: Tab | null = null;
  path = "";
  all: Entry[] = [];
  private up: string | null = null;
  private shown: Entry[] = [];
  private selected = new Set<string>();
  private anchor = 0;
  /** Voce su cui si trova la tastiera. */
  private cursor = 0;
  private request = 0;
  private order: "name" | "size" | "mtime" = "name";
  private back = false;
  private input = h("input", { spellcheck: false });
  private filter = h("input", { type: "search", placeholder: tr("Filtra"), className: "filter" });
  private heads = h("div", { className: "row heads" });
  list = h("div", { className: "list", tabIndex: 0, role: "listbox", "aria-multiselectable": "true" });
  private rows = new Rows(this.list);
  private more = iconButton("more", tr("Altre azioni sui file selezionati"), (e) => menu(e, this.onMenu(this.picked)));
  private foot = h("small", { className: "foot" });
  el: HTMLElement;
  onOpen: (e: Entry) => void = () => {};
  /** Senza `dest` vale la cartella aperta nell'altro pannello. */
  onSend: (dest?: string) => void = () => {};
  onMenu: (picked: Entry[]) => MenuItem[] = () => [];
  onKey: (key: string, picked: Entry[]) => boolean = () => false;
  onSelect: () => void = () => {};
  /** L'altro pannello, dove si possono trascinare i file. */
  other?: Side;
  /** Ultimo pannello da cui si è trascinato: serve se i file escono dalla finestra e rientrano. */
  static dragged?: Side;

  constructor(title: Node, private read: (path: string) => Promise<Listing>, ...extra: Node[]) {
    this.input.onkeydown = (e) => { if (e.key === "Enter") void this.load(this.input.value.trim()); };
    this.filter.oninput = () => this.render();
    this.list.onkeydown = (e) => this.key(e);
    this.el = h(
      "section",
      { className: "side" },
      h("div", { className: "bar" }, title, this.filter, ...extra, this.more),
      h("div", { className: "bar" },
        iconButton("up", tr("Cartella superiore"), () => this.goUp()),
        this.input,
        iconButton("refresh", tr("Aggiorna"), () => void this.load())),
      this.heads, this.list, this.foot,
    );
  }

  /** Cambia posto: l'elenco di prima non deve sembrare di quello nuovo. */
  become(tab: Tab | null, path: string) {
    this.request++;
    this.tab = tab;
    const title = this.name;
    this.input.setAttribute("aria-label", tr`Percorso: ${title}`);
    this.filter.setAttribute("aria-label", tr`Filtra: ${title}`);
    this.list.setAttribute("aria-label", title);
    this.el.classList.toggle("server", !!tab);
    this.path = this.input.value = path;
    this.up = null;
    this.all = [];
    this.selected.clear();
    this.filter.value = "";
    this.list.classList.remove("busy");
    this.render();
  }

  get name() {
    return this.tab ? label(this.tab.session!) : tr("Questo computer");
  }

  get picked() {
    return this.shown.filter((e) => this.selected.has(e.path));
  }

  goUp() {
    if (this.up) void this.load(this.up);
  }

  /** `false` se la cartella chiesta non si può leggere. */
  async load(path = this.path): Promise<boolean> {
    const mine = ++this.request;
    this.list.classList.add("busy");
    try {
      const r = await this.read(path);
      if (mine !== this.request) return true;
      const moved = r.path !== this.path;
      this.path = r.path;
      this.up = r.parent ?? null;
      this.all = r.entries;
      this.selected.clear();
      this.anchor = this.cursor = 0;
      if (moved) this.filter.value = "";
      this.render();
      if (moved) this.list.scrollTop = 0;
      return true;
    } catch (e) {
      if (mine !== this.request) return true;
      fail(explain(e));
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
      name: (a: Entry, b: Entry) => names.compare(a.name, b.name),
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
    this.rows.fill(
      this.shown.length,
      (i) => {
        const e = this.shown[i];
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
      },
      (row, i) => row.setAttribute("aria-selected", String(this.selected.has(this.shown[i].path))),
    );
    if (!this.shown.length) this.list.append(h("p", { className: "empty" }, q ? tr("Nessun file corrisponde al filtro.") : tr("Cartella vuota.")));
    this.paint();
  }

  private paint() {
    const p = this.picked;
    point(this.list, this.rows.paint(p.length ? this.cursor : -1));
    const size = p.reduce((n, e) => n + (e.isDir ? 0 : e.size), 0);
    this.foot.textContent = p.length ? tr`${p.length} selezionati, ${bytes(size)}` : tr`${this.shown.length} elementi`;
    this.more.disabled = !p.length;
    this.onSelect();
  }

  private select(i: number, ev?: Partial<Pick<MouseEvent, "shiftKey" | "metaKey" | "ctrlKey">>) {
    this.cursor = i;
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
      connId: this.tab?.connId,
      begin: () => {
        Side.dragged = this;
        if (!this.selected.has(this.shown[i]?.path)) this.select(i);
        return this.picked;
      },
      over: (x, y) => {
        this.other?.mark(x, y);
        const dest = this.other?.destAt(x, y);
        return dest && `${this.other!.name}: ${dest}`;
      },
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
        const at = p.length ? this.cursor + (e.key === "ArrowDown" ? 1 : -1) : 0;
        this.select(Math.min(this.shown.length - 1, Math.max(0, at)), { shiftKey: e.shiftKey });
        this.rows.show(this.cursor);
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

/** Le copie non passano da `sudo`: farle in silenzio con meno permessi confonderebbe. */
const OWN = tr("I trasferimenti usano il tuo utente: esci dalla modalità amministratore per copiare.");
const NO_ADMIN = tr("Questo server non esegue comandi: qui non si può lavorare come amministratore");
const admin = (s: Side) => !!s.tab && isAdmin(s.tab.connId);

/** Come passano i file di un server, e che cosa non può fare. */
interface PlaceInfo { byShell: boolean; commands: boolean; only?: Only | null }
/** Un luogo di soli file: `top` è la cartella più alta che si apre. */
interface Only { kind: string; top: string; modes: boolean; dates: boolean; folders: boolean; open: boolean }

function commander(tab: Tab): View {
  let running = 0;

  /** Un server del gestore: quello della scheda, o un altro con una connessione propria. */
  function link(t: Tab) {
    /** Attesa prima di riprovare, sempre più lunga. */
    let wait = 2000;
    const l = {
      tab: t, live: false, joining: false, said: "", info: null as PlaceInfo | null,
      async connect(force = false) {
        l.joining = true;
        l.said = tr("Connessione in corso…");
        buttons();
        try {
          await t.connect(force);
          l.live = true;
          wait = 2000;
          l.said = tr`Connesso a ${address(t.session!)}`;
          l.info = await invoke<PlaceInfo>("place_info", { connId: t.connId }).catch(() => null);
          if (l.info?.byShell) l.said += `. ${tr("Non offre SFTP: i file passano dalla sua shell, più lentamente")}`;
          const only = l.info?.only;
          if (only?.open) l.said += `. ${tr("Senza protezione: chi è sulla stessa rete può leggere ciò che passa")}`;
          if (only && !only.dates) l.said += `. ${tr("Qui i file non tengono data e permessi di partenza")}`;
          await Promise.all(both.filter((s) => s.tab === t).map((s) => s.load()));
        } catch (e) {
          l.live = false;
          l.said = explain(e);
          // Una copia a metà aspetta la linea: si insiste, ma non dopo un accesso negato.
          if (settings.reconnect && moving(t) && !PERSONAL.test(String(e))) {
            setTimeout(() => { if (inUse(t) && !l.live && moving(t)) { t.automatic = true; void l.connect(true); } }, wait);
            wait = Math.min(60_000, wait * 2);
          }
        }
        l.joining = false;
        buttons();
        tab.changed();
      },
      lost() {
        l.live = false;
        l.said = settings.reconnect ? tr("Connessione interrotta. Riconnessione…") : tr("Connessione interrotta.");
        buttons();
        tab.changed();
        if (settings.reconnect) setTimeout(() => { if (inUse(t) && !l.live) void l.connect(true); }, 500);
      },
    };
    return l;
  }
  const own = link(tab);
  const links = [own];
  const linkOf = (s: Side) => links.find((l) => l.tab === s.tab);

  /** Server ospiti che nessun pannello mostra più: si chiudono, ma non a metà di una copia. */
  function tidy(all = false) {
    for (const l of links.filter((l) => l !== own && (all || (!both.some((s) => s.tab === l.tab) && !moving(l.tab))))) {
      links.splice(links.indexOf(l), 1);
      guests.splice(guests.indexOf(l.tab), 1);
      void l.tab.dispose();
      closeHooks.forEach((f) => f(l.tab));
    }
  }

  const servers = () => choices(allSessions(), [tab.session, ...links.map((l) => l.tab.session), ...tabs.map((t) => t.session)]);
  /** Dove si era in ogni posto, per ritrovarlo tornando indietro. */
  const visited = new Map<Tab | null, string>([[null, localStorage.localPath ?? ""]]);

  function pane(title: string) {
    const pick = h("select", { className: "place", "aria-label": title });
    const again = h("button", { type: "button", onclick: () => void linkOf(side)?.connect(true) }, tr("Riconnetti"));
    const more = iconButton("plus", tr("Nuovo"), (e) => menu(e, [[tr("Nuova cartella…"), () => mkdir(side)], [tr("Nuovo file…"), () => mkfile(side)]]));
    const find = iconButton("search", tr("Cerca nelle sottocartelle"), () => void search(side).catch(fail));
    const shield = iconButton("shield", tr("Modalità amministratore"), () => void setAdmin(side, !admin(side)));
    const side: Side = new Side(pick, async (path) => {
      if (!side.tab) return invoke<Listing>("local_list", { path });
      const r = await invoke<Listing>(admin(side) ? "admin_list" : "sftp_list", { connId: side.tab.connId, path });
      return { ...r, parent: r.path === linkOf(side)?.info?.only?.top ? null : remoteParent(r.path) };
    }, find, more, shield, again);
    const strip = banner(() => void setAdmin(side, false));
    side.el.children[1].after(strip);
    const options = () => {
      pick.replaceChildren(h("option", { value: "" }, tr("Questo computer")), ...servers().map(([key, name]) => h("option", { value: key }, name)));
      pick.value = side.tab ? keyOf(side.tab.session!) : "";
    };
    // L'elenco delle connessioni può essere cambiato nel frattempo.
    pick.onpointerdown = pick.onfocus = options;
    pick.onchange = () => choose(side, pick.value);
    const paint = () => {
      const l = linkOf(side);
      again.hidden = !l || l.joining;
      more.hidden = find.hidden = shield.hidden = !l;
      more.disabled = !side.path || !side.tab?.connected;
      const mute = l?.info?.commands === false;
      strip.hidden = !admin(side);
      shield.setAttribute("aria-pressed", String(!strip.hidden));
      shield.disabled = more.disabled || mute;
      shield.title = mute ? NO_ADMIN : tr("Modalità amministratore");
      shield.setAttribute("aria-label", shield.title);
      find.disabled = more.disabled || mute || admin(side);
      find.title = mute ? tr("Questo server non esegue comandi: qui non si può cercare") : admin(side) ? tr("La ricerca usa il tuo utente: esci dalla modalità amministratore per cercare.") : tr("Cerca nelle sottocartelle");
      find.setAttribute("aria-label", find.title);
    };
    side.onSend = (dest) => void copy(side, side.other!, dest);
    side.onSelect = buttons;
    side.onOpen = (e) => { if (side.tab) void edit(side.tab, e.path, () => void side.load(), 0, admin(side)).catch(fail); };
    side.onMenu = (p) => {
      // Un doppio clic non carica: sarebbe troppo facile farlo per sbaglio.
      const t = side.tab;
      const to = side.other!;
      const send: MenuItem = [t && to.tab ? tr`Copia su ${to.name}` : t ? tr("Scarica su questo computer") : tr("Carica sul server"), () => copy(side, to)];
      if (!t) return [send];
      const root = admin(side);
      const mute = linkOf(side)?.info?.commands === false;
      return [
        ...(root ? [] : [send]),
        ...(p.length === 1
          ? ([
              ...(p[0].isDir ? [] : [
                [tr("Modifica"), () => side.onOpen(p[0])],
                // Il proprio editor e i trasferimenti lavorano con il proprio utente.
                ...(root ? [] : [[tr("Apri come amministratore"), () => edit(t, p[0].path, () => void side.load(), 0, true), undefined, mute ? NO_ADMIN : undefined], [tr("Modifica con il tuo editor"), () => busy(() => editOutside(t.connId, p[0].path, () => void side.load()))]]),
                [tr("Versioni precedenti…"), () => past(t, p[0].path, () => side.load(), root)],
              ] as MenuItem[]),
              [tr("Rinomina…"), () => rename(side, p[0]), undefined, fixed(side, p[0])],
            ] as MenuItem[])
          : []),
        ...(root && p.length > 1 ? [] : [null]),
        [tr("Elimina…"), () => remove(side, p)],
      ];
    };
    side.onKey = (key, p) => {
      if (!side.tab) return false;
      if (key === "Delete" && p.length) void remove(side, p);
      else if (key === "F2" && p.length === 1) void rename(side, p[0]);
      else if (key === "F7") void mkdir(side);
      else return false;
      return true;
    };
    return { side, paint, options };
  }

  const status = h("p", { className: "center-note", role: "status" });
  const toRight = h("button", { type: "button", className: "primary" });
  const toLeft = h("button", { type: "button", className: "primary" });
  const sync = h("button", { type: "button", onclick: () => {
    const [here, there] = left.tab ? [right, left] : [left, right];
    syncDialog(there.tab!, address(there.tab!.session!), here.path, there.path, envOf(there.tab!.session!) === "prod", (up) => void (up ? there : here).load());
  } }, tr("Sincronizza…"));
  const panes = [pane(tr("Posto nel pannello di sinistra")), pane(tr("Posto nel pannello di destra"))];
  const both = panes.map((p) => p.side);
  const [left, right] = both;
  left.other = right;
  right.other = left;
  toRight.onclick = () => left.onSend();
  toLeft.onclick = () => right.onSend();

  const reached = (s: Side) => !!s.path && (!s.tab || s.tab.connected);
  function buttons() {
    for (const p of panes) p.paint();
    for (const [b, from, to] of [[toRight, left, right], [toLeft, right, left]] as const) {
      [b.textContent, b.title] = arrow(from.tab && from.name, to.tab && to.name, from === left);
      const root = admin(from) || admin(to);
      if (root) b.title = OWN;
      b.disabled = root || !from.picked.length || !reached(from) || !reached(to);
    }
    const two = !!left.tab && !!right.tab;
    const root = both.some(admin);
    sync.disabled = two || root || !reached(left) || !reached(right);
    sync.title = two ? tr("Si sincronizza solo tra questo computer e un server") : root ? OWN : "";
    const text = links.filter((l) => both.some((s) => s.tab === l.tab)).map((l) => (two && left.tab !== right.tab ? `${label(l.tab.session!)}: ${l.said}` : l.said)).join("\n");
    // Riscriverlo uguale lo farebbe rileggere al lettore di schermo.
    if (status.dataset.said === text) return;
    status.dataset.said = text;
    status.replaceChildren(text, helpButton(text) ?? "");
  }

  adminHooks.push(buttons);

  /** Accende o spegne la modalità amministratore. Se la password non arriva si resta con il proprio utente. */
  async function setAdmin(side: Side, on: boolean) {
    const t = side.tab;
    if (!t?.connected || !side.path) return;
    const id = t.connId;
    if (on && !(await enter(t.session, id))) return;
    if (!on) leave(id);
    if (side.tab !== t) return;
    if (!(await side.load()) && on) return leave(id);
    // Lo stesso server può essere in tutti e due i pannelli.
    if (side.other!.tab === t) await side.other!.load();
  }

  function show(side: Side, to: Tab | null) {
    if (side.path) visited.set(side.tab, side.path);
    side.become(to, visited.get(to) ?? "");
    if (!to) void side.load().then((ok) => { if (!ok && !side.tab) void side.load(""); });
    else if (to.connected) void side.load();
  }

  function choose(side: Side, key: string) {
    const s = servers().find(([k]) => k === key)?.[2];
    let l = s && links.find((l) => keyOf(l.tab.session!) === key);
    if (s && !l) {
      const t = new Tab(structuredClone(s), "File", true);
      guests.push(t);
      l = link(t);
      const mine = l;
      t.view = { el: h("div"), get live() { return mine.live; }, lost: mine.lost };
      links.push(l);
    }
    const before = side.tab;
    // Un server serve sempre: scegliendo il computer da tutte e due le parti i pannelli si scambiano.
    if (!l && !side.other!.tab) show(side.other!, before);
    show(side, l?.tab ?? null);
    if (l && !l.live && !l.joining) void l.connect();
    tidy();
    panes.forEach((p) => p.options());
    buttons();
  }

  async function busy(job: () => Promise<unknown>) {
    running++;
    try {
      await job();
    } catch (e) {
      fail(explain(e));
    } finally {
      running--;
      tidy();
    }
  }

  const copy = (from: Side | null, to: Side, into?: string, paths = from?.picked.map((e) => e.path) ?? []) => busy(async () => {
    const [a, b] = [from?.tab ?? null, to.tab];
    if (!paths.length || (a && !a.connected) || (b && !b.connected)) return;
    if ([a, b].some((t) => t && isAdmin(t.connId))) return fail(OWN);
    // Senza una cartella già letta il file finirebbe nella radice del server.
    if (!to.path) return fail(tr("Attendi che la cartella del server sia caricata"));
    const dest = into || to.path;
    // Scaricando, chi ha già lo stesso nome non viene toccato: si salva una copia "nome (1)".
    if (a && b) await between(a, b, paths, dest);
    else await transfer((a ?? b)!.connId, !a, paths, dest);
    if (to.tab === b && to.path === dest) await to.load();
  });

  async function name(title: string, value = "") {
    const r = await dialog({ title, fields: [{ name: "n", label: tr("Nome"), value, required: true }] });
    const n = r?.n.trim();
    if (n && (n.includes("/") || n === "." || n === "..")) return fail(tr("Il nome non può contenere /")), null;
    return n || null;
  }
  async function act(side: Side, t: Tab, what: "mkdir" | "rename", args: { path: string; to?: string }) {
    if (isAdmin(t.connId) && !(await sure(t.session, tr`Modificare ${args.path} come amministratore?`))) return;
    await change(t.connId, what, args).catch(fail);
    if (side.tab === t) await side.load();
  }
  async function search(side: Side) {
    const { path: dir, tab: t } = side;
    if (!t) return;
    const r = await dialog({ title: tr("Cerca nelle sottocartelle"), message: dir, ok: tr("Cerca"), fields: [{ name: "q", label: tr("Parte del nome"), required: true }] });
    if (!r) return;
    toast(tr("Ricerca in corso…"));
    const found = await invoke<string[]>("server_find", { connId: t.connId, path: dir, text: r.q });
    if (!found.length) return toast(tr`Nessun file contiene "${r.q}" nel nome`);
    openPalette(
      found.map((p) => ({ title: p.slice(dir === "/" ? 1 : dir.length + 1) || p, run: () => { if (side.tab === t) void side.load(remoteParent(p) ?? "/"); } })),
      undefined, tr`${found.length === 1 ? tr("1 risultato") : tr`${found.length === 500 ? tr("Primi 500") : found.length} risultati`}. Scrivi per filtrare, Invio per aprire la cartella`);
  }
  async function mkdir(side: Side) {
    const { path: dir, tab: t } = side;
    if (!dir || !t) return;
    const n = await name(tr("Nuova cartella"));
    if (n) await act(side, t, "mkdir", { path: remoteJoin(dir, n) });
  }
  async function mkfile(side: Side) {
    const { path: dir, tab: t } = side;
    if (!dir || !t) return;
    const taken = new Set(side.all.map((e) => e.name));
    const n = await name(tr("Nuovo file"));
    if (!n) return;
    if (taken.has(n)) return fail(tr`${n} esiste già`);
    if (isAdmin(t.connId) && !(await sure(t.session, tr`Modificare ${remoteJoin(dir, n)} come amministratore?`))) return;
    await createFile(t.connId, remoteJoin(dir, n)).catch(fail);
    if (side.tab === t) await side.load();
  }
  /** Perché questo elemento qui non si può rinominare; `undefined` se si può. */
  const fixed = (side: Side, e: Entry) => {
    const only = linkOf(side)?.info?.only;
    return only && !only.folders && e.isDir ? tr("Su S3 una cartella non si può rinominare: copiala con il nuovo nome, poi elimina la vecchia") : undefined;
  };
  async function rename(side: Side, e: Entry) {
    const t = side.tab!;
    const why = fixed(side, e);
    if (why) return toast(why);
    const n = await name(tr("Rinomina"), e.name);
    if (n && n !== e.name) await act(side, t, "rename", { path: e.path, to: remoteJoin(remoteParent(e.path) ?? "/", n) });
  }
  async function remove(side: Side, items: Entry[]) {
    const t = side.tab!;
    const what = items.length === 1 ? items[0].name : tr`${items.length} elementi`;
    const dirs = items.some((e) => e.isDir && !e.isLink) ? tr(" Le cartelle vengono eliminate con tutto il contenuto.") : "";
    const prod = envOf(t.session!) === "prod" ? tr("\n\nAttenzione: questo server è in produzione.") : "";
    // Con due server aperti si deve leggere da quale si elimina.
    const from = side.other!.tab ? `${side.name}. ` : "";
    if (!(await confirm(tr`Eliminare ${what}?`, from + tr`L'eliminazione dal server è definitiva.${dirs}${prod}`, tr("Elimina")))) return;
    if (isAdmin(t.connId) && !(await sure(t.session, tr`Eliminare ${what} come amministratore?`))) return;
    for (const e of items) {
      try {
        await change(t.connId, "delete", { path: e.path });
      } catch (x) {
        fail(x);
        break;
      }
    }
    if (side.tab === t) await side.load();
  }

  return {
    el: h("div", { className: "view commander" },
      status,
      h("div", { className: "sides" }, left.el, h("div", { className: "between" }, toRight, toLeft, sync), right.el)),
    get live() { return own.live; },
    get busy() { return running > 0 || links.some((l) => moving(l.tab)); },
    start: () => {
      show(left, null);
      show(right, tab);
      panes.forEach((p) => p.options());
      void own.connect();
    },
    focus: () => (right.tab?.connected ? right : left).list.focus(),
    hover: (x, y) => both.forEach((s) => s.tab && s.mark(x, y)),
    drop: (paths, x, y) => {
      const at = both.find((s) => s.destAt(x, y) !== undefined);
      const dest = at?.destAt(x, y);
      // File di un server usciti dalla finestra e poi rientrati.
      if (isOwnCopy(paths)) return void (at && Side.dragged === at.other && copy(at.other!, at, dest));
      if (at && !at.tab) return toast(tr("Per caricarli, rilascia i file sul pannello di un server."));
      if (!at && left.tab && right.tab) return toast(tr("Rilascia i file sopra uno dei due pannelli."));
      void copy(null, at ?? (left.tab ? left : right), dest, paths);
    },
    lost: () => own.lost(),
    dispose: () => {
      adminHooks.splice(adminHooks.indexOf(buttons), 1);
      localStorage.localPath = both.find((s) => !s.tab)?.path || visited.get(null) || "";
      tidy(true);
    },
  };
}

export const openFiles = (s: Session) => openExtra(s, "File", commander);
openers.files = openFiles;
for (const p of PLACES) viewFor[p] = commander;
