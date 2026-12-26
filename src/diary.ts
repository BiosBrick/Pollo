// Registro locale dell'app: gli errori mostrati alla persona, senza i loro dati.
// Il file lo scrive il motore, che lo tiene su questo computer.
import { invoke } from "@tauri-apps/api/core";
import { shape } from "./i18n";

let last = "";
let when = 0;

/** Per un errore del programma bastano il tipo e i punti del codice: il messaggio può contenere dati. */
const crash = (e: Error) => `${/^\w{1,30}$/.test(e.name) ? e.name : "Error"} ${[...(e.stack ?? "").matchAll(/([\w.-]{1,40}\.[jt]s)[^\s:]*(:\d+:\d+)/g)].slice(0, 3).map((m) => m[1] + m[2]).join(" ")}`.trim();

/** Segna un errore. I testi non riconosciuti non si scrivono: potrebbero contenere qualsiasi cosa. */
export function trace(e: unknown) {
  const text = e instanceof Error ? crash(e) : shape(String(e).slice(0, 4000));
  // Lo stesso errore passa spesso da due punti.
  if (!text || (text === last && Date.now() - when < 2000)) return;
  [last, when] = [text, Date.now()];
  void invoke("diary_add", { text }).catch(() => {});
}

addEventListener("error", (e) => trace(e.error ?? new Error()));
addEventListener("unhandledrejection", (e) => trace(e.reason));
