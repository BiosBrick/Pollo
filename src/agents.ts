// Agenti AI: ogni comando chiesto da un agente si legge qui e aspetta un sì. L'agente vede solo i nomi scelti
// qui e le risposte coperte. Nulla si salva tra una volta e l'altra: chiusa la scheda è tutto spento.
// Il progetto e il modello delle minacce sono in docs/agenti-ai.md.
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow, UserAttentionType } from "@tauri-apps/api/window";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { announce, redraw } from "./access";
import { address, ENVS, explain, isSsh, label, type Session } from "./api";
import { envOf } from "./defaults";
import { readOnly, risks } from "./risks";
import { allSessions, changeHooks } from "./sessions";
import { mask, outcome, put, recordingOf, type Act, type Recording } from "./tape";
import { activate, active, openView, otherConns, type Tab, type View } from "./terminal";
import { confirm, dialog, fail, h, icon, iconButton, toast } from "./ui";
import { engine, tr } from "./i18n";

/** Di chi sono le connessioni e le domande: come in agents.rs. */
const OWNER = "agents";
/** Un clic partito mentre l'elenco si spostava poteva essere per un altro pulsante. */
const STILL = 700;
const KEPT = 200;

type Ended = "done" | "refused" | "expired" | "stopped" | "failed";
export type Event =
  | { kind: "ask"; id: string; agent: string; sessionId: string; command: string; listed: boolean }
  | { kind: "start"; id: string; agent: string; sessionId: string; command: string; free: boolean }
  | { kind: "raw"; id: string; text: string; skipped: number; code: number | null; late: boolean }
  | { kind: "end"; id: string; state: Ended; note: string }
  | { kind: "off"; sessionId: string; note: string }
  | { kind: "agents"; names: string[] };

interface Call { id: string; agent: string; sessionId: string; name: string; command: string; listed: boolean; free: boolean; state: "waiting" | "running" | Ended; at: number; note: string; text?: string; skipped: number; code: number | null; late: boolean }

/** Per ora il passaggio è provato solo su macOS e Linux. */
export const agentsReady = !navigator.userAgent.includes("Windows");

/** Che cosa far notare prima del sì. Regole fisse: ciò che dice l'agente non conta. */
export const notes = (cmd: string) => [
  ...risks(cmd),
  ...(/[^\x20-\x7e]/.test(cmd) ? [tr("Contiene lettere non comuni, che possono somigliare ad altre: rileggilo con attenzione.")] : []),
  ...(risks(cmd).length || readOnly(cmd) ? [] : [tr("Può cambiare qualcosa sul server: Shellhen non lo riconosce come un comando che guarda soltanto.")]),
];

/** Il nome proposto per l'agente: mai uno che dica l'indirizzo. */
export const suggested = (s: Session) => (s.name && !s.name.toLowerCase().includes(s.host.toLowerCase()) ? s.name.trim().slice(0, 60) : "");

/** Comando e risposta come si registrano, con i segreti coperti in entrambi. */
export function covered(command: string, text: string): { cmd: string; out: string } {
  const [a] = mask([{ cmd: command, out: text.split("\n"), at: 0, keep: true }]).acts;
  return { cmd: a.cmd, out: a.out.join("\n") };
}

function agentsView(tab: Tab): View {
  /** Le connessioni accese, con il nome che vede l'agente. */
  const on = new Map<string, string>();
  const calls = new Map<string, Call>();
  /** Una registrazione per ogni connessione, da quando si apre la pagina. */
  const tapes = new Map<string, Recording>();
  let agents: string[] = [];
  let moved = 0;
  let closed = false;

  const rows = h("div", { className: "hosts" });
  const status = h("p", { className: "summary", role: "status" });
  const stop = h("button", { type: "button", className: "halt", disabled: true }, icon("stop"), tr("Ferma tutto"));
  const title = h("h3", { tabIndex: -1 }, tr("Aspettano te"));
  const asks = h("div", { className: "asks" });
  const past = h("div", { className: "results" });
  const setup = h("div", {});
  const session = (id: string) => allSessions().find((s) => s.id === id);
  const waiting = () => [...calls.values()].filter((c) => c.state === "waiting");
  const running = () => [...calls.values()].filter((c) => c.state === "running");

  // ---- connessioni ----

  function paint() {
    const all = allSessions().filter(isSsh);
    const folders = new Map<string, Session[]>();
    for (const s of all) folders.set(s.folder, [...(folders.get(s.folder) ?? []), s]);
    redraw(rows, () => rows.replaceChildren(...[...folders].sort(([a], [b]) => a.localeCompare(b)).map(([name, items]) =>
      h("fieldset", {}, h("legend", {}, name || tr("Senza cartella")), ...items.map((s) => {
        const box = h("input", { type: "checkbox", className: "switch", checked: on.has(s.id), "aria-label": tr`Accendi ${label(s)} per gli agenti` });
        box.onchange = () => { box.disabled = true; void (box.checked ? allow(s) : deny(s.id)).catch(fail).finally(paint); };
        const name = on.get(s.id);
        return h("label", { className: "inline", title: address(s), "data-key": s.id }, box, h("span", {}, label(s), name && name !== label(s) && h("small", {}, ` ${tr`L'agente vede: ${name}`}`)), envOf(s) === "prod" && h("small", { className: "prod" }, ENVS.prod));
      }))), all.length ? "" : h("p", { className: "empty" }, tr("Salva almeno una sessione SSH per usarla con un agente."))));
    count();
  }

  function count() {
    const n = waiting().length;
    const busy = running().length;
    view.live = n + busy > 0;
    // Una connessione spenta può avere ancora un comando che sta finendo.
    const off = !on.size && !view.live;
    // Con la tastiera su un pulsante che si spegne il posto andrebbe perso.
    if (off && document.activeElement === stop) title.focus();
    stop.disabled = off;
    status.textContent = off ? tr("Spento: nessun agente può collegarsi.") : [
      !on.size ? tr("Nessuna connessione accesa") : on.size === 1 ? tr("Una connessione accesa") : tr`${on.size} connessioni accese`,
      agents.length ? tr`agenti collegati: ${agents.join(", ")}` : tr("nessun agente collegato"),
      busy && (busy === 1 ? tr("un comando in corso") : tr`${busy} comandi in corso`),
    ].filter(Boolean).join(", ");
    title.hidden = !on.size && !n;
    asks.dataset.empty = n ? "" : on.size ? tr("Nessuna richiesta. Quando un agente chiede un comando, lo leggi qui.") : "";
    tab.changed();
  }

  async function allow(s: Session) {
    const prod = envOf(s) === "prod";
    if (prod && !(await confirm(tr`Accendere ${label(s)}, che è in produzione?`, tr("Un comando sbagliato qui lo vedono tutti. Ogni comando aspetterà il tuo sì, anche quelli che guardano soltanto."), tr("Accendi in produzione")))) return;
    for (let name = suggested(s); ;) {
      const v = await dialog({
        title: tr`Accendere ${label(s)} per gli agenti AI?`,
        message: tr("L'agente vedrà solo questo nome, mai indirizzo, utente, password o chiavi. Leggerà però le risposte dei comandi che approvi, e può mandarle al servizio che usa."),
        ok: tr("Accendi"), fields: [{ name: "name", label: tr("Nome per l'agente"), value: name, required: true }],
      });
      if (!v || closed) return;
      name = v.name.trim();
      try {
        otherConns.add(OWNER);
        await invoke("agents_allow", { id: s.id, name, prod });
        // Intanto la scheda si è chiusa: nessuno potrebbe più rispondere.
        if (closed) return void invoke("agents_stop").catch(fail);
        on.set(s.id, name);
        return;
      } catch (e) { fail(e); }
    }
  }

  async function deny(id: string) {
    on.delete(id);
    count();
    await invoke("agents_deny", { id });
  }

  async function halt() {
    on.clear();
    paint();
    await invoke("agents_stop");
    dispatchEvent(new CustomEvent("conn-ended", { detail: OWNER }));
  }
  stop.onclick = () => void halt().then(() => toast(tr("Fermato: è tutto spento")), fail);

  // ---- richieste ----

  function ask(c: Call) {
    const time = h("select", {}, ...([[60, tr("1 minuto")], [300, tr`${5} minuti`], [1800, tr`${30} minuti`]] as const).map(([v, t]) => h("option", { value: String(v), selected: v === 300 }, t)));
    const say = (word: "no" | "once" | "reads") => () => {
      // Il no vale sempre; un sì solo se l'elenco è fermo da un momento.
      if (word !== "no" && performance.now() - moved < STILL) return;
      card.querySelectorAll("button").forEach((b) => { b.disabled = true; });
      void invoke("agents_say", { call: c.id, say: word, seconds: +time.value }).catch(fail);
    };
    const s = session(c.sessionId);
    const card = h("div", { className: "ask", role: "group", "aria-label": tr`${c.agent} su ${c.name}`, "data-key": c.id },
      h("p", {}, h("strong", {}, c.agent), ` ${tr("vuole eseguire su")} `, h("strong", {}, s ? label(s) : c.name), s && envOf(s) === "prod" && h("small", { className: "prod" }, ` ${ENVS.prod}`)),
      h("pre", {}, c.command),
      ...notes(c.command).map((w) => h("p", { className: "danger" }, icon("warn"), w)),
      h("div", { className: "actions" }, h("label", { className: "inline" }, tr("Tempo massimo"), time), h("span", { className: "choice" },
        h("button", { type: "button", onclick: say("no") }, tr("Rifiuta")),
        c.listed && h("button", { type: "button", onclick: say("reads"), title: tr("Per un'ora, o finché l'agente resta collegato, i comandi dell'elenco che guarda soltanto partono senza chiedere. Solo su questa connessione.") }, tr("Sì, e permetti le letture")),
        h("button", { type: "button", className: "primary", onclick: say("once") }, tr("Esegui una volta")))));
    return card;
  }

  /** L'elenco delle richieste si è spostato: per un momento i sì non valgono. */
  function shift() {
    moved = performance.now();
    asks.classList.add("moving");
    setTimeout(() => { if (performance.now() - moved >= STILL - 20) asks.classList.remove("moving"); }, STILL);
  }

  function leave(c: Call) {
    const card = [...asks.children].find((x) => (x as HTMLElement).dataset.key === c.id);
    if (!card) return;
    const here = card.contains(document.activeElement);
    card.remove();
    shift();
    // Mai su un pulsante: un Invio in più approverebbe la richiesta dopo.
    if (here) title.focus();
  }

  const STATES: Record<Call["state"], () => string> = {
    waiting: () => tr("In attesa"), running: () => tr("In corso…"), done: () => tr("Risposta data all'agente"), refused: () => tr("Rifiutato"),
    expired: () => tr("Nessuna risposta in tempo: non eseguito"), stopped: () => tr("Interrotto"), failed: () => tr("Non riuscito"),
  };
  const said = (c: Call) => [
    c.state === "done" ? (c.late ? tr("tempo scaduto, fermato") : c.code === null ? tr("esito sconosciuto") : c.code ? outcome(c.code) : tr("riuscito")) : STATES[c.state](),
    c.free && tr("lettura permessa"),
  ].filter(Boolean).join(", ");

  function told(c: Call) {
    const tape = tapes.get(c.sessionId);
    return h("details", { className: c.state === "failed" || c.state === "stopped" ? "result bad" : "result", "data-key": c.id },
      h("summary", {}, h("code", {}, c.command), h("small", {}, ` ${c.name}, ${said(c)}`)),
      c.note && h("p", {}, explain(engine(c.note))),
      c.text !== undefined && c.state === "done" && h("small", {}, tr("Ciò che ha ricevuto l'agente")),
      c.text !== undefined && c.state === "done" && h("pre", {}, c.text.trim() ? c.text : tr("Nessuna risposta")),
      c.skipped > 0 && h("small", {}, tr`Tagliati ${c.skipped} byte.`),
      tape && c.state === "done" && h("div", { className: "actions" }, h("button", { type: "button", onclick: () => dispatchEvent(new CustomEvent("guide", { detail: tape.id })) }, tr("Apri la registrazione"))));
  }

  function history() {
    const open = new Set([...past.children].filter((x) => (x as HTMLDetailsElement).open).map((x) => (x as HTMLElement).dataset.key));
    const all = [...calls.values()].filter((c) => c.state !== "waiting").reverse();
    all.slice(KEPT).forEach((c) => { if (c.state !== "running") calls.delete(c.id); });
    redraw(past, () => past.replaceChildren(...all.slice(0, KEPT).map((c) => { const el = told(c); el.open = open.has(c.id); return el; })));
  }

  // ---- registrazione ----

  async function record(c: Call) {
    const s = session(c.sessionId);
    const { cmd } = covered(c.command, "");
    const out = c.state === "done" ? [...c.text!.split("\n"), ...(c.skipped ? [tr`Tagliati ${c.skipped} byte.`] : [])] : [STATES[c.state]()];
    const act: Act = { cmd, at: c.at, out, keep: c.state === "done" && c.code === 0, ...(c.state === "done" && c.code !== null ? { code: c.code } : {}) };
    const was = tapes.get(c.sessionId) ?? recordingOf(tr`Agente AI su ${c.name}`, s ? address(s) : c.name, Date.now(), []);
    const tape = { ...was, acts: [...was.acts, act] };
    tapes.set(c.sessionId, tape);
    await put(tape);
  }

  function end(c: Call, state: Ended, note: string) {
    c.state = state;
    c.note = note;
    leave(c);
    void record(c).catch(fail);
    history();
    count();
  }

  // ---- eventi ----

  function hear(e: Event) {
    if (e.kind === "agents") { agents = e.names; return count(); }
    if (e.kind === "off") {
      on.delete(e.sessionId);
      const s = session(e.sessionId);
      toast(tr`Spenta per gli agenti: ${s ? label(s) : e.sessionId}. ${engine(e.note)}`, true);
      return paint();
    }
    if (e.kind === "ask" || e.kind === "start") {
      const c: Call = calls.get(e.id) ?? { id: e.id, agent: e.agent, sessionId: e.sessionId, name: on.get(e.sessionId) ?? "", command: e.command, listed: false, free: false, state: "waiting", at: Date.now(), note: "", skipped: 0, code: null, late: false };
      if (!calls.has(c.id)) calls.set(c.id, c);
      if (e.kind === "start") {
        [c.state, c.free, c.at] = ["running", e.free, Date.now()];
        leave(c);
        history();
      } else {
        c.listed = e.listed;
        asks.append(ask(c));
        shift();
        call(c);
      }
      return count();
    }
    const c = calls.get(e.id);
    if (!c) return;
    if (e.kind === "end") return end(c, e.state, e.note);
    [c.skipped, c.code, c.late] = [e.skipped, e.code, e.late];
    // Senza questo passaggio il motore non risponde: un errore qui vuol dire nessun testo all'agente.
    c.text = covered(c.command, e.text).out;
    void invoke("agents_cover", { call: c.id, text: c.text }).catch(fail);
  }

  /** Qualcuno aspetta: si dice anche a chi sta guardando altro. */
  function call(c: Call) {
    const text = tr`${c.agent} chiede un comando su ${c.name}`;
    if (active !== tab) {
      tab.activity = true;
      toast(text, false, [tr("Guarda"), () => { if (!closed) activate(tab); }]);
    } else announce(text);
    if (active !== tab || !document.hasFocus()) void getCurrentWindow().requestUserAttention(UserAttentionType.Informational).catch(() => {});
  }

  void invoke<{ program: string; reads: string[] }>("agents_setup").then(({ program, reads }) => {
    const config = JSON.stringify({ mcpServers: { shellhen: { command: program, args: ["mcp"] } } }, null, 2);
    setup.append(
      h("details", {}, h("summary", {}, tr("Collegare un agente")),
        h("p", {}, tr("Aggiungi questo alla configurazione dei server MCP del programma che usi. La forma può cambiare da un programma all'altro: contano il programma e la parola mcp.")),
        h("div", { className: "code" }, h("pre", {}, config), iconButton("copy", tr("Copia"), () => void writeText(config).then(() => toast(tr("Copiato")), fail)))),
      h("details", {}, h("summary", {}, tr("Le letture che puoi permettere, sempre le stesse")),
        h("div", { className: "commands" }, ...reads.map((r) => h("pre", {}, r)))));
  }).catch(fail);

  const listening = listen<Event>("agents", ({ payload }) => hear(payload));
  changeHooks.push(paint);
  const view: View = {
    el: h("div", { className: "view fleet checkup agents" },
      h("aside", {}, h("h2", {}, tr("Agenti AI")), h("small", {}, tr("Accendi solo le connessioni che servono")), rows),
      h("section", {},
        h("p", {}, tr("Un agente AI può chiederti di eseguire comandi sui server che accendi. Li leggi per intero e decidi tu. Chiudendo questa scheda si spegne tutto.")),
        h("div", { className: "actions" }, status, h("span", { className: "grow" }), stop),
        setup, title, asks, past)),
    live: false,
    dispose: async () => {
      closed = true;
      const i = changeHooks.indexOf(paint);
      if (i >= 0) changeHooks.splice(i, 1);
      await invoke("agents_stop").catch(fail);
      (await listening)();
      // Ciò che il motore non ha fatto in tempo a raccontare resta comunque scritto.
      for (const c of [...waiting(), ...running()]) end(c, "stopped", "");
      otherConns.delete(OWNER);
      dispatchEvent(new CustomEvent("conn-ended", { detail: OWNER }));
    },
  };
  paint();
  return view;
}

export const openAgents = () => openView(tr("Agenti AI"), agentsView);
