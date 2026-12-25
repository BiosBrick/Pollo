// Scorciatoie scelte dalla persona. Una combinazione si scrive "Meta+Shift+d":
// lettere e simboli sono quelli stampati sulla tastiera in uso, le cifre seguono la posizione.
import { isMac } from "./api";
import { tr } from "./i18n";
import type { Command } from "./palette";
import { settings } from "./settings";

export interface Action extends Command {
  id: string;
  /** Nome fisso per le impostazioni, se il titolo cambia. */
  name?: string;
  /** Serve un terminale davanti: altrimenti il tasto non è nostro. */
  here?: boolean;
  /** Ha una scorciatoia, ma nella palette non avrebbe senso. */
  hidden?: boolean;
  /** Con i tasti si comporta diversamente, es. mostra e nasconde. */
  press?: () => unknown;
}

const M = isMac ? "Meta+" : "Ctrl+Shift+";
const DEFAULTS: Record<string, string[]> = {
  palette: [`${M}k`], new: [`${M}n`], local: [`${M}t`], home: [`${M}o`], close: [`${M}w`],
  right: [`${M}d`], down: [isMac ? "Meta+Shift+d" : `${M}e`], find: [`${M}f`], story: [`${M}j`],
  previous: [`${M}ArrowUp`], next: [`${M}ArrowDown`], settings: [isMac ? "Meta+," : `${M}i`],
  // Il più e il meno cambiano posto e maiuscola da una tastiera all'altra.
  bigger: isMac ? ["Meta++", "Meta+=", "Meta+Shift++", "Meta+Shift+="] : [`${M}+`, `${M}*`, `${M}=`],
  smaller: isMac ? ["Meta+-", "Meta+Shift+_"] : [`${M}-`, `${M}_`],
  normal: [`${M}0`],
  zone: ["Shift+F6"],
  ...Object.fromEntries([1, 2, 3, 4, 5, 6, 7, 8, 9].map((n) => [`tab:${n}`, [`${M}${n}`]])),
};

/** Tasti che il sistema o il terminale usano già per copiare, incollare e uscire. */
const RESERVED = isMac
  ? ["Meta+c", "Meta+v", "Meta+x", "Meta+a", "Meta+z", "Meta+Shift+z", "Meta+q", "Meta+h", "Alt+Meta+h", "Meta+m", "Ctrl+Meta+f"]
  : ["Ctrl+Shift+c", "Ctrl+Shift+v", "Alt+F4"];
export const reserved = (combo: string) => RESERVED.includes(combo);

/** Simboli nella posizione americana: per gli alfabeti senza quei caratteri. */
const PLACES: Record<string, string> = { Comma: ",", Period: ".", Slash: "/", Semicolon: ";", Quote: "'", BracketLeft: "[", BracketRight: "]", Backslash: "\\", Backquote: "`", Minus: "-", Equal: "=" };

type Press = Pick<KeyboardEvent, "key" | "code" | "keyCode" | "ctrlKey" | "altKey" | "shiftKey" | "metaKey" | "getModifierState">;

/** Nomi possibili della combinazione premuta, il più preciso per primo; vuoto se non può essere una scorciatoia. */
export function combos(e: Press): string[] {
  const { key, code } = e;
  if (["Control", "Shift", "Alt", "Meta", "AltGraph", "CapsLock", "Fn", "OS", "Process", "Unidentified"].includes(key)) return [];
  // Su Windows e Linux AltGr scrive caratteri come @ e €, non è Ctrl+Alt.
  if (!isMac && e.getModifierState("AltGraph")) return [];
  const digit = /^Digit(\d)$/.exec(code)?.[1];
  const letter = /^[a-z]$/i.test(key) ? key.toLowerCase()
    // Con Option il carattere cambia (å, ∂); il codice del tasto resta la lettera della tastiera in uso.
    : e.keyCode >= 65 && e.keyCode <= 90 ? String.fromCharCode(e.keyCode + 32)
    : /^Key[A-Z]$/.test(code) && !/^[!-~]$/.test(key) ? code.slice(3).toLowerCase() : "";
  const ascii = /^[!-~]$/.test(key);
  const names = digit ? [digit] : letter ? [letter] : ascii ? [key]
    : [...(key.length === 1 && key !== " " ? [key.toLowerCase()] : key === " " ? ["Space"] : key === "Dead" ? [] : [key]), ...(PLACES[code] ? [PLACES[code]] : [])];
  const mods = [e.ctrlKey && "Ctrl+", e.altKey && "Alt+", e.metaKey && "Meta+", e.shiftKey && "Shift+"].filter(Boolean).join("");
  return names.map((n) => order(mods + n));
}

const split = (combo: string) => /^((?:(?:Ctrl|Alt|Meta|Shift)\+)*)([\s\S]+)$/.exec(combo)!;
/** Modificatori sempre nello stesso ordine, qualunque sia quello scritto. */
const order = (combo: string) => {
  const [, mods, key] = split(combo);
  return ["Ctrl+", "Alt+", "Meta+", "Shift+"].filter((m) => mods.includes(m)).join("") + key;
};

/** Senza un modificatore ruberebbe un tasto che serve a scrivere. */
export const usable = (combo: string) => {
  const [, mods, key] = split(combo);
  return /Ctrl|Alt|Meta/.test(mods) || /^F\d+$/.test(key);
};

/** Combinazione da leggere: "⌘⇧D" su Mac, "Ctrl+Shift+D" altrove. */
export function show(combo: string): string {
  const [, mods, key] = split(combo);
  const arrows: Record<string, string> = { ArrowUp: "↑", ArrowDown: "↓", ArrowLeft: "←", ArrowRight: "→", Space: tr("Spazio"), "-": "−" };
  const name = arrows[key] ?? (key.length === 1 ? key.toUpperCase() : key);
  if (isMac) return mods.replace("Ctrl+", "⌃").replace("Alt+", "⌥").replace("Meta+", "⌘").replace("Shift+", "⇧") + name;
  return mods.replace("Meta+", navigator.userAgent.includes("Windows") ? "Win+" : "Super+") + name;
}

const taken = (combo: string) => Object.values(settings.keys).includes(combo);

/** Tasti di un'azione. Quelli scelti dalla persona vincono sugli originali delle altre. */
export function keysOf(id: string): string[] {
  const mine = settings.keys[id];
  return mine === undefined ? (DEFAULTS[id] ?? []).filter((c) => !taken(c)) : mine ? [mine] : [];
}
export const original = (id: string): string => DEFAULTS[id]?.[0] ?? "";

/** Tasti da mostrare accanto a un'azione; vuoto se non ne ha. */
export const shown = (id: string) => (keysOf(id)[0] ? show(keysOf(id)[0]) : "");
/** Testo di un pulsante con la sua scorciatoia tra parentesi. */
export const withKeys = (text: string, id: string) => (shown(id) ? `${text} (${shown(id)})` : text);

/** Azioni che rispondono a una combinazione. */
export const owners = (combo: string): string[] =>
  [...new Set([...Object.keys(settings.keys), ...Object.keys(DEFAULTS)])].filter((id) => keysOf(id).includes(combo));

/** Azioni legate al tasto premuto; vuoto = il tasto è del terminale. */
export function pressed(e: Press): string[] {
  for (const c of combos(e)) {
    const ids = usable(c) ? owners(c) : [];
    if (ids.length) return ids;
  }
  return [];
}

/** Nuove preferenze dopo aver dato `combo` a `id`, togliendola a chi l'aveva; "" = nessuna scorciatoia. */
export function assign(id: string, combo: string): Record<string, string> {
  // Chi usava l'originale la riprende da solo se un giorno torna libera.
  const next = Object.fromEntries(Object.entries(settings.keys).map(([k, v]) => [k, combo && v === combo ? "" : v]));
  if (combo === original(id)) delete next[id];
  else next[id] = combo;
  return next;
}

/** Elenco delle azioni, fornito dalla finestra principale. */
let source: () => Action[] = () => [];
export const setActions = (f: typeof source) => { source = f; };
export const actions = () => source();

/** Vero mentre le impostazioni aspettano i nuovi tasti: nessuna azione deve partire. */
export const capture = { on: false };
