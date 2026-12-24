// Preferenze dell'app: una sola copia, salvata a ogni modifica.
import type { ITheme } from "@xterm/xterm";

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
    "#6b7a8a", "#ff9095", "#a4e8b0", "#ffe27a", "#96ccff", "#e2c5ff", "#9aeaea", "#ffffff"]) },
  giorno: { name: "Giorno", theme: scheme(["#ffffff", "#1d2732", "#b86e00", "#cfe0f2",
    "#1d2732", "#c0262d", "#1f7a34", "#8a5a00", "#0b62b8", "#8037b8", "#0b7285", "#6b7785",
    "#5b6875", "#d9383f", "#2c8f43", "#9c6a00", "#1f78d1", "#9750cf", "#178599", "#3b4754"]) },
  abisso: { name: "Abisso", theme: scheme(["#071426", "#c9dcf2", "#5ad1ff", "#1d3b60",
    "#14263d", "#ff7a85", "#6fdba6", "#f3cf6b", "#69aaff", "#b9a2ff", "#5ad1ff", "#c9dcf2",
    "#5c7896", "#ff9ea6", "#98ebc2", "#ffe199", "#96c4ff", "#d0c0ff", "#90e1ff", "#f2f8ff"]) },
  bosco: { name: "Bosco", theme: scheme(["#121a14", "#d8e4d5", "#c8e06a", "#33482f",
    "#26332a", "#f07f6b", "#8fd17a", "#e6c65c", "#7fb8d6", "#cfa3c9", "#7ccfb4", "#d8e4d5",
    "#74866f", "#f7a393", "#b1e3a0", "#f2da8a", "#a5d0e8", "#e0c0dc", "#a2e2cd", "#f6fbf4"]) },
  brace: { name: "Brace", theme: scheme(["#1d1412", "#f0ded3", "#ff9d4d", "#54362c",
    "#38261f", "#ff7461", "#a9cf78", "#f7bd59", "#8fb6e8", "#e39cc0", "#83cdbf", "#f0ded3",
    "#927568", "#ff9c8e", "#c5e09f", "#fbd48c", "#b3cef2", "#efbdd5", "#a9e0d5", "#fff8f3"]) },
  contrasto: { name: "Alto contrasto", theme: scheme(["#000000", "#ffffff", "#ffff00", "#4d4d9e",
    "#3a3a3a", "#ff7070", "#5cff5c", "#ffff50", "#7ab8ff", "#ff8cff", "#50ffff", "#ffffff",
    "#a8a8a8", "#ffa0a0", "#a0ffa0", "#ffffa0", "#b0d6ff", "#ffb8ff", "#b0ffff", "#ffffff"]) },
};

const DEFAULTS = {
  language: "system" as "system" | "it" | "en",
  fontSize: 13,
  fontFamily: "",
  theme: "dark" as "dark" | "light" | "system",
  /** "auto" segue il tema dell'app. */
  scheme: "auto",
  scrollback: 10000,
  cursor: "block" as "block" | "bar" | "underline",
  copyOnSelect: false,
  reconnect: true,
  /** Programma con cui aprire i file remoti; vuoto = quello di testo del sistema. */
  editor: "",
  accent: "giallo",
  /** Riconosce i comandi eseguiti e segnala cosa cambia. */
  memory: true,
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

function read(): Settings {
  let saved: Partial<Settings> = {};
  try {
    // La prima versione salvava solo queste due voci, separate.
    saved = localStorage.settings
      ? JSON.parse(localStorage.settings)
      : { ...(localStorage.fontSize && { fontSize: +localStorage.fontSize }), ...(localStorage.theme && { theme: localStorage.theme }) };
  } catch {
    // Preferenze illeggibili: si riparte da quelle iniziali.
  }
  return { ...DEFAULTS, ...saved };
}

export const DEFAULT_SETTINGS: Readonly<Settings> = DEFAULTS;
export const settings = read();
export const saveSettings = () => { localStorage.settings = JSON.stringify(settings); };

export const systemLight = matchMedia("(prefers-color-scheme: light)");
export const isLight = () => (settings.theme === "system" ? systemLight.matches : settings.theme === "light");
export const terminalTheme = (): ITheme =>
  (SCHEMES[settings.scheme] ?? (isLight() ? SCHEMES.giorno : SCHEMES.notte)).theme;
/** Sfondo del terminale chiaro: i testi sovrapposti devono essere scuri. */
export const lightTerminal = () => {
  const [r, g, b] = [1, 3, 5].map((i) => parseInt(terminalTheme().background!.slice(i, i + 2), 16));
  return r * 0.299 + g * 0.587 + b * 0.114 > 140;
};
export const terminalFont = () =>
  `${settings.fontFamily ? `${JSON.stringify(settings.fontFamily)}, ` : ""}"JetBrains Mono", "SF Mono", Menlo, "Cascadia Mono", Consolas, "DejaVu Sans Mono", monospace`;
