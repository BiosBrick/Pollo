// Registrazioni: i comandi dati tra "Registra" e "Ferma", con esito e risposta.
// L'esito lo dice la shell stessa: le si aggiunge una funzione che vale solo
// per la sessione aperta. I segreti riconosciuti sono coperti prima di salvare.
import { load, save } from "./data";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { uid } from "./api";
import { duration } from "./story";
import { confirm, dialog, fail, h, icon, iconButton, toast } from "./ui";
import { locale, tr } from "./i18n";

export interface Act {
  cmd: string;
  /** Codice di uscita; assente se la shell non lo ha detto. */
  code?: number;
  /** Millisecondi; assente se non misurati. */
  took?: number;
  at: number;
  out: string[];
  /** Righe tolte dal mezzo di una risposta lunga. */
  cut?: number;
  /** Risposta troppo lunga: resta solo la fine. */
  tail?: boolean;
  /** Ha usato un programma a tutto schermo, come un editor. */
  full?: boolean;
  /** Da tenere nella procedura. */
  keep: boolean;
}

export interface GuideStep {
  title: string;
  text: string;
  cmd: string;
  /** Guarda soltanto: ha senso mostrare che cosa risponde. */
  check: boolean;
  out: string[];
  /** Codice con cui era finito; assente nelle guide vecchie. */
  code?: number;
  full?: boolean;
}

export interface Guide {
  title: string;
  goal: string;
  steps: GuideStep[];
  by: "ai" | "plain";
  made: number;
}

export interface Recording {
  id: string;
  name: string;
  where: string;
  at: number;
  acts: Act[];
  guide?: Guide;
}

// ---- esito dei comandi ----

/** Numero della sequenza di controllo, scelto tra quelli che nessuno usa. */
export const HOOK = 7133;

/**
 * Riga da dare a bash o zsh perché a ogni prompt dicano esito e testo
 * dell'ultimo comando. `rows` sono le righe che occupa: alla fine si cancella.
 */
const script = (rows: number) =>
  ` eval '__shn(){ __she=$?; if [ -n "$ZSH_VERSION" ]; then __shk=z; __shc=$__shp; __shp=; else __shk=b; __shc=$(HISTTIMEFORMAT= history 1 2>/dev/null); fi; ` +
  `__shc=\${__shc//[%]/%25}; __shc=\${__shc//[$__shl]/%0A}; __shc=\${__shc//[[:cntrl:]]/ }; printf "\\033]${HOOK};%s;%s;%s\\007" "$__she" "$__shk" "$__shc"; return $__she; }; ` +
  `__shx(){ __shp=$1; }; __shl=$(printf "\\nx"); __shl=\${__shl%x}; ` +
  `if [ -n "$ZSH_VERSION" ]; then eval "precmd_functions=(__shn \\\${precmd_functions:#__shn}); preexec_functions=(__shx \\\${preexec_functions:#__shx})"; ` +
  `elif [ -n "$BASH_VERSION" ]; then case "$PROMPT_COMMAND" in *__shn*) ;; *) PROMPT_COMMAND="__shn\${PROMPT_COMMAND:+;$PROMPT_COMMAND}";; esac; ` +
  `__shc=$(HISTTIMEFORMAT= history 1); case "$__shc" in *__shn*) __shc=\${__shc#"\${__shc%%[0-9]*}"}; history -d \${__shc%%[!0-9]*};; esac; fi'; printf '\\033[${rows}A\\r\\033[J'`;

/** Riga pronta per un prompt largo `col` su un terminale di `cols` colonne. */
export function hookLine(col: number, cols: number, height: number, make = script): string {
  let rows = 1;
  // Le cifre delle righe cambiano la lunghezza: bastano due giri.
  for (let i = 0; i < 2; i++) rows = Math.ceil((col + make(rows).length + 1) / cols);
  // Più alta dello schermo: meglio lasciarla che cancellare la riga sbagliata.
  let line = rows < height - 1 ? make(rows) : make(0).replace(/; printf '[^']*'$/, "");
  // Se finisse giusto sul bordo, il cursore sarebbe già una riga più sotto.
  if ((col + line.length) % cols === 0) line += " ";
  return `${line}\r`;
}

export interface Told { code: number; cmd: string; /** Numero nella cronologia (bash). */ n?: number }

export function told(data: string): Told | null {
  const m = /^(\d+);([zb]);([\s\S]*)$/.exec(data);
  if (!m) return null;
  const text = m[3].replace(/%0A/g, "\n").replace(/%25/g, "%");
  const b = m[2] === "b" ? /^\s*(\d+)\*?\s+([\s\S]*)$/.exec(text) : null;
  return { code: +m[1], cmd: (b ? b[2] : m[2] === "b" ? "" : text).trim(), n: b ? +b[1] : undefined };
}

// ---- segreti ----

const HIDDEN = tr("‹segreto›");
const VALUE = `("[^"]*"|'[^']*'|[^\\s"';&|]+)`;
// Lunghezza limitata: un testo fatto apposta terrebbe occupata l'app per secondi.
const NAME = `[\\w.-]{0,80}(?:passw(?:or)?d|passphrase|_pwd|secret|token|api[_-]?key|access[_-]?key|credential)[\\w.-]{0,80}`;
/** Ogni regola: ciò che precede il segreto, poi il segreto. */
const RULES: RegExp[] = [
  new RegExp(`(\\b${NAME}["']?\\s*[=:]\\s*)${VALUE}`, "gi"),
  new RegExp(`(--?${NAME}\\s+)${VALUE}`, "gi"),
  new RegExp(`(\\b(?:mysql|mariadb|mysqldump|mysqladmin)\\b[^|;&\\n]*?\\s-p)${VALUE}`, "gi"),
  new RegExp(`(\\bsshpass\\s+-p\\s*)${VALUE}`, "gi"),
  new RegExp(`(\\bredis-cli\\b[^|;&\\n]*?\\s-a\\s+)${VALUE}`, "gi"),
  /(\bcurl\b[^|;&\n]*?\s(?:-u|--user)\s+["']?[^\s:"']+:)([^\s"']+)/gi,
  /(\b[a-z][\w+.-]*:\/\/[^\s:/@]*:)([^\s@/]+)(?=@)/gi,
  /(\b(?:Bearer|Basic)\s+)([\w.~+/=-]{8,})/g,
  /(\b(?:PASSWORD|IDENTIFIED\s+BY)\s+)('[^']*'|"[^"]*")/gi,
  new RegExp(`(\\b(?:echo|printf)\\s+(?:-\\w+\\s+)?)${VALUE}(?=\\s*\\|\\s*(?:sudo\\s+-S|sudo\\s+passwd|passwd|sudo\\s+chpasswd|chpasswd|docker\\s+login))`, "gi"),
  /()\b(AKIA[0-9A-Z]{16}|gh[pousr]_\w{20,}|github_pat_\w{20,}|glpat-[\w-]{16,}|xox[abprs]-[\w-]{10,}|sk-[\w-]{20,}|eyJ[\w-]{8,}\.[\w-]{8,}\.[\w-]*)/g,
];

/** Password date alle ricette da quando l'app è aperta. Restano solo in memoria, per coprirle. */
export const typedSecrets = new Set<string>();
const NAMED = /passw|passphrase|_pwd|secret|token|key|credential/i;

/** Applica le regole a un testo e aggiunge a `found` ciò che ha coperto. */
const apply = (t: string, found: Set<string>) => RULES.reduce((s, r, i) => (i < 2 && !NAMED.test(s) ? s : s.replace(r, (all, before: string, v: string) => {
  const bare = v.replace(/^(["'])([\s\S]*)\1$/, "$2");
  // Una variabile non rivela nulla.
  if (!bare || bare.includes(HIDDEN) || /^\$[\w{(]/.test(bare)) return all;
  found.add(bare);
  return before + v.replace(bare, () => HIDDEN);
})), t);
/** Copre valori noti, tutti in un passaggio e i più lunghi per primi: uno può contenerne un altro. */
const hide = (t: string, secrets: Iterable<string>) => {
  const all = [...secrets].filter(Boolean).sort((a, b) => b.length - a.length).map((v) => v.replace(/[.*+?^${}()|[\]\\]/g, "\\$&"));
  return all.length ? t.replace(new RegExp(all.join("|"), "g"), HIDDEN) : t;
};

/** Una domanda di password seguita dalla risposta, su apparati che la ripetono. */
const ASKED = /^(.*\b(?:password|passwd|passphrase|passcode|pin|otp|(?:verification|security) code|codice(?: di (?:verifica|sicurezza))?)\b[^:]{0,60}:\s+)(\S.*)$/i;

/**
 * Come `mask`, ma una riga alla volta e senza rilettura: nel dubbio copre.
 * Restituisce `null` per le righe dentro una chiave privata.
 */
export function censor(): (line: string) => string | null {
  const found = new Set<string>();
  let key = false;
  /** Ciò che precede ogni riga della chiave: numeri di `cat -n` e `grep -n`, nomi di file, segni di un diff. */
  let before = /^/;
  return (line) => {
    if (key) {
      key = !/-----END [A-Z ]*PRIVATE KEY-----/.test(line);
      if (!key) return line;
      key = [line, line.replace(before, "")].some((l) => /^\s*([A-Za-z0-9+/=]*|[A-Za-z-]+: [\w, -]*)\s*$/.test(l)) || /[A-Za-z0-9+/=]{16,}\s*$/.test(line);
      if (key) return null;
    }
    const begin = line.search(/-----BEGIN [A-Z ]*PRIVATE KEY-----/);
    if (begin >= 0) {
      key = !/-----END [A-Z ]*PRIVATE KEY-----/.test(line);
      // I numeri cambiano a ogni riga, e grep mette ":" oppure "-".
      const start = line.slice(0, begin).trim().slice(-200).replace(/\d+|[:-]|\s+|[^\w]/g, (c) => (/\d/.test(c) ? "\\d+" : /[:-]/.test(c) ? "[:-]" : /\s/.test(c) ? "\\s+" : `\\${c}`));
      before = new RegExp(`^\\s*${start}`);
      return `${line.slice(0, begin)}-----BEGIN PRIVATE KEY----- ${HIDDEN}`;
    }
    const known = hide(line, typedSecrets);
    const out = apply(known.replace(ASKED, `$1${HIDDEN}`), found);
    // Una parola comune trovata una volta non deve sparire da tutto il registro.
    for (const v of found) if (v.length < 6 || /^[a-z]+$/i.test(v) || found.size > 500) found.delete(v);
    return hide(out, found);
  };
}

/** Copre i segreti riconosciuti, ovunque ricompaiano; dice quanti erano. */
export function mask(acts: Act[]): { acts: Act[]; hidden: number } {
  const found = new Set<string>();
  for (const v of typedSecrets) if (v && acts.some((a) => a.cmd.includes(v) || a.out.join("\n").includes(v))) found.add(v);
  const block = (t: string) => t.replace(/(-----BEGIN [A-Z ]*PRIVATE KEY-----)[\s\S]*?(-----END [A-Z ]*PRIVATE KEY-----|$)/g, (_, a: string, b: string) => {
    found.add(a + b);
    return `${a}\n${HIDDEN}\n${b}`;
  });
  const first = acts.map((a) => ({ ...a, cmd: apply(block(a.cmd), found), out: apply(block(a.out.join("\n")), found) }));
  const again = [...found].filter((v) => typedSecrets.has(v) || (v.length >= 6 && !v.startsWith("-----")));
  const all = (t: string) => hide(t, again);
  return { acts: first.map((a) => ({ ...a, cmd: all(a.cmd), out: a.out ? all(a.out).split("\n") : [] })), hidden: found.size };
}

// ---- archivio ----

export let recordings: Recording[] = [];
export const loadRecordings = async () => {
  recordings = (await load<Recording[]>("recordings")) ?? [];
};
async function store(next: Recording[], silent = false) {
  // Subito in memoria: due modifiche ravvicinate non devono pestarsi.
  const old = recordings;
  recordings = next;
  try {
    await save("recordings", next, (merged) => {
      // Se intanto qui è cambiato altro, le novità arrivano col salvataggio dopo.
      if (recordings !== next) return false;
      recordings = merged;
      return true;
    });
  } catch (e) {
    recordings = old;
    throw e;
  }
  if (!silent) dispatchEvent(new Event("recordings"));
}

/** `silent`: chi scrive ha già davanti il valore nuovo. */
export const update = (id: string, change: Partial<Recording>, silent = false) =>
  store(recordings.map((r) => (r.id === id ? { ...r, ...change } : r)), silent);

/** Salva una registrazione che cresce da sola, nuova o già presente. Nome e guida restano quelli scelti intanto. */
export const put = (r: Recording) =>
  recordings.some((x) => x.id === r.id) ? update(r.id, { acts: r.acts }) : store([r, ...recordings]);

// ---- finestre ----

/** Nome e opzioni prima di iniziare. */
export async function askTape(name: string, able: boolean): Promise<{ name: string; hook: boolean } | null> {
  const v = await dialog({
    title: tr("Registra le operazioni"),
    message: tr("Lavora come sempre: da qui a Ferma tengo i comandi, l'esito e la risposta. Le password digitate di nascosto non vengono lette."),
    ok: tr("Registra"),
    fields: [
      { name: "name", label: tr("Che cosa stai per fare?"), value: name, required: true },
      { name: "hook", label: tr("Riconosci i comandi falliti"), type: "checkbox", value: able ? "1" : "", hint: tr("Aggiunge una funzione alla shell aperta, bash o zsh, che sparisce quando la chiudi. Spegnilo su router e apparati.") },
    ],
  });
  return v && { name: v.name.trim() || name, hook: !!v.hook };
}

const state = (a: Act): "ok" | "bad" | "unknown" => (a.code === undefined ? "unknown" : a.code ? "bad" : "ok");
export const outcome = (code: number) => (code === 130 ? tr("interrotto") : code === 127 ? tr("comando non trovato") : tr`errore ${code}`);

/** Rilettura di una registrazione: cosa tenere, e i segreti già coperti. */
export function review(raw: Recording, saved = false) {
  const { acts, hidden } = saved ? { acts: raw.acts.map((a) => ({ ...a })), hidden: 0 } : mask(raw.acts);
  const name = h("input", { value: raw.name, required: true, "aria-label": tr("Nome") });
  const sum = h("p", { className: "summary", role: "status" });
  const paint = () => {
    const n = acts.filter((a) => a.keep).length;
    const bad = acts.filter((a) => state(a) === "bad").length;
    const dark = acts.filter((a) => state(a) === "unknown").length;
    sum.textContent = [tr`${n} comandi da tenere su ${acts.length}`, bad && tr`falliti: ${bad}`, dark && tr`esito sconosciuto: ${dark}`].filter(Boolean).join(", ");
  };
  const rows = acts.map((a) => {
    const box = h("input", { type: "checkbox", className: "switch", checked: a.keep, "aria-label": tr`Tieni ${a.cmd}` });
    const st = state(a);
    const row = h("div", { className: `took-row ${st}${a.keep ? "" : " off"}` });
    box.onchange = () => { a.keep = box.checked; row.classList.toggle("off", !a.keep); paint(); };
    const said = st === "ok" ? tr("riuscito") : st === "bad" ? outcome(a.code!) : tr("esito sconosciuto");
    const notes = [said, a.took !== undefined && duration(a.took), a.full && tr("programma a tutto schermo: i passaggi interni non ci sono")].filter(Boolean).join(", ");
    const half = Math.min(120, a.out.length);
    const text = a.cut ? [...a.out.slice(0, half), tr`… ${a.cut} righe tolte …`, ...a.out.slice(half)] : a.out;
    row.append(h("i", { "aria-hidden": "true" }, st === "ok" ? "✓" : st === "bad" ? "✕" : "?"),
      h("div", {}, h("code", {}, a.cmd), h("small", {}, notes),
        a.out.some((l) => l.trim()) && h("details", {}, h("summary", {}, a.tail ? tr("Risposta molto lunga: ecco la fine") : tr("Risposta del server")), h("pre", {}, text.join("\n")))), box);
    return row;
  });
  const save = h("button", { type: "submit", className: "primary" }, saved ? tr("Salva") : tr("Salva e crea la guida"));
  const form = h("form", {},
    h("label", { className: "field" }, h("span", {}, tr("Nome")), name), sum,
    hidden > 0 && h("p", { className: "covered-note" }, icon("key"), hidden === 1 ? tr("Ho coperto 1 segreto. Rileggi comunque: potrei non averli riconosciuti tutti.") : tr`Ho coperto ${hidden} segreti. Rileggi comunque: potrei non averli riconosciuti tutti.`),
    h("div", { className: "taken" }, ...rows),
    h("footer", {},
      h("button", { type: "button", className: "quiet bad", onclick: () => void drop().catch(fail) }, icon("trash"), saved ? tr("Elimina") : tr("Scarta")),
      h("button", { type: "button", className: "quiet", onclick: () => void copy().catch(fail) }, icon("copy"), tr("Copia i comandi")),
      h("span", { className: "grow" }), save));
  const d = h("dialog", { className: "wizard tape" },
    h("header", {}, h("div", {}, h("h2", {}, saved ? tr("Registrazione") : tr("Registrazione finita")), h("small", {}, `${raw.where}, ${new Date(raw.at).toLocaleString(locale, { dateStyle: "medium", timeStyle: "short" })}`)),
      iconButton("close", tr("Chiudi"), () => void leave().catch(fail))),
    form);
  const first = JSON.stringify([name.value, acts]);
  const copy = async () => {
    await writeText(acts.filter((a) => a.keep).map((a) => a.cmd).join("\n"));
    toast(tr("Copiato"));
  };
  const drop = async () => {
    if (!(await confirm(tr`Eliminare ${name.value || raw.name}?`, tr("La registrazione non si potrà recuperare."), tr("Elimina")))) return;
    if (saved) await store(recordings.filter((r) => r.id !== raw.id));
    d.close();
  };
  // Una registrazione appena finita esiste solo qui: chiudere vuol dire perderla.
  const leave = () => {
    if (!saved) return drop();
    if (JSON.stringify([name.value, acts]) === first) return Promise.resolve(d.close());
    return confirm(tr("Scartare le modifiche?"), tr("Quello che hai cambiato non è stato salvato."), tr("Scarta")).then((y) => { if (y) d.close(); });
  };
  d.oncancel = (e) => { if (e.target === d) { e.preventDefault(); void leave().catch(fail); } };
  d.onclose = (e) => { if (e.target === d) d.remove(); };
  form.onsubmit = async (e) => {
    e.preventDefault();
    save.disabled = true;
    const next: Recording = { ...(recordings.find((r) => r.id === raw.id) ?? raw), name: name.value.trim() || raw.name, acts };
    try {
      await store([next, ...recordings.filter((r) => r.id !== raw.id)]);
      d.close();
      if (saved) toast(tr("Registrazione salvata"));
      else dispatchEvent(new CustomEvent("guide", { detail: next.id }));
    } catch (err) {
      fail(err);
    }
    save.disabled = false;
  };
  paint();
  document.body.append(d);
  d.showModal();
  save.focus();
}

export const recordingOf = (name: string, where: string, at: number, acts: Act[]): Recording => ({ id: uid(), name, where, at, acts });
