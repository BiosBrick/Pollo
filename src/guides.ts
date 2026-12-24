// Registrazioni e guide: da ciò che si è fatto a un testo da seguire.
// I comandi li mette sempre il programma, copiati dalla registrazione:
// il modello scrive soltanto titoli e spiegazioni.
import { invoke } from "@tauri-apps/api/core";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { save } from "@tauri-apps/plugin-dialog";
import { ai, ask } from "./ai";
import { bytes } from "./api";
import { openSettings } from "./preferences";
import SYSTEM from "./prompt.txt?raw";
// Il compito è ripetuto in fondo ai dati: una risposta del server non deve cambiarlo.
import DATA from "./prompt-dati.txt?raw";
import SYSTEM_TITLE from "./prompt-titolo.txt?raw";
import { recordings, review, update, type Act, type Guide, type GuideStep, type Recording } from "./tape";
import { openView, type Tab, type View } from "./terminal";
import { confirm, fail, h, icon, iconButton, toast } from "./ui";
import { lang, locale, tr } from "./i18n";

// ---- avvisi ----

/** Comandi da non copiare alla cieca. Regole fisse: su questo il modello non decide. */
const RISKS: [RegExp, () => string][] = [
  [/\brm\s+(-\w*\s+)*-\w*[rRf]|\brm\s+-|\bfind\b.*-delete\b|\bshred\b/, () => tr("Cancella file senza passare dal cestino.")],
  [/\b(docker|podman)\b.*\b(prune|rm|rmi|down\s+.*-v)\b/, () => tr("Elimina elementi di Docker: controlla prima che non servano.")],
  [/\b(DROP|TRUNCATE)\b|\bDELETE\s+FROM\b|\bdropdb\b|\bpg_restore\b.*(--clean|\s-c\b)/i, () => tr("Cancella dati del database: fai prima una copia.")],
  [/\b(mkfs(\.\w+)?|fdisk|parted|wipefs|sgdisk)\b|\bdd\b.*\bof=/, () => tr("Può cancellare un intero disco: controlla bene il nome.")],
  [/\b(reboot|shutdown|poweroff|halt)\b/, () => tr("Riavvia o spegne il server.")],
  [/\b(ufw|iptables|nft|firewall-cmd)\b/, () => tr("Cambia le regole del firewall: può aprire accessi da internet o chiuderti fuori.")],
  [/\bchmod\b.*\b0?777\b/, () => tr("Dà a tutti il permesso di modificare i file.")],
  [/\b(systemctl|service)\b.*\b(stop|disable|mask)\b/, () => tr("Ferma un servizio che qualcuno potrebbe stare usando.")],
  [/\bjournalctl\b.*--vacuum/, () => tr("Elimina i registri più vecchi.")],
  [/\bgit\b.*(\bpush\b.*(--force|\s-f\b)|\breset\b.*--hard|\bclean\b.*-\w*f)/, () => tr("Può far perdere modifiche non salvate altrove.")],
  [/\b(userdel|deluser|passwd|usermod)\b/, () => tr("Modifica gli utenti del server.")],
  [/\b(curl|wget)\b[^|]*\|\s*(sudo\s+)?(ba|z|da)?sh\b/, () => tr("Esegue un programma scaricato da internet: controlla da dove viene.")],
  [/‹(segreto|secret)›/, () => tr("Qui c'era una password: scrivi quella giusta al posto di ‹segreto›.")],
];
export const risks = (cmd: string) => RISKS.filter(([r]) => r.test(cmd)).map(([, t]) => t());

// ---- scrittura ----

const text = { type: "string" };
const object = (properties: Record<string, object>) => ({ type: "object", properties, required: Object.keys(properties), additionalProperties: false });
const KIND = { type: "string", enum: ["passo", "controllo"] };

/** Le risposte lunghe si accorciano: contano l'inizio e la fine. */
function brief(out: string[], head = 14, tail = 10) {
  const l = out.map((x) => `| ${x.slice(0, 180)}`);
  return (l.length > head + tail ? [...l.slice(0, head), "…", ...l.slice(-tail)] : l).join("\n");
}

const kept = (r: Recording) => r.acts.filter((a) => a.keep);
const base = (a: Act): GuideStep => ({ title: "", text: "", cmd: a.cmd, check: false, out: a.out.filter((l) => l.trim()).slice(0, 12), full: a.full });

/** Senza modello: comandi e risposte in ordine, da completare a mano. */
export function plain(r: Recording): Guide {
  return { title: r.name, goal: "", by: "plain", made: Date.now(), steps: kept(r).map((a, i) => ({ ...base(a), title: tr`Passo ${i + 1}` })) };
}

/** Un gruppo di comandi alla volta, così anche una sessione lunga entra nel modello. */
export async function write(r: Recording, wish: string, onStep: (done: number, all: number) => void): Promise<Guide> {
  const fill = (t: string) => t.replace(/\{lingua\}/g, lang === "en" ? "inglese" : "italiano").replace("{richiesta}", () => wish);
  const all = kept(r).length;
  const steps: GuideStep[] = [];
  let i = 0;
  while (i < r.acts.length) {
    const group: string[] = [];
    const mine: Act[] = [];
    let size = 0;
    for (; i < r.acts.length && mine.length < 8 && size < 14000; i++) {
      const a = r.acts[i];
      const said = `${a.cmd.slice(0, 3000)}\n${brief(a.out)}`;
      if (a.keep) {
        mine.push(a);
        group.push(`[${mine.length}] $ ${said}`);
      } else if (a.code) group.push(`(tentativo fallito, escluso: ${said})`);
      else continue;
      size += said.length;
    }
    if (!mine.length) continue;
    const before = steps.length ? `TITOLI PRECEDENTI: ${steps.map((s) => s.title).join("; ").slice(-1500)}\n\n` : "";
    const names = mine.map((_, n) => String(n + 1));
    const schema = object({ comandi: object(Object.fromEntries(names.map((n) => [n, object({ effetto: text, tipo: KIND, titolo: text })]))) });
    const answer = await ask<{ comandi: Record<string, { effetto: string; tipo: string; titolo: string }> }>(
      fill(SYSTEM), DATA.replace("{prima}", () => before).replace("{comandi}", () => group.join("\n\n")), schema,
      (t) => onStep(Math.min(all, steps.length + (t.match(/"titolo"/g)?.length ?? 0)), all));
    mine.forEach((a, n) => {
      const x = answer.comandi[names[n]];
      steps.push({ ...base(a), title: x.titolo.trim(), text: x.effetto.trim(), check: x.tipo === "controllo" });
    });
    onStep(steps.length, all);
  }
  const top = await ask<{ titolo: string; obiettivo: string }>(fill(SYSTEM_TITLE),
    steps.map((s, n) => `${n + 1}. ${s.title}: ${s.text}`).join("\n").slice(0, 14000), object({ titolo: text, obiettivo: text }));
  return { title: top.titolo.trim(), goal: top.obiettivo.trim(), by: "ai", made: Date.now(), steps };
}

/** Recinto più lungo di quelli già presenti nel testo. */
const fence = (t: string, kind = "") => {
  const f = "`".repeat(Math.max(3, ...[...t.matchAll(/`+/g)].map((m) => m[0].length + 1)));
  return `${f}${kind}\n${t}\n${f}`;
};

export function markdown(g: Guide): string {
  const parts = [`# ${g.title}`];
  if (g.goal.trim()) parts.push(g.goal.trim());
  g.steps.forEach((s, i) => {
    parts.push(`## ${i + 1}. ${s.title}`);
    if (s.text.trim()) parts.push(s.text.trim());
    for (const w of risks(s.cmd)) parts.push(`> **${tr("Attenzione")}:** ${w}`);
    parts.push(fence(s.cmd, "bash"));
    if (s.full) parts.push(`*${tr("Qui è stato usato un programma a tutto schermo: descrivi a mano che cosa hai fatto.")}*`);
    if ((s.check || g.by === "plain") && s.out.length) parts.push(`${tr("Si deve vedere qualcosa come:")}`, fence(s.out.join("\n"), "text"));
  });
  return `${parts.join("\n\n")}\n`;
}

// ---- pagina ----

let wanted = "";
/** Scrittura in corso: una alla volta, e continua anche cambiando scheda. */
let work: { id: string; done: number; all: number } | null = null;
const told = () => dispatchEvent(new Event("guides"));

async function start(r: Recording, wish: string) {
  if (work) return fail(tr("Sto già scrivendo una guida: aspetta che finisca."));
  if (!kept(r).length) return fail(tr("Non c'è nessun comando da tenere: apri Rivedi i comandi e scegline almeno uno."));
  work = { id: r.id, done: 0, all: kept(r).length };
  told();
  try {
    const guide = await write(r, wish, (done, all) => {
      if (!work || work.done === done) return;
      work = { id: r.id, done, all };
      told();
    });
    await update(r.id, { guide });
    toast(tr("La guida è pronta: rileggila prima di usarla"));
  } catch (e) {
    if (String(e) !== "Interrotto") fail(e);
  } finally {
    work = null;
    await invoke("ai_close").catch(() => {});
    told();
  }
}

/** Area di testo alta quanto ciò che contiene. */
function area(value: string, name: string, change: (v: string) => void, placeholder = "") {
  const t = h("textarea", { rows: 1, value, placeholder, "aria-label": name });
  const fit = () => { t.style.height = "auto"; t.style.height = `${t.scrollHeight + 2}px`; };
  t.oninput = () => { fit(); change(t.value); };
  requestAnimationFrame(fit);
  return t;
}

function page(tab: Tab): View {
  const list = h("div", { className: "tape-list" });
  const main = h("section", {});
  let id = "";
  let timer = 0;
  let pending: { id: string; guide: Guide } | null = null;
  const flush = async () => {
    clearTimeout(timer);
    const p = pending;
    pending = null;
    if (p) await update(p.id, { guide: p.guide }, true);
  };
  const later = (r: Recording, guide: Guide) => {
    if (pending && pending.id !== r.id) void flush().catch(fail);
    pending = { id: r.id, guide };
    clearTimeout(timer);
    timer = window.setTimeout(() => void flush().catch(fail), 600);
  };
  const quiet = (name: Parameters<typeof icon>[0], label: string, run: () => unknown, cls = "") =>
    h("button", { type: "button", className: `quiet ${cls}`, onclick: () => void (async () => run())().catch(fail) }, icon(name), label);

  function empty() {
    main.replaceChildren(h("div", { className: "nothing", "data-tone": "red" }, h("span", { className: "badge" }, icon("record")),
      h("strong", {}, tr("Fallo una volta, trovalo scritto")),
      h("p", {}, tr("Apri un terminale, premi Registra in alto e lavora come sempre. Quando premi Ferma, da qui nasce la guida.")),
      h("ol", { className: "how" }, h("li", {}, tr("Registra")), h("li", {}, tr("Lavora")), h("li", {}, tr("Ferma")), h("li", {}, tr("Scrivi la guida")))));
  }

  function writing() {
    const w = work!;
    const bar = h("i");
    bar.style.width = `${Math.max(3, (w.done / Math.max(1, w.all)) * 100)}%`;
    return h("div", { className: "ask", "data-tone": "violet" },
      h("div", { className: "ticket" }, h("span", { className: "badge" }, icon("spark")), h("div", {}, h("strong", {}, tr("Sto scrivendo la guida")),
        h("small", { role: "status" }, w.done ? tr`${w.done} comandi spiegati su ${w.all}` : tr("Accendo il modello: ci vuole qualche secondo")))),
      h("div", { className: "meter" }, bar),
      h("div", { className: "row-actions" }, h("small", {}, tr("Tutto avviene su questo computer.")), h("button", { type: "button", onclick: () => void invoke("ai_stop") }, tr("Interrompi"))));
  }

  function asking(r: Recording) {
    const wish = h("textarea", { rows: 2, value: r.name, "aria-label": tr("Che guida ti serve?"), placeholder: tr("Una guida per un collega che lo fa per la prima volta") });
    const ready = ai.phase === "ready";
    const go = ready
      ? h("button", { type: "button", className: "primary with-icon", onclick: () => void start(r, wish.value.trim() || r.name) }, icon("spark"), tr("Scrivi la guida"))
      : ai.phase !== "unsupported" && h("button", { type: "button", className: "primary with-icon", onclick: () => openSettings("ai") }, icon("spark"), ai.phase === "absent" ? tr`Scarica il modello AI (${bytes(ai.total)})` : tr("Il modello AI non è ancora pronto"));
    return h("div", { className: "ask", "data-tone": "violet" },
      h("label", { className: "field" }, h("span", {}, tr("Che guida ti serve?")), wish),
      h("div", { className: "row-actions" }, go, h("button", { type: "button", onclick: () => void update(r.id, { guide: plain(r) }).catch(fail) }, tr("Guida semplice, senza AI"))),
      h("small", {}, ready ? tr("Il modello gira su questo computer: niente esce da qui. I comandi restano quelli registrati, lui scrive le spiegazioni.")
        : ai.phase === "unsupported" ? tr("Per ora l'AI funziona solo sui Mac con Apple Silicon. La guida semplice mette in ordine comandi e risposte.")
        : tr("Il modello si scarica una volta sola. Intanto puoi creare la guida semplice, con comandi e risposte in ordine.")));
  }

  function editor(r: Recording) {
    const g = structuredClone(r.guide!);
    const changed = () => later(r, g);
    const body = h("div", { className: "steps-list" });
    const paint = () => body.replaceChildren(...g.steps.map((s, i) => {
      const danger = risks(s.cmd);
      const title = h("input", { value: s.title, "aria-label": tr("Titolo del passo"), oninput: () => { s.title = title.value; changed(); } });
      const move = (to: number) => { g.steps.splice(to, 0, ...g.steps.splice(i, 1)); changed(); paint(); };
      return h("article", { className: s.check ? "check" : "" },
        h("header", {}, h("b", {}, String(i + 1)), title, s.check && h("span", { className: "tag" }, tr("Controllo")),
          i > 0 && iconButton("up", tr("Sposta su"), () => move(i - 1)),
          iconButton("close", tr`Togli il passo ${i + 1}`, () => { g.steps.splice(i, 1); changed(); paint(); })),
        area(s.text, tr("Spiegazione"), (v) => { s.text = v; changed(); }, tr("Spiega a cosa serve")),
        ...danger.map((w) => h("p", { className: "danger" }, icon("warn"), w)),
        s.full && h("p", { className: "danger" }, icon("info"), tr("Qui è stato usato un programma a tutto schermo: descrivi a mano che cosa hai fatto.")),
        h("div", { className: "code" }, h("pre", {}, s.cmd), iconButton("copy", tr("Copia il comando"), () => void writeText(s.cmd).then(() => toast(tr("Copiato")), fail))),
        s.out.length > 0 && h("details", { open: s.check }, h("summary", {}, tr("Cosa si vede")), h("pre", {}, s.out.join("\n"))));
    }));
    paint();
    const again = async () => {
      if (!(await confirm(tr("Rifare la guida?"), tr("Quella attuale, comprese le tue correzioni, viene eliminata. La registrazione resta."), tr("Rifai")))) return;
      pending = null;
      await update(r.id, { guide: undefined });
    };
    const title = h("input", { className: "guide-title", value: g.title, "aria-label": tr("Titolo della guida"), oninput: () => { g.title = title.value; changed(); } });
    return [
      h("div", { className: "guide-tools" }, h("span", { className: "grow" }),
        quiet("back", tr("Rifai"), again),
        quiet("copy", tr("Copia"), async () => { await writeText(markdown(g)); toast(tr("Guida copiata")); }),
        h("button", { type: "button", className: "primary", onclick: () => void exportGuide(g).catch(fail) }, tr("Esporta…"))),
      title, area(g.goal, tr("Obiettivo"), (v) => { g.goal = v; changed(); }, tr("Che cosa si ottiene seguendola")),
      g.by === "ai" && h("p", { className: "covered-note" }, icon("spark"), tr("Spiegazioni scritte dall'AI: possono contenere errori. I comandi sono quelli che hai eseguito tu.")),
      body,
    ].filter(Boolean) as HTMLElement[];
  }

  function show() {
    const r = recordings.find((x) => x.id === id) ?? recordings[0];
    id = r?.id ?? "";
    list.replaceChildren(...recordings.map((x) => h("button", { type: "button", "aria-current": String(x.id === id), onclick: () => { void flush().catch(fail); id = x.id; show(); } },
      icon(x.guide ? "book" : "record"), h("span", {}, h("strong", { className: "name" }, x.guide?.title || x.name), h("small", { className: "name" }, `${x.where}, ${new Date(x.at).toLocaleDateString(locale)}`)))));
    if (!r) return empty();
    const top = main.scrollTop;
    const mine = work?.id === r.id;
    main.replaceChildren(
      h("div", { className: "guide" },
        h("div", { className: "guide-head" }, h("small", {}, tr`${kept(r).length} comandi registrati su ${r.where}`), quiet("history", tr("Rivedi i comandi"), async () => { await flush(); review(recordings.find((x) => x.id === r.id)!, true); })),
        ...(mine ? [h("h2", {}, r.name), writing()] : r.guide ? editor(r) : [h("h2", {}, r.name), asking(r)])));
    main.scrollTop = top;
  }

  const onGuides = () => {
    if (wanted) { id = wanted; wanted = ""; }
    show();
  };
  for (const n of ["guides", "recordings", "ai"]) addEventListener(n, onGuides);
  void tab;
  return {
    el: h("div", { className: "view guides" }, h("aside", {}, h("h2", {}, tr("Guide")), h("small", {}, tr("Le registrazioni e ciò che ne è nato")), list), main),
    live: false,
    start: onGuides,
    focus: onGuides,
    dispose: () => {
      for (const n of ["guides", "recordings", "ai"]) removeEventListener(n, onGuides);
      void flush().catch(fail);
    },
  };
}

async function exportGuide(g: Guide) {
  const path = await save({
    title: tr("Esporta la guida"),
    defaultPath: `${g.title.replace(/[^\p{L}\p{N}]+/gu, "-").replace(/^-|-$/g, "").toLowerCase() || "guida"}.md`,
    filters: [{ name: "Markdown", extensions: ["md"] }],
  });
  if (!path) return;
  await invoke("text_export", { path, text: markdown(g) });
  toast(tr("Guida esportata"));
}

export function openGuides(id = "") {
  wanted = id;
  openView(tr("Guide"), page);
}
