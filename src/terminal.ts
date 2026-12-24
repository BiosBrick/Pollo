import { Channel, invoke } from "@tauri-apps/api/core";
import { readText, writeText } from "@tauri-apps/plugin-clipboard-manager";
import { Terminal, type ITheme } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { SearchAddon } from "@xterm/addon-search";
import { WebglAddon } from "@xterm/addon-webgl";
import "@xterm/xterm/css/xterm.css";
import { isMac, label, uid, write, type Session } from "./api";
import { dialog, drag, fail, h, iconButton, menu } from "./ui";

const DARK: ITheme = {
  background: "#12181f", foreground: "#dbe2ea", cursor: "#ffd23f", cursorAccent: "#12181f",
  selectionBackground: "#3a4a5c", black: "#2a3440", red: "#ff6b70", green: "#7fd88f",
  yellow: "#ffd23f", blue: "#6cb6ff", magenta: "#d2a8ff", cyan: "#6fdcdc", white: "#dbe2ea",
  brightBlack: "#6b7a8a", brightRed: "#ff9095", brightGreen: "#a4e8b0", brightYellow: "#ffe27a",
  brightBlue: "#96ccff", brightMagenta: "#e2c5ff", brightCyan: "#9aeaea", brightWhite: "#ffffff",
};
const LIGHT: ITheme = {
  background: "#ffffff", foreground: "#1d2732", cursor: "#b86e00", cursorAccent: "#ffffff",
  selectionBackground: "#cfe0f2", black: "#1d2732", red: "#c0262d", green: "#1f7a34",
  yellow: "#8a5a00", blue: "#0b62b8", magenta: "#8037b8", cyan: "#0b7285", white: "#6b7785",
  brightBlack: "#5b6875", brightRed: "#d9383f", brightGreen: "#2c8f43", brightYellow: "#9c6a00",
  brightBlue: "#1f78d1", brightMagenta: "#9750cf", brightCyan: "#178599", brightWhite: "#3b4754",
};

export const settings = {
  fontSize: +(localStorage.fontSize ?? 13),
  theme: (localStorage.theme ?? "dark") as "dark" | "light",
};

export const tabs: Tab[] = [];
export let active: Tab | null = null;
/** null = spento */
export let broadcast: "tab" | "all" | null = null;
let onChange = () => {};
export const setOnChange = (f: () => void) => { onChange = f; };

export function setBroadcast(b: typeof broadcast) {
  broadcast = b;
  paintBroadcast();
  onChange();
}

export function targets(): Pane[] {
  const from = broadcast === "all" ? tabs : active ? [active] : [];
  return from.flatMap((t) => t.panes).filter((p) => p.live);
}

function paintBroadcast() {
  const on = new Set(broadcast ? targets() : []);
  for (const p of tabs.flatMap((t) => t.panes)) p.el.classList.toggle("cast", on.has(p));
}

export function applySettings() {
  localStorage.fontSize = settings.fontSize;
  localStorage.theme = settings.theme;
  document.documentElement.dataset.theme = settings.theme;
  for (const p of tabs.flatMap((t) => t.panes)) {
    p.term.options.fontSize = settings.fontSize;
    p.term.options.theme = settings.theme === "dark" ? DARK : LIGHT;
    p.fit();
  }
}

export class Pane {
  id = uid();
  live = false;
  el = h("div", { className: "pane" });
  term: Terminal;
  search = new SearchAddon();
  private fitter = new FitAddon();
  private observer: ResizeObserver;
  private findBar: HTMLElement | null = null;
  private opening = false;
  private disposed = false;

  constructor(public tab: Tab) {
    this.term = new Terminal({
      fontSize: settings.fontSize,
      fontFamily: '"JetBrains Mono", "SF Mono", Menlo, "Cascadia Mono", Consolas, "DejaVu Sans Mono", monospace',
      theme: settings.theme === "dark" ? DARK : LIGHT,
      scrollback: 10000,
      cursorBlink: true,
      macOptionIsMeta: false,
      allowProposedApi: true,
    });
    this.term.loadAddon(this.fitter);
    this.term.loadAddon(this.search);
    this.term.onData((d) => this.input(d));
    this.term.onResize(({ cols, rows }) => {
      if (this.live) void invoke("term_resize", { id: this.id, cols, rows });
      onChange();
    });
    this.term.attachCustomKeyEventHandler((e) => this.key(e));
    this.el.addEventListener("focusin", () => {
      tab.current = this;
      for (const p of tab.panes) p.el.classList.toggle("current", p === this);
      onChange();
    });
    this.el.addEventListener("contextmenu", (e) =>
      menu(e, [
        ["Copia", () => this.copy()],
        ["Incolla", () => this.paste()],
        ["Cerca…", () => this.find()],
        null,
        ["Dividi a destra", () => tab.split(this, "row")],
        ["Dividi in basso", () => tab.split(this, "column")],
        null,
        ["Pulisci", () => this.term.clear()],
        ["Chiudi pannello", () => tab.closePane(this)],
      ]),
    );
    this.observer = new ResizeObserver(() => this.fit());
  }

  /** Da chiamare quando `el` è già nella pagina. */
  mount() {
    this.term.open(this.el);
    try {
      const gl = new WebglAddon();
      gl.onContextLoss(() => gl.dispose());
      this.term.loadAddon(gl);
    } catch {
      // Senza WebGL resta il disegno via DOM.
    }
    this.observer.observe(this.el);
    this.fit();
  }

  fit() {
    if (this.el.offsetWidth > 20 && this.el.offsetHeight > 20 && this.term.element) this.fitter.fit();
  }

  private input(d: string) {
    if (this.live) {
      write(broadcast ? targets().map((p) => p.id) : [this.id], d).catch(fail);
    } else if (d === "\r" && !this.opening) {
      void this.open();
    }
  }

  private key(e: KeyboardEvent): boolean {
    if (e.type !== "keydown" || isMac || !e.ctrlKey || !e.shiftKey) return true;
    const run = { KeyC: () => this.copy(), KeyV: () => this.paste() }[e.code];
    if (!run) return true;
    e.preventDefault();
    run().catch(fail);
    return false;
  }

  async copy() {
    if (this.term.hasSelection()) await writeText(this.term.getSelection());
  }

  async paste() {
    this.term.paste(await readText().catch(() => ""));
    this.term.focus();
  }

  find() {
    if (this.findBar) return this.findBar.querySelector("input")!.focus();
    const input = h("input", { type: "search", placeholder: "Cerca nel terminale", spellcheck: false });
    const close = () => {
      this.findBar?.remove();
      this.findBar = null;
      this.search.clearDecorations();
      this.term.focus();
    };
    input.oninput = () => this.search.findPrevious(input.value, { incremental: true });
    input.onkeydown = (e) => {
      if (e.key === "Escape") close();
      else if (e.key === "Enter") e.shiftKey ? this.search.findNext(input.value) : this.search.findPrevious(input.value);
      else return;
      e.preventDefault();
    };
    this.findBar = h("div", { className: "find" }, input, iconButton("close", "Chiudi ricerca", close));
    this.el.append(this.findBar);
    input.focus();
  }

  private say(text: string) {
    this.term.write(`\x1b[0m\r\n\x1b[2m${text.replace(/\r?\n/g, "\r\n")}\x1b[0m\r\n`);
  }

  async open() {
    this.opening = true;
    const ch = new Channel<ArrayBuffer | { exit: string }>();
    let acked = 0;
    // Ogni apertura ha un id proprio: messaggi tardivi non confondono la nuova.
    const id = (this.id = uid());
    let ended = false;
    ch.onmessage = (m) => {
      if (m instanceof ArrayBuffer) {
        const n = m.byteLength;
        this.term.write(new Uint8Array(m), () => {
          acked += n;
          if (acked >= 65536) {
            void invoke("term_ack", { id, bytes: acked });
            acked = 0;
          }
        });
      } else {
        ended = true;
        if (id !== this.id || this.disposed) return;
        this.live = false;
        void invoke("term_close", { id });
        this.say(`${m.exit}. Premi Invio per riaprire.`);
        this.changed();
      }
    };
    try {
      const { cols, rows } = this.term;
      const args = { termId: id, cols, rows, onOutput: ch };
      if (this.tab.session) {
        const before = this.tab.connId;
        try {
          await this.tab.connect();
          await invoke("shell_open", { connId: this.tab.connId, ...args });
        } catch (e) {
          // Ci si riconnette solo se la connessione è caduta: con altri pannelli
          // vivi l'errore è un altro (es. MaxSessions) e rifarla li chiuderebbe.
          if (this.disposed || !this.tab.wasConnected || this.tab.panes.some((p) => p.live)) throw e;
          this.say("Riconnessione…");
          // Un altro pannello può averla già rifatta nel frattempo.
          await this.tab.connect(this.tab.connId === before);
          await invoke("shell_open", { connId: this.tab.connId, ...args });
        }
      } else {
        await invoke("local_open", args);
      }
      if (this.disposed) return void invoke("term_close", { id });
      this.live = !ended;
      // La finestra può essere cambiata durante la connessione.
      if (this.term.cols !== cols || this.term.rows !== rows) {
        void invoke("term_resize", { id, cols: this.term.cols, rows: this.term.rows });
      }
    } catch (e) {
      if (!this.disposed) this.say(`\x1b[22;31m${e}\x1b[39;2m\nPremi Invio per riprovare.`);
    } finally {
      this.opening = false;
      this.changed();
    }
  }

  private changed() {
    paintBroadcast();
    onChange();
  }

  dispose() {
    this.disposed = true;
    this.live = false;
    this.observer.disconnect();
    void invoke("term_close", { id: this.id });
    this.term.dispose();
    this.el.remove();
  }
}

export class Tab {
  connId = uid();
  panes: Pane[] = [];
  current!: Pane;
  el = h("div", { className: "tab-body" });
  connected = false;
  wasConnected = false;
  runningTunnels = new Map<string, number>();
  /** Cartella mostrata nel pannello File. */
  path = "";
  private connecting: Promise<void> | null = null;
  private closed = false;

  constructor(public session: Session | null) {}

  get title() {
    return this.session ? label(this.session) : "Locale";
  }

  get state(): "on" | "wait" | "off" {
    if (this.connecting) return "wait";
    return this.panes.some((p) => p.live) ? "on" : "off";
  }

  connect(force = false): Promise<void> {
    if (this.connecting) return this.connecting;
    if (this.connected && !force) return Promise.resolve();
    const run = async () => {
      if (this.connected) {
        this.connected = false;
        this.runningTunnels.clear();
        await invoke("disconnect", { connId: this.connId });
        this.connId = uid();
      }
      await invoke("connect", { connId: this.connId, session: this.session });
      if (this.closed) {
        await invoke("disconnect", { connId: this.connId });
        throw "Scheda chiusa";
      }
      this.connected = this.wasConnected = true;
      for (const t of this.session!.tunnels) await this.startTunnel(t).catch(fail);
    };
    this.connecting = run().finally(() => {
      this.connecting = null;
      onChange();
    });
    onChange();
    return this.connecting;
  }

  async startTunnel(t: Session["tunnels"][number]) {
    const port = await invoke<number>("tunnel_start", { connId: this.connId, spec: t });
    this.runningTunnels.set(t.id, port);
    onChange();
  }

  async stopTunnel(id: string) {
    await invoke("tunnel_stop", { connId: this.connId, id });
    this.runningTunnels.delete(id);
    onChange();
  }

  start() {
    const p = new Pane(this);
    this.panes.push(p);
    this.current = p;
    this.el.append(p.el);
    p.mount();
    p.term.focus();
    void p.open();
  }

  split(from: Pane, dir: "row" | "column") {
    const p = new Pane(this);
    const box = h("div", { className: `split ${dir}` });
    const grip = h("div", { className: "grip" });
    box.style.flex = from.el.style.flex;
    from.el.replaceWith(box);
    from.el.style.flex = p.el.style.flex = "1 1 0";
    box.append(from.el, grip, p.el);
    grip.onpointerdown = (e) => {
      const r = box.getBoundingClientRect();
      drag(e, (ev) => {
        const f = dir === "row" ? (ev.clientX - r.left) / r.width : (ev.clientY - r.top) / r.height;
        const a = Math.min(0.9, Math.max(0.1, f));
        (box.firstElementChild as HTMLElement).style.flex = `${a} 1 0`;
        (box.lastElementChild as HTMLElement).style.flex = `${1 - a} 1 0`;
      });
    };
    this.panes.push(p);
    p.mount();
    p.term.focus();
    void p.open();
  }

  closePane(p: Pane) {
    if (this.panes.length === 1) return closeTab(this);
    const box = p.el.parentElement!;
    const other = (box.firstElementChild === p.el ? box.lastElementChild : box.firstElementChild) as HTMLElement;
    other.style.flex = box.style.flex;
    p.dispose();
    this.panes = this.panes.filter((x) => x !== p);
    box.replaceWith(other);
    this.current = this.panes.find((x) => other.contains(x.el)) ?? this.panes[0];
    this.current.term.focus();
    paintBroadcast();
    onChange();
  }

  dispose() {
    this.closed = true;
    for (const p of this.panes) p.dispose();
    if (this.session) void invoke("disconnect", { connId: this.connId });
    this.el.remove();
  }
}

export const closeHooks: ((t: Tab) => void)[] = [];

export function openTab(session: Session | null) {
  const t = new Tab(session && structuredClone(session));
  tabs.push(t);
  document.getElementById("work")!.append(t.el);
  activate(t);
  t.start();
}

export function activate(t: Tab | null) {
  active = t;
  for (const x of tabs) x.el.hidden = x !== t;
  if (t?.current) {
    t.panes.forEach((p) => p.fit());
    t.current.term.focus();
  }
  // Cambiando scheda l'invio multiplo non deve colpire terminali inattesi.
  if (broadcast === "tab") broadcast = null;
  paintBroadcast();
  onChange();
}

export function closeTab(t: Tab) {
  const i = tabs.indexOf(t);
  if (i < 0) return;
  tabs.splice(i, 1);
  t.dispose();
  closeHooks.forEach((f) => f(t));
  if (active === t) activate(tabs[Math.min(i, tabs.length - 1)] ?? null);
  else onChange();
}

export async function askClose(t: Tab) {
  if (t.session && t.panes.some((p) => p.live)) {
    const r = await dialog({
      title: `Chiudere ${t.title}?`,
      message: "La sessione è attiva: i programmi in esecuzione al suo interno potrebbero interrompersi.",
      ok: "Chiudi sessione",
    });
    if (!r) return;
  }
  closeTab(t);
}
