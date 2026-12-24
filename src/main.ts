import "./style.css";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { address, bytes, ENVS, isMac, isSsh, label, parseTarget, type Prompt, type Session, type Stats } from "./api";
import { openFiles } from "./commander";
import "./desktop";
import { canDrop, filesView, hover, upload } from "./files";
import { openFleet } from "./fleet";
import { home, reopen, showHome } from "./home";
import { openPalette, type Command } from "./palette";
import { cook, edit as editRecipe, loadRecipes, recipes, recipesView } from "./recipes";
import { openServer } from "./server";
import { allSessions, editSession, importConfig, loadUsage, menuExtras, reload, saveTab, sessionsView, tunnelsView } from "./sessions";
import { editSettings } from "./preferences";
import { isLight, settings } from "./settings";
import { exportSessions, importSessions, openKeys, openLicenses } from "./tools";
import {
  activate, activateHooks, active, applySettings, askClose, broadcast, closeHooks, openSession, openTab, setBroadcast,
  otherConns, setOnChange, tabs, targets, type Tab,
} from "./terminal";
import { dialog, drag, fail, h, icon, iconButton, menu, toast, type MenuItem } from "./ui";
import { guide } from "./wizard";

const $ = (id: string) => document.getElementById(id)!;
const mod = isMac ? "⌘" : "Ctrl+Shift+";

// ---- barra laterale ----

const views = { sessions: ["Sessioni", sessionsView], files: ["File", filesView], tunnels: ["Tunnel", tunnelsView], recipes: ["Ricette", recipesView] } as const;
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

let homeOpen = true;
activateHooks.push(() => { homeOpen = false; });
const goHome = (on = true) => {
  homeOpen = on || !tabs.length;
  render();
  if (!homeOpen) activate(active);
};

/** Comando equivalente da usare in un altro terminale. */
async function copySsh(s: Session) {
  const target = (x: Session, sep: string) => `${x.user}@${x.host}${sep}`;
  const word = (t: string) => (/^[\w@%+=:,./~-]+$/.test(t) ? t : `'${t.replace(/'/g, `'\\''`)}'`);
  const hops: string[] = [];
  const seen = new Set([s.id]);
  for (let j = allSessions().find((x) => x.id === s.jump); j && !seen.has(j.id); j = allSessions().find((x) => x.id === j!.jump)) {
    seen.add(j.id);
    hops.unshift(target(j, `:${j.port}`));
  }
  const parts = ["ssh"];
  if (hops.length) parts.push("-J", word(hops.join(",")));
  if (s.auth === "key" && s.keyPath) parts.push("-i", word(s.keyPath));
  if (s.port !== 22) parts.push("-p", String(s.port));
  await writeText([...parts, word(target(s, ""))].join(" "));
  toast("Comando copiato");
}
menuExtras.push((s) =>
  isSsh(s)
    ? [["Gestisci i file", () => openFiles(s)], ["Cruscotto del server", () => openServer(s)], ["Copia comando ssh", () => copySsh(s)]]
    : []);

const split = (d: "row" | "column") => active?.current && active.split(active.current, d);
const zoom = (n: number) => {
  settings.fontSize = n ? Math.min(32, Math.max(8, settings.fontSize + n)) : 13;
  applySettings();
};

function toggleTheme() {
  settings.theme = isLight() ? "dark" : "light";
  applySettings();
}

function palette() {
  const key = (k: string) => mod + k;
  const pane = active?.current;
  const here: Command[] = pane
    ? [
        { title: "Dividi a destra", hint: key("D"), run: () => split("row") },
        { title: "Dividi in basso", hint: key(isMac ? "⇧D" : "E"), run: () => split("column") },
        { title: "Cerca nel terminale", hint: key("F"), run: () => pane.find() },
        { title: pane.recording ? "Ferma registrazione" : "Registra il terminale", run: () => pane.record() },
        { title: broadcast ? "Smetti di scrivere in più terminali" : "Scrivi in più terminali", run: () => setBroadcast(broadcast ? null : "tab") },
      ]
    : [];
  openPalette(
    [
      ...allSessions().map((s) => ({ title: label(s), hint: s.folder || "Connessione", run: () => openSession(s) })),
      ...allSessions().filter(isSsh).flatMap((s) => [
        { title: `File di ${label(s)}`, hint: "Gestore file", run: () => openFiles(s) },
        { title: `Cruscotto di ${label(s)}`, hint: "Server", run: () => openServer(s) },
      ]),
      ...tabs.filter((t) => t !== active).map((t) => ({ title: `Vai a ${t.title}`, hint: "Scheda", run: () => activate(t) })),
      ...recipes.map((r) => ({ title: r.name, hint: "Ricetta", run: () => cook(r) })),
      ...here,
      { title: "Terminale locale", hint: key("T"), run: () => openTab(null) },
      { title: "Le tue connessioni", hint: key("O"), run: () => goHome() },
      { title: "Nuova connessione con guida", run: guide },
      { title: "Nuova connessione, modulo completo", run: () => editSession() },
      { title: "Nuova ricetta", run: () => editRecipe() },
      { title: "Flotta: un comando su più server", run: () => openFleet() },
      { title: "Chiavi SSH", run: openKeys },
      { title: "Mostra i file del server", run: () => show("files") },
      { title: "Mostra i tunnel", run: () => show("tunnels") },
      { title: "Impostazioni", hint: key(isMac ? "," : "I"), run: editSettings },
      { title: "Tema chiaro o scuro", run: toggleTheme },
      { title: "Importa da ~/.ssh/config", run: importConfig },
      { title: "Importa sessioni da file", run: importSessions },
      { title: "Esporta sessioni su file", run: exportSessions },
      { title: "Licenze di terze parti", run: openLicenses },
    ],
    (text) => {
      const s = parseTarget(text);
      return s && { title: `Connetti a ${address(s)}`, run: () => openTab(s) };
    },
  );
}

const castBtn = iconButton("cast", "Scrivi in più terminali", () => setBroadcast(broadcast ? null : "tab"));
const homeBtn = iconButton("home", `Le tue connessioni (${mod}O)`, () => goHome(!homeOpen));
$("tabbar").prepend(homeBtn);
$("tools").append(
  iconButton("search", `Palette comandi (${mod}K)`, palette),
  iconButton("fleet", "Flotta: un comando su più server", () => openFleet()),
  iconButton("key", "Chiavi SSH", openKeys),
  iconButton("plus", `Nuovo terminale locale (${mod}T)`, () => openTab(null)),
  iconButton("right", `Dividi a destra (${mod}D)`, () => split("row")),
  iconButton("down", `Dividi in basso (${mod}${isMac ? "⇧D" : "E"})`, () => split("column")),
  castBtn,
  iconButton("theme", "Tema chiaro o scuro", toggleTheme),
  iconButton("gear", `Impostazioni (${isMac ? "⌘," : "Ctrl+Shift+I"})`, () => void editSettings()),
);

function tabButton(t: Tab) {
  const el = h(
    "div",
    { className: `tab ${t.state}${t.activity ? " activity" : ""}`, role: "tab", tabIndex: 0, "aria-selected": String(t === active && !homeOpen), title: t.title },
    h("i", {}),
    h("span", {}, t.title),
    iconButton("close", `Chiudi ${t.title}`, (e) => { e.stopPropagation(); void askClose(t); }),
  );
  el.onclick = () => activate(t);
  el.onkeydown = (e) => { if (e.key === "Enter" && e.target === el) activate(t); };
  el.onauxclick = (e) => { if (e.button === 1) void askClose(t); };
  el.oncontextmenu = (e) =>
    menu(e, [
      ...(t.session && !t.session.id && !t.extra ? [["Salva nel catalogo…", () => saveTab(t)] as MenuItem] : []),
      ...(t.session ? menuExtras.flatMap((f) => f(t.session!)) : []),
      ...(t.view && !t.session ? [] : [[t.extra ? "Apri terminale" : "Duplica", () => openTab(t.session)] as MenuItem]),
      ["Chiudi", () => askClose(t)],
    ]);
  return el;
}

// ---- schede della volta precedente ----

let savedWorkspace = "";
let workspaceReady = false;
let opened = false;

function saveWorkspace() {
  // Finché non si apre nulla restano valide le schede della volta precedente.
  if (tabs.length) opened = true;
  if (!workspaceReady || !opened) return;
  // "id" per il terminale, "id#File" o "id#Server" per le altre viste.
  const ids = tabs.filter((t) => t.session?.id).map((t) => t.session!.id + (t.extra ? `#${t.name}` : ""));
  const now = JSON.stringify(ids);
  if (now === savedWorkspace) return;
  savedWorkspace = now;
  invoke("data_save", { name: "workspace", value: ids }).catch(fail);
}

async function loadWorkspace() {
  const ids = (await invoke<string[] | null>("data_load", { name: "workspace" }).catch(() => null)) ?? [];
  savedWorkspace = JSON.stringify(ids);
  const found = ids.flatMap((entry) => {
    const [id, kind] = entry.split("#");
    const s = allSessions().find((x) => x.id === id);
    return s ? [{ s, open: kind === "File" ? openFiles : kind === "Server" ? openServer : (x: Session) => openTab(x) }] : [];
  });
  reopen.hidden = !found.length;
  reopen.textContent = found.length === 1 ? `Riapri ${label(found[0].s)}` : `Riapri le ${found.length} schede dell'ultima volta`;
  reopen.onclick = () => {
    reopen.hidden = true;
    found.forEach(({ s, open }) => open(s));
  };
  workspaceReady = true;
}

$("work").append(home);

const stats = new WeakMap<Tab, Stats | null>();

function renderStatus() {
  const out: (Node | string)[] = [];
  const t = homeOpen ? null : active;
  if (t) {
    const text = { on: "Connesso", wait: "Connessione in corso…", off: "Non connesso" }[t.state];
    out.push(h("span", { className: `state ${t.state}` }, t.session ? text : t.title));
    if (t.session) out.push(h("span", {}, address(t.session)));
    if (t.session?.env) out.push(h("span", { className: `env ${t.session.env}` }, ENVS[t.session.env]));
    if (t.session && !t.session.id && !t.extra && t.live) {
      out.push(h("button", { type: "button", onclick: () => void saveTab(t).catch(fail) }, "Salva questa connessione"));
    }
    if (t.current?.recording) out.push(h("span", { className: "rec" }, "Registrazione in corso"));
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
  if (!tabs.length) homeOpen = true;
  showHome(homeOpen);
  homeBtn.setAttribute("aria-pressed", String(homeOpen));
  saveWorkspace();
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
  if (t && isSsh(t.session) && t.connected && t.state === "on" && !document.hidden && stats.get(t) !== null) {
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
    if (homeOpen && /^Key[DEF]$/.test(e.code)) return;
    if (digit) run = () => tabs[+digit[1] - 1] && activate(tabs[+digit[1] - 1]);
    else if (e.code === "KeyD" && isMac && e.shiftKey) run = () => split("column");
    else if (e.code === (isMac ? "Comma" : "KeyI")) run = editSettings;
    else if (e.code === "KeyE" && !isMac) run = () => split("column");
    else
      run = ({
        KeyT: () => openTab(null),
        KeyO: () => goHome(!homeOpen),
        KeyW: () => homeOpen ? goHome(false) : active && (active.current && active.panes.length > 1 ? active.closePane(active.current) : askClose(active)),
        KeyD: () => split("row"),
        KeyF: () => active?.current?.find(),
        KeyK: palette,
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

let asked: Promise<void> = Promise.resolve();
const asking = new Map<string, Set<AbortController>>();
addEventListener("conn-ended", (e) => asking.get((e as CustomEvent<string>).detail)?.forEach((a) => a.abort()));
closeHooks.push((t) => asking.get(t.connId)?.forEach((a) => a.abort()));

void listen<Prompt>("prompt", async ({ payload: { id, connId, ask } }) => {
  if (!tabs.some((t) => t.connId === connId) && !otherConns.has(connId)) return invoke("prompt_reply", { id, answer: null });
  const abort = new AbortController();
  const set = asking.get(connId) ?? new Set();
  asking.set(connId, set.add(abort));
  // Con più server insieme le domande si mostrano una alla volta.
  const turn = asked;
  let done!: () => void;
  asked = new Promise((ok) => { done = ok; });
  await turn;
  const r = abort.signal.aborted ? null : await dialog({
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
  done();
  set.delete(abort);
  if (!set.size) asking.delete(connId);
  const answer = r && { values: ask.fields.map((_, i) => r[i]), remember: !!r.remember };
  await invoke("prompt_reply", { id, answer });
});

void listen<string>("closed", (e) => tabs.find((t) => t.connId === e.payload)?.view?.lost?.());

void listen<string>("notice", (e) => toast(e.payload, true));

/** Su macOS il punto di rilascio conta anche la barra del titolo, che la pagina non vede. */
let titleBar = 0;
void getCurrentWebview().onDragDropEvent(({ payload: p }) => {
  if (isMac && p.type === "enter")
    void getCurrentWebview().size().then((s) => (titleBar = Math.max(0, s.height / devicePixelRatio - innerHeight)));
  const target = homeOpen ? undefined : active?.view;
  document.body.classList.toggle("dropping", p.type !== "leave" && p.type !== "drop" && (!!target?.drop || canDrop()));
  // Solo Windows indica il punto in pixel fisici.
  const k = navigator.userAgent.includes("Windows") ? devicePixelRatio : 1;
  const [x, y] = "position" in p ? [p.position.x / k, p.position.y / k - titleBar] : [];
  const over = p.type === "enter" || p.type === "over";
  if (target?.drop) target.hover?.(over ? x : undefined, over ? y : undefined);
  else hover(over ? x : undefined, over ? y : undefined);
  if (p.type !== "drop" || !p.paths.length) return;
  if (target?.drop) target.drop(p.paths, x!, y!);
  else if (canDrop()) void upload(p.paths, x, y);
  else toast("Apri il pannello File di una sessione SSH per caricare i file.");
});

void getCurrentWindow().onCloseRequested(async (e) => {
  const n = tabs.filter((t) => t.session && t.live).length;
  if (!n) return;
  e.preventDefault();
  const r = await dialog({
    title: "Chiudere PolloSsh?",
    message: n === 1 ? "C'è una sessione attiva." : `Ci sono ${n} sessioni attive.`,
    ok: "Chiudi tutto",
  });
  if (r) await getCurrentWindow().destroy();
});

applySettings();
render();
reload().catch(fail).finally(loadWorkspace);
loadUsage().catch(fail);
loadRecipes().catch(fail);
