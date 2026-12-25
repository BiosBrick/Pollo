import { Channel, invoke } from "@tauri-apps/api/core";
import { readText, writeText } from "@tauri-apps/plugin-clipboard-manager";
import { open as openFile, save } from "@tauri-apps/plugin-dialog";
import { getCurrentWindow, UserAttentionType } from "@tauri-apps/api/window";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import { SearchAddon } from "@xterm/addon-search";
import { WebLinksAddon } from "@xterm/addon-web-links";
import { WebglAddon } from "@xterm/addon-webgl";
import { ImageAddon } from "@xterm/addon-image";
import "@xterm/xterm/css/xterm.css";
import { sharp, splitter, still } from "./access";
import { beep, clipboardText, optionIsMeta } from "./comfort";
import { shown } from "./shortcuts";
import { address, explain, isMac, isSsh, label, protocol, uid, write, type Port, type Session, type Shell } from "./api";
import { ACCENTS, isLight, lightTerminal, saveSettings, settings, systemLight, terminalFont, terminalTheme } from "./settings";
import { confirm, dialog, drag, fail, h, helpButton, iconButton, menu, toast, type MenuItem } from "./ui";
import { envOf, jumpOf, userOf } from "./defaults";
import type { ConnInfo } from "./details";
import { prepareGraphics } from "./graphics";
import { Lens } from "./lens";
import { hasText, loadShells, localShell, shellName, shells } from "./shells";
import { engine, tr } from "./i18n";
import { Memory, Story } from "./story";
import { Log, wanted } from "./log";
import { diaryOf } from "./remember";
import { endKept, forget, isKept, newKeep, remember, waiting } from "./keep";
import { openLeftovers } from "./leftovers";
import { askTape, recordingOf, review } from "./tape";
import { announced, CWD, cwdScript, quote, safePath } from "./folder";
import { asLine } from "./risks";
import { leaves, moved, type Shape } from "./layout";
import { Marks, type Palette } from "./marks";
import { useWidths } from "./unicode";
import { editWords, wordsFor } from "./words";

/** Errori che un nuovo tentativo non risolve: serve una persona. */
export const PERSONAL = /negat|annullat|approvat|accettat|certificat|chiave|known_hosts/i;

/** Contenuto di una scheda che non è un terminale. */
export interface View {
  el: HTMLElement;
  live: boolean;
  start?(): void;
  focus?(): void;
  /** Può restituire ciò che va aspettato prima di lasciare la pagina. */
  dispose?(): void | Promise<unknown>;
  /** File trascinati dal sistema sopra la vista. */
  drop?(paths: string[], x: number, y: number): void;
  /** Passaggio dei file trascinati; senza coordinate sono usciti. */
  hover?(x?: number, y?: number): void;
  /** La connessione è caduta. */
  lost?(): void;
  /** Un lavoro in corso che la chiusura interromperebbe. */
  busy?: boolean;
  /** Modifiche che la chiusura farebbe perdere. */
  unsaved?: boolean;
}

/** Chiamate quando una scheda viene portata in primo piano. */
export const activateHooks: (() => void)[] = [];

/** Collega un tipo di sessione alla sua vista; registrate dai rispettivi moduli. */
export const viewFor: Partial<Record<string, (t: Tab) => View>> = {};

/** Connessioni fuori dalle schede (Flotta) a cui è lecito fare domande. */
export const otherConns = new Set<string>();

export const tabs: Tab[] = [];
/** Connessioni che una scheda usa accanto alla propria, come il secondo server del gestore file. */
export const guests: Tab[] = [];
/** A chi appartiene una connessione. */
export const tabOf = (connId: string) => [...tabs, ...guests].find((t) => t.connId === connId);
export const inUse = (t: Tab) => tabs.includes(t) || guests.includes(t);
export let active: Tab | null = null;
/** null = spento */
export let broadcast: "tab" | "all" | null = null;
let onChange = () => {};
export const setOnChange = (f: () => void) => { onChange = f; };

export async function setBroadcast(b: typeof broadcast) {
  if (b) {
    // Solo le schede con terminali ricevono i tasti, e solo le nuove vanno confermate.
    const known = new Set(broadcast ? targets().map((p) => p.tab) : []);
    const all = (b === "all" ? tabs : active ? [active] : []).filter((t) => !!t.session && envOf(t.session) === "prod" && t.panes.some((p) => p.live) && !known.has(t));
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
  for (const p of to) p.typed(data);
  return write(to.map((p) => p.id), data);
}

const isLinux = !isMac && navigator.userAgent.includes("Linux");
/** Ultimo testo selezionato col mouse: scrivendo la selezione sparisce, ma il tasto centrale la incolla ancora. */
let selected = "";
/** Server in attesa di risposta sugli appunti, con l'ultimo testo ricevuto. */
const clipboardAsk = new Map<string, string>();

const options = (s: Session | null) => ({
  fontSize: settings.fontSize,
  fontFamily: terminalFont(),
  theme: terminalTheme(s?.scheme),
  scrollback: settings.scrollback,
  cursorStyle: settings.cursor,
  cursorBlink: !still.matches,
  screenReaderMode: settings.screenReader,
  // 1 lascia i colori come sono.
  minimumContrastRatio: sharp.matches ? 7 : 1,
  // Selezionare la parola sotto il mouse non serve a chi incolla con quel tasto.
  rightClickSelectsWord: isMac && settings.rightClick === "menu",
});

export function applySettings() {
  saveSettings(fail);
  const root = document.documentElement;
  root.dataset.theme = isLight() ? "light" : "dark";
  root.style.setProperty("--accent", (ACCENTS[settings.accent] ?? ACCENTS.giallo).colors[+isLight()]);
  for (const p of tabs.flatMap((t) => t.panes)) {
    Object.assign(p.term.options, options(p.tab.session));
    p.paint();
    p.marks.refresh();
    p.showImages();
    p.fit();
  }
  dispatchEvent(new Event("settings"));
  onChange();
}
for (const m of [systemLight, still, sharp]) m.addEventListener("change", applySettings);
Terminal.strings.promptLabel = tr("Terminale: scrivi qui");
Terminal.strings.tooMuchOutput = tr("Troppo testo da leggere: scorri le righe con il lettore di schermo");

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
  /** Registro automatico: segue il pannello anche se la connessione si riapre. */
  log: Log | null = null;
  /** Nome e inizio della registrazione dei comandi in corso. */
  taping: { name: string; at: number } | null = null;
  /** Comando da eseguire una sola volta, alla prima apertura. */
  initial = "";
  private watching = false;
  private quiet = 0;
  /** Tentativi automatici fatti dall'ultima connessione riuscita. */
  private tries = 0;
  private retry = 0;
  /** Caduta senza che nessuno l'abbia chiusa: riparte appena torna la rete. */
  private lost = false;
  /** La rete è tornata mentre un tentativo era in corso. */
  private hurry = false;
  /** Quando si è aperta l'ultima volta. */
  private since = 0;
  /** Avviso in fondo al pannello: avvio di WSL, invio di un file, incolla lento. */
  private banner: HTMLElement | null = null;
  /** Si aspetta il primo testo della shell. */
  private waiting = false;
  /** Ferma l'invio in corso; finché c'è, i tasti non partono. */
  private halt: (() => void) | null = null;
  private lens = new Lens();
  marks: Marks;
  private images: ImageAddon | null = null;
  /** Cartella in cui si trova la shell; `null` = non si sa. */
  folder: string | null = null;
  /** Computer che annuncia la cartella: da lì in poi un altro nome vuol dire un altro server. */
  private host = "";
  /** È già stato dato un comando. */
  private entered = false;
  /** La nostra funzione parla a ogni prompt: se tace, la shell è un'altra. */
  private tells = false;
  private silent = false;
  private answered = false;
  private listen = 0;
  private lines = { dtr: true, rts: true };
  /** Nome con cui il terminale continua sul server; vuoto se si ferma con la linea. */
  keep: string;
  /** Continua davvero: sul server c'è tmux. */
  kept = false;

  constructor(public tab: Tab, keep = "") {
    this.keep = keep || (isSsh(tab.session) && tab.session.keep ? newKeep(tab.session) : "");
    this.term = new Terminal({
      ...options(tab.session),
      macOptionIsMeta: false,
      allowProposedApi: true,
    });
    this.memory = new Memory(this.term, () => tab.title, () => { tab.story?.paint(); if (this.taping) onChange(); }, (line) => void write([this.id], line).catch(fail));
    this.memory.diary = () => diaryOf(tab.session, this.tellable);
    this.term.loadAddon(this.fitter);
    this.term.loadAddon(this.search);
    useWidths(this.term);
    this.marks = new Marks(this.term, () => ({ ready: settings.highlight, words: wordsFor(tab.session?.id), theme: terminalTheme(tab.session?.scheme) as Palette }), () => active === tab);
    this.term.loadAddon(new WebLinksAddon((e, url) => {
      // Un clic semplice deve restare libero per selezionare il testo.
      if (isMac ? e.metaKey : e.ctrlKey) void this.follow(url).catch(fail);
      else toast(tr`${isMac ? "⌘" : "Ctrl"}+clic per aprire il link`);
    }));
    // xterm.js ripete queste sequenze quante volte dice il server: un numero enorme
    // bloccherebbe tutta l'app. Oltre una soglia che nessun programma usa si ignorano.
    for (const final of "ILMSTZb") this.term.parser.registerCsiHandler({ final }, ([n]) => +n > 10000);
    this.paint();
    this.el.addEventListener("mouseup", () => {
      if (!this.term.hasSelection()) return;
      selected = this.term.getSelection();
      if (settings.copyOnSelect) void this.copy().catch(fail);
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
    this.term.onBell(() => this.ring());
    // Sempre consumata: il server non deve sapere se la richiesta è stata ignorata.
    this.term.parser.registerOscHandler(52, (d) => {
      void this.fromServer(d).catch(fail);
      return true;
    });
    this.term.parser.registerOscHandler(7, (d) => {
      const at = announced(d);
      // Dentro un altro ssh la cartella è di un altro computer: qui non esisterebbe.
      // Vale il nome sentito prima di dare comandi: dopo potrebbe già essere quell'altro.
      if (at?.host && !this.entered) this.host ||= at.host;
      this.enter(at && (!at.host || at.host === this.host) ? at.path : null);
      return true;
    });
    this.term.parser.registerOscHandler(CWD, (d) => {
      this.tells = this.answered = true;
      this.silent = false;
      this.enter(safePath(d) ? d : null);
      return true;
    });
    // Su Linux il tasto centrale incolla già da solo la selezione del sistema.
    const middle = (e: MouseEvent) => e.button === 1 && settings.middleClick === "paste" && !isLinux && !this.busyMouse(e);
    this.el.addEventListener("mousedown", (e) => { if (middle(e)) e.preventDefault(); });
    this.el.addEventListener("auxclick", (e) => {
      if (!middle(e)) return;
      e.preventDefault();
      const text = this.term.getSelection() || selected;
      if (text) void this.pasteText(text).catch(fail);
    });
    this.el.addEventListener("contextmenu", (e) => {
      // Con Maiusc il menu resta sempre raggiungibile.
      if (settings.rightClick === "paste" && !e.shiftKey) {
        if ((e.target as Element).closest(".find")) return;
        e.preventDefault();
        if (!this.busyMouse(e)) void this.paste().catch(fail);
        return;
      }
      menu(e, [
        [tr("Copia"), () => this.copy()],
        [tr("Incolla"), () => this.paste()],
        [tr("Cerca…"), () => this.find(), shown("find")],
        [tr("Spiega…"), () => dispatchEvent(new CustomEvent("explain", { detail: { pane: this } }))],
        [tr("Memoria dei comandi"), () => tab.toggleStory(), shown("story")],
        [tr("Evidenzia parole…"), () => this.words()],
        null,
        [tr("Dividi a destra"), () => tab.split(this, "row"), shown("right")],
        [tr("Dividi in basso"), () => tab.split(this, "column"), shown("down")],
        null,
        [this.watching ? tr("Non avvisare più") : tr("Avvisami quando si ferma"), () => { this.watching = !this.watching; }],
        [this.taping ? tr("Ferma e rivedi la registrazione") : tr("Registra le operazioni…"), () => this.tape(), shown("tape")],
        [this.recording ? tr("Ferma il video") : tr("Registra un video (.cast)…"), () => this.record(), shown("video")],
        ...(this.serial ? [null, ...this.serialItems(), null] : []),
        [tr("Pulisci"), () => { this.memory.clear(); this.term.clear(); }],
        [tr("Chiudi pannello"), () => tab.closePane(this), tab.panes.length > 1 ? shown("close") : ""],
      ]);
    });
    // In produzione un incolla di più righe va confermato: partirebbe subito.
    this.el.addEventListener("paste", (e) => {
      const text = e.clipboardData?.getData("text/plain") ?? "";
      if (!this.risky(text) && !this.slow(text)) return;
      e.preventDefault();
      e.stopPropagation();
      void this.pasteText(text);
    }, true);
    this.observer = new ResizeObserver(() => this.fit());
  }

  // ---- cartella della shell ----

  private enter(path: string | null) {
    if (path === this.folder) return;
    this.folder = path;
    onChange();
  }

  /** Tasti in partenza verso il server. */
  typed(d: string) {
    this.memory.typed(d);
    if (!d.includes("\r")) return;
    this.entered = true;
    this.silent = this.tells;
  }

  /** Il prompt è tornato senza che la nostra funzione parlasse: è un'altra shell, es. dopo `sudo su`. */
  private check() {
    if (!this.silent) return;
    clearTimeout(this.listen);
    this.listen = window.setTimeout(() => {
      if (!this.silent || this.disposed || !this.memory.idle()) return;
      this.tells = this.silent = false;
      this.enter(null);
    }, 500);
  }

  /** Aggiunge alla shell aperta, e solo a lei, la funzione che dice la cartella. */
  askFolder() {
    if (!this.live) return fail(tr("Il terminale non è attivo"));
    if (this.taping) return fail(tr("Prima ferma la registrazione delle operazioni."));
    // tmux non lascia passare i messaggi della nostra funzione.
    if (this.kept) return fail(tr("Un terminale che continua sul server non può dire in quale cartella si trova."));
    if (!this.memory.hook(cwdScript)) return fail(tr("Serve il prompt libero: finisci il comando in corso, o cancella quello che hai scritto."));
    this.answered = false;
    setTimeout(() => {
      if (!this.answered && !this.disposed) toast(tr("Questa shell non dice in quale cartella si trova."));
    }, 4000);
  }

  /** Porta la shell in una cartella; solo a prompt libero, o si scriverebbe dentro un programma. */
  async go(path: string) {
    if (!safePath(path)) return fail(tr("Il nome contiene caratteri che nel terminale non sono sicuri."));
    if (!this.live) return fail(tr("Il terminale non è attivo"));
    if (!this.memory.idle()) return fail(tr("Serve il prompt libero: finisci il comando in corso, o cancella quello che hai scritto."));
    await send([this], `cd ${quote(path)}\r`);
    this.term.focus();
  }

  /** La shell può dire l'esito dei comandi? tmux non lascia passare i messaggi della nostra funzione. */
  get tellable() {
    const s = this.tab.session;
    return !this.kept && (!s || protocol(s) === "ssh") && !(!s && /Windows/.test(navigator.userAgent));
  }

  /** Un testo da scrivere appena il prompt è libero, dopo aver aperto il terminale. */
  draft = "";
  private drafting = 0;

  /** Scrive un comando in questo terminale, e in nessun altro. Non lo esegue: l'Invio resta alla persona. */
  async put(text: string) {
    const line = asLine(text);
    if (line === null) return fail(tr("Il comando contiene caratteri che nel terminale non sono sicuri."));
    if (!this.live) return fail(tr("Il terminale non è attivo"));
    if (!this.memory.idle()) return fail(tr("Serve il prompt libero: finisci il comando in corso, o cancella quello che hai scritto."));
    const many = line.includes("\n");
    // Senza questo modo la shell eseguirebbe subito ogni riga.
    if (many && !this.term.modes.bracketedPasteMode) {
      await writeText(line);
      return toast(tr("Il comando ha più righe e questa shell le eseguirebbe subito: l'ho copiato negli appunti."));
    }
    await send([this], many ? `\x1b[200~${line}\x1b[201~` : line);
    this.term.focus();
  }

  /** Il prompt può arrivare a pezzi: si scrive quando tace. */
  private place() {
    if (!this.draft) return;
    clearTimeout(this.drafting);
    this.drafting = window.setTimeout(() => {
      if (!this.draft || this.disposed || !this.live || !this.memory.idle()) return;
      const text = this.draft;
      this.draft = "";
      void this.put(text).catch(fail);
    }, 500);
  }

  words() {
    editWords(this.tab.session?.id ?? "", this.tab.title, applySettings);
  }

  /** Immagini nel terminale (sixel e iTerm2), con un tetto alla memoria: le più vecchie lasciano il posto. */
  showImages() {
    if (settings.images === !!this.images || !this.term.element) return;
    if (this.images) {
      this.images.dispose();
      this.images = null;
      return;
    }
    // Una più grande dei limiti si scarta prima di disegnarla.
    const images = new ImageAddon({ pixelLimit: 8_388_608, storageLimit: 64, sixelSizeLimit: 10_000_000, iipSizeLimit: 10_000_000 });
    try {
      this.term.loadAddon(images);
      this.images = images;
    } catch (e) {
      // Il terminale funziona anche senza.
      console.warn(e);
    }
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

  /** Il programma sullo schermo usa il mouse; con Maiusc il clic torna nostro. */
  private busyMouse(e: MouseEvent) {
    return this.term.modes.mouseTrackingMode !== "none" && !e.shiftKey;
  }

  /** Motivo per cui chiedere conferma prima di incollare. */
  private risky(text: string): "" | "prod" | "lines" {
    if (!/[\r\n]/.test(text.trim())) return "";
    const to: Pane[] = broadcast ? [this, ...targets()] : [this];
    return to.some((p) => !!p.tab.session && envOf(p.tab.session) === "prod") ? "prod" : settings.confirmPaste ? "lines" : "";
  }

  private async pasteText(text: string) {
    const risk = this.risky(text);
    if (risk) {
      const start = text.length > 600 ? `${text.slice(0, 600)}…` : text;
      if (!(await confirm(risk === "prod" ? tr("Incollare più righe in produzione?") : tr("Incollare più righe?"), start, tr("Incolla")))) return;
    }
    this.term.focus();
    if (this.slow(text)) return this.pasteSlowly(text);
    this.term.paste(text);
  }

  // ---- porta seriale ----

  private get serial() {
    const s = this.tab.session;
    return s && protocol(s) === "serial" ? s : null;
  }

  private slow(text: string) {
    return !!this.serial?.pasteDelay && /[\r\n]/.test(text.trim());
  }

  /** Una riga alla volta, con la pausa scelta nella connessione. */
  private async pasteSlowly(text: string) {
    if (!this.live || this.halt) return;
    const to = broadcast ? targets() : [this];
    const lines = text.replace(/\r\n?/g, "\n").split("\n");
    // L'ultimo a capo chiude la riga, non ne apre un'altra.
    const count = lines.length - +!lines[lines.length - 1];
    let on = true;
    this.halt = () => { on = false; };
    const note = this.notify(tr("Ferma"));
    try {
      for (let i = 0; i < count && on && this.live; i++) {
        note.text(tr`Incollo la riga ${i + 1} di ${count}`, i / count);
        const last = i === lines.length - 1;
        await send(to.filter((p) => p.live), last ? lines[i] : `${lines[i]}\r`);
        if (!last) await new Promise((ok) => setTimeout(ok, this.serial!.pasteDelay));
      }
    } finally {
      this.halt = null;
      note.close();
    }
  }

  serialItems(): [string, () => unknown][] {
    if (!this.serial) return [];
    const signal = async (line: "dtr" | "rts") => {
      const on = !this.lines[line];
      await invoke("serial_signal", { id: this.id, line, on });
      this.lines[line] = on;
    };
    const look = (k: "hex" | "time") => {
      this.lens[k] = !this.lens[k];
      this.lens.reset();
      this.term.write("\r\n");
    };
    return [
      [this.lens.hex ? tr("Torna alla vista normale") : tr("Vista esadecimale"), () => look("hex")],
      [this.lens.time ? tr("Nascondi l'ora di ogni riga") : tr("Mostra l'ora di ogni riga"), () => look("time")],
      ...(this.live && !this.halt ? [
        [tr("Invia un file…"), () => this.sendFile()],
        [tr("Invia Break"), () => invoke("serial_signal", { id: this.id, line: "break" })],
        [this.lines.dtr ? tr("Spegni DTR") : tr("Accendi DTR"), () => signal("dtr")],
        // Con RTS/CTS il segnale lo comanda la porta.
        ...(this.serial.flow === "rtscts" ? [] : [[this.lines.rts ? tr("Spegni RTS") : tr("Accendi RTS"), () => signal("rts")]]),
      ] as [string, () => unknown][] : []),
    ];
  }

  private async sendFile() {
    const r = await dialog({
      title: tr("Invia un file"),
      message: tr("Avvia prima la ricezione sul dispositivo, poi scegli qui lo stesso protocollo."),
      fields: [
        { name: "path", label: tr("File"), required: true, pick: { label: tr("Sfoglia…"), run: async () => { const p = await openFile({ title: tr("Invia un file") }); return typeof p === "string" ? p : null; } } },
        { name: "kind", label: tr("Protocollo"), type: "select", value: "xmodem", options: [["xmodem", "XMODEM"], ["xmodem1k", "XMODEM 1K"], ["ymodem", "YMODEM"], ["zmodem", "ZMODEM"]] },
      ],
      ok: tr("Invia"),
    });
    if (!r || !this.live || this.halt) return;
    const transferId = uid();
    const name = r.path.split(/[\\/]/).pop()!;
    this.halt = () => void invoke("transfer_cancel", { id: transferId });
    const note = this.notify(tr("Annulla"));
    note.text(tr`${name}: aspetto il dispositivo`, 0);
    const onProgress = new Channel<[number, number]>();
    onProgress.onmessage = ([done, total]) => note.text(tr`Invio di ${name}`, done / total);
    try {
      await invoke("serial_send", { id: this.id, transferId, path: r.path, kind: r.kind, onProgress });
      toast(tr`${name} inviato`);
    } catch (e) {
      fail(e);
    } finally {
      this.halt = null;
      note.close();
    }
  }

  /** Aspetta che il dispositivo ricompaia e riapre la porta. */
  private replug(path: string) {
    const look = async () => {
      const ports = await invoke<Port[]>("serial_ports").catch(() => [] as Port[]);
      // Nel frattempo un tasto può aver fermato l'attesa, o il pannello essere chiuso.
      if (this.retry !== timer || this.disposed) return;
      if (!ports.some((p) => p.path === path)) return wait();
      this.retry = 0;
      // Appena collegato può non essere ancora pronto: valgono i tentativi automatici.
      this.tries = 1;
      void this.open();
    };
    let timer = 0;
    const wait = () => { timer = this.retry = window.setTimeout(() => void look(), 1000); };
    wait();
  }

  /** Mostra un avviso sopra il fondo del pannello, con un pulsante per fermare. */
  private notify(stop?: string) {
    this.banner?.remove();
    const label = h("span", { role: "status" });
    const bar = h("i");
    const el = h("div", { className: "pane-note" }, label, stop && h("div", { className: "meter" }, bar), stop && h("button", { type: "button", onclick: () => this.halt?.() }, stop));
    this.el.append(el);
    this.banner = el;
    return {
      text: (t: string, part = 0) => { label.textContent = t; bar.style.width = `${part * 100}%`; },
      close: () => { el.remove(); if (this.banner === el) this.banner = null; },
    };
  }

  private rang = 0;
  /** Il campanello del terminale. Un file binario mostrato per sbaglio ne suona migliaia. */
  private ring() {
    const now = Date.now();
    if (settings.bell === "none" || now - this.rang < (settings.bell === "notify" ? 5000 : 300)) return;
    this.rang = now;
    if (settings.bell === "sound") beep();
    else if (settings.bell === "flash") {
      this.el.animate([{ outline: "4px solid var(--accent)", outlineOffset: "-4px" }, { outline: "4px solid transparent", outlineOffset: "-4px" }], 450);
    } else {
      toast(tr`${this.tab.title} ha suonato il campanello`);
      void getCurrentWindow().requestUserAttention(UserAttentionType.Informational).catch(() => {});
    }
  }

  private copied = 0;
  /** Un programma del server vuole scrivere negli appunti: si chiede una volta per server. */
  private async fromServer(data: string) {
    const text = settings.serverClipboard ? clipboardText(data) : null;
    if (text === null) return;
    const s = this.tab.session;
    // Vale l'indirizzo, non il nome: cambiando server si chiede di nuovo.
    const who = s ? [address(s), jumpOf(s)].filter(Boolean).join(" ") : "local";
    if (!Object.hasOwn(settings.clipboardHosts, who)) {
      const waiting = clipboardAsk.has(who);
      clipboardAsk.set(who, text);
      if (waiting) return;
      const ok = await confirm(tr("Permettere di scrivere negli appunti?"),
        tr`Un programma su ${this.tab.title} vuole copiare del testo nei tuoi appunti. Non potrà mai leggerli. La risposta vale anche in futuro per questo server: si cambia dalle impostazioni.`, tr("Permetti"));
      const last = clipboardAsk.get(who)!;
      clipboardAsk.delete(who);
      // Nel frattempo può essere stato spento tutto.
      if (!settings.serverClipboard) return;
      settings.clipboardHosts = { ...settings.clipboardHosts, [who]: ok };
      applySettings();
      return ok ? this.store(last) : undefined;
    }
    if (settings.clipboardHosts[who]) await this.store(text);
  }

  private async store(text: string) {
    await writeText(text);
    // Chi incolla deve sapere da dove arriva il testo, senza una pioggia di avvisi.
    if (Date.now() - this.copied > 3000) toast(tr`Copiato negli appunti da ${this.tab.title}`);
    this.copied = Date.now();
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
    this.showImages();
    this.observer.observe(this.el);
    this.fit();
  }

  paint() {
    this.el.style.background = terminalTheme(this.tab.session?.scheme).background!;
    this.el.classList.toggle("paper", lightTerminal(this.tab.session?.scheme));
  }

  fit() {
    if (this.el.offsetWidth > 20 && this.el.offsetHeight > 20 && this.term.element) this.fitter.fit();
  }

  private input(d: string) {
    if (this.halt) {
      // Altri tasti si mescolerebbero ai dati in partenza.
      if (d === "\x1b") this.halt();
    } else if (this.live) {
      // Chi scrive da sé ha già altro da fare; le risposte automatiche del terminale iniziano con ESC.
      if (!d.startsWith("\x1b")) this.draft = "";
      send(broadcast ? targets() : [this], d).catch(fail);
    } else if (!this.opening && !d.startsWith("\x1b")) {
      // Le sequenze che iniziano con ESC le manda anche il terminale da solo.
      const waiting = this.retry;
      clearTimeout(this.retry);
      this.retry = this.tries = 0;
      this.lost = false;
      if (d === "\r") void this.open();
      else if (waiting) this.say(tr("Riconnessione automatica fermata. Premi Invio per riprovare."));
    }
  }

  private key(e: KeyboardEvent): boolean {
    // xterm conosce solo sì o no: il lato si decide a ogni tasto.
    if (isMac) this.term.options.macOptionIsMeta = optionIsMeta(settings.optionMeta);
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
    const r = await askTape(tr`Lavoro su ${this.tab.title}`, this.tellable);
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

  private helpBar: HTMLElement | null = null;
  /** Un errore che ferma il terminale: accanto c'è la pagina che lo spiega. */
  private sorry(text: string) {
    this.say(`\x1b[22;31m${text}\x1b[39;2m\n${tr("Premi Invio per riprovare.")}`);
    const button = helpButton(text);
    if (button) this.el.append((this.helpBar = h("div", { className: "help-bar" }, button)));
  }

  /** Programma un nuovo tentativo; `false` se non è il caso. */
  private again(reason: string): boolean {
    if (!settings.reconnect || this.disposed) return false;
    if (this.serial && reason.startsWith("Dispositivo scollegato")) {
      this.say(tr("Dispositivo scollegato. Riapro la porta appena torna; un tasto per fermare."));
      this.replug(this.serial.host);
      return true;
    }
    this.lost = true;
    // Subito, se la linea reggeva da un po': così un server che chiude appena
    // aperto non viene richiamato senza sosta.
    const now = this.hurry || (!this.tries && Date.now() - this.since > 30000);
    this.hurry = false;
    if (this.tries >= 8) return false;
    const wait = Math.min(60, 2 ** ++this.tries);
    this.say(now ? tr`${engine(reason)}. Riconnessione…` : tr`${engine(reason)}. Nuovo tentativo tra ${wait} secondi. Invio per provare subito, un altro tasto per fermare.`);
    this.retry = window.setTimeout(() => {
      this.retry = 0;
      void this.open(true);
    }, now ? 0 : wait * 1000);
    return true;
  }

  /** La rete è cambiata o il computer si è risvegliato: non si aspetta oltre. */
  network() {
    if (!this.lost || this.disposed || !settings.reconnect) return;
    if (this.opening) { this.hurry = true; return; }
    clearTimeout(this.retry);
    this.retry = 0;
    // Con la rete nuova i tentativi ripartono da capo.
    this.tries = 1;
    void this.open(true);
  }

  /** `automatic`: nessuno l'ha chiesto, riparte da solo dopo una caduta. */
  async open(automatic = false) {
    this.tab.automatic = automatic;
    this.opening = true;
    this.helpBar?.remove();
    this.memory.reopened();
    this.folder = null;
    this.host = "";
    this.tells = this.silent = this.entered = false;
    this.lens.reset();
    let acked = 0;
    // Ogni apertura ha un id proprio: messaggi tardivi non confondono la nuova.
    const id = (this.id = uid());
    let ended = false;
    let note: ReturnType<typeof this.notify> | undefined;
    const onMessage = (m: ArrayBuffer | { exit: string } | { note: string }) => {
      if (m instanceof ArrayBuffer) {
        const n = m.byteLength;
        this.noticed();
        const data = new Uint8Array(m);
        if (this.waiting && hasText(data)) {
          this.waiting = false;
          note?.close();
        }
        this.term.write(this.lens.feed(data, new Date(), this.term.cols), () => {
          this.memory.heard();
          this.check();
          this.place();
          acked += n;
          if (acked >= 65536) {
            void invoke("term_ack", { id, bytes: acked });
            acked = 0;
          }
        });
      } else if ("note" in m) {
        if (id === this.id) fail(m.note);
      } else {
        ended = true;
        note?.close();
        if (id !== this.id || this.disposed) return;
        this.live = this.recording = false;
        if (this.kept && m.exit.startsWith("Sessione terminata")) void forget(this.keep).catch(fail);
        void invoke("term_close", { id });
        if (/^(Connessione interrotta|Dispositivo scollegato)/.test(m.exit) && this.again(m.exit)) return this.changed();
        this.say(tr`${engine(m.exit)}. Premi Invio per riaprire.`);
        this.changed();
      }
    };
    try {
      const { cols, rows } = this.term;
      // Un canale vale per una sola chiamata: se fallisce il motore lo chiude,
      // e riusandolo il terminale resterebbe muto.
      const args = () => {
        const ch = new Channel<ArrayBuffer | { exit: string } | { note: string }>();
        ch.onmessage = onMessage;
        return { termId: id, cols, rows, onOutput: ch };
      };
      const s = this.tab.session;
      /** Com'era la sessione sul server: "new", "back" o vuoto. */
      let there = "";
      if (s) {
        // Senza SSH né jump host non c'è una connessione condivisa da rifare.
        const ssh = isSsh(s) as boolean;
        const shared = ssh || !!jumpOf(s);
        const start = async () => {
          await this.startLog(s);
          if (!ssh) return invoke("net_open", { connId: this.tab.connId, session: s, ...args() });
          // tmux ridisegna tutto lo schermo: ciò che c'era passa prima nello storico.
          const { baseY, cursorY } = this.term.buffer.active;
          if (this.keep && baseY + cursorY) this.term.write("\r\n".repeat(this.term.rows));
          there = await invoke<string>("shell_open", { connId: this.tab.connId, keep: this.keep || null, ...args() });
        };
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
          if (!automatic) this.say(tr("Riconnessione…"));
          // Un altro pannello può averla già rifatta nel frattempo.
          await this.tab.connect(this.tab.connId === before);
          await start();
        }
      } else {
        const shell = this.tab.shell ?? localShell();
        if (shell.distro) {
          // Una distribuzione spenta ci mette anche mezzo minuto, senza scrivere nulla.
          this.waiting = true;
          note = this.notify();
          note.text(tr`Avvio di ${shell.distro}…`);
        }
        await invoke("local_open", { shell, ...args() });
      }
      if (this.disposed) return void invoke("term_close", { id });
      // La conferma dell'invio multiplo valeva per i terminali attivi allora.
      if (broadcast && !!this.tab.session && envOf(this.tab.session) === "prod" && !this.tab.panes.some((p) => p.live)) {
        void setBroadcast(null);
        toast(tr`Invio multiplo spento: ${this.tab.title} è in produzione.`);
      }
      this.live = !ended;
      this.kept = !!there;
      if (s && this.keep) this.keeping(s, there);
      this.tries = 0;
      this.lost = this.hurry = false;
      this.since = Date.now();
      this.lines = { dtr: true, rts: true };
      // Chi riprende il lavoro lo trova com'era: niente comando iniziale.
      const first = there === "back" ? [] : [s && isSsh(s) ? s.startCommand : "", this.initial].filter(Boolean);
      this.initial = "";
      if (this.live && first.length) await write([id], first.map((c) => `${c}\r`).join(""));
      // La finestra può essere cambiata durante la connessione.
      if (this.term.cols !== cols || this.term.rows !== rows) {
        void invoke("term_resize", { id, cols: this.term.cols, rows: this.term.rows });
      }
    } catch (e) {
      note?.close();
      // Durante una riconnessione automatica si insiste solo sui problemi di rete.
      const personal = PERSONAL.test(String(e));
      if (personal) this.lost = false;
      if (!this.disposed && !(this.tries && !personal && this.again(String(e)))) this.sorry(explain(e));
    } finally {
      this.opening = false;
      this.changed();
    }
  }

  /** Dice com'è andata a chi si aspetta di ritrovare il lavoro. */
  private keeping(s: Session, there: string) {
    if (there === "new" && isKept(this.keep)) toast(tr("Il lavoro di prima non c'è più: il server è stato riavviato o qualcuno l'ha chiuso. Questo terminale è nuovo."), true);
    else if (there === "new" && !this.tab.warned && waiting(s, tabs.flatMap((t) => t.panes.map((p) => p.keep)))) {
      this.tab.warned = true;
      toast(tr("Su questo server hai lasciato del lavoro aperto"), false, [tr("Mostra"), () => openLeftovers(s)]);
    }
    if (there) return void remember(this.keep, s).catch(fail);
    if (this.tab.warned) return;
    this.tab.warned = true;
    toast(tr("Su questo server manca tmux: se cade la linea ciò che è in esecuzione si ferma. I dettagli sono nella barra in basso."), true);
  }

  /** Se il file non si può creare lo si dice, ma il terminale si apre lo stesso. */
  private async startLog(s: Session) {
    if (this.log || this.disposed || !wanted(s)) return;
    const log = await Log.start(this.term, s, () => this.changed()).catch((e) => fail(tr`Registro automatico non avviato: ${engine(e)}`));
    if (!log) return;
    this.log = log;
    if (this.disposed) void log.end();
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
    clearTimeout(this.listen);
    this.marks.dispose();
    this.observer.disconnect();
    this.memory.dispose();
    void this.log?.end().catch(fail);
    const closed = invoke("term_close", { id: this.id });
    this.term.dispose();
    this.el.remove();
    return closed;
  }
}

/** Parte di spazio della prima metà di un pannello diviso. */
const partOf = (box: Element) => {
  const [a, b] = [box.firstElementChild, box.lastElementChild].map((e) => parseFloat((e as HTMLElement).style.flexGrow) || 1);
  return a / (a + b);
};

export class Tab {
  connId = uid();
  panes: Pane[] = [];
  /** Assente nelle schede con una vista propria. */
  current?: Pane;
  view: View | null = null;
  activity = false;
  /** Nome dato dalla persona; vuoto = quello della connessione. */
  custom = "";
  /** Resta a sinistra e non si chiude con un clic distratto. */
  pinned = false;
  story: Story | null = null;
  el = h("div", { className: "tab-body" });
  connected = false;
  /** Per un file: la scheda da cui è stato aperto. */
  from?: Tab;
  runningTunnels = new Map<string, number>();
  /** Come è protetto ogni salto, finché è connessa. */
  info: ConnInfo[] = [];
  /** Shell dei terminali locali di questa scheda. */
  shell?: Shell;
  /** Cartella mostrata nel pannello File. */
  path = "";
  /** Mostra ogni passo dell'accesso, per capire dove si ferma. */
  detail = false;
  /** Il prossimo collegamento parte da solo: nessuno può rispondere sulla chiave cambiata. */
  automatic = false;
  /** Già avvisato di ciò che manca, o che è rimasto aperto, sul server. */
  warned = false;
  private connecting: Promise<void> | null = null;
  /** È già stata connessa: ciò che è stato scritto allora vale ancora. */
  private again = false;
  /** La vista ha perso la linea e aspetta di riprenderla. */
  private dropped = false;
  private silent = 0;
  private notice = h("p", { className: "silence", role: "timer", hidden: true });
  /** Tunnel da tenere aperti, con la porta avuta: dopo una caduta tornano uguali. */
  private kept = new Map<string, Session["tunnels"][number]>();
  private disposed = false;

  /**
   * `extra`: scheda di servizio (file, cruscotto) che si affianca a una
   * sessione, con una connessione propria e senza riaprirne i tunnel.
   */
  constructor(public session: Session | null, public name = "Locale", public extra = false) {
    this.el.append(this.notice);
  }

  /** Chi ha la connessione: per un file è la scheda da cui viene, finché è aperta. */
  get host(): Tab {
    return this.from && inUse(this.from) ? this.from : this;
  }

  get title() {
    if (this.custom) return this.custom;
    if (!this.session) return this.shell?.name ? shellName(this.shell) : tr(this.name);
    return this.extra ? `${tr(this.name)}: ${label(this.session)}` : label(this.session);
  }

  get live() {
    return this.view ? this.view.live : this.panes.some((p) => p.live);
  }

  changed() {
    onChange();
  }

  step(text: string) {
    this.current?.term.write(`\x1b[90m· ${text.replace(/[\x00-\x1f\x7f-\x9f]/g, " ")}\x1b[0m\r\n`);
  }

  get state(): "on" | "wait" | "off" | "mute" {
    if (this.connecting) return "wait";
    if (this.silent) return "mute";
    return this.live ? "on" : "off";
  }

  /** Secondi passati senza risposte dal server; 0 quando torna. */
  quiet(secs: number) {
    const changed = !this.silent !== !secs;
    this.silent = secs;
    this.notice.hidden = !secs;
    this.notice.textContent = tr`Nessuna risposta da ${secs} secondi`;
    if (changed) onChange();
  }

  /** La connessione è caduta. I terminali se ne accorgono da soli. */
  closed() {
    this.quiet(0);
    if (!this.view) return;
    this.automatic = this.dropped = settings.reconnect;
    this.view.lost?.();
  }

  network() {
    for (const p of this.panes) p.network();
    if (!this.dropped || this.connecting || !settings.reconnect) return;
    this.automatic = true;
    this.view?.lost?.();
  }

  connect(force = false): Promise<void> {
    if (this.connecting) return this.connecting;
    if (this.connected && !force) return Promise.resolve();
    const { automatic, again } = this;
    this.automatic = false;
    this.quiet(0);
    const run = async () => {
      if (this.connected) {
        this.connected = false;
        this.runningTunnels.clear();
        this.info = [];
        await invoke("disconnect", { connId: this.connId });
        this.connId = uid();
      }
      if (this.session?.x11 && isSsh(this.session) && !automatic && !this.extra) await prepareGraphics();
      await invoke("connect", { connId: this.connId, session: this.session, automatic, again, detail: this.detail });
      if (this.disposed) {
        await invoke("disconnect", { connId: this.connId });
        throw tr("Scheda chiusa");
      }
      this.connected = this.again = true;
      // Le connessioni dirette senza SSH non hanno nulla da dire.
      this.info = await invoke<ConnInfo[]>("conn_info", { connId: this.connId }).catch(() => []);
      this.dropped = false;
      if (!isSsh(this.session) || this.extra) return;
      // Alla riconnessione tornano quelli che erano aperti, sulle stesse porte.
      const mine = this.session.tunnels;
      const list = again ? [...this.kept.values()].filter((t) => t.id.startsWith("link:") || mine.some((x) => x.id === t.id)) : mine;
      for (const t of list) {
        this.kept.set(t.id, t);
        await this.startTunnel(t).catch((e) => {
          fail(e);
          if (again && t.kind === "remote") this.insist(t.id, this.connId);
        });
      }
    };
    this.connecting = run().catch((e) => {
      if (PERSONAL.test(String(e))) this.dropped = false;
      throw e;
    }).finally(() => {
      this.connecting = null;
      onChange();
    });
    onChange();
    return this.connecting;
  }

  /** Dopo una caduta il server può tenere occupata la porta per un po': si riprova in silenzio. */
  private insist(id: string, conn: string) {
    window.setTimeout(() => {
      const t = this.kept.get(id);
      // Nel frattempo può essere stato tolto, riacceso a mano o ripreso da un'altra connessione.
      if (!t || this.disposed || this.connId !== conn || this.runningTunnels.has(id) || !this.session?.tunnels.some((x) => x.id === id)) return;
      this.startTunnel(t).catch(() => this.insist(id, conn));
    }, 10000);
  }

  async startTunnel(t: Session["tunnels"][number]) {
    const port = await invoke<number>("tunnel_start", { connId: this.connId, spec: t });
    this.runningTunnels.set(t.id, port);
    // La porta scelta dal server può essere ancora occupata dalla linea caduta.
    this.kept.set(t.id, t.kind === "remote" ? t : { ...t, listenPort: port });
    onChange();
  }

  async stopTunnel(id: string) {
    await invoke("tunnel_stop", { connId: this.connId, id });
    this.runningTunnels.delete(id);
    this.kept.delete(id);
    onChange();
  }

  /** Si è fermato il tunnel che la scheda usava senza averlo aperto. `again`: torna alla prossima connessione. */
  lostTunnel(id: string, again: boolean) {
    if (!again) this.kept.delete(id);
    if (this.runningTunnels.delete(id)) onChange();
  }

  start(view?: View, command = "", keep = "") {
    const make = this.session && viewFor[protocol(this.session)];
    this.view = view ?? make?.(this) ?? null;
    if (this.view) {
      this.el.append(this.view.el);
      this.view.start?.();
      this.view.focus?.();
      return onChange();
    }
    const p = new Pane(this, keep);
    p.initial = command;
    this.panes.push(p);
    this.current = p;
    this.el.append(p.el);
    p.mount();
    p.term.focus();
    void p.open();
  }

  /** `command`: da eseguire nel pannello nuovo; `keep`: lavoro sul server da riprendere. */
  split(from: Pane, dir: "row" | "column", command = "", keep = "") {
    const p = new Pane(this, keep);
    p.initial = command;
    const box = h("div", { className: `split ${dir}` });
    const grip = h("div", { className: "grip" });
    box.style.flex = from.el.style.flex;
    from.el.replaceWith(box);
    from.el.style.flex = p.el.style.flex = "1 1 0";
    box.append(from.el, grip, p.el);
    const place = (f: number) => {
      const part = Math.min(0.9, Math.max(0.1, f));
      (box.firstElementChild as HTMLElement).style.flex = `${part} 1 0`;
      (box.lastElementChild as HTMLElement).style.flex = `${1 - part} 1 0`;
    };
    splitter(grip, tr("Spazio tra i due pannelli"), dir === "row", () => partOf(box) * 100, (step) => { place(partOf(box) + step * 0.05); onChange(); });
    grip.onpointerdown = (e) => {
      const r = box.getBoundingClientRect();
      drag(e, (ev) => {
        place(dir === "row" ? (ev.clientX - r.left) / r.width : (ev.clientY - r.top) / r.height);
      }, onChange);
    };
    this.panes.push(p);
    p.mount();
    p.term.focus();
    void p.open();
    return p;
  }

  /** Come sono divisi i pannelli, per ritrovarli la prossima volta. */
  get shape(): Shape {
    const read = (el: Element | undefined): Shape => {
      if (!el?.classList.contains("split")) return null;
      return { dir: el.classList.contains("row") ? "row" : "column", at: Math.round(partOf(el) * 1000) / 1000, a: read(el.firstElementChild!), b: read(el.lastElementChild!) };
    };
    return read([...this.el.children].find((e) => e.classList.contains("split")));
  }

  /** I lavori sul server mostrati dai pannelli, nell'ordine in cui si vedono. */
  get keeps(): string[] {
    return [...this.panes].sort((a, b) => (a.el.compareDocumentPosition(b.el) & Node.DOCUMENT_POSITION_FOLLOWING ? -1 : 1)).map((p) => p.keep);
  }

  /** Divide un pannello com'era quando è stato salvato; `keep`: vedi `keeps`. */
  arrange(shape: Shape | undefined, keep: string[] = [], from = this.current) {
    if (!shape || !from) return;
    const n = leaves(shape.a);
    const p = this.split(from, shape.dir, "", keep[n]);
    from.el.style.flex = `${shape.at} 1 0`;
    p.el.style.flex = `${1 - shape.at} 1 0`;
    this.arrange(shape.a, keep.slice(0, n), from);
    this.arrange(shape.b, keep.slice(n), p);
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
    if (p.live && p.kept) toast(tr("Quello che era nel pannello continua sul server"), false, [tr("Chiudi sul server"), () => endKept(this.connId, p.keep)]);
    void p.dispose();
    this.panes = this.panes.filter((x) => x !== p);
    box.replaceWith(other);
    this.current = this.panes.find((x) => other.contains(x.el)) ?? this.panes[0];
    this.current.term.focus();
    this.story?.paint();
    paintBroadcast();
    onChange();
  }

  dispose() {
    this.disposed = true;
    const ends: Promise<unknown>[] = this.panes.map((p) => p.dispose());
    ends.push(Promise.resolve(this.view?.dispose?.()));
    if (this.session) ends.push(invoke("disconnect", { connId: this.connId }));
    this.el.remove();
    return Promise.allSettled(ends);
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

/** Apre un terminale, eventualmente eseguendo subito un comando; `shell` vale per quelli locali, `keep` riprende un lavoro sul server, `detail` racconta l'accesso. */
export function openTab(session: Session | null, command = "", shell?: Shell, keep = "", detail = false) {
  if (session) openHooks.forEach((f) => f(session));
  const t = new Tab(session && structuredClone(session));
  if (!session) t.shell = localShell(shell);
  t.detail = detail;
  mountTab(t, undefined, command, keep);
}

/** Scrive un comando in un terminale libero di questa connessione, o in uno nuovo. Non lo esegue. */
export function compose(session: Session, text: string) {
  const free = (p: Pane) => p.live && p.memory.idle();
  const t = tabs.find((x) => !x.view && x.session?.id === session.id && x.panes.some(free));
  if (t) {
    if (!t.current || !free(t.current)) t.current = t.panes.find(free)!;
    activate(t);
    return t.current.put(text);
  }
  openTab(session);
  const p = active?.current;
  if (p) p.draft = text;
}

/** Menu con le shell trovate su questo computer. */
export async function shellMenu(e: MouseEvent) {
  if (!shells.length) await loadShells();
  menu(e, shells.map((s): MenuItem => [shellName(s), () => openTab(null, "", s)]));
}

/** Apre una vista di servizio legata a una sessione SSH. */
export function openExtra(session: Session, name: string, make: (t: Tab) => View) {
  // Se la connessione è stata modificata la vecchia scheda punta a un altro server.
  const where = (s: Session) => JSON.stringify([s.id, s.host, s.port, userOf(s), jumpOf(s), s.identity, s.auth, s.keyPath, envOf(s), s.proxy, s.agent, s.agentKey, s.legacy, s.tls, s.base, s.region]);
  const open = tabs.find((t) => t.extra && t.name === name && !!t.session && where(t.session) === where(session));
  if (open) return activate(open);
  openHooks.forEach((f) => f(session));
  const t = new Tab(structuredClone(session), name, true);
  mountTab(t, make(t));
}

/** Apre un file accanto alla scheda `from`, che gli presta la connessione. */
export function openFileTab(from: Tab, name: string, make: (t: Tab) => View) {
  const t = new Tab(structuredClone(from.session), name, true);
  t.from = from.host;
  mountTab(t, make(t));
}

/** Apre una vista, o torna a quella già aperta con lo stesso titolo. */
export function openView(title: string, make: (t: Tab) => View) {
  const open = tabs.find((t) => t.view && !t.session && t.name === title);
  if (open) return activate(open);
  const t = new Tab(null, title);
  mountTab(t, make(t));
}

function mountTab(t: Tab, view?: View, command = "", keep = "") {
  tabs.push(t);
  document.getElementById("work")!.append(t.el);
  activate(t);
  t.start(view, command, keep);
}

/** Cambia posto a una scheda. */
export function moveTab(t: Tab, to: number) {
  tabs.splice(0, tabs.length, ...moved(tabs, t, to));
  onChange();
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
  void t.dispose();
  closeHooks.forEach((f) => f(t));
  if (active === t) activate(tabs[Math.min(i, tabs.length - 1)] ?? null);
  else onChange();
}

/** Prima di ricaricare la pagina: nel motore resterebbero aperti senza nessuno ad ascoltarli. */
export function abandon() {
  // Le schede da ritrovare restano quelle che si vedevano.
  onChange = () => {};
  return Promise.race([Promise.all(tabs.map((t) => t.dispose())), new Promise((ok) => setTimeout(ok, 3000))]);
}

export async function askClose(t: Tab) {
  const busy = t.extra ? t.view?.busy : t.live && (t.session || t.view);
  if (t.view?.unsaved) {
    if (!(await confirm(tr("Scartare le modifiche?"), tr`${t.title} ha modifiche non salvate.`, tr("Scarta")))) return;
  } else if (busy || t.pinned) {
    const kept = t.panes.filter((p) => p.live && p.kept);
    const rest = !kept.length || t.panes.some((p) => p.live && !p.kept);
    const r = await dialog({
      title: tr`Chiudere ${t.title}?`,
      message: !busy ? tr("L'hai fissata: chiudendola non torna al prossimo avvio.") : [
        kept.length && tr("I programmi continuano sul server: li ritrovi in \"Lavori aperti sul server\"."),
        rest && (kept.length ? tr("I pannelli senza tmux invece si interrompono.") : tr("È ancora attiva: i programmi in esecuzione al suo interno potrebbero interrompersi.")),
      ].filter(Boolean).join(" "),
      fields: kept.length ? [{ name: "end", label: tr("Interrompili anche sul server"), type: "checkbox" }] : [],
      ok: tr("Chiudi"),
    });
    if (!r) return;
    if (r.end) for (const p of kept) await endKept(t.connId, p.keep).catch(fail);
  }
  closeTab(t);
}
