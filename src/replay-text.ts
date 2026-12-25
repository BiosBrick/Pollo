// Testo di una guida da ripetere: parti variabili, valori al posto giusto ed esportazione
// come script. Qui nulla tocca lo schermo.
import { quote } from "./folder";
import { trouble } from "./interactive";
import { tr } from "./i18n";
import { risks } from "./risks";
import type { Act, Guide } from "./tape";

export interface Step {
  title: string;
  text: string;
  /** Il comando, con le parti variabili scritte ‹così›. */
  cmd: string;
  /** Com'era nella guida. */
  was: string;
  out: string[];
  /** Il codice con cui era finito. */
  code: number;
  check: boolean;
  full: boolean;
  keep: boolean;
}

const PART = /‹([^‹›\n]{1,60})›/g;
const HIDDEN = tr("‹segreto›").slice(1, -1);
export const SERVER = tr("server");
export const USER = tr("utente");
/** Le registrazioni mettono ‹segreto› al posto delle password, nella lingua di allora. */
export const isSecret = (name: string) => /^(segreto|secret)\b/i.test(name) || name.startsWith(HIDDEN);
export const names = (steps: Step[]) => [...new Set(steps.filter((s) => s.keep).flatMap((s) => [...s.cmd.matchAll(PART)].map((m) => m[1])))];

/** I passi di una guida. Ogni password coperta ha un nome suo: potrebbero essere diverse. */
export function steps(g: Guide, acts: Act[] = []): Step[] {
  const all = g.steps.reduce((n, s) => n + [...s.cmd.matchAll(PART)].filter((m) => isSecret(m[1])).length, 0);
  let n = 0;
  return g.steps.map((s) => {
    const cmd = s.cmd.replace(PART, (part, name: string) => (isSecret(name) && all > 1 ? `‹${name} ${++n}›` : part));
    // Le guide vecchie non hanno il codice: lo sa la registrazione.
    const code = s.code ?? acts.find((a) => a.keep && a.cmd === s.cmd)?.code ?? 0;
    return { title: s.title, text: s.text, cmd, was: cmd, out: s.out, code, check: s.check, full: !!s.full, keep: true };
  });
}

/** Vuole dire la stessa cosa tra qualunque virgolette. */
const BARE = /^[\w@%+=:,./-]+$/;
/** La prima parte variabile che cade dove un valore potrebbe diventare un comando. */
function unsure(cmd: string, values?: Map<string, string>): string | null {
  let found: string | null = null;
  place(cmd, (name, at) => { if (at === "unsure" && !BARE.test(values?.get(name) ?? "")) found ??= name; return ""; });
  return found;
}
const byHand = (name: string) => tr`Qui un valore potrebbe diventare un pezzo di comando: scrivi a mano ${`‹${name}›`}.`;

/** Perché il passo non può partire alla cieca. `values`: se ci sono già, si guardano anche quelli. */
export const blocked = (s: Pick<Step, "cmd" | "was" | "full">, values?: Map<string, string>) =>
  trouble(s.cmd) ?? ((name) => name && byHand(name))(unsure(s.cmd, values)) ?? (s.full && s.cmd === s.was ? tr("Quando l'hai registrato ha usato un programma a tutto schermo: qui non si può ripetere. Cambialo, oppure fallo a mano e saltalo.") : null);

/** `raw`: la shell non sostituisce nulla. `unsure`: non si sa come leggerebbe un valore con spazi o simboli. */
type Place = "plain" | "single" | "double" | "ansi" | "tick" | "here" | "raw" | "unsure";
/** Ciò che può stare prima di un comando. */
const START = /(^|[;&|(\n`]|\b(then|do|else|elif|if|while|until)\b|[!{])\s*$/;

/** Sostituisce ogni parte variabile, sapendo tra quali virgolette cade. */
export function place(cmd: string, put: (name: string, at: Place) => string): string {
  let out = "";
  const stack: ("paren" | "double" | "tick" | "math" | "brace")[] = [];
  /** Un `case` dentro `"$(…)"`: le sue parentesi non si sanno più contare. */
  let lost = false;
  const here: { end: string; tabs: boolean; raw: boolean }[] = [];
  const top = () => stack[stack.length - 1];
  const parts = (text: string, at: Place) => text.replace(PART, (_, name: string) => put(name, at));
  for (let i = 0; i < cmd.length;) {
    const rest = cmd.slice(i);
    const c = cmd[i];
    const plain = !["double", "math", "brace"].includes(top());
    let m: RegExpExecArray | null;
    if ((m = /^‹([^‹›\n]{1,60})›/.exec(rest))) out += put(m[1], lost || stack.includes("math") || stack.includes("brace") ? "unsure" : top() === "double" ? "double" : stack.includes("tick") ? "tick" : "plain");
    else if ((m = /^\\[\s\S]?/.exec(rest))) out += m[0];
    else if (plain && (m = /^\$'((?:\\[\s\S]|[^'\\])*)'?/.exec(rest))) out += parts(m[0], "ansi");
    else if (plain && (m = /^'[^']*'?/.exec(rest))) out += parts(m[0], "single");
    else if (plain && (m = /^<<<|^<<(-?)[ \t]*(?:'([^'\n]+)'|"([^"\n]+)"|(\\?)([A-Za-z_]\w*))/.exec(rest))) {
      const end = m[2] ?? m[3] ?? m[5];
      if (end) here.push({ end, tabs: !!m[1], raw: !m[5] || !!m[4] });
      out += m[0];
    } else if (plain && c === "#" && /(^|[\s;&|(])$/.test(cmd.slice(0, i)) && (m = /^[^\n]*/.exec(rest))) out += parts(m[0], "raw");
    else if (c === "\n" && plain && here.length) {
      // Da qui cominciano i testi degli heredoc annunciati nella riga.
      m = /^\n/.exec(rest);
      out += "\n";
      let at = i + 1;
      let runs = false;
      while (here.length && at < cmd.length) {
        const h = here[0];
        const stop = cmd.indexOf("\n", at) < 0 ? cmd.length : cmd.indexOf("\n", at) + 1;
        const line = cmd.slice(at, stop);
        if ((h.tabs ? line.replace(/^\t+/, "") : line).replace(/\n$/, "") === h.end) { here.shift(); out += line; runs = false; }
        else {
          // Un comando dentro il testo ha virgolette sue.
          runs ||= /\$[({[]|`/.test(line);
          out += parts(line, h.raw ? "raw" : runs ? "unsure" : "here");
        }
        at = stop;
      }
      i = at;
      continue;
    } else {
      if (plain && stack.includes("double") && /^case\s/.test(rest) && START.test(cmd.slice(0, i))) lost = true;
      m = /^(\$?\(\((?=[\s\S])|\$[({]|[\s\S])/.exec(rest)!;
      if (m[0] === "((" && !plain) m = /^\(/.exec(rest)!;
      // Un conto: `<<` sposta i bit, e le virgolette non proteggono.
      if (m[0].endsWith("((")) stack.push("math", "math");
      else if (m[0] === "${") { if (!plain) stack.push("brace"); }
      else if (top() === "brace" && c === "}") stack.pop();
      else if (top() === "brace" && c === '"') { /* Dentro le virgolette di fuori: la shell le legge a modo suo. */ }
      else if (top() === "math" && (c === "(" || c === ")")) c === "(" ? stack.push("math") : stack.pop();
      else if (m[0] === "$(" || (c === "(" && plain)) stack.push("paren");
      else if (c === ")" && top() === "paren") stack.pop();
      else if (c === '"') top() === "double" ? stack.pop() : stack.push("double");
      else if (c === "`") top() === "tick" ? stack.pop() : stack.push("tick");
      out += m[0];
    }
    i += m![0].length;
  }
  return out;
}

/** Il valore scritto in modo che per la shell sia solo testo. */
export function quoted(v: string, at: Place): string {
  const plain = BARE.test(v) ? v : quote(v);
  switch (at) {
    case "plain": return plain;
    case "tick": return plain.replace(/[\\$`]/g, "\\$&");
    case "single": return quote(v).slice(1, -1);
    case "ansi": return v.replace(/[\\']/g, "\\$&");
    case "double": return v.replace(/[\\"$`]/g, "\\$&");
    case "here": return v.replace(/[\\$`]/g, "\\$&");
    default: return v;
  }
}

/** Il comando da eseguire. Una parte senza valore resta scritta com'è. */
export const fill = (cmd: string, values: Map<string, string>) => place(cmd, (name, at) => (values.has(name) && (at !== "unsure" || BARE.test(values.get(name)!)) ? quoted(values.get(name)!, at) : `‹${name}›`));
/** Lo stesso comando da mostrare: le password restano ‹coperte›. */
export const shown = (cmd: string, values: Map<string, string>) => fill(cmd, new Map([...values].filter(([k]) => !isSecret(k))));

/** Nomi e indirizzi che su un altro server potrebbero essere diversi. */
export function guesses(list: Step[]): string[] {
  const text = list.filter((s) => s.keep).map((s) => s.cmd.replace(PART, " ")).join("\n");
  const FILES = /\.(conf|cfg|ini|json|ya?ml|toml|xml|html?|css|m?js|ts|php|py|rb|sh|go|rs|java|sql|db|log|txt|md|csv|env|service|timer|socket|target|gz|tgz|xz|bz2|zip|tar|deb|rpm|key|pem|crt|csr|pub|list|repo|so|d|old|bak|orig|local|lock|sock|pid)$/i;
  const found = [
    ...[...text.matchAll(/\b[\w.+-]+@[\w-]+(?:\.[\w-]+)+\b/g)].map((m) => m[0]),
    ...[...text.matchAll(/(?<![\w.])(?:\d{1,3}\.){3}\d{1,3}(?![\w.])/g)].map((m) => m[0]).filter((x) => !/^(127\.|0\.0\.0\.0|255\.)/.test(x)),
    ...[...text.matchAll(/(?<![\w@./-])(?:https?:\/\/)?((?:[a-z0-9-]+\.)+[a-z]{2,})(?![\w-])/gi)].map((m) => m[1]).filter((x) => !FILES.test(x)),
    ...[...text.matchAll(/\/home\/([\w.-]+)/g)].map((m) => m[1]),
  ];
  return [...new Set(found)].slice(0, 12);
}

/** Cambia un testo in una parte variabile in tutti i comandi, non dentro quelle che ci sono già. */
export function replaceAll(list: Step[], text: string, name: string) {
  const clean = name.replace(/[‹›\n]/g, "").trim().slice(0, 60);
  if (!text || !clean) return 0;
  let n = 0;
  for (const s of list) s.cmd = s.cmd.split(/(‹[^‹›\n]{1,60}›)/).map((p, i) => (i % 2 ? p : p.split(text).map((x, k) => (k && n++, x)).join(`‹${clean}›`))).join("");
  return n;
}

const line = (t: string) => t.replace(/[\r\n\u2028\u2029]+/g, " ").trim();
const comment = (t: string) => t.split(/\r\n|[\r\n\u2028\u2029]/).map((l) => `# ${l}`.trimEnd()).join("\n");
const str = (t: string) => quote(line(t));

/** La guida come script per bash: chiede i valori, si ferma ai comandi rischiosi e al primo passo diverso. */
export function script(title: string, goal: string, list: Step[]): string {
  const kept = list.filter((s) => s.keep);
  const vars = new Map<string, string>();
  for (const name of names(kept)) {
    const base = `G_${name.normalize("NFD").replace(/[^A-Za-z0-9]+/g, "_").replace(/^_|_$/g, "").toUpperCase() || "X"}`;
    let id = base;
    for (let i = 2; [...vars.values()].includes(id); i++) id = `${base}_${i}`;
    vars.set(name, id);
  }
  const out = ["#!/usr/bin/env bash", comment(title), ...(goal.trim() ? [comment(goal)] : []), "",
    `fine() { [ "$1" = "$2" ] || { printf '%s\\n' ${str(tr("Mi fermo: questo passo è finito in modo diverso."))}" $3 ($1)" >&2; exit 1; }; }`,
    `sicuro() { printf '%s\\n' "$@"; read -r -p ${str(tr("Continuare? [s/N]"))}" " r </dev/tty; case $r in [sSyY]*) ;; *) exit 1;; esac; }`, ""];
  for (const [name, id] of vars) out.push(`read -r ${isSecret(name) ? "-s " : ""}-p ${str(name)}": " ${id} </dev/tty${isSecret(name) ? "; echo" : ""}`);
  if (vars.size) out.push("");
  kept.forEach((s, i) => {
    const name = `${i + 1}. ${line(s.title)}`;
    out.push(comment(name), ...(s.text.trim() ? [comment(s.text.trim())] : []));
    let bad = blocked(s);
    const cmd = place(s.cmd, (v, at) => {
      const id = vars.get(v)!;
      if (at === "unsure") return `‹${v}›`;
      if (at === "raw") { bad ??= tr`Qui la shell non sostituisce le variabili: scrivi a mano ${`‹${v}›`}.`; return `‹${v}›`; }
      return at === "single" ? `'"$${id}"'` : at === "ansi" ? `'"$${id}"$'` : at === "double" || at === "here" ? `\${${id}}` : `"$${id}"`;
    });
    if (bad) return out.push(comment(`${tr("Da fare a mano:")} ${bad}`), comment(cmd), "");
    const danger = dangers(s.cmd);
    if (danger.length) out.push(`sicuro ${str(name)} ${danger.map(str).join(" ")} ${str(s.cmd)}`);
    out.push(cmd, `fine $? ${s.code} ${str(name)}`, "");
    return;
  });
  return `${out.join("\n").trimEnd()}\n`;
}

/** Come i rischi di una guida, ma la password qui la si chiede: non serve avvisare che manca. */
export const dangers = (cmd: string) => risks(cmd.replace(PART, (p, name: string) => (isSecret(name) ? "x" : p)));
