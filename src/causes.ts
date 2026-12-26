// Spiegare un errore con il modello locale: che cosa gli si manda e che cosa si accetta.
// Il testo del server è un dato: può contenere frasi scritte apposta per il modello.
// Perciò i comandi che il modello propone passano da regole fisse, che lui non può cambiare.
import { asLine, readOnly, risks } from "./risks";
import SYSTEM from "./prompt-spiega.txt?raw";
// Il compito è ripetuto in fondo ai dati: una risposta del server non deve cambiarlo.
import DATA from "./prompt-spiega-dati.txt?raw";
import { mask } from "./tape";
import { lang, tr } from "./i18n";

export interface Trouble {
  /** Vuoto quando si spiega un testo selezionato. */
  cmd: string;
  code?: number;
  out: string[];
}
export interface Raw { successo: string; cause: string[]; comandi: { comando: string; perche: string }[] }
export interface Hint { cmd: string; why: string; warnings: string[] }
export interface Explained { what: string; causes: string[]; hints: Hint[]; /** Comandi proposti e non mostrati. */ dropped: number }

/** Copre i segreti riconosciuti e toglie ciò che non si vedrebbe sullo schermo. */
export function clean(t: Trouble): Trouble {
  const lines = t.out.flatMap((l) => l.split(/[\r\n\v\f\u0085\u2028\u2029]+/)).map((l) => l.replace(/\t/g, " ").replace(/[\x00-\x1f\x7f-\x9f\u200b-\u200f\u202a-\u202e\u2060-\u2069\ufeff]|[\u{e0000}-\u{e007f}]/gu, "").trimEnd());
  const [safe] = mask([{ cmd: t.cmd, out: lines.filter(Boolean), at: 0, keep: true }]).acts;
  return { cmd: safe.cmd, code: t.code, out: safe.out };
}

/** I segni con cui il modello riconosce l'inizio di un ordine, scritti da un server, non devono valere. */
const inert = (t: string) => t.replace(/<(?=[|/\w])|(?<=[|\w])>/g, (c) => (c === "<" ? "< " : " >"));

/** Della risposta contano l'inizio e la fine: di solito l'errore sta in fondo. */
const HEAD = 15;
const TAIL = 45;

/** `t` già passato da `clean`. */
export function prompt(t: Trouble): [system: string, data: string] {
  const all = t.out.map((l) => `| ${inert(l.slice(0, 240))}`);
  const lines = all.length > HEAD + TAIL ? [...all.slice(0, HEAD), "| …", ...all.slice(-TAIL)] : all;
  const cmd = inert(t.cmd.slice(0, 1500)).split("\n").map((l) => `| $ ${l}`).join("\n");
  const head = t.cmd ? `COMANDO DATO DALLA PERSONA${t.code ? ` (codice ${t.code})` : ""}\n${cmd}\n\n` : "";
  return [
    SYSTEM.replace("{lingua}", new Intl.DisplayNames("it", { type: "language" }).of(lang)!),
    DATA.replace(/\{(comando|testo)\}/g, (_, k) => (k === "comando" ? head : lines.join("\n") || "| (nessuna risposta)")),
  ];
}

const text = { type: "string" };
export const SCHEMA = {
  type: "object", required: ["successo", "cause", "comandi"], additionalProperties: false,
  properties: {
    successo: text,
    cause: { type: "array", maxItems: 3, items: text },
    comandi: { type: "array", maxItems: 4, items: { type: "object", required: ["comando", "perche"], additionalProperties: false, properties: { comando: text, perche: text } } },
  },
};

/** Programmi che eseguono testo altrui o parlano con altri computer. */
const REACH = /(^|[\s|;&(])(curl|wget|nc|ncat|socat|telnet|ssh|scp|sftp|rsync|eval|source|exec|xargs|base64|xxd|openssl|python\d?|perl|ruby|node|php|(ba|z|da|k|fi)?sh)(?=\s|$)/;

/** Ciò che il modello ha scritto, ripulito. Il testo resta testo; i comandi passano solo se le regole lo permettono. */
export function accept(raw: Raw, t: Trouble): Explained {
  const line = (x: unknown, max: number) => String(x ?? "").replace(/[\x00-\x1f\x7f-\x9f\u200b-\u200f\u2028-\u202e\u2060-\u2069\ufeff]+/g, " ").trim().slice(0, max);
  // Per la shell le virgolette e le barre attorno a un nome non lo cambiano.
  const plain = (x: string) => x.replace(/["'\\]/g, "");
  const out = t.out.join(" ").toLowerCase();
  const said = new Set(`${out} ${plain(out)}`.match(/[\w-]+/g));
  const mine = new Set(t.cmd.toLowerCase().match(/[\w-]+/g));
  const hints: Hint[] = [];
  const all = Array.isArray(raw.comandi) ? raw.comandi.slice(0, 4) : [];
  for (const c of all) {
    const cmd = asLine(String(c?.comando ?? "").replace(/^\s*\$\s+/, ""));
    if (cmd === null || cmd.includes("\n") || cmd.length > 300 || hints.some((h) => h.cmd === cmd)) continue;
    const warnings = risks(cmd);
    if (!readOnly(cmd)) {
      // Se cambia qualcosa, non deve averlo suggerito il server né raggiungere altri computer.
      const bare = plain(cmd);
      const programs = bare.toLowerCase().split(/[|;&]+/).map((p) => /^\s*(?:sudo\s+)?([\w.-]+)/.exec(p)?.[1] ?? "");
      if (REACH.test(cmd) || REACH.test(bare) || programs.some((p) => said.has(p) && !mine.has(p))) continue;
      if (!warnings.length) warnings.push(tr("Può cambiare qualcosa sul server: leggilo bene prima di eseguirlo."));
    }
    hints.push({ cmd, why: line(c.perche, 300), warnings });
  }
  return { what: line(raw.successo, 1200), causes: (Array.isArray(raw.cause) ? raw.cause : []).slice(0, 3).map((c) => line(c, 400)).filter(Boolean), hints, dropped: all.length - hints.length };
}
