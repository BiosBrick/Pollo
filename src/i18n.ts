// Lingue: nel codice i testi sono in italiano e fanno da chiave per le traduzioni.
// Ogni file in src/lingue è una lingua in più: compare da sola nelle impostazioni.
import * as en from "./en";
import { settings } from "./settings";
import { choose, engineText, reader, shape as strip, translate, type Language } from "./translate";

const files = import.meta.glob<Language>("./lingue/*.ts", { eager: true });
const all: Record<string, Language> = { en, ...Object.fromEntries(Object.entries(files).map(([path, l]) => [path.replace(/^.*\/|\.ts$/g, ""), l])) };

/** Codice e nome di ogni lingua disponibile. */
export const LANGUAGES: [code: string, name: string][] = Object.entries(all).map(([code, l]) => [code, l.NAME]);

const spoken = navigator.languages ?? [navigator.language];
/** Fissata all'avvio: cambia ricaricando la finestra. */
export const lang = choose(settings.language, spoken, LANGUAGES.map(([code]) => code));
/** Dove cercare una traduzione: un testo che manca si vede in inglese. */
const chain = lang === "it" || lang === "en" ? [all[lang]] : [all[lang], en];

/** Per date e orari vale la variante del sistema, se la lingua è la stessa. */
export const locale = spoken.find((l) => l.split("-")[0] === lang) ?? (lang === "en" ? "en-GB" : lang);
document.documentElement.lang = lang;

/** Traduce un testo: tr("Salva") oppure tr`Eliminare ${nome}?`. */
export function tr(text: string): string;
export function tr(parts: TemplateStringsArray, ...values: unknown[]): string;
export function tr(text: string | TemplateStringsArray, ...values: unknown[]): string {
  return translate(typeof text === "string" ? text : text.reduce((a, p, i) => `${a}{${i - 1}}${p}`), values, chain, lang);
}

const read = reader(Object.keys(en.ENGINE));
/** Traduce un messaggio del motore, che arriva già composto. */
export const engine = (message: unknown): string => (lang === "it" ? String(message) : engineText(String(message), read, chain));
/** Traduce un messaggio del motore che arriva come testo fisso e valori. */
export const engineStep = (text: string, values: string[]) => (chain.find((l) => l.ENGINE[text])?.ENGINE[text] ?? text).replace(/\{(\d)\}/g, (_, i) => values[+i]);
/** Un messaggio del motore senza indirizzi, nomi e altri valori. */
export const shape = (message: string) => strip(message, read);
