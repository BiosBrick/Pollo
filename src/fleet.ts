// Flotta: un comando o un file su molti server, con le risposte uguali raggruppate.
import { Channel, invoke } from "@tauri-apps/api/core";
import { open, save } from "@tauri-apps/plugin-dialog";
import { explain, label, uid, type Session } from "./api";
import { Answers, csv, ended, envName, good, json, markdown, outcome, pairs, record, summary, textOf, waves, type Event, type Group, type Kind, type Run, type Summary } from "./answers";
import { envOf } from "./defaults";
import { segs } from "./editor";
import { hostList } from "./hosts";
import { openLogs } from "./logs";
import { diff } from "./story";
import { openView, otherConns, type Tab, type View } from "./terminal";
import { confirm, dialog, fail, h, iconButton, menu, toast } from "./ui";
import { engine, locale, tr } from "./i18n";

/** Server già selezionati quando si arriva dal catalogo. */
let preset: string[] | null = null;
const when = (at: number) => new Date(at).toLocaleString(locale, { dateStyle: "medium", timeStyle: "short" });
/** Quanto testo si disegna subito: il resto si chiede. */
const SHOWN = 32 * 1024;
const LIVE = 4 * 1024;

function fleetView(tab: Tab): View {
  const owner = uid();
  const hosts = hostList(() => count(), tr("Salva almeno una sessione SSH per usare la Flotta."));
  const kind = segs<Kind>(tr("Che cosa fare"), [["command", tr("Comando"), "term"], ["send", tr("Invia un file"), "upload"], ["collect", tr("Raccogli un file"), "file"]], "command");
  const command = h("textarea", { rows: 3, spellcheck: false, placeholder: "uptime", "aria-label": tr("Comando") });
  // Domande comuni che non cambiano nulla sui server.
  const ideas = h("div", { className: "chips" }, ...([[tr("Da quanto è acceso"), "uptime"], [tr("Spazio su disco"), "df -h"], [tr("Memoria"), "free -h"], [tr("Versione del sistema"), "cat /etc/os-release"], [tr("Servizi in errore"), "systemctl --failed --no-pager"]]).map(([t, c]) =>
    h("button", { type: "button", className: "chip", title: c, onclick: () => { command.value = c; command.focus(); } }, t)));
  const browse = (input: HTMLInputElement, directory: boolean) => h("button", { type: "button", onclick: () => void open({ directory }).then((p) => { if (typeof p === "string") input.value = p; }).catch(fail) }, tr("Sfoglia…"));
  const line = (text: string, input: HTMLElement, ...more: (Node | false)[]) => h("label", { className: "field" }, h("span", {}, text), h("span", { className: "line" }, input, ...more));
  const local = h("input", {});
  const dest = h("input", { placeholder: "/etc/nginx" });
  const replace = h("input", { type: "checkbox" });
  const remote = h("input", { placeholder: "/etc/nginx/nginx.conf" });
  const folder = h("input", { placeholder: tr("Facoltativa") });
  const forms: Record<Kind, HTMLElement> = {
    command: h("div", {}, h("div", { className: "field" }, h("span", {}, tr("Comando")), command), ideas),
    send: h("div", {}, line(tr("File di questo computer"), local, browse(local, false)), line(tr("Cartella sul server"), dest), h("label", { className: "inline" }, replace, tr("Se c'è già, sostituiscilo"))),
    collect: h("div", {}, line(tr("File sul server"), remote), line(tr("Tieni una copia in questa cartella, divisa per server"), folder, browse(folder, true))),
  };

  const pace = h("select", { "aria-label": tr("Come procedere") }, h("option", { value: "waves" }, tr("A ondate: prima uno, poi pochi, poi tutti")), h("option", { value: "all" }, tr("Tutti insieme")));
  const first = h("select", { "aria-label": tr("Primo server") });
  const spare = h("input", { type: "number", value: "0", min: "0", max: "999", "aria-label": tr("Errori accettati dopo la prima ondata") });
  const limit = h("input", { type: "number", value: "60", min: "1", max: "3600", "aria-label": tr("Tempo massimo in secondi") });
  const inWaves = h("div", { className: "inline" }, h("label", { className: "inline" }, tr("Comincia da"), first), h("label", { className: "inline", title: tr("Un errore nella prima ondata ferma sempre le altre.") }, tr("Errori accettati"), spare));
  const go = h("button", { type: "button", className: "primary" }, tr("Esegui"));
  const stop = h("button", { type: "button", hidden: true }, tr("Interrompi"));
  const saved = h("button", { type: "button", onclick: () => void openSaved(show).catch(fail) }, tr("Risultati salvati"));
  const status = h("p", { className: "summary", role: "status" });
  const tools = h("div", { className: "actions", hidden: true });
  const results = h("div", { className: "results" });

  let runId = "";
  let gone = false;
  let answers: Answers | null = null;
  /** Di che cosa sono le risposte. */
  let about = { at: 0, kind: "command" as Kind, title: "" };
  /** Un'esecuzione salvata, da rivedere al posto di quella di adesso. */
  let run: Run | null = null;
  /** Le risposte di adesso sono già state salvate. */
  let kept = false;
  let mark: Group | null = null;
  const cards = new Map<string, { el: HTMLElement; sign: string }>();

  function count() {
    const list = hosts.chosen();
    const n = list.length;
    go.textContent = kind.value === "command" ? (n ? tr`Esegui su ${n} server` : tr("Esegui")) : kind.value === "send" ? tr`Invia a ${n} server` : tr`Raccogli da ${n} server`;
    go.disabled = !n || !!runId;
    saved.disabled = !!runId;
    pace.hidden = n < 2;
    inWaves.hidden = n < 2 || pace.value === "all";
    const was = first.value;
    first.replaceChildren(h("option", { value: "" }, tr("Uno non in produzione")), ...list.map((s) => h("option", { value: s.id }, label(s) + (envOf(s) === "prod" ? ` (${envName("prod")})` : ""))));
    first.value = list.some((s) => s.id === was) ? was : "";
    for (const [k, el] of Object.entries(forms)) el.hidden = k !== kind.value;
  }

  // ---- risultati ----

  function card(g: Group, live: boolean): HTMLElement {
    const text = textOf(g, live ? LIVE : SHOWN);
    const names = g.servers.map((s) => s.name).join(", ");
    const pre = h("pre", {}, text || (g.note ? "" : tr("(nessun output)")));
    const long = !live && g.head.length + g.tail.length > SHOWN;
    const all = h("button", { type: "button", onclick: () => { pre.textContent = textOf(g); all.remove(); } }, tr("Mostra tutto"));
    const versus = h("button", { type: "button", className: "versus-btn", onclick: () => pick(g) }, tr("Confronta"));
    return h("details", { open: true, className: good(g) || live ? "result" : "result bad" },
      h("summary", {},
        h("strong", {}, `${g.servers.length} ${g.servers.length === 1 ? "server" : tr("server uguali")}`), ` ${names}`,
        h("small", {}, live ? ` ${tr("in esecuzione…")}` : good(g) ? "" : ` ${outcome(g)}`)),
      g.note && h("p", { className: "said" }, g.state === "error" ? explain(g.note) : engine(g.note)),
      (text || !g.note) && pre,
      !live && h("div", { className: "actions" }, long && all, versus));
  }

  function render() {
    const groups = run?.groups ?? answers?.groups() ?? [];
    const total = groups.reduce((n, g) => n + g.servers.length, 0);
    const over = groups.filter((g) => ended(g) && g.state !== "skipped");
    const sum = (list: Group[]) => list.reduce((n, g) => n + g.servers.length, 0);
    const bad = sum(over.filter((g) => !good(g)));
    const skipped = sum(groups.filter((g) => g.state === "skipped"));
    status.textContent = [
      run ? `${when(run.at)}, ${run.title.split("\n")[0].slice(0, 120)}.` : "",
      total ? tr`${sum(over)} di ${total} completati${bad ? tr`, ${bad} con errori` : ""}${over.length > 1 ? tr`, ${over.length} risposte diverse` : ""}` + (skipped ? "." : "") : "",
      skipped ? tr`Mi sono fermato: ${skipped} server non sono stati toccati.` : "",
    ].filter(Boolean).join(" ");
    tools.hidden = !!runId || !over.length;
    keep.disabled = !!run || kept;
    now.hidden = !run || !answers;
    const seen = new Set<string>();
    const nodes = groups.filter((g) => g.state !== "waiting" && g.state !== "connecting" && g.state !== "skipped").map((g) => {
      const live = g.state === "running";
      // Mentre lavora il gruppo cambia a ogni riga: lo si riconosce dal primo server.
      const id = live ? `live:${g.id}` : g.key;
      const sign = `${g.key} ${g.servers.length}`;
      seen.add(id);
      const old = cards.get(id);
      if (old?.sign === sign) return old.el;
      const el = card(g, live);
      if (old && live) {
        // Resta lo stesso elemento: chi l'ha chiuso non lo vede riaprirsi.
        old.el.replaceChildren(...el.childNodes);
        old.sign = sign;
        return old.el;
      }
      cards.set(id, { el, sign });
      return el;
    });
    for (const id of cards.keys()) if (!seen.has(id)) cards.delete(id);
    const rest = groups.filter((g) => ["waiting", "connecting", "skipped"].includes(g.state)).map((g) =>
      h("p", { className: "empty" }, `${g.state === "skipped" ? tr("Non eseguito") : g.state === "connecting" ? tr("Connessione in corso") : tr("In attesa")}: ${g.servers.map((s) => s.name).join(", ")}`));
    // Le schede già a posto non si spostano: perderebbero lo scorrimento.
    const next = [...nodes, ...rest];
    next.forEach((n, i) => { if (results.children[i] !== n) results.insertBefore(n, results.children[i] ?? null); });
    while (results.children.length > next.length) results.lastChild!.remove();
  }

  /** Il primo tocco sceglie, il secondo confronta. */
  function pick(g: Group) {
    if (mark && mark !== g) {
      compare(mark, g);
      mark = null;
    } else mark = mark ? null : g;
    for (const b of results.querySelectorAll<HTMLElement>(".versus-btn")) b.textContent = mark ? tr("Confronta con questo") : tr("Confronta");
    const mine = mark && cards.get(mark.key)?.el.querySelector(".versus-btn");
    if (mine) mine.textContent = tr("Non confrontare");
  }

  const current = () => run ?? record(about.at, about.kind, about.title, answers?.groups() ?? []);

  async function exportAs(name: string, ext: string, make: (r: Run) => string) {
    const r = current();
    const path = await save({ title: tr("Esporta i risultati"), defaultPath: `${tr("flotta")}-${new Date(r.at).toISOString().slice(0, 16).replace(/[T:]/g, "-")}.${ext}`, filters: [{ name, extensions: [ext] }] });
    if (!path) return;
    await invoke("text_export", { path, text: make(r) });
    toast(tr("Risultati esportati"));
  }

  const keep = h("button", { type: "button", onclick: () => void (async () => {
    const r = current();
    const mine = answers;
    await invoke("fleet_save", { summary: summary(r), run: r });
    if (mine === answers) kept = true;
    // «Salva» si spegne: la tastiera passa al pulsante accanto.
    if (document.activeElement === keep) more.focus();
    render();
    toast(tr("Risultati salvati su questo computer"));
  })().catch(fail) }, tr("Salva"));
  const now = h("button", { type: "button", onclick: () => { show(null); saved.focus(); } }, tr("Torna ai risultati di adesso"));
  const more = h("button", { type: "button", onclick: (e: MouseEvent) => menu(e, [
    ["Markdown", () => exportAs("Markdown", "md", (r) => markdown(r, when(r.at)))], ["CSV", () => exportAs("CSV", "csv", csv)], ["JSON", () => exportAs("JSON", "json", json)]]) }, tr("Esporta…"));
  tools.append(now, keep, more);

  /** `null`: di nuovo le risposte di adesso, che restano da parte. */
  function show(r: Run | null) {
    if (runId) return;
    [run, mark] = [r, null];
    cards.clear();
    render();
  }

  // ---- esecuzione ----

  /** Le ondate; `null` se la persona rinuncia. */
  async function plan(list: Session[]): Promise<Session[][] | null> {
    if (pace.value === "all") return [list];
    const w = waves(list, first.value);
    if (w) return w;
    const r = await dialog({
      title: tr("Da quale server comincio?"), ok: tr("Continua"),
      message: tr("Sono tutti in produzione. Il primo fa da prova per gli altri: scegli quello che dà meno problemi se qualcosa va storto."),
      fields: [{ name: "id", label: tr("Primo server"), type: "select", value: list[0].id, options: list.map((s) => [s.id, label(s)]) }],
    });
    return r && waves(list, r.id);
  }

  /** Il lavoro per il motore e come raccontarlo; `null` se manca qualcosa. */
  function job(): { job: Record<string, unknown>; title: string } | null {
    const need = (el: HTMLInputElement | HTMLTextAreaElement) => el.value.trim() || (el.focus(), "");
    if (kind.value === "command") {
      const text = need(command);
      return text ? { job: { kind: "command", command: text }, title: text } : null;
    }
    if (kind.value === "send") {
      const [path, to] = [need(local), dest.value.trim() || "~"];
      return path ? { job: { kind: "send", path, dest: to, replace: replace.checked }, title: `${path} → ${to}` } : null;
    }
    const path = need(remote);
    return path ? { job: { kind: "collect", path, folder: folder.value.trim() || null }, title: path } : null;
  }

  async function start() {
    const what = job();
    const list = hosts.chosen();
    if (!what || !list.length || runId) return;
    const steps = await plan(list);
    if (!steps) return;
    if (kind.value !== "collect") {
      const names = list.slice(0, 8).map(label).join(", ") + (list.length > 8 ? "…" : "");
      const prod = list.filter((s) => envOf(s) === "prod").length;
      const order = steps.length > 1 ? `\n\n${tr`Comincio da ${label(steps[0][0])}. Se qualcosa va storto mi fermo.`}` : "";
      const warn = prod ? tr`\n\nAttenzione: ${prod} sono in produzione.` : "";
      const title = kind.value === "send" ? tr`Inviare il file a ${list.length} server?` : tr`Eseguire su ${list.length} server?`;
      if (!(await confirm(title, `${what.title}\n\n${names}${order}${warn}`, kind.value === "send" ? tr("Invia") : tr("Esegui")))) return;
    }
    if (runId || gone) return;
    const mine = (answers = new Answers(list));
    [run, mark, kept] = [null, null, false];
    cards.clear();
    about = { at: Date.now(), kind: kind.value, title: what.title };
    const id = (runId = uid());
    otherConns.add(id);
    view.live = true;
    stop.hidden = false;
    // «Esegui» si spegne: la tastiera passa a ciò che serve adesso.
    if ([go, document.body].includes(document.activeElement as HTMLElement)) stop.focus();
    count();
    render();
    tab.changed();
    let queued = false;
    const onEvent = new Channel<Event[]>();
    onEvent.onmessage = (news) => {
      mine.add(news);
      void invoke("stream_ack", { runId: id });
      if (queued || runId !== id) return;
      queued = true;
      requestAnimationFrame(() => { queued = false; if (runId === id) render(); });
    };
    try {
      await invoke("fleet_run", { runId: id, owner, waves: steps, job: what.job, timeoutSecs: Math.round(+limit.value) || 60, spare: steps.length > 1 ? Math.max(0, Math.round(+spare.value) || 0) : null, onEvent });
    } catch (e) {
      fail(e);
    }
    otherConns.delete(id);
    dispatchEvent(new CustomEvent("conn-ended", { detail: id }));
    mine.close("Interrotto");
    runId = "";
    view.live = false;
    const at = document.activeElement === stop;
    stop.hidden = true;
    count();
    if (at) go.focus();
    render();
    tab.changed();
  }

  go.onclick = () => void start().catch(fail);
  stop.onclick = () => void invoke("fleet_cancel", { runId });
  command.onkeydown = (e) => {
    if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) { e.preventDefault(); void start().catch(fail); }
  };
  pace.onchange = count;
  kind.el.addEventListener("change", () => {
    // Un file può metterci più di un comando.
    if (limit.value === "60" || limit.value === "600") limit.value = kind.value === "command" ? "60" : "600";
    count();
  });
  const view: View = {
    el: h("div", { className: "view fleet" },
      h("aside", {}, h("h2", {}, tr("Flotta")), h("small", {}, tr("Un comando su più server insieme")), hosts.el,
        h("p", {}, h("small", {}, tr("Le connessioni restano aperte finché non chiudi questa scheda: codici e password non vengono chiesti due volte.")))),
      h("section", {},
        kind.el, ...Object.values(forms),
        h("div", { className: "actions" }, pace, inWaves, h("label", { className: "inline" }, tr("Tempo massimo"), limit, tr("secondi"))),
        h("div", { className: "actions" },
          saved,
          h("button", { type: "button", onclick: () => openLogs(hosts.chosen().map((s) => s.id)) }, tr("Segui i log")), h("span", { className: "grow" }), stop, go),
        status, tools, results)),
    live: false,
    focus: () => { if (preset) hosts.only(preset); preset = null; count(); command.focus(); },
    dispose: () => {
      gone = true;
      hosts.dispose();
      // Il motore ferma il comando sui server, e solo dopo chiude le connessioni.
      return invoke("pool_close", { owner });
    },
  };
  return view;
}

/** Due risposte fianco a fianco. */
function compare(a: Group, b: Group) {
  const [x, y] = [a, b].map((g) => textOf(g).split("\n"));
  const d = diff(x, y);
  // Troppo diverse e troppo lunghe per allinearle: si vedono comunque una accanto all'altra.
  const all = d ? pairs(d) : Array.from({ length: Math.max(x.length, y.length) }, (_, i) => [x[i] ?? null, y[i] ?? null, x[i] === y[i]] as const);
  const changed = all.filter((r) => !r[2]).length;
  const near = (i: number) => all.slice(Math.max(0, i - 2), i + 3).some((r) => !r[2]);
  const rows: HTMLElement[] = [];
  let same = 0;
  const flush = () => { if (same) rows.push(h("div", { className: "skip" }, same === 1 ? tr("1 riga uguale") : tr`${same} righe uguali`)); same = 0; };
  for (let i = 0; i < all.length && rows.length < 3000; i++) {
    const [l, r, eq] = all[i];
    if (!near(i)) { same++; continue; }
    flush();
    rows.push(h("div", { className: "two" }, h("span", { className: eq || l === null ? "" : "del" }, l || " "), h("span", { className: eq || r === null ? "" : "add" }, r || " ")));
  }
  flush();
  const note = [changed ? (changed === 1 ? tr("1 riga diversa") : tr`${changed} righe diverse`) : tr("Nessuna differenza nel testo"), !d && tr("sono troppo lunghe per allinearle"), rows.length >= 3000 && tr("si vedono solo le prime")].filter(Boolean).join(", ");
  const names = (g: Group) => h("strong", {}, g.servers.map((s) => s.name).join(", "));
  const w: HTMLDialogElement = h("dialog", { className: "compare beside" },
    h("header", {}, h("h2", {}, tr("Due risposte a confronto")), iconButton("close", tr("Chiudi"), () => w.close())),
    h("div", { className: "two" }, names(a), names(b)), h("p", { className: "summary" }, note),
    h("div", { className: "lines", tabIndex: 0, role: "region", "aria-label": tr("Che cosa cambia") }, ...rows));
  const back = document.activeElement as HTMLElement | null;
  w.onclose = () => { w.remove(); back?.focus(); };
  document.body.append(w);
  w.showModal();
}

/** Elenco delle esecuzioni salvate. */
async function openSaved(show: (r: Run) => void) {
  const all = Object.entries(await invoke<Record<string, Summary>>("fleet_saved")).sort((a, b) => b[1].at - a[1].at);
  if (!all.length) return toast(tr("Nessun risultato salvato. Dopo un'esecuzione premi Salva."));
  const w: HTMLDialogElement = h("dialog", { className: "compare" },
    h("header", {}, h("h2", {}, tr("Risultati salvati")), iconButton("close", tr("Chiudi"), () => w.close())),
    h("div", { className: "keys" }, ...all.map(([id, s]) => {
      const row: HTMLElement = h("div", { className: "card" },
        h("div", { className: "grow" }, h("strong", {}, s.title.split("\n")[0].slice(0, 120)), h("small", {}, `${when(s.at)}, ${s.servers} server${s.bad ? tr`, ${s.bad} con errori` : ""}`)),
        h("button", { type: "button", onclick: () => void invoke<Run>("fleet_load", { id }).then((r) => { w.close(); show(r); }).catch(fail) }, tr("Apri")),
        iconButton("trash", tr`Elimina ${s.title.split("\n")[0].slice(0, 60)}`, () => void (async () => {
          if (!(await confirm(tr("Eliminare questi risultati?"), tr("I server non vengono toccati."), tr("Elimina")))) return;
          await invoke("fleet_delete", { id });
          row.remove();
        })().catch(fail)));
      return row;
    })));
  const back = document.activeElement as HTMLElement | null;
  w.onclose = () => { w.remove(); back?.focus(); };
  document.body.append(w);
  w.showModal();
}

export function openFleet(ids?: string[]) {
  preset = ids ?? null;
  openView(tr("Flotta"), fleetView);
}
