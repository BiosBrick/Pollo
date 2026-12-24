import { Channel, invoke } from "@tauri-apps/api/core";
import { readText, writeText } from "@tauri-apps/plugin-clipboard-manager";
import { save } from "@tauri-apps/plugin-dialog";
import { getCurrentWindow, UserAttentionType } from "@tauri-apps/api/window";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { SearchAddon } from "@xterm/addon-search";
import { WebLinksAddon } from "@xterm/addon-web-links";
import { WebglAddon } from "@xterm/addon-webgl";
import "@xterm/xterm/css/xterm.css";
import { explain, isMac, isSsh, label, protocol, uid, write, type Session } from "./api";
import { ACCENTS, isLight, lightTerminal, saveSettings, settings, systemLight, terminalFont, terminalTheme } from "./settings";
import { confirm, dialog, drag, fail, h, iconButton, menu, toast } from "./ui";
import { engine, tr } from "./i18n";
import { Memory, Story } from "./story";
import { askTape, recordingOf, review } from "./tape";

/** Contenuto di una scheda che non è un terminale. */
export interface View {
  el: HTMLElement;
  live: boolean;
  start?(): void;
  focus?(): void;
  dispose?(): void;
  /** File trascinati dal sistema sopra la vista. */
  drop?(paths: string[], x: number, y: number): void;
  /** Passaggio dei file trascinati; senza coordinate sono usciti. */
  hover?(x?: number, y?: number): void;
  /** La connessione è caduta. */
  lost?(): void;
  /** Un lavoro in corso che la chiusura interromperebbe. */
  busy?: boolean;
}

/** Chiamate quando una scheda viene portata in primo piano. */
export const activateHooks: (() => void)[] = [];

/** Collega un tipo di sessione alla sua vista; registrate dai rispettivi moduli. */
export const viewFor: Partial<Record<string, (t: Tab) => View>> = {};

/** Connessioni fuori dalle schede (Flotta) a cui è lecito fare domande. */
export const otherConns = new Set<string>();

export const tabs: Tab[] = [];
export let active: Tab | null = null;
/** null = spento */
export let broadcast: "tab" | "all" | null = null;
let onChange = () => {};
export const setOnChange = (f: () => void) => { onChange = f; };

export async function setBroadcast(b: typeof broadcast) {
  if (b) {
    // Solo le schede con terminali ricevono i tasti, e solo le nuove vanno confermate.
    const known = new Set(broadcast ? targets().map((p) => p.tab) : []);
    const all = (b === "all" ? tabs : active ? [active] : []).filter((t) => t.session?.env === "prod" && t.panes.some((p) => p.live) && !known.has(t));
    if (all.length) {
      const names = all.map((t) => t.title).join(", ");
      if (!(await confirm(tr("Scrivere anche in produzione?"), tr`Ogni tasto arriverà anche a: ${names}.`, tr("Attiva")))) return;
    }
  }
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

/** Invia testo ai terminali, segnando i comandi nella loro memoria. */
export function send(to: Pane[], data: string) {
  for (const p of to) p.memory.typed(data);
  return write(to.map((p) => p.id), data);
}

const options = () => ({
  fontSize: settings.fontSize,
  fontFamily: terminalFont(),
  theme: terminalTheme(),
  scrollback: settings.scrollback,
  cursorStyle: settings.cursor,
});

export function applySettings() {
  saveSettings();
  const root = document.documentElement;
  root.dataset.theme = isLight() ? "light" : "dark";
  root.style.setProperty("--accent", (ACCENTS[settings.accent] ?? ACCENTS.giallo).colors[+isLight()]);
  for (const p of tabs.flatMap((t) => t.panes)) {
    Object.assign(p.term.options, options());
    p.paint();
    p.fit();
  }
  dispatchEvent(new Event("settings"));
  onChange();
}
systemLight.addEventListener("change", applySettings);

export class Pane {
  id = uid();
  live = false;
  el = h("div", { className: "pane" });
  term: Terminal;
  memory: Memory;
  search = new SearchAddon();
  private fitter = new FitAddon();
  private observer: ResizeObserver;
  private findBar: HTMLElement | null = null;
  private opening = false;
  private disposed = false;
  recording = false;
  /** Nome e inizio della registrazione dei comandi in corso. */
  taping: { name: string; at: number } | null = null;
  /** Comando da eseguire una sola volta, alla prima apertura. */
  initial = "";
  private watching = false;
  private quiet = 0;
  /** Tentativi automatici fatti dall'ultima connessione riuscita. */
  private tries = 0;
  private retry = 0;

  constructor(public tab: Tab) {
    this.term = new Terminal({
      ...options(),
      cursorBlink: true,
      macOptionIsMeta: false,
      allowProposedApi: true,
    });
    this.memory = new Memory(this.term, () => tab.title, () => { tab.story?.paint(); if (this.taping) onChange(); }, (line) => void write([this.id], line).catch(fail));
    this.term.loadAddon(this.fitter);
    this.term.loadAddon(this.search);
    this.term.loadAddon(new WebLinksAddon((e, url) => {
      // Un clic semplice deve restare libero per selezionare il testo.
      if (isMac ? e.metaKey : e.ctrlKey) void this.follow(url).catch(fail);
      else toast(tr`${isMac ? "⌘" : "Ctrl"}+clic per aprire il link`);
    }));
    this.paint();
    this.el.addEventListener("mouseup", () => {
      if (settings.copyOnSelect && this.term.hasSelection()) void this.copy().catch(fail);
    });
    this.term.onData((d) => this.input(d));
    this.term.onResize(({ cols, rows }) => {
      if (this.live) void invoke("term_resize", { id: this.id, cols, rows });
      onChange();
    });
    this.term.attachCustomKeyEventHandler((e) => this.key(e));
    this.el.addEventListener("focusin", () => {
      tab.current = this;
      for (const p of tab.panes) p.el.classList.toggle("current", p === this);
      tab.story?.paint();
      onChange();
    });
    this.el.addEventListener("contextmenu", (e) =>
      menu(e, [
        [tr("Copia"), () => this.copy()],
        [tr("Incolla"), () => this.paste()],
        [tr("Cerca…"), () => this.find()],
        [tr("Memoria dei comandi"), () => tab.toggleStory()],
        null,
        [tr("Dividi a destra"), () => tab.split(this, "row")],
        [tr("Dividi in basso"), () => tab.split(this, "column")],
        null,
        [this.watching ? tr("Non avvisare più") : tr("Avvisami quando si ferma"), () => { this.watching = !this.watching; }],
        [this.taping ? tr("Ferma e rivedi la registrazione") : tr("Registra le operazioni…"), () => this.tape()],
        [this.recording ? tr("Ferma il video") : tr("Registra un video (.cast)…"), () => this.record()],
        [tr("Pulisci"), () => { this.memory.clear(); this.term.clear(); }],
        [tr("Chiudi pannello"), () => tab.closePane(this)],
      ]),
    );
    // In produzione un incolla di più righe va confermato: partirebbe subito.
    this.el.addEventListener("paste", (e) => {
      const text = e.clipboardData?.getData("text/plain") ?? "";
      if (!this.risky(text)) return;
      e.preventDefault();
      e.stopPropagation();
      void this.pasteText(text);
    }, true);
    this.observer = new ResizeObserver(() => this.fit());
  }

  /** Apre un link; "localhost" scritto da un server passa da un tunnel. */
  private async follow(text: string) {
    const url = new URL(text);
    const host = url.hostname.replace(/^\[|\]$/g, "");
    if (this.tab.connected && isSsh(this.tab.session) && /^(localhost|127\.\d+\.\d+\.\d+|0\.0\.0\.0|::1?)$/.test(host)) {
      const port = +(url.port || (url.protocol === "https:" ? 443 : 80));
      const id = `link:${port}`;
      if (!this.tab.runningTunnels.has(id)) {
        await this.tab.startTunnel({ id, kind: "local", listenPort: 0, targetHost: "localhost", targetPort: port });
        toast(tr`Porta ${port} del server collegata a questo computer`);
      }
      url.hostname = "localhost";
      url.port = String(this.tab.runningTunnels.get(id));
    }
    await invoke("open_link", { url: url.href });
  }

  private risky(text: string) {
    const to: Pane[] = broadcast ? [this, ...targets()] : [this];
    return /[\r\n]/.test(text.trim()) && to.some((p) => p.tab.session?.env === "prod");
  }

  private async pasteText(text: string) {
    if (this.risky(text)) {
      const shown = text.length > 600 ? `${text.slice(0, 600)}…` : text;
      if (!(await confirm(tr("Incollare più righe in produzione?"), shown, tr("Incolla")))) return;
    }
    this.term.paste(text);
    this.term.focus();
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

  paint() {
    this.el.style.background = terminalTheme().background!;
    this.el.classList.toggle("paper", lightTerminal());
  }

  fit() {
    if (this.el.offsetWidth > 20 && this.el.offsetHeight > 20 && this.term.element) this.fitter.fit();
  }

  private input(d: string) {
    if (this.live) {
      send(broadcast ? targets() : [this], d).catch(fail);
    } else if (!this.opening && !d.startsWith("\x1b")) {
      // Le sequenze che iniziano con ESC le manda anche il terminale da solo.
      const waiting = this.retry;
      clearTimeout(this.retry);
      this.retry = this.tries = 0;
      if (d === "\r") void this.open();
      else if (waiting) this.say(tr("Riconnessione automatica fermata. Premi Invio per riprovare."));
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
    await this.pasteText(await readText().catch(() => ""));
  }

  /** Avvia o ferma la registrazione dei comandi. */
  async tape() {
    if (this.taping) return this.endTape();
    if (!this.live) return fail(tr("Il terminale non è attivo"));
    if (!this.memory.idle()) return fail(tr("Per registrare serve il prompt libero: finisci il comando in corso, o cancella quello che hai scritto."));
    const s = this.tab.session;
    const kind = s ? protocol(s) : "ssh";
    const able = kind === "ssh" && !(!s && /Windows/.test(navigator.userAgent));
    const r = await askTape(tr`Lavoro su ${this.tab.title}`, able);
    if (!r || this.disposed) return;
    this.taping = { name: r.name, at: Date.now() };
    this.memory.record(r.hook);
    this.changed();
    this.term.focus();
  }

  private endTape() {
    const { name, at } = this.taping!;
    this.taping = null;
    const acts = this.memory.stop();
    if (!this.disposed) this.changed();
    if (acts.length) review(recordingOf(name, this.tab.title, at, acts));
    else toast(tr("Nessun comando registrato"));
  }

  async record() {
    if (this.recording) {
      this.recording = false;
      this.changed();
      await invoke("record_stop", { id: this.id });
      return toast(tr("Video salvato"));
    }
    if (!this.live) return fail(tr("Il terminale non è attivo"));
    const path = await save({
      title: tr("Registra un video del terminale"),
      defaultPath: `${this.tab.title.replace(/[^\w.-]+/g, "-")}.cast`,
      filters: [{ name: "asciicast", extensions: ["cast"] }],
    });
    if (!path) return;
    await invoke("record_start", { id: this.id, path, cols: this.term.cols, rows: this.term.rows });
    this.recording = true;
    this.changed();
  }

  /** Segnala attività nelle schede nascoste e la fine di un'operazione lunga. */
  private noticed() {
    if (active !== this.tab && !this.tab.activity) {
      this.tab.activity = true;
      onChange();
    }
    clearTimeout(this.quiet);
    if (!this.watching) return;
    this.quiet = window.setTimeout(() => {
      this.watching = false;
      if (this.disposed) return;
      toast(tr`${this.tab.title}: nessun nuovo output da 5 secondi`);
      void getCurrentWindow().requestUserAttention(UserAttentionType.Informational).catch(() => {});
    }, 5000);
  }

  find() {
    if (this.findBar) return this.findBar.querySelector("input")!.focus();
    const input = h("input", { type: "search", placeholder: tr("Cerca nel terminale"), spellcheck: false });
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
    this.findBar = h("div", { className: "find" }, input, iconButton("close", tr("Chiudi ricerca"), close));
    this.el.append(this.findBar);
    input.focus();
  }

  private say(text: string) {
    this.term.write(`\x1b[0m\r\n\x1b[2m${text.replace(/\r?\n/g, "\r\n")}\x1b[0m\r\n`);
  }

  /** Programma un nuovo tentativo; `false` se non è il caso. */
  private again(reason: string): boolean {
    if (!settings.reconnect || this.tries >= 8 || this.disposed) return false;
    const wait = Math.min(60, 2 ** ++this.tries);
    this.say(tr`${engine(reason)}. Nuovo tentativo tra ${wait} secondi. Invio per provare subito, un altro tasto per fermare.`);
    this.retry = window.setTimeout(() => {
      this.retry = 0;
      void this.open();
    }, wait * 1000);
    return true;
  }

  async open() {
    this.opening = true;
    this.memory.reopened();
    let acked = 0;
    // Ogni apertura ha un id proprio: messaggi tardivi non confondono la nuova.
    const id = (this.id = uid());
    let ended = false;
    const onMessage = (m: ArrayBuffer | { exit: string }) => {
      if (m instanceof ArrayBuffer) {
        const n = m.byteLength;
        this.noticed();
        this.term.write(new Uint8Array(m), () => {
          this.memory.heard();
          acked += n;
          if (acked >= 65536) {
            void invoke("term_ack", { id, bytes: acked });
            acked = 0;
          }
        });
      } else {
        ended = true;
        if (id !== this.id || this.disposed) return;
        this.live = this.recording = false;
        void invoke("term_close", { id });
        if (m.exit === "Connessione interrotta" && this.again(m.exit)) return this.changed();
        this.say(tr`${engine(m.exit)}. Premi Invio per riaprire.`);
        this.changed();
      }
    };
    try {
      const { cols, rows } = this.term;
      // Un canale vale per una sola chiamata: se fallisce il motore lo chiude,
      // e riusandolo il terminale resterebbe muto.
      const args = () => {
        const ch = new Channel<ArrayBuffer | { exit: string }>();
        ch.onmessage = onMessage;
        return { termId: id, cols, rows, onOutput: ch };
      };
      const s = this.tab.session;
      if (s) {
        // Senza SSH né jump host non c'è una connessione condivisa da rifare.
        const ssh = isSsh(s) as boolean;
        const shared = ssh || !!s.jump;
        const start = () =>
          ssh
            ? invoke("shell_open", { connId: this.tab.connId, ...args() })
            : invoke("net_open", { connId: this.tab.connId, session: s, ...args() });
        const before = this.tab.connId;
        // Se era già scollegata, connect() qui sotto è il tentativo: non se ne fa un altro.
        const had = this.tab.connected;
        try {
          await this.tab.connect();
          await start();
        } catch (e) {
          // Ci si riconnette solo se la connessione è caduta: con altri pannelli
          // vivi l'errore è un altro (es. MaxSessions) e rifarla li chiuderebbe.
          if (this.disposed || !shared || !had || this.tab.panes.some((p) => p.live)) throw e;
          this.say(tr("Riconnessione…"));
          // Un altro pannello può averla già rifatta nel frattempo.
          await this.tab.connect(this.tab.connId === before);
          await start();
        }
      } else {
        await invoke("local_open", args());
      }
      if (this.disposed) return void invoke("term_close", { id });
      // La conferma dell'invio multiplo valeva per i terminali attivi allora.
      if (broadcast && this.tab.session?.env === "prod" && !this.tab.panes.some((p) => p.live)) {
        void setBroadcast(null);
        toast(tr`Invio multiplo spento: ${this.tab.title} è in produzione.`);
      }
      this.live = !ended;
      this.tries = 0;
      const first = [s && isSsh(s) ? s.startCommand : "", this.initial].filter(Boolean);
      this.initial = "";
      if (this.live && first.length) await write([id], first.map((c) => `${c}\r`).join(""));
      // La finestra può essere cambiata durante la connessione.
      if (this.term.cols !== cols || this.term.rows !== rows) {
        void invoke("term_resize", { id, cols: this.term.cols, rows: this.term.rows });
      }
    } catch (e) {
      // Durante una riconnessione automatica si insiste solo sui problemi di rete.
      const personal = /negat|annullat|chiave|known_hosts/i.test(String(e));
      if (!this.disposed && !(this.tries && !personal && this.again(String(e)))) this.say(`\x1b[22;31m${explain(e)}\x1b[39;2m\n${tr("Premi Invio per riprovare.")}`);
    } finally {
      this.opening = false;
      this.changed();
    }
  }

  private changed() {
    this.el.classList.toggle("recording", this.recording || !!this.taping);
    paintBroadcast();
    onChange();
  }

  dispose() {
    this.disposed = true;
    this.live = false;
    // Chiudere il pannello non deve far perdere ciò che si è registrato.
    if (this.taping) this.endTape();
    clearTimeout(this.quiet);
    clearTimeout(this.retry);
    this.observer.disconnect();
    this.memory.dispose();
    void invoke("term_close", { id: this.id });
    this.term.dispose();
    this.el.remove();
  }
}

export class Tab {
  connId = uid();
  panes: Pane[] = [];
  /** Assente nelle schede con una vista propria. */
  current?: Pane;
  view: View | null = null;
  activity = false;
  story: Story | null = null;
  el = h("div", { className: "tab-body" });
  connected = false;
  runningTunnels = new Map<string, number>();
  /** Cartella mostrata nel pannello File. */
  path = "";
  private connecting: Promise<void> | null = null;
  private closed = false;

  /**
   * `extra`: scheda di servizio (file, cruscotto) che si affianca a una
   * sessione, con una connessione propria e senza riaprirne i tunnel.
   */
  constructor(public session: Session | null, public name = "Locale", public extra = false) {}

  get title() {
    if (!this.session) return tr(this.name);
    return this.extra ? `${tr(this.name)}: ${label(this.session)}` : label(this.session);
  }

  get live() {
    return this.view ? this.view.live : this.panes.some((p) => p.live);
  }

  changed() {
    onChange();
  }

  get state(): "on" | "wait" | "off" {
    if (this.connecting) return "wait";
    return this.live ? "on" : "off";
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
        throw tr("Scheda chiusa");
      }
      this.connected = true;
      if (isSsh(this.session) && !this.extra) for (const t of this.session.tunnels) await this.startTunnel(t).catch(fail);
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

  start(view?: View, command = "") {
    const make = this.session && viewFor[protocol(this.session)];
    this.view = view ?? make?.(this) ?? null;
    if (this.view) {
      this.el.append(this.view.el);
      this.view.start?.();
      this.view.focus?.();
      return onChange();
    }
    const p = new Pane(this);
    p.initial = command;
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

  toggleStory() {
    if (this.story) {
      this.story.el.remove();
      this.story = null;
      this.current?.term.focus();
    } else if (this.current) {
      this.story = new Story(() => this.current?.memory, () => this.toggleStory());
      this.el.append(this.story.el);
      this.story.paint();
    }
    onChange();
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
    this.story?.paint();
    paintBroadcast();
    onChange();
  }

  dispose() {
    this.closed = true;
    for (const p of this.panes) p.dispose();
    this.view?.dispose?.();
    if (this.session) void invoke("disconnect", { connId: this.connId });
    this.el.remove();
  }
}

export const closeHooks: ((t: Tab) => void)[] = [];

/** Chiamate a ogni sessione aperta: servono a "recenti". */
export const openHooks: ((s: Session) => void)[] = [];
/** Viste con cui aprire una sessione al posto del terminale. */
export const openers: Partial<Record<string, (s: Session) => void>> = {};

/** Apre la sessione nel modo scelto nel catalogo. */
export function openSession(session: Session) {
  const other = isSsh(session) && session.openWith ? openers[session.openWith] : undefined;
  if (other) other(session);
  else openTab(session);
}

/** Apre un terminale, eventualmente eseguendo subito un comando. */
export function openTab(session: Session | null, command = "") {
  if (session) openHooks.forEach((f) => f(session));
  mountTab(new Tab(session && structuredClone(session)), undefined, command);
}

/** Apre una vista di servizio legata a una sessione SSH. */
export function openExtra(session: Session, name: string, make: (t: Tab) => View) {
  // Se la connessione è stata modificata la vecchia scheda punta a un altro server.
  const where = (s: Session) => JSON.stringify([s.id, s.host, s.port, s.user, s.jump, s.auth, s.keyPath, s.env]);
  const open = tabs.find((t) => t.extra && t.name === name && !!t.session && where(t.session) === where(session));
  if (open) return activate(open);
  openHooks.forEach((f) => f(session));
  const t = new Tab(structuredClone(session), name, true);
  mountTab(t, make(t));
}

/** Apre una vista, o torna a quella già aperta con lo stesso titolo. */
export function openView(title: string, make: (t: Tab) => View) {
  const open = tabs.find((t) => t.view && !t.session && t.title === title);
  if (open) return activate(open);
  const t = new Tab(null, title);
  mountTab(t, make(t));
}

function mountTab(t: Tab, view?: View, command = "") {
  tabs.push(t);
  document.getElementById("work")!.append(t.el);
  activate(t);
  t.start(view, command);
}

export function activate(t: Tab | null) {
  active = t;
  activateHooks.forEach((f) => f());
  for (const x of tabs) x.el.hidden = x !== t;
  if (t) t.activity = false;
  t?.panes.forEach((p) => p.fit());
  t?.current?.term.focus();
  t?.view?.focus?.();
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
  if (t.extra ? t.view?.busy : t.live && (t.session || t.view)) {
    const r = await dialog({
      title: tr`Chiudere ${t.title}?`,
      message: tr("È ancora attiva: i programmi in esecuzione al suo interno potrebbero interrompersi."),
      ok: tr("Chiudi"),
    });
    if (!r) return;
  }
  closeTab(t);
}
