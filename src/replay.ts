// Scheda per ripetere una guida su altri server. Il progetto è in docs/ripeti-una-guida.md.
import { Channel, invoke } from "@tauri-apps/api/core";
import { redraw } from "./access";
import { Answers, envName, textOf, waves, type Event } from "./answers";
import { explain, label, lookup, uid, type Session } from "./api";
import { envOf } from "./defaults";
import { exportGuide } from "./guides";
import { hostList } from "./hosts";
import { locale, tr } from "./i18n";
import { blocked, dangers as risky, guesses, isSecret, names, replaceAll, script, SERVER, steps as prepare, USER, type Step } from "./replay-text";
import { lineOf, Replay, report, stateOf, type Question, type Reply, type Result, type Track } from "./replay-run";
import { mask, typedSecrets, type Guide, type Recording } from "./tape";
import { openTab, openView, otherConns, type Tab, type View } from "./terminal";
import { confirm, fail, h, helpButton, icon, toast } from "./ui";

let wanted: { guide: Guide; from: Recording } | null = null;
/** Senza colori, e di una riga riscritta più volte solo l'ultima. */
const readable = (t: string) => t.replace(/\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b\[[0-?]*[ -/]*[@-~]|\x1b./g, "").replace(/\r+\n/g, "\n").replace(/^.*\r(?=[^\n])/gm, "");
/** Quanto si tiene di una risposta. */
const SHOWN = 32 * 1024;

function replayView(tab: Tab): View {
  const owner = uid();
  let guide: Guide | null = null;
  let list: Step[] = [];
  let work: Replay | null = null;
  let live = false;
  /** Valori: per tutti con chiave "nome", per un server con chiave "nome\nid". Mai salvati. */
  const typed = new Map<string, string>();
  const each = new Set<string>();
  const running = new Map<Track, string>();
  const replies = new Map<Track, (r: Reply) => void>();

  const hosts = hostList(() => paintValues(), tr("Salva almeno una sessione SSH per ripetere una guida."));
  const main = h("section", { className: "replay" });
  const values = h("div", { className: "values" });
  const first = h("select", { "aria-label": tr("Primo server") });
  const limit = h("input", { type: "number", value: "600", min: "1", max: "86400", "aria-label": tr("Tempo massimo in secondi") });
  const go = h("button", { type: "button", className: "primary", onclick: () => void start().catch(fail) });
  const kept = () => list.filter((s) => s.keep && s.cmd.trim());

  // ---- preparazione ----

  function paintValues() {
    const chosen = hosts.chosen();
    const was = first.value;
    first.replaceChildren(...(waves(chosen) ? [] : [h("option", { value: "" }, tr("Scegli: sono tutti in produzione"))]), ...chosen.map((s) => h("option", { value: s.id }, label(s) + (envOf(s) === "prod" ? ` (${envName("prod")})` : ""))));
    first.value = chosen.some((s) => s.id === was) ? was : waves(chosen)?.[0][0]?.id ?? "";
    go.disabled = !chosen.length || !kept().length;
    go.textContent = chosen.length ? tr("Comincia dal primo server") : tr("Scegli almeno un server");
    const input = (key: string, name: string, who = "") => {
      const i = h("input", { type: isSecret(name) ? "password" : "text", value: typed.get(key) ?? "", "aria-label": who ? tr`${name} su ${who}` : name });
      i.oninput = () => void typed.set(key, i.value);
      return i;
    };
    const vars = names(list);
    values.replaceChildren(...vars.map((name) => {
      if (name === SERVER || name === USER) return h("div", { className: "value" }, h("strong", {}, `‹${name}›`), h("small", {}, name === SERVER ? tr("L'indirizzo di ogni server, dal catalogo.") : tr("L'utente con cui si entra in ogni server.")));
      const split = h("input", { type: "checkbox", checked: each.has(name), "data-key": name, onchange: () => { split.checked ? each.add(name) : each.delete(name); redraw(values, paintValues); } });
      return h("div", { className: "value" }, h("strong", {}, `‹${name}›`),
        ...(each.has(name) ? chosen.map((s) => h("label", { className: "inline" }, h("span", {}, label(s)), input(`${name}\n${s.id}`, name, label(s)))) : [input(name, name)]),
        chosen.length > 1 && h("label", { className: "inline" }, split, tr("Diverso per ogni server")),
        isSecret(name) && h("small", {}, tr("Non viene salvata. Sul server fa parte del comando, come quando l'hai registrato.")));
    }));
    if (!vars.length) values.append(h("small", {}, tr("Nessuna: su ogni server verranno eseguiti gli stessi comandi.")));
  }

  function setup() {
    const rows = h("div", { className: "steps-list" });
    const chips = h("div", { className: "chips" });
    const text = h("input", { placeholder: "web1.example.com", "aria-label": tr("Testo da sostituire") });
    const name = h("input", { value: SERVER, "aria-label": tr("Nome della variabile") });
    const paint = () => {
      rows.replaceChildren(...list.map((s, i) => {
        const cmd = h("textarea", { value: s.cmd, rows: Math.min(12, s.cmd.split("\n").length), "aria-label": tr`Comando del passo ${i + 1}` });
        const notes = h("div", {});
        const look = () => {
          const hand = blocked(s);
          notes.replaceChildren(...(hand ? [h("p", { className: "danger" }, icon("info"), hand)] : []), ...risky(s.cmd).map((w) => h("p", { className: "danger" }, icon("warn"), w)));
        };
        // Il comando si deve vedere tutto, anche quando va a capo.
        const fit = () => { cmd.style.height = ""; cmd.style.height = `${cmd.scrollHeight + 2}px`; };
        requestAnimationFrame(fit);
        cmd.oninput = () => { s.cmd = cmd.value; fit(); look(); paintValues(); };
        const keep = h("input", { type: "checkbox", className: "switch", checked: s.keep, "aria-label": tr`Ripeti il passo ${i + 1}` });
        const row = h("article", { className: s.keep ? "" : "off" }, h("header", {}, h("b", {}, String(i + 1)), h("strong", { className: "grow" }, s.title), keep), cmd, notes,
          s.out.length > 0 && h("details", {}, h("summary", {}, tr("Cosa si vedeva")), h("pre", {}, s.out.join("\n"))));
        keep.onchange = () => { s.keep = keep.checked; row.classList.toggle("off", !s.keep); paintValues(); suggest(); };
        look();
        return row;
      }));
      suggest();
      paintValues();
    };
    const suggest = () => {
      chips.replaceChildren(...guesses(list).map((g) => h("button", { type: "button", className: "chip", onclick: () => { text.value = g; name.focus(); name.select(); } }, g)));
      chips.hidden = !chips.childElementCount;
    };
    const turn = h("button", { type: "button", onclick: () => {
      if (!text.value) return text.focus();
      if (!name.value.trim()) return name.focus();
      if (!replaceAll(list, text.value, name.value)) return fail(tr("Nessun comando contiene questo testo"));
      text.value = "";
      paint();
    } }, tr("Trasforma in variabile"));
    main.replaceChildren(h("div", { className: "guide" },
      h("h2", {}, guide!.title), h("p", {}, tr("Togli o correggi i passi, scegli i server a sinistra e comincia. Sul primo server ogni passo parte con un clic; gli altri dopo, solo se il primo arriva in fondo.")),
      h("h3", {}, tr("Passi")), rows,
      h("h3", {}, tr("Variabili")), h("p", {}, h("small", {}, tr`Nomi e indirizzi che cambiano da un server all'altro. ${`‹${SERVER}›`} e ${`‹${USER}›`} si riempiono da soli.`)),
      chips, h("div", { className: "actions" }, text, h("span", { "aria-hidden": "true" }, "→"), name, turn), values,
      h("div", { className: "actions" }, h("label", { className: "inline" }, tr("Comincia da"), first), h("label", { className: "inline" }, tr("Tempo massimo per passo"), limit, tr("secondi")), h("span", { className: "grow" }),
        h("button", { type: "button", onclick: () => void exportGuide(guide!.title, "Shell", "sh", script(guide!.title, guide!.goal, list)).catch(fail) }, tr("Esporta come script…")), go)));
    paint();
  }

  const valuesOf = (s: Session) => new Map(names(list).map((n) => [n, n === SERVER ? s.host : n === USER ? lookup.user(s) : typed.get(each.has(n) ? `${n}\n${s.id}` : n) ?? ""]));

  // ---- esecuzione ----

  async function start() {
    const chosen = hosts.chosen();
    if (live || !chosen.length || !kept().length) return;
    const order = waves(chosen, first.value);
    if (!order) return first.focus();
    for (const s of chosen) for (const [n, v] of valuesOf(s)) {
      if (!v) {
        const miss = [...values.querySelectorAll("input")].find((i) => i.type !== "checkbox" && !i.value);
        miss?.focus();
        return fail(tr`Manca il valore di ${`‹${n}›`} per ${label(s)}`);
      }
      if (isSecret(n)) typedSecrets.add(v);
    }
    const mine = kept().map((s) => ({ ...s }));
    work = new Replay(mine, order, valuesOf, { exec, ask, onward, changed: later, isProd: (s) => envOf(s) === "prod", risks: risky });
    live = view.live = view.busy = true;
    show(mine);
    tab.changed();
    try {
      await work.run();
    } finally {
      live = view.live = view.busy = false;
      // Le password non servono più.
      for (const k of [...typed.keys()]) if (isSecret(k)) typed.delete(k);
      draw();
      tab.changed();
    }
  }

  async function exec(s: Session, command: string, tell: (text: string, asking: boolean) => void): Promise<Result> {
    const id = uid();
    const t = work!.tracks.find((x) => x.session === s)!;
    const answers = new Answers([s]);
    const now = () => {
      const g = answers.groups()[0];
      const text = readable(textOf(g, SHOWN));
      return { g, out: mask([{ cmd: "", out: text.split("\n"), at: 0, keep: true }]).acts[0].out.join("\n").trim() };
    };
    running.set(t, id);
    otherConns.add(id);
    const onEvent = new Channel<Event[]>();
    onEvent.onmessage = (news) => {
      answers.add(news);
      void invoke("stream_ack", { runId: id });
      tell(now().out, (news[news.length - 1]?.state as string) === "asking");
    };
    try {
      await invoke("replay_step", { runId: id, owner, session: s, command, timeoutSecs: Math.max(1, Math.round(+limit.value) || 600), onEvent });
    } finally {
      running.delete(t);
      otherConns.delete(id);
      dispatchEvent(new CustomEvent("conn-ended", { detail: id }));
    }
    answers.close("Interrotto");
    const { g, out } = now();
    return { code: g.code, out, error: g.state === "error" ? g.note : undefined };
  }

  const ask = (t: Track, _: Question) => new Promise<Reply>((done) => replies.set(t, done));
  function reply(t: Track, r: Reply) {
    const done = replies.get(t);
    replies.delete(t);
    done?.(r);
  }

  async function onward(rest: Track[], stopped: number) {
    if (stopped) return confirm(tr("Qualche server si è fermato"), tr`Fermi: ${stopped}. Continuare con gli altri ${rest.length}?`, tr("Continua"));
    // I comandi di ognuno, scritti per intero: spesso cambiano solo i valori.
    return new Promise<boolean>((done) => {
      const plans = new Map<string, string[]>();
      for (const t of rest) {
        const key = work!.plan(t.session).map((c, i) => `${i + 1}. ${c}`).join("\n");
        plans.set(key, [...(plans.get(key) ?? []), label(t.session)]);
      }
      let yes = false;
      const run = h("button", { type: "button", className: "primary", onclick: () => { yes = true; d.close(); } }, tr`Continua su ${rest.length} server`);
      const d: HTMLDialogElement = h("dialog", { className: "compare" }, h("h2", {}, tr("Il primo server è a posto")),
        h("p", {}, tr("Ecco i comandi esatti per gli altri. Mi fermo e chiedo se un passo finisce in modo diverso, se è rischioso e a ogni passo in produzione.")),
        h("div", { className: "plans grow" }, ...[...plans].map(([text, who]) => h("details", { open: true }, h("summary", {}, who.join(", ")), h("pre", {}, text)))),
        h("menu", {}, h("button", { type: "button", onclick: () => d.close() }, tr("Mi basta così")), run));
      d.onclose = () => { d.remove(); done(yes); };
      document.body.append(d);
      d.showModal();
    });
  }

  function halt() {
    if (!work) return;
    work.halted = true;
    for (const id of running.values()) void invoke("fleet_cancel", { runId: id }).catch(fail);
    for (const t of [...replies.keys()]) reply(t, { do: "stop" });
  }

  // ---- schermo ----

  let draw = () => {};
  let queued = false;
  const later = () => {
    if (queued) return;
    queued = true;
    requestAnimationFrame(() => { queued = false; draw(); });
  };

  function panel(t: Track, q: Question, step: Step, n: number): HTMLElement {
    const edit = h("textarea", { value: q.template, hidden: true, rows: Math.min(12, q.template.split("\n").length + 1), "aria-label": tr("Comando da eseguire") });
    const cmd = h("pre", { className: "exact" }, q.cmd);
    const button = (text: string, run: () => void, className = "") => h("button", { type: "button", className, onclick: run }, text);
    const WHY: Record<Question["why"], string> = {
      guided: tr("Prossimo passo"), prod: tr("Questo server è in produzione"), risk: tr("Un comando rischioso"), blocked: tr("Questo passo non si può ripetere da solo"), failed: tr("È finito in modo diverso"),
    };
    const run = button(q.why === "failed" ? tr("Riprova") : q.why === "blocked" ? tr("Esegui comunque") : tr("Esegui"), () => reply(t, { do: "run", cmd: edit.hidden ? undefined : edit.value }), q.why === "blocked" ? "" : "primary");
    const change = button(tr("Cambia"), () => {
      edit.hidden = false;
      change.hidden = cmd.hidden = true;
      run.textContent = tr("Esegui questo");
      run.className = "primary";
      edit.focus();
    });
    const said = q.result && h("div", { className: "two" },
      h("div", {}, h("strong", {}, tr`Atteso, codice ${step.code}`), h("pre", {}, step.out.join("\n") || tr("(nessun output)"))),
      h("div", {}, h("strong", {}, q.result.error ? explain(q.result.error) : tr`Arrivato, codice ${q.result.code ?? "?"}`), h("pre", {}, q.result.out || tr("(nessun output)")), q.result.error && helpButton(explain(q.result.error))));
    return h("div", { className: "question", role: "group", "aria-label": `${label(t.session)}: ${WHY[q.why]}`, tabIndex: -1 },
      h("strong", {}, `${WHY[q.why]}: ${n + 1}. ${step.title}`), step.text && h("p", {}, step.text), cmd, edit, ...q.note.map((w) => h("p", { className: "danger" }, icon("warn"), w)), said,
      !q.result && step.out.length > 0 && h("details", {}, h("summary", {}, tr("Che cosa mi aspetto")), h("pre", {}, step.out.join("\n"))),
      h("div", { className: "actions" }, run, change, button(tr("Salta"), () => reply(t, { do: "skip" })), button(tr("Rinuncia"), () => reply(t, { do: "stop" })), h("span", { className: "grow" }),
        q.why === "blocked" && button(tr("Apri un terminale"), () => openTab(t.session))));
  }

  function show(mine: Step[]) {
    const mineWork = work!;
    const cards = new Map<Track, { el: HTMLDetailsElement; head: HTMLElement; body: HTMLElement; rows: (HTMLElement | null)[]; signs: string[]; /** Il passo in corso: la risposta si aggiorna senza rifare i pulsanti. */ now?: { i: number; note: HTMLElement; pre: HTMLElement | null }; q?: Question; form?: HTMLElement }>();
    for (const t of mineWork.tracks) {
      const [head, body] = [h("summary", {}), h("div", { className: "taken" })];
      cards.set(t, { el: h("details", { className: "result", open: t === mineWork.tracks[0] }, head, body), head, body, rows: [], signs: [] });
    }
    const status = h("p", { className: "summary", role: "status" });
    const stop = h("button", { type: "button", onclick: halt }, tr("Interrompi tutto"));
    const again = h("button", { type: "button", onclick: () => { work = null; setup(); go.focus(); } }, tr("Torna ai passi"));
    const out = h("button", { type: "button", className: "primary", onclick: () => void exportGuide(guide!.title, "Markdown", "md", report(guide!.title, new Date().toLocaleString(locale), mine, mineWork.tracks)).catch(fail) }, tr("Esporta il resoconto…"));
    main.replaceChildren(h("div", { className: "guide" }, h("h2", {}, guide!.title), h("div", { className: "actions" }, status, h("span", { className: "grow" }), stop, again, out), ...[...cards.values()].map((c) => c.el)));
    draw = () => {
      if (work !== mineWork) return;
      const count = (s: Track["state"]) => mineWork.tracks.filter((t) => t.state === s).length;
      const said = [tr`${count("done")} server finiti su ${mineWork.tracks.length}`, count("asking") && tr`aspettano una risposta: ${count("asking")}`, count("stopped") && tr`fermati: ${count("stopped")}`, count("skipped") && tr`non eseguiti: ${count("skipped")}`].filter(Boolean).join(", ");
      if (status.textContent !== said) status.textContent = said;
      const at = document.activeElement === stop;
      stop.hidden = !live;
      again.hidden = out.hidden = live;
      if (at && !live) again.focus();
      for (const [t, c] of cards) {
        const prod = envOf(t.session) === "prod";
        c.head.replaceChildren(h("strong", {}, label(t.session)), h("small", {}, ` ${stateOf(t)}${prod ? `, ${envName("prod")}` : ""}`));
        c.el.classList.toggle("bad", t.state === "stopped");
        t.lines.forEach((l, i) => {
          const sign = JSON.stringify([l.state, l.cmd, l.other, l.result]);
          if (c.signs[i] === sign) return;
          c.signs[i] = sign;
          const said = l.result?.error === "asking" && l.state === "running" ? tr("Sembra aspettare una risposta, che da qui non può ricevere: se non prosegue, interrompi.") : lineOf(l, mine[i]);
          const now = c.now;
          if (l.state === "running" && now?.i === i && !!now.pre === !!l.result?.out) {
            if (now.note.textContent !== said) now.note.textContent = said;
            if (now.pre) now.pre.textContent = l.result!.out;
            return;
          }
          const [note, pre] = [h("small", {}, said), l.result?.out ? h("pre", {}, l.result.out) : null];
          c.now = l.state === "running" ? { i, note, pre } : undefined;
          const old = c.rows[i]?.querySelector("details");
          const row = h("div", { className: `took-row ${l.state === "ok" ? "ok" : l.state === "differs" ? "bad" : ""}` },
            h("i", { "aria-hidden": "true" }, { ok: "✓", differs: "✕", skipped: "–", running: "…" }[l.state]),
            h("div", {}, h("code", {}, l.cmd), note,
              pre && h("details", { open: old ? old.open : l.state !== "ok" || t === mineWork.tracks[0] }, h("summary", { "data-key": `${i}:out` }, tr("Risposta del server")), pre),
              l.state === "running" && h("button", { type: "button", "data-key": `${i}:stop`, onclick: () => { const id = running.get(t); if (id) void invoke("fleet_cancel", { runId: id }).catch(fail); } }, tr("Interrompi il passo"))));
          redraw(c.body, () => {
            c.body.insertBefore(row, c.rows[i] ?? c.rows.slice(i + 1).find(Boolean) ?? null);
            c.rows[i]?.remove();
          });
          c.rows[i] = row;
        });
        if (c.q === t.question) continue;
        const inside = c.el.contains(document.activeElement) || document.activeElement === document.body;
        c.form?.remove();
        c.q = t.question;
        c.form = t.question && panel(t, t.question, mine[t.lines.length > 0 && t.lines[t.lines.length - 1].state === "differs" ? t.lines.length - 1 : t.lines.length], t.lines.length > 0 && t.lines[t.lines.length - 1].state === "differs" ? t.lines.length - 1 : t.lines.length);
        if (!c.form) continue;
        c.el.append(c.form);
        c.el.open = true;
        // Invio di seguito solo quando il passo prima è andato come doveva.
        if (inside) (t.question!.why === "guided" && !t.question!.note.length ? c.form.querySelector<HTMLElement>(".primary")! : c.form).focus();
        c.form.scrollIntoView({ block: "nearest" });
      }
    };
    draw();
  }

  const take = () => {
    if (!wanted) return;
    if (live) {
      wanted = null;
      return toast(tr("Una guida è già in corso: aspetta che finisca o interrompila."));
    }
    guide = structuredClone(wanted.guide);
    list = prepare(guide, wanted.from.acts);
    wanted = null;
    work = null;
    typed.clear();
    each.clear();
    setup();
  };
  const view: View = {
    el: h("div", { className: "view fleet guides-run" }, h("aside", {}, h("h2", {}, tr("Ripeti")), h("small", {}, tr("Su quali server")), hosts.el), main),
    live: false,
    start: take,
    focus: take,
    dispose: () => {
      halt();
      typed.clear();
      hosts.dispose();
      // Il motore ferma i comandi sui server, e solo dopo chiude le connessioni.
      return invoke("pool_close", { owner });
    },
  };
  return view;
}

export function openReplay(guide: Guide, from: Recording) {
  wanted = { guide, from };
  openView(tr("Ripeti una guida"), replayView);
}
