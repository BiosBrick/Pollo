import "./style.css";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { bytes, isMac, type Prompt, type Stats } from "./api";
import { canDrop, filesView, upload } from "./files";
import { editSession, focusSearch, importConfig, reload, sessionsView, tunnelsView } from "./sessions";
import {
  activate, active, applySettings, askClose, broadcast, closeHooks, openTab, setBroadcast,
  setOnChange, settings, tabs, targets, type Tab,
} from "./terminal";
import { dialog, drag, fail, h, icon, iconButton, menu, toast } from "./ui";

const $ = (id: string) => document.getElementById(id)!;
const mod = isMac ? "⌘" : "Ctrl+Shift+";

// ---- barra laterale ----

const views = { sessions: ["Sessioni", sessionsView], files: ["File", filesView], tunnels: ["Tunnel", tunnelsView] } as const;
type View = keyof typeof views;
let view: View = "sessions";

function show(v: View) {
  view = v;
  render();
}

for (const v of Object.keys(views) as View[]) {
  $("side-tabs").append(h("button", { type: "button", role: "tab", onclick: () => show(v) }, views[v][0]));
}

const side = $("side");
side.style.width = `${localStorage.sideWidth ?? 270}px`;
$("side-grip").onpointerdown = (e) =>
  drag(
    e,
    (ev) => { side.style.width = `${Math.min(innerWidth * 0.6, Math.max(200, ev.clientX))}px`; },
    () => { localStorage.sideWidth = side.offsetWidth; },
  );

// ---- schede e strumenti ----

const split = (d: "row" | "column") => active?.split(active.current, d);
const zoom = (n: number) => {
  settings.fontSize = n ? Math.min(32, Math.max(8, settings.fontSize + n)) : 13;
  applySettings();
};

const castBtn = iconButton("cast", "Scrivi in più terminali", () => setBroadcast(broadcast ? null : "tab"));
$("tools").append(
  iconButton("plus", `Nuovo terminale locale (${mod}T)`, () => openTab(null)),
  iconButton("right", `Dividi a destra (${mod}D)`, () => split("row")),
  iconButton("down", `Dividi in basso (${mod}${isMac ? "⇧D" : "E"})`, () => split("column")),
  castBtn,
  iconButton("theme", "Tema chiaro o scuro", () => {
    settings.theme = settings.theme === "dark" ? "light" : "dark";
    applySettings();
  }),
);

function tabButton(t: Tab) {
  const el = h(
    "div",
    { className: `tab ${t.state}`, role: "tab", tabIndex: 0, "aria-selected": String(t === active), title: t.title },
    h("i", {}),
    h("span", {}, t.title),
    iconButton("close", `Chiudi ${t.title}`, (e) => { e.stopPropagation(); void askClose(t); }),
  );
  el.onclick = () => activate(t);
  el.onkeydown = (e) => { if (e.key === "Enter" && e.target === el) activate(t); };
  el.onauxclick = (e) => { if (e.button === 1) void askClose(t); };
  el.oncontextmenu = (e) =>
    menu(e, [
      ["Duplica", () => openTab(t.session)],
      ["Chiudi", () => askClose(t)],
    ]);
  return el;
}

const welcome = h(
  "div",
  { id: "welcome" },
  h("h1", {}, "PolloSsh"),
  h("p", {}, "Scegli una sessione a sinistra, oppure parti da qui."),
  h("button", { type: "button", className: "primary", onclick: () => void editSession() }, "Nuova sessione SSH"),
  h("button", { type: "button", onclick: () => openTab(null) }, "Terminale locale"),
  h("button", { type: "button", onclick: () => void importConfig() }, "Importa da ~/.ssh/config"),
);
$("work").append(welcome);

const stats = new WeakMap<Tab, Stats | null>();

function renderStatus() {
  const out: (Node | string)[] = [];
  const t = active;
  if (t) {
    const text = { on: "Connesso", wait: "Connessione in corso…", off: "Non connesso" }[t.state];
    out.push(h("span", { className: `state ${t.state}` }, t.session ? text : "Terminale locale"));
    if (t.session) out.push(h("span", {}, `${t.session.user}@${t.session.host}:${t.session.port}`));
    const s = t.state === "on" ? stats.get(t) : null;
    if (s) {
      out.push(
        h("span", { title: `${s.cpus} CPU` }, `Carico ${s.load.toFixed(2)}`),
        h("span", {}, `RAM ${bytes(s.memUsed)} di ${bytes(s.memTotal)}`),
        h("span", {}, `Disco ${s.disk}`),
      );
    }
    if (t.current) out.push(h("span", { className: "end" }, `${t.current.term.cols}×${t.current.term.rows}`));
  }
  $("status").replaceChildren(...out);
}

function render() {
  welcome.hidden = tabs.length > 0;
  $("tabs").replaceChildren(...tabs.map(tabButton));
  [...$("side-tabs").children].forEach((b, i) =>
    b.setAttribute("aria-selected", String(Object.keys(views)[i] === view)),
  );
  const body = views[view][1]();
  if ($("side-body").firstChild !== body) $("side-body").replaceChildren(body);
  const bar = $("broadcast");
  bar.hidden = !broadcast;
  castBtn.setAttribute("aria-pressed", String(!!broadcast));
  if (broadcast) {
    const n = targets().length;
    bar.replaceChildren(
      icon("cast"),
      h("strong", {}, `Stai scrivendo in ${n} ${n === 1 ? "terminale" : "terminali"}`),
      h("button", { type: "button", onclick: () => setBroadcast(broadcast === "all" ? "tab" : "all") },
        broadcast === "all" ? "Solo questa scheda" : "Tutte le schede"),
      h("button", { type: "button", onclick: () => setBroadcast(null) }, "Interrompi"),
    );
  }
  renderStatus();
}

// Molti eventi ravvicinati, un solo ridisegno.
let pending = false;
setOnChange(() => {
  if (pending) return;
  pending = true;
  queueMicrotask(() => {
    pending = false;
    render();
  });
});

async function pollStats() {
  const t = active;
  if (t?.session && t.connected && t.state === "on" && !document.hidden && stats.get(t) !== null) {
    try {
      // null = non è Linux: non si chiede più.
      stats.set(t, await invoke<Stats | null>("stats", { connId: t.connId }));
    } catch {
      stats.delete(t);
    }
    renderStatus();
  }
  setTimeout(pollStats, 5000);
}
void pollStats();

// ---- scorciatoie ----

addEventListener(
  "keydown",
  (e) => {
    const ours = isMac ? e.metaKey && !e.ctrlKey : e.ctrlKey && e.shiftKey;
    if (!ours || document.querySelector("dialog[open]")) return;
    const digit = /^Digit([1-9])$/.exec(e.code);
    let run: (() => unknown) | undefined;
    if (digit) run = () => tabs[+digit[1] - 1] && activate(tabs[+digit[1] - 1]);
    else if (e.code === "KeyD" && isMac && e.shiftKey) run = () => split("column");
    else if (e.code === "KeyE" && !isMac) run = () => split("column");
    else
      run = ({
        KeyT: () => openTab(null),
        KeyW: () => active && (active.panes.length > 1 ? active.closePane(active.current) : askClose(active)),
        KeyD: () => split("row"),
        KeyF: () => active?.current.find(),
        KeyK: () => { show("sessions"); focusSearch(); },
        Equal: () => zoom(1),
        Minus: () => zoom(-1),
        Digit0: () => zoom(0),
      } as Record<string, () => unknown>)[e.code];
    if (!run) return;
    e.preventDefault();
    e.stopPropagation();
    run();
  },
  true,
);

// ---- eventi dal motore ----

const asking = new Map<string, Set<AbortController>>();
closeHooks.push((t) => asking.get(t.connId)?.forEach((a) => a.abort()));

void listen<Prompt>("prompt", async ({ payload: { id, connId, ask } }) => {
  if (!tabs.some((t) => t.connId === connId)) return invoke("prompt_reply", { id, answer: null });
  const abort = new AbortController();
  const set = asking.get(connId) ?? new Set();
  asking.set(connId, set.add(abort));
  const r = await dialog({
    title: ask.title,
    message: ask.message,
    ok: ask.kind === "hostkey" ? "Mi fido, connetti" : "Continua",
    signal: abort.signal,
    fields: [
      ...ask.fields.map((f, i) => ({
        name: String(i),
        label: f.label.replace(/:\s*$/, "") || "Risposta",
        type: f.echo ? ("text" as const) : ("password" as const),
      })),
      ...(ask.canRemember ? [{ name: "remember", label: "Ricorda nel portachiavi", type: "checkbox" as const }] : []),
    ],
  });
  set.delete(abort);
  if (!set.size) asking.delete(connId);
  const answer = r && { values: ask.fields.map((_, i) => r[i]), remember: !!r.remember };
  await invoke("prompt_reply", { id, answer });
});

void listen<string>("notice", (e) => toast(e.payload, true));

void getCurrentWebview().onDragDropEvent(({ payload: p }) => {
  document.body.classList.toggle("dropping", p.type !== "leave" && p.type !== "drop" && canDrop());
  if (p.type !== "drop" || !p.paths.length) return;
  if (canDrop()) void upload(p.paths);
  else toast("Apri il pannello File di una sessione SSH per caricare i file.");
});

void getCurrentWindow().onCloseRequested(async (e) => {
  const n = tabs.filter((t) => t.session && t.state === "on").length;
  if (!n) return;
  e.preventDefault();
  const r = await dialog({
    title: "Chiudere PolloSsh?",
    message: n === 1 ? "C'è una sessione SSH attiva." : `Ci sono ${n} sessioni SSH attive.`,
    ok: "Chiudi tutto",
  });
  if (r) await getCurrentWindow().destroy();
});

applySettings();
render();
reload().catch(fail);
