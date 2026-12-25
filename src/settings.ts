// Preferenze dell'app: una sola copia, salvata a ogni modifica in settings.json.
import type { ITheme } from "@xterm/xterm";
import { load, save } from "./data";
import type { OptionMeta } from "./comfort";
import type { Scheme } from "./schemes";
import type { Shell } from "./api";
import type { Defaults } from "./defaults";
import type { Saved } from "./layout";
import type { Word } from "./marks";

type Colors = [bg: string, fg: string, cursor: string, sel: string, ...ansi: string[]];
const scheme = ([background, foreground, cursor, selectionBackground, ...a]: Colors): ITheme => ({
  background, foreground, cursor, cursorAccent: background, selectionBackground,
  black: a[0], red: a[1], green: a[2], yellow: a[3], blue: a[4], magenta: a[5], cyan: a[6], white: a[7],
  brightBlack: a[8], brightRed: a[9], brightGreen: a[10], brightYellow: a[11],
  brightBlue: a[12], brightMagenta: a[13], brightCyan: a[14], brightWhite: a[15],
});

/** Schemi di colori disegnati per quest'app. */
export const SCHEMES: Record<string, { name: string; theme: ITheme }> = {
  notte: { name: "Notte", theme: scheme(["#12181f", "#dbe2ea", "#ffd23f", "#3a4a5c",
    "#2a3440", "#ff6b70", "#7fd88f", "#ffd23f", "#6cb6ff", "#d2a8ff", "#6fdcdc", "#dbe2ea",
    "#738292", "#ff9095", "#a4e8b0", "#ffe27a", "#96ccff", "#e2c5ff", "#9aeaea", "#ffffff"]) },
  giorno: { name: "Giorno", theme: scheme(["#ffffff", "#1d2732", "#b86e00", "#cfe0f2",
    "#1d2732", "#c0262d", "#1f7a34", "#8a5a00", "#0b62b8", "#8037b8", "#0b7285", "#6b7785",
    "#5b6875", "#d9383f", "#24873b", "#9c6a00", "#1f78d1", "#9750cf", "#138195", "#3b4754"]) },
  abisso: { name: "Abisso", theme: scheme(["#071426", "#c9dcf2", "#5ad1ff", "#1d3b60",
    "#14263d", "#ff7a85", "#6fdba6", "#f3cf6b", "#69aaff", "#b9a2ff", "#5ad1ff", "#c9dcf2",
    "#65819f", "#ff9ea6", "#98ebc2", "#ffe199", "#96c4ff", "#d0c0ff", "#90e1ff", "#f2f8ff"]) },
  bosco: { name: "Bosco", theme: scheme(["#121a14", "#d8e4d5", "#c8e06a", "#33482f",
    "#26332a", "#f07f6b", "#8fd17a", "#e6c65c", "#7fb8d6", "#cfa3c9", "#7ccfb4", "#d8e4d5",
    "#74866f", "#f7a393", "#b1e3a0", "#f2da8a", "#a5d0e8", "#e0c0dc", "#a2e2cd", "#f6fbf4"]) },
  brace: { name: "Brace", theme: scheme(["#1d1412", "#f0ded3", "#ff9d4d", "#54362c",
    "#38261f", "#ff7461", "#a9cf78", "#f7bd59", "#8fb6e8", "#e39cc0", "#83cdbf", "#f0ded3",
    "#96796c", "#ff9c8e", "#c5e09f", "#fbd48c", "#b3cef2", "#efbdd5", "#a9e0d5", "#fff8f3"]) },
  contrasto: { name: "Alto contrasto", theme: scheme(["#000000", "#ffffff", "#ffff00", "#4d4d9e",
    "#3a3a3a", "#ff7070", "#5cff5c", "#ffff50", "#7ab8ff", "#ff8cff", "#50ffff", "#ffffff",
    "#a8a8a8", "#ffa0a0", "#a0ffa0", "#ffffa0", "#b0d6ff", "#ffb8ff", "#b0ffff", "#ffffff"]) },
};

const DEFAULTS = {
  language: "system",
  fontSize: 13,
  fontFamily: "",
  theme: "dark" as "dark" | "light" | "system",
  /** "auto" segue il tema dell'app. */
  scheme: "auto",
  scrollback: 10000,
  cursor: "block" as "block" | "bar" | "underline",
  copyOnSelect: false,
  reconnect: true,
  /** Apre i collegamenti ssh:// e sftp://, sempre dopo una conferma. */
  links: false,
  /** Avvisi delle versioni nuove: "" finché non si è risposto. Li legge il motore, con questo nome. */
  updates: "" as "" | "yes" | "no",
  /** Programma con cui aprire i file remoti; vuoto = quello di testo del sistema. */
  editor: "",
  accent: "giallo",
  /** Date e permessi dei file copiati restano quelli dell'originale. */
  keepMeta: true,
  /** KB al secondo per tutti i trasferimenti insieme; 0 = nessun limite. */
  maxSpeed: 0,
  /** Shell dei terminali locali; assente = quella del sistema. */
  shell: null as Shell | null,
  /** Al posto degli argomenti normali della shell scelta. */
  shellArgs: "",
  /** Cartella iniziale; vuota = quella dell'utente. */
  shellDir: "",
  /** Regole pronte di evidenziazione accese: "error", "warning", "ip", "date". */
  highlight: [] as string[],
  /** Parole da evidenziare per ogni connessione; "" = tutte. */
  words: {} as Record<string, Word[]>,
  /** Mostra le immagini mandate dai programmi. */
  images: true,
  /** Il pannello File segue la cartella del terminale. */
  follow: false,
  /** Disposizioni di schede salvate con un nome. */
  layouts: {} as Record<string, Saved[]>,
  /** Riconosce i comandi eseguiti e segnala cosa cambia. */
  memory: true,
  /** Schemi importati o modificati. Come `keys` e `clipboardHosts` si sostituisce intero, mai sul posto. */
  custom: {} as Record<string, Scheme>,
  /** Scorciatoie diverse dalle originali; "" = tolta. */
  keys: {} as Record<string, string>,
  // Nelle comodità del terminale il valore iniziale è il comportamento di sempre.
  optionMeta: "no" as OptionMeta,
  rightClick: "menu" as "menu" | "paste",
  middleClick: "system" as "system" | "paste",
  bell: "none" as "none" | "flash" | "sound" | "notify",
  confirmPaste: false,
  /** I programmi del server possono scrivere negli appunti; leggerli mai. */
  serverClipboard: false,
  /** Risposta data per ogni server. */
  clipboardHosts: {} as Record<string, boolean>,
  /** Valori predefiniti per cartella. Si sostituisce intero, mai sul posto. */
  folders: {} as Record<string, Partial<Defaults>>,
  /** Le connessioni importate seguono ~/.ssh/config. */
  linkConfig: false,
  /** Il terminale scrive anche per i lettori di schermo: rallenta un poco, quindi si sceglie. */
  screenReader: false,
  /** Registri automatici: cartelle di connessioni da registrare, sempre. */
  logFolders: [] as string[],
  /** Dove salvarli; vuoto = tra i dati dell'app. */
  logDir: "",
  logName: "",
  /** Giorni di conservazione; 0 = per sempre. */
  logDays: 0,
  /** Versioni precedenti dei file cambiati sui server. Le legge il motore, con questi nomi. */
  versions: true,
  versionsCount: 20,
  versionsDays: 30,
  versionsMb: 200,
  /** Cronologia dei comandi: spenta finché la persona non la accende. Il motore legge questa voce e i giorni. */
  history: false,
  /** Per tutte le connessioni, oppure solo per quelle di `historyFolders`. */
  historyAll: true,
  historyFolders: [] as string[],
  /** 0 = per sempre. */
  historyDays: 90,
  /** Chiede l'esito alla shell con una funzione che vale solo per la sessione aperta. */
  historyResult: false,
};

/** Colore principale: per il tema scuro e per quello chiaro, sempre leggibile col testo scuro sopra. */
export const ACCENTS: Record<string, { name: string; colors: [string, string] }> = {
  giallo: { name: "Giallo", colors: ["#ffd23f", "#f2b705"] },
  arancio: { name: "Arancio", colors: ["#ffa24d", "#f08a24"] },
  rosa: { name: "Rosa", colors: ["#ff8fb8", "#f2729f"] },
  viola: { name: "Viola", colors: ["#c3a2ff", "#a887f5"] },
  azzurro: { name: "Azzurro", colors: ["#5cc8f5", "#35aee0"] },
  verde: { name: "Verde", colors: ["#7fd88f", "#4dbb64"] },
};
export type Settings = typeof DEFAULTS;

export const DEFAULT_SETTINGS: Readonly<Settings> = DEFAULTS;
export const settings: Settings = { ...DEFAULTS };
/** Ultimo valore salvato: si scrive solo se qualcosa è cambiato. */
let last = JSON.stringify(settings);

/** Le prime versioni tenevano le preferenze nella pagina, la primissima in due voci separate. */
function legacy(): Partial<Settings> | null {
  try {
    if (localStorage.settings) return JSON.parse(localStorage.settings);
  } catch {
    // Preferenze illeggibili: si riparte da quelle iniziali.
  }
  const old = { ...(localStorage.fontSize && { fontSize: +localStorage.fontSize }), ...(localStorage.theme && { theme: localStorage.theme }) };
  return Object.keys(old).length ? old : null;
}

const text = (v: unknown) => typeof v === "string";
const COLORS = Object.keys(SCHEMES.notte.theme).filter((c) => c !== "cursorAccent");
/** Come dev'essere ogni elemento delle voci che ne contengono altri. */
const ITEMS: { [K in keyof Settings]?: (v: any) => boolean } = {
  highlight: text, logFolders: text, historyFolders: text, keys: text, words: Array.isArray, layouts: Array.isArray,
  clipboardHosts: (v) => typeof v === "boolean", folders: (v) => !!v && typeof v === "object",
  custom: (v) => text(v?.name) && COLORS.every((c) => /^#[\da-f]{6}$/i.test(v.theme?.[c])),
};
/** Il file si può modificare a mano o importare: valgono solo le voci e gli elementi del tipo giusto. */
const clean = (saved: Partial<Settings>) =>
  Object.fromEntries(Object.entries(saved).flatMap(([k, v]) => {
    const first = Object.hasOwn(DEFAULTS, k) ? DEFAULTS[k as keyof Settings] : undefined;
    if (typeof v !== typeof first || Array.isArray(v) !== Array.isArray(first) || (v === null && first !== null)) return [];
    const ok = ITEMS[k as keyof Settings];
    return [[k, !ok ? v : Array.isArray(v) ? v.filter(ok) : Object.fromEntries(Object.entries(v as object).filter(([, x]) => ok(x)))]];
  }));

export async function loadSettings() {
  const saved = await load<Partial<Settings>>("settings");
  const old = saved ? null : legacy();
  Object.assign(settings, DEFAULTS, clean(saved ?? old ?? {}));
  // Quelle vecchie passano nel file al primo salvataggio, cioè subito.
  last = old ? "" : JSON.stringify(settings);
}

let timer = 0;
let saving: Promise<void> = Promise.resolve();
/** Un cursore trascinato cambia valore di continuo: si salva quando si ferma. */
export function saveSettings(fail: (e: unknown) => void) {
  clearTimeout(timer);
  timer = window.setTimeout(() => void flushSettings().catch(fail), 300);
}

/** Salva subito, se serve: prima di chiudere, ricaricare o esportare. */
export function flushSettings(): Promise<void> {
  clearTimeout(timer);
  const now = JSON.stringify(settings);
  if (now === last) return saving;
  const before = last;
  last = now;
  saving = save("settings", settings).then(
    () => { for (const k of ["settings", "fontSize", "theme"]) localStorage.removeItem(k); },
    (e) => { if (last === now) last = before; throw e; },
  );
  return saving;
}

export const systemLight = matchMedia("(prefers-color-scheme: light)");
export const isLight = () => (settings.theme === "system" ? systemLight.matches : settings.theme === "light");
/** Colori del terminale. `own`: schema della connessione; se non esiste più vale quello generale. */
export const terminalTheme = (own = ""): ITheme => {
  const find = (id: string) => (Object.hasOwn(SCHEMES, id) ? SCHEMES[id] : Object.hasOwn(settings.custom, id) ? settings.custom[id] : undefined);
  return (own !== "auto" && (find(own)?.theme ?? find(settings.scheme)?.theme)) || (isLight() ? SCHEMES.giorno : SCHEMES.notte).theme;
};
/** Schemi tra cui scegliere, compresi quelli della persona. */
export const allSchemes = (): [id: string, scheme: { name: string; theme: ITheme }, own: boolean][] =>
  [...Object.entries(SCHEMES).map(([k, s]) => [k, s, false] as [string, typeof s, boolean]), ...Object.entries(settings.custom).map(([k, s]) => [k, s, true] as [string, typeof s, boolean])];
/** Sfondo del terminale chiaro: i testi sovrapposti devono essere scuri. */
export const lightTerminal = (own = "") => {
  const [r, g, b] = [1, 3, 5].map((i) => parseInt(terminalTheme(own).background!.slice(i, i + 2), 16));
  return r * 0.299 + g * 0.587 + b * 0.114 > 140;
};
export const terminalFont = () =>
  `${settings.fontFamily ? `${JSON.stringify(settings.fontFamily)}, ` : ""}"JetBrains Mono", "SF Mono", Menlo, "Cascadia Mono", Consolas, "DejaVu Sans Mono", monospace`;
