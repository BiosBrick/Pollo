// Testo delle ricette: parti variabili ed esportazione. Qui nulla tocca lo schermo.
import { uid } from "./api";
import { tr } from "./i18n";

export interface Recipe {
  id: string;
  name: string;
  command: string;
  run: boolean;
  /** Assenti nelle ricette delle prime versioni. */
  group?: string;
  note?: string;
  /** Importata e mai usata: la prima volta si mostra il comando intero. */
  fresh?: boolean;
}

export interface Variable {
  name: string;
  /** Password: nascosta mentre si scrive e mai salvata. */
  secret: boolean;
  value: string;
  options: string[];
  /** Può restare vuota. */
  empty: boolean;
}

const PART = /\{\{\s*([^{}]+?)\s*\}\}/g;

/** `nome`, `nome=valore`, `nome=uno|due` oppure `!password`. */
function parse(text: string): Variable {
  const secret = /^!\s*[^\s=]/.test(text);
  const body = secret ? text.slice(1).trim() : text;
  const cut = body.indexOf("=");
  const plain = { name: body, secret, value: "", options: [], empty: false };
  if (cut < 1) return plain;
  const name = body.slice(0, cut).trim();
  if (secret) return { ...plain, name };
  const options = [...new Set(body.slice(cut + 1).split("|").map((x) => x.trim()))];
  return { name, secret, value: options[0], options: options.length > 1 ? options : [], empty: options.includes("") };
}

/** Il comando a pezzi: testo fisso e parti variabili. */
export function parts(command: string): (string | Variable)[] {
  // Le parti dispari sono le variabili.
  return command.split(new RegExp(PART.source)).map((p, i) => (i % 2 ? parse(p) : p));
}

/** Le domande da fare, una per nome: vale il primo valore iniziale trovato. */
export function variables(command: string): Variable[] {
  const found = new Map<string, Variable>();
  for (const v of parts(command)) {
    if (typeof v === "string") continue;
    const old = found.get(v.name);
    if (!old) found.set(v.name, v);
    else if (old.secret || v.secret) found.set(v.name, { name: v.name, secret: true, value: "", options: [], empty: false });
    else if (!old.value && !old.empty) found.set(v.name, v);
  }
  return [...found.values()];
}

export const fill = (command: string, values: Map<string, string>) =>
  parts(command).map((p) => (typeof p === "string" ? p : values.get(p.name) ?? "")).join("");

/** Una password scritta come valore iniziale finirebbe su file: si toglie. */
export const tidy = (command: string) =>
  command.replace(PART, (all, text: string) => {
    const v = parse(text);
    return v.secret ? `{{!${v.name}}}` : all;
  });

// ---- esportazione e importazione ----

export function exported(list: Recipe[]): string {
  const recipes = list.map(({ name, group, note, command, run }) => {
    const rows = tidy(command).split("\n");
    // Più righe si leggono meglio una sotto l'altra.
    return { name, ...(group && { group }), ...(note && { description: note }), command: rows.length > 1 ? rows : rows[0], run };
  });
  return `${JSON.stringify({ shellhen: "recipes", version: 1, recipes }, null, 2)}\n`;
}

/** Senza caratteri di controllo o invisibili: potrebbero premere Invio o nascondere una parte del comando. */
const clean = (text: string) =>
  text.replace(/\r\n?/g, "\n").replace(/[\0-\x08\x0b-\x1f\x7f-\x9f\u00ad\u200b-\u200f\u2028-\u202e\u2060-\u206f\ufeff]/g, "");
const line = (x: unknown, max: number) => (typeof x === "string" ? clean(x).replace(/\s+/g, " ").trim().slice(0, max) : "");

/** Legge un file esportato. Le ricette arrivano da altri: nessuna parte da sola. */
export function imported(text: string): Recipe[] {
  let data: unknown;
  try {
    data = JSON.parse(text.replace(/^\ufeff/, ""));
  } catch {
    data = null;
  }
  const file = data as { shellhen?: unknown; version?: unknown; recipes?: unknown } | null;
  if (file?.shellhen !== "recipes" || !Array.isArray(file.recipes)) throw tr("Questo file non contiene ricette di Shellhen");
  if (file.version !== 1) throw tr("Il file viene da una versione più recente di Shellhen");
  const found = file.recipes.flatMap((x: Record<string, unknown> | null): Recipe[] => {
    const raw = Array.isArray(x?.command) ? x.command.join("\n") : x?.command;
    const command = typeof raw === "string" ? tidy(clean(raw)).trimEnd() : "";
    const name = line(x?.name, 200);
    if (!name || !command) return [];
    const group = line(x?.group, 100);
    const note = line(x?.description, 500);
    return [{ id: uid(), name, command, run: false, ...(group && { group }), ...(note && { note }), fresh: true }];
  });
  if (!found.length) throw tr("Il file non contiene ricette");
  return found;
}
