// Log di servizi, container e file di più server, in un solo elenco. Legge soltanto.
import { point } from "./access";
import { Channel, invoke } from "@tauri-apps/api/core";
import { save } from "@tauri-apps/plugin-dialog";
import { explain, label, uid, type Session } from "./api";
import { hostList } from "./hosts";
import { clocks, levelOf, Stream, timeOf, type Raw, type Row, type Skew } from "./stream";
import { openView, otherConns, PERSONAL, type Tab, type View } from "./terminal";
import { fail, h, iconButton, toast } from "./ui";
import { locale, tr } from "./i18n";

type Kind = "service" | "docker" | "podman" | "file";
interface What {
  kind: Kind;
  name: string;
}
interface Found {
  services: { manager: string; items: { name: string; state: string }[] } | null;
  containers: { items: { engine: "docker" | "podman"; name: string }[] } | null;
  files: string[];
}
interface Source extends What {
  id: number;
  session: Session;
  /** Il lavoro nel motore; vuoto se non ce n'è uno. */
  run: string;
  state: "wait" | "on" | "off" | "ended";
  /** Perché non arriva più nulla, già tradotto. */
  why: string;
  /** Ora dell'ultima riga secondo il server, per riprendere da lì. */
  last: number;
  lost: number;
  /** Ha già dato delle righe: riprendendo un file non si chiedono di nuovo. */
  read: boolean;
  hidden: boolean;
  tries: number;
  timer: number;
}

const TONES = ["blue", "green", "violet", "yellow", "pink", "red"];
const KINDS: Record<Kind, string> = { service: tr("Servizio"), docker: "Docker", podman: "Podman", file: "File" };
/** Altezza di una riga: tutte uguali, così se ne disegnano solo quelle che si vedono. */
const HIGH = 20;
const HISTORY = 200;
let preset: string[] | null = null;

const clock = new Intl.DateTimeFormat(locale, { hour: "2-digit", minute: "2-digit", second: "2-digit", hour12: false });
const time = (at: number) => `${clock.format(at)}.${String(Math.floor(at) % 1000).padStart(3, "0")}`;
/** Una durata in parole, per gli orologi. */
export function gap(ms: number) {
  const s = Math.round(Math.abs(ms) / 1000);
  if (s < 120) return tr`${s} secondi`;
  return s < 7200 ? tr`${Math.round(s / 60)} minuti` : tr`${Math.round(s / 3600)} ore`;
}

function logsView(tab: Tab): View {
  const owner = uid();
  const stream = new Stream();
  const sources: Source[] = [];
  const skews = new Map<string, Skew & { zone: number }>();
  const names = new Map<string, string>();
  let next = 0;
  let disposed = false;
  /** Fermo immagine: le righe che si vedono, mentre le nuove continuano ad arrivare. */
  let frozen: Row[] | null = null;
  let around = false;
  let arrived = 0;
  let view: Row[] = [];
  let chosen: Row | null = null;
  let follow = true;

  const hosts = hostList(() => { pickBtn.disabled = !hosts.chosen().length; }, tr("Salva almeno una sessione SSH per seguire i suoi log."));
  const pickBtn = h("button", { type: "button", className: "primary", onclick: () => void choose(hosts.chosen()) }, tr("Scegli i log…"));
  const text = h("input", { type: "search", className: "filter", placeholder: tr("Filtra"), "aria-label": tr("Filtra le righe") });
  const level = h("select", { "aria-label": tr("Gravità") }, h("option", { value: "7" }, tr("Tutte le righe")), h("option", { value: "4" }, tr("Avvisi ed errori")), h("option", { value: "3" }, tr("Solo errori")));
  const pause = h("button", { type: "button", onclick: () => (frozen ? resume() : freeze()) });
  const saveBtn = h("button", { type: "button", onclick: () => void exportRows().catch(fail) }, tr("Salva le righe…"));
  const chips = h("div", { className: "sources" });
  const alerts = h("div", { className: "alerts", role: "status" });
  const box = h("div", { className: "rows" });
  const space = h("div", { className: "space" }, box);
  const list = h("div", { className: "log-list", tabIndex: 0, role: "listbox", "aria-label": tr("Righe dei log") }, space);
  const detail = h("div", { className: "detail", hidden: true });
  const foot = h("small", { className: "foot" });
  const none = h("div", { className: "nothing" }, h("h3", {}, tr("Nessun log aperto")), h("p", {}, tr("Scegli uno o più server a sinistra, poi quali log seguire. Qui li vedi insieme, in ordine di tempo.")));

  const nameOf = (s: Source) => `${label(s.session)}: ${s.kind === "service" ? s.name.replace(/\.service$/, "") : s.kind === "file" ? s.name.split("/").pop() : s.name}`;
  const toneOf = (id: number) => TONES[id % TONES.length];

  // ---- elenco ----

  const filtered = () => !!text.value || level.value !== "7";
  function refilter() {
    stream.set({ text: text.value.trim(), level: +level.value, hidden: new Set(sources.filter((s) => s.hidden).map((s) => s.id)) });
    if (around) around = false;
    if (frozen) [frozen, arrived] = [stream.shown(), 0];
    made.clear();
    draw();
  }

  /** Righe già nella pagina: rifarle farebbe perdere un clic a metà, e la voce al lettore di schermo. */
  const made = new Map<Row, HTMLElement>();

  /** Ridisegna le sole righe in vista. */
  function paint() {
    const top = Math.max(0, Math.floor(list.scrollTop / HIGH) - 10);
    const some = view.slice(top, top + Math.ceil(list.clientHeight / HIGH) + 20);
    const find = text.value.trim().toLowerCase();
    box.style.transform = `translateY(${top * HIGH}px)`;
    const wanted = new Set(some);
    for (const [r, el] of made) if (!wanted.has(r)) { el.remove(); made.delete(r); }
    const make = (r: Row) => {
      const at = find && !r.aside ? r.text.toLowerCase().indexOf(find) : -1;
      const el = h("div", { className: `log-row${r.aside ? " aside" : r.level <= 3 ? " bad" : r.level === 4 ? " warn" : ""}`, role: "option", onclick: () => select(r) },
        h("time", {}, time(r.at)), h("b", { "data-tone": toneOf(r.source) }, names.get(String(r.source)) ?? ""),
        h("span", {}, ...(at < 0 ? [r.text.slice(0, 2000)] : [r.text.slice(Math.max(0, at - 200), at), h("mark", {}, r.text.slice(at, at + find.length)), r.text.slice(at + find.length, at + 2000)])));
      made.set(r, el);
      return el;
    };
    some.forEach((r, i) => {
      const el = made.get(r) ?? make(r);
      for (const [k, v] of [["aria-selected", r === chosen], ["aria-posinset", top + i + 1], ["aria-setsize", view.length]]) el.setAttribute(String(k), String(v));
      if (box.children[i] !== el) box.insertBefore(el, box.children[i] ?? null);
    });
    while (box.children.length > some.length) box.lastChild!.remove();
    point(list, chosen ? made.get(chosen) : undefined);
  }

  function draw() {
    // Ciò che si sta leggendo resta fermo anche se sopra arrivano o se ne vanno righe.
    const first = Math.floor(list.scrollTop / HIGH);
    const anchor = follow && !frozen ? undefined : view[first];
    const shift = list.scrollTop - first * HIGH;
    view = frozen ?? stream.shown();
    space.style.height = `${view.length * HIGH}px`;
    if (!frozen && follow) list.scrollTop = list.scrollHeight;
    else if (anchor) {
      const at = view.indexOf(anchor);
      if (at >= 0 && at !== first) list.scrollTop = at * HIGH + shift;
    }
    paint();
    none.hidden = !!sources.length;
    list.hidden = foot.hidden = !sources.length;
    count();
  }

  /** Quello che cambia anche in pausa. */
  function count() {
    pause.textContent = frozen ? (arrived ? tr`Riprendi (${arrived} nuove)` : tr("Riprendi")) : tr("Pausa");
    pause.disabled = saveBtn.disabled = !sources.length;
    const lost = sources.reduce((n, s) => n + s.lost, 0);
    foot.textContent = [
      tr`${view.length.toLocaleString(locale)} righe`,
      around ? tr("righe attorno a quella scelta, senza filtro") : "",
      stream.dropped ? tr`${stream.dropped.toLocaleString(locale)} più vecchie tolte per non riempire la memoria` : "",
      lost ? tr`${lost.toLocaleString(locale)} saltate perché arrivavano troppo in fretta` : "",
    ].filter(Boolean).join(", ");
  }

  let queued = false;
  let pressed = 0;
  box.onpointerdown = () => { pressed = Date.now(); };
  box.onpointerup = () => { pressed = 0; };
  function later() {
    if (queued) return;
    queued = true;
    setTimeout(() => requestAnimationFrame(() => {
      queued = false;
      if (disposed) return;
      // In pausa le righe sono ferme. Sotto un clic a metà non devono scorrere, ma nemmeno restare ferme per sempre.
      if (frozen) count();
      else if (Date.now() - pressed < 500) later();
      else draw();
    }), 150);
  }

  function freeze(rows = view) {
    frozen = rows.slice();
    arrived = 0;
    draw();
  }
  function resume() {
    frozen = null;
    around = false;
    arrived = 0;
    follow = true;
    draw();
    showDetail();
  }

  function select(r: Row | null) {
    chosen = r;
    // Scegliendo una riga ci si ferma a guardarla.
    if (r && follow) follow = false;
    showDetail();
    paint();
  }

  function showDetail() {
    detail.hidden = !chosen;
    if (!chosen) return;
    const r = chosen;
    const full = new Date(r.at).toLocaleString(locale, { dateStyle: "medium", timeStyle: "medium" });
    detail.replaceChildren(
      h("header", {}, h("strong", { "data-tone": toneOf(r.source) }, names.get(String(r.source)) ?? ""), h("small", { className: "grow" }, full),
        around ? h("button", { type: "button", onclick: () => { around = false; frozen = stream.shown(); arrived = 0; draw(); centre(r); showDetail(); } }, tr("Torna al filtro"))
          : filtered() && h("button", { type: "button", onclick: () => { around = true; frozen = stream.shown(true); arrived = 0; draw(); centre(r); showDetail(); } }, tr("Righe attorno")),
        iconButton("close", tr("Chiudi"), () => { select(null); list.focus(); })),
      h("pre", {}, r.text));
  }
  function centre(r: Row) {
    const at = view.indexOf(r);
    if (at >= 0) list.scrollTop = at * HIGH - list.clientHeight / 2;
    paint();
  }

  list.onscroll = () => {
    if (!frozen) follow = list.scrollHeight - list.scrollTop - list.clientHeight < HIGH;
    paint();
  };
  list.onkeydown = (e) => {
    const page = Math.max(1, Math.floor(list.clientHeight / HIGH) - 1);
    const step = { ArrowUp: -1, ArrowDown: 1, PageUp: -page, PageDown: page, Home: -Infinity, End: Infinity }[e.key];
    if (e.key === "Escape" && chosen) { e.preventDefault(); return select(null); }
    if (step === undefined || !view.length) return;
    e.preventDefault();
    const now = chosen ? view.indexOf(chosen) : -1;
    const to = Math.min(view.length - 1, Math.max(0, now < 0 ? view.length - 1 : now + step));
    select(view[to]);
    if (to * HIGH < list.scrollTop) list.scrollTop = to * HIGH;
    else if ((to + 1) * HIGH > list.scrollTop + list.clientHeight) list.scrollTop = (to + 1) * HIGH - list.clientHeight;
    paint();
  };
  const sized = new ResizeObserver(() => { if (follow && !frozen) list.scrollTop = list.scrollHeight; paint(); });
  sized.observe(list);

  // ---- fonti ----

  function paintSources() {
    const at = chips.contains(document.activeElement) ? (document.activeElement as HTMLElement).dataset.key : undefined;
    chips.replaceChildren(...sources.map((s) => {
      const state = { wait: tr("connessione…"), on: "", off: tr("interrotto"), ended: tr("finito") }[s.state];
      const eye = h("button", { type: "button", className: "chip", "data-key": `${s.id}:eye`, "aria-pressed": String(!s.hidden), title: s.name, onclick: () => { s.hidden = !s.hidden; paintSources(); refilter(); } }, h("i", { className: "dot" }), nameOf(s), state && h("small", {}, state));
      const again = (s.state === "off" || s.state === "ended") && h("button", { type: "button", className: "chip", "data-key": `${s.id}:again`, onclick: () => { s.tries = 0; void start(s, true); } }, tr("Riprova"));
      const close = iconButton("close", tr`Smetti di seguire ${nameOf(s)}`, () => remove(s));
      close.dataset.key = `${s.id}:close`;
      return h("span", { className: "source", "data-tone": toneOf(s.id), "data-state": s.state }, eye, again, close);
    }));
    chips.hidden = !sources.length;
    // Il pulsante di prima, o quello che c'è della stessa fonte, o la prima fonte rimasta.
    if (at) (["", ":eye"].map((k) => chips.querySelector<HTMLElement>(`[data-key="${k ? at.split(":")[0] + k : at}"]`)).find(Boolean) ?? chips.querySelector("button") ?? text).focus();
    const { mine, off } = clocks(skews);
    const server = (id: string) => sources.find((s) => s.session.id === id)?.session;
    alerts.replaceChildren(
      ...sources.filter((s) => s.state === "off").map((s) => h("p", { className: "warn" }, `${nameOf(s)}: ${s.why}.${s.timer ? ` ${tr("Riprovo da solo.")}` : ""}`)),
      ...[...off].filter(([id]) => server(id)).map(([id, d]) => h("p", { className: "warn" }, d > 0 ? tr`L'orologio di ${label(server(id)!)} è avanti di ${gap(d)}: qui le sue ore sono corrette.` : tr`L'orologio di ${label(server(id)!)} è indietro di ${gap(d)}: qui le sue ore sono corrette.`)),
      ...(mine ? [h("p", { className: "warn" }, mine > 0 ? tr`L'orologio di questo computer è avanti di ${gap(mine)} rispetto ai server: le ore che vedi sono le sue.` : tr`L'orologio di questo computer è indietro di ${gap(mine)} rispetto ai server: le ore che vedi sono le sue.`)] : []));
    const live = sources.some((s) => s.state === "on" || s.state === "wait");
    if (live !== me.live) { me.live = live; tab.changed(); }
  }

  /** Una riga dell'app dentro l'elenco: chi legge vede dove si è interrotto. */
  function say(s: Source, message: string) {
    stream.add([{ at: Date.now(), source: s.id, level: 6, text: message, aside: true }]);
    later();
  }

  function receive(s: Source, raw: Raw[], began: number) {
    const now = Date.now();
    const { offset, slack, zone } = skews.get(s.session.id) ?? { offset: 0, slack: 0, zone: 0 };
    // Uno scarto più piccolo dell'errore di misura non si corregge.
    const skew = { offset: Math.abs(offset) > slack ? offset : 0, zone };
    let before = 0;
    stream.add(raw.map((r) => {
      let at = r.at ?? (r.aside ? null : timeOf(r.text, skew.zone, now + skew.offset));
      if (r.at !== null) s.last = Math.max(s.last, r.at);
      if (at !== null) at -= skew.offset;
      // Una riga appena scritta con un'ora lontana usa un fuso che non dice: vale l'arrivo.
      if (at !== null && r.at === null && now - began > 5000 && Math.abs(at - now) > 300_000) at = null;
      // Le righe senza ora (il resto di un errore lungo) seguono quella prima.
      at ??= before || now;
      before = at;
      return { at, source: s.id, level: r.aside ? 6 : r.level ?? levelOf(r.text), text: r.text, aside: r.aside };
    }));
    if (frozen) arrived += raw.length;
    later();
  }

  async function start(s: Source, attended: boolean) {
    clearTimeout(s.timer);
    s.timer = 0;
    if (s.run || disposed || !sources.includes(s)) return;
    const id = (s.run = uid());
    const resumed = s.tries > 0 || s.read;
    [s.state, s.why] = ["wait", ""];
    paintSources();
    const began = Date.now();
    let end: { why: "ended" | "stopped" | "lost" | "failed"; text: string };
    try {
      skews.set(s.session.id, await invoke<Skew & { zone: number }>("log_clock", { owner, session: s.session, attended }));
      if (s.run !== id) return;
      s.state = "on";
      if (resumed) say(s, tr("Di nuovo collegato."));
      paintSources();
      const onBatch = new Channel<{ lines: Raw[]; lost: number }>();
      onBatch.onmessage = (b) => {
        void invoke("stream_ack", { runId: id });
        if (disposed || !sources.includes(s)) return;
        s.lost += b.lost;
        s.read ||= b.lines.some((l) => !l.aside);
        receive(s, b.lines, began);
      };
      // Riprendendo, dove si può, si chiede ciò che è stato scritto nel frattempo.
      const since = s.last && s.kind !== "file" ? s.last / 1000 + 0.000001 : null;
      end = await invoke("log_follow", { runId: id, owner, session: s.session, kind: s.kind, name: s.name, lines: since ? 1000 : s.read && s.kind === "file" ? 0 : HISTORY, since, attended, onBatch });
    } catch (e) {
      end = { why: PERSONAL.test(String(e)) ? "failed" : "lost", text: String(e) };
    }
    if (s.run !== id || disposed) return;
    s.run = "";
    if (end.why === "stopped") return;
    // Una linea che cade di continuo non si richiama ogni due secondi.
    if (Date.now() - began > 30_000) s.tries = 0;
    if (end.why === "ended") {
      s.state = "ended";
      say(s, tr("Il log è finito: forse il container si è fermato."));
    } else {
      s.state = "off";
      s.why = explain(end.text).split("\n")[0].replace(/\.$/, "");
      if (!s.tries) say(s, s.kind === "file" ? tr`${s.why}. Le righe scritte finché non si ricollega possono mancare.` : `${s.why}.`);
      if (end.why === "lost") {
        const wait = Math.min(60, 2 ** ++s.tries);
        s.timer = window.setTimeout(() => void start(s, false), wait * 1000);
      }
    }
    paintSources();
  }

  function stopSource(s: Source) {
    clearTimeout(s.timer);
    if (s.run) void invoke("fleet_cancel", { runId: s.run });
    s.run = "";
  }
  function remove(s: Source) {
    stopSource(s);
    sources.splice(sources.indexOf(s), 1);
    if (!sources.some((x) => x.session.id === s.session.id)) skews.delete(s.session.id);
    stream.forget(s.id);
    if (chosen?.source === s.id) select(null);
    if (!sources.length) resume();
    paintSources();
    refilter();
  }
  function add(session: Session, what: What) {
    if (sources.some((s) => s.session.id === session.id && s.kind === what.kind && s.name === what.name)) return;
    const s: Source = { ...what, id: next++, session, run: "", state: "wait", why: "", last: 0, lost: 0, read: false, hidden: false, tries: 0, timer: 0 };
    sources.push(s);
    names.set(String(s.id), nameOf(s));
    void start(s, true);
  }

  // ---- scelta ----

  /** Che cosa c'è da seguire sui server scelti; lo stesso nome su più server è una voce sola. */
  async function choose(list: Session[]) {
    const found = new Map<string, What & { on: Session[] }>();
    const picked = new Set<string>();
    const filter = h("input", { type: "search", placeholder: tr("Cerca un servizio, un container o un file"), "aria-label": tr("Cerca un servizio, un container o un file") });
    const path = h("input", { placeholder: "/var/log/nginx/error.log", "aria-label": tr("Percorso di un file di log") });
    const rows = h("div", { className: "choices" });
    const status = h("p", { className: "summary", role: "status" });
    const ok = h("button", { type: "button", className: "primary" }, tr("Segui"));
    const keyOf = (w: What) => `${w.kind} ${w.name}`;
    let left = list.length;
    const failed: string[] = [];
    const paint = () => {
      const q = filter.value.trim().toLowerCase();
      const all = [...found.values()].filter((w) => picked.has(keyOf(w)) || `${KINDS[w.kind]} ${w.name}`.toLowerCase().includes(q))
        .sort((a, b) => b.on.length - a.on.length || a.name.localeCompare(b.name));
      const at = (document.activeElement as HTMLElement | null)?.dataset.pick;
      rows.replaceChildren(...all.slice(0, 300).map((w) => {
        const box = h("input", { type: "checkbox", checked: picked.has(keyOf(w)), "data-pick": keyOf(w), onchange: () => { box.checked ? picked.add(keyOf(w)) : picked.delete(keyOf(w)); sync(); } });
        return h("label", {}, box, h("span", { className: "grow" }, w.name), h("small", {}, KINDS[w.kind]), h("small", { title: w.on.map(label).join(", ") }, w.on.length === 1 ? label(w.on[0]) : tr`${w.on.length} server`));
      }));
      if (at) rows.querySelector<HTMLElement>(`[data-pick="${CSS.escape(at)}"]`)?.focus();
      status.textContent = [left ? tr`Leggo da ${left} server…` : "", ...failed, all.length > 300 ? tr("Si vedono i primi 300: cerca per nome.") : ""].filter(Boolean).join(" ");
    };
    const sync = () => {
      const n = [...picked].reduce((sum, k) => sum + (found.get(k)?.on.length ?? 0), 0) + (path.value.trim() ? list.length : 0);
      ok.disabled = !n;
      ok.textContent = n ? tr`Segui ${n} log` : tr("Segui");
    };
    const put = (w: What, s: Session) => {
      const k = keyOf(w);
      const x = found.get(k) ?? { ...w, on: [] };
      x.on.push(s);
      found.set(k, x);
    };
    const d: HTMLDialogElement = h("dialog", { className: "compare pick-logs" },
      h("header", {}, h("h2", {}, tr("Quali log?")), iconButton("close", tr("Chiudi"), () => d.close())),
      filter, rows, status,
      h("label", { className: "field" }, h("span", {}, tr("Oppure un file, su tutti i server scelti")), path),
      h("menu", {}, h("button", { type: "button", onclick: () => d.close() }, tr("Annulla")), ok));
    filter.oninput = paint;
    path.oninput = sync;
    path.onkeydown = (e) => { if (e.key === "Enter" && !ok.disabled) ok.click(); };
    ok.onclick = () => {
      const file = path.value.trim();
      if (file && !file.startsWith("/")) { path.focus(); return fail(tr("Serve il percorso completo del file, che comincia con /")); }
      d.close();
      for (const k of picked) for (const s of found.get(k)?.on ?? []) add(s, { kind: found.get(k)!.kind, name: found.get(k)!.name });
      if (file) for (const s of list) add(s, { kind: "file", name: file });
      paintSources();
      refilter();
    };
    const back = document.activeElement as HTMLElement | null;
    d.onclose = () => { d.remove(); back?.focus(); };
    document.body.append(d);
    sync();
    paint();
    d.showModal();
    filter.focus();
    await Promise.all(list.map(async (s) => {
      try {
        const f = await invoke<Found>("log_sources", { owner, session: s });
        // Solo systemd tiene i log dei servizi; per gli altri ci sono i file.
        if (f.services?.manager === "systemd") for (const x of f.services.items) put({ kind: "service", name: x.name }, s);
        for (const x of f.containers?.items ?? []) put({ kind: x.engine, name: x.name }, s);
        for (const x of f.files) put({ kind: "file", name: x }, s);
      } catch (e) {
        failed.push(`${label(s)}: ${explain(e).split("\n")[0]}.`);
      }
      left--;
      if (d.isConnected) paint();
    }));
  }

  /** Salva ciò che si vede: con il filtro, e fermo se è in pausa. */
  async function exportRows() {
    const rows = view;
    const path = await save({ title: tr("Salva le righe"), defaultPath: `log-${new Date().toISOString().slice(0, 16).replace(/[T:]/g, "-")}.txt`, filters: [{ name: "Log", extensions: ["txt", "log"] }] });
    if (!path) return;
    await invoke("text_export", { path, text: rows.map((r) => `${new Date(r.at).toISOString()}  ${names.get(String(r.source))}  ${r.text}\n`).join("") });
    toast(tr`${rows.length.toLocaleString(locale)} righe salvate`);
  }

  let typing = 0;
  text.oninput = () => { clearTimeout(typing); typing = window.setTimeout(refilter, 120); };
  level.onchange = refilter;
  otherConns.add(owner);
  const me: View = {
    el: h("div", { className: "view fleet logs" },
      h("aside", {}, h("h2", {}, tr("Log")), h("small", {}, tr("Più server in un solo elenco. Qui si legge soltanto.")), hosts.el, pickBtn),
      h("section", {}, h("div", { className: "log-bar" }, text, level, pause, saveBtn), chips, alerts, none, list, detail, foot)),
    live: false,
    focus: () => {
      if (preset) hosts.only(preset);
      preset = null;
      pickBtn.disabled = !hosts.chosen().length;
      draw();
    },
    dispose: () => {
      disposed = true;
      sources.forEach(stopSource);
      hosts.dispose();
      sized.disconnect();
      otherConns.delete(owner);
      dispatchEvent(new CustomEvent("conn-ended", { detail: owner }));
      return invoke("pool_close", { owner });
    },
  };
  paintSources();
  return me;
}

/** `ids`: server da trovare già scelti. */
export function openLogs(ids?: string[]) {
  preset = ids?.length ? ids : null;
  openView(tr("Log"), logsView);
}
