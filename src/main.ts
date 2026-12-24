import { refreshAi } from "./ai";
import { openGuides } from "./guides";
import { loadRecordings } from "./tape";
import "./style.css";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { address, bytes, ENVS, isMac, isSsh, label, parseTarget, type Prompt, type Session, type Stats } from "./api";
import { openFiles } from "./commander";
import "./desktop";
import { canDrop, filesView, hover, upload } from "./files";
import { openFleet } from "./fleet";
import { home, reopen, showHome } from "./home";
import { openPalette, type Command } from "./palette";
import { cook, edit as editRecipe, loadRecipes, recipes, recipesView } from "./recipes";
import { openServer } from "./server";
import { allSessions, copySsh, editSession, importConfig, loadUsage, menuExtras, reload, saveTab, sessionsView, tunnelsView } from "./sessions";
import { openSettings, resumeSettings } from "./preferences";
import { isLight, settings } from "./settings";
import { exportSessions, importSessions, openKeys, openLicenses } from "./tools";
import {
  activate, activateHooks, active, applySettings, askClose, broadcast, closeHooks, openSession, openTab, setBroadcast,
  otherConns, setOnChange, tabs, targets, type Tab,
} from "./terminal";
import { dialog, drag, fail, h, icon, iconButton, menu, toast, type MenuItem } from "./ui";
import { guide } from "./wizard";
import { engine, lang, tr } from "./i18n";

const $ = (id: string) => document.getElementById(id)!;
const mod = isMac ? "⌘" : "Ctrl+Shift+";

// ---- barra laterale ----

const views = { sessions: [tr("Sessioni"), sessionsView], files: [tr("File"), filesView], tunnels: [tr("Tunnel"), tunnelsView], recipes: [tr("Ricette"), recipesView] } as const;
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

menuExtras.push((s) =>
  isSsh(s)
    ? [[tr("Gestisci i file"), () => openFiles(s)], [tr("Cruscotto del server"), () => openServer(s)], [tr("Copia comando ssh"), () => copySsh(s)]]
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
        { title: tr("Dividi a destra"), hint: key("D"), run: () => split("row") },
        { title: tr("Dividi in basso"), hint: key(isMac ? "⇧D" : "E"), run: () => split("column") },
        { title: tr("Cerca nel terminale"), hint: key("F"), run: () => pane.find() },
        { title: tr("Memoria dei comandi"), hint: key("J"), run: () => active?.toggleStory() },
        { title: pane.taping ? tr("Ferma e rivedi la registrazione") : tr("Registra le operazioni…"), run: () => pane.tape() },
        { title: pane.recording ? tr("Ferma il video") : tr("Registra un video (.cast)…"), run: () => pane.record() },
        { title: broadcast ? tr("Smetti di scrivere in più terminali") : tr("Scrivi in più terminali"), run: () => setBroadcast(broadcast ? null : "tab") },
      ]
    : [];
  openPalette(
    [
      { title: tr("Registrazioni e guide"), run: () => openGuides() },
      ...allSessions().map((s) => ({ title: label(s), hint: s.folder || tr("Connessione"), run: () => openSession(s) })),
      ...allSessions().filter(isSsh).flatMap((s) => [
        { title: tr`File di ${label(s)}`, hint: tr("Gestore file"), run: () => openFiles(s) },
        { title: tr`Cruscotto di ${label(s)}`, hint: "Server", run: () => openServer(s) },
      ]),
      ...tabs.filter((t) => t !== active).map((t) => ({ title: tr`Vai a ${t.title}`, hint: tr("Scheda"), run: () => activate(t) })),
      ...recipes.map((r) => ({ title: r.name, hint: tr("Ricetta"), run: () => cook(r) })),
      ...here,
      { title: tr("Terminale locale"), hint: key("T"), run: () => openTab(null) },
      { title: tr("Le tue connessioni"), hint: key("O"), run: () => goHome() },
      { title: tr("Nuovo"), hint: key("N"), run: () => guide() },
      { title: tr("Nuova connessione, modulo completo"), run: () => editSession() },
      { title: tr("Nuova ricetta"), run: () => editRecipe() },
      { title: tr("Flotta: un comando su più server"), run: () => openFleet() },
      { title: tr("Chiavi SSH"), run: openKeys },
      { title: tr("Mostra i file del server"), run: () => show("files") },
      { title: tr("Mostra i tunnel"), run: () => show("tunnels") },
      { title: tr("Impostazioni"), hint: key(isMac ? "," : "I"), run: openSettings },
      { title: tr("Tema chiaro o scuro"), run: toggleTheme },
      { title: tr("Importa da ~/.ssh/config"), run: importConfig },
      { title: tr("Importa sessioni da file"), run: importSessions },
      { title: tr("Esporta sessioni su file"), run: exportSessions },
      { title: tr("Licenze di terze parti"), run: openLicenses },
    ],
    (text) => {
      const s = parseTarget(text);
      return s && { title: tr`Connetti a ${address(s)}`, run: () => openTab(s) };
    },
  );
}

const castBtn = iconButton("cast", tr("Scrivi in più terminali"), () => setBroadcast(broadcast ? null : "tab"));
const tapeBtn = iconButton("record", tr("Registra le operazioni"), () => {
  const pane = homeOpen ? null : active?.current;
  if (!pane) return toast(tr("Apri prima un terminale: la registrazione parte da lì."));
  void pane.tape().catch(fail);
});
tapeBtn.classList.add("tape-btn");
const themeBtn = iconButton("moon", tr("Tema chiaro o scuro"), toggleTheme);
const storyBtn = iconButton("history", tr`Memoria dei comandi (${mod}J)`, () => active?.current && active.toggleStory());
const homeBtn = iconButton("home", tr`Le tue connessioni (${mod}O)`, () => goHome(!homeOpen));
$("tabbar").prepend(homeBtn);
$("tools").append(
  tapeBtn,
  iconButton("search", tr`Palette comandi (${mod}K)`, palette),
  iconButton("fleet", tr("Flotta: un comando su più server"), () => openFleet()),
  iconButton("key", tr("Chiavi SSH"), openKeys),
  iconButton("plus", tr`Nuovo (${mod}N)`, () => guide()),
  iconButton("right", tr`Dividi a destra (${mod}D)`, () => split("row")),
  iconButton("down", tr`Dividi in basso (${mod}${isMac ? "⇧D" : "E"})`, () => split("column")),
  castBtn,
  storyBtn,
  themeBtn,
  iconButton("gear", tr`Impostazioni (${isMac ? "⌘," : "Ctrl+Shift+I"})`, () => openSettings()),
);

function tabButton(t: Tab) {
  const el = h(
    "div",
    { className: `tab ${t.state}${t.activity ? " activity" : ""}`, role: "tab", tabIndex: 0, "aria-selected": String(t === active && !homeOpen), title: t.title },
    h("i", {}),
    h("span", {}, t.title),
    iconButton("close", tr`Chiudi ${t.title}`, (e) => { e.stopPropagation(); void askClose(t); }),
  );
  el.onclick = () => activate(t);
  el.onkeydown = (e) => { if (e.key === "Enter" && e.target === el) activate(t); };
  el.onauxclick = (e) => { if (e.button === 1) void askClose(t); };
  el.oncontextmenu = (e) =>
    menu(e, [
      ...(t.session && !t.session.id && !t.extra ? [[tr("Salva nel catalogo…"), () => saveTab(t)] as MenuItem] : []),
      ...(t.session ? menuExtras.flatMap((f) => f(t.session!)) : []),
      ...(t.view && !t.session ? [] : [[t.extra ? tr("Apri terminale") : tr("Duplica"), () => openTab(t.session)] as MenuItem]),
      [tr("Chiudi"), () => askClose(t)],
    ]);
  return el;
}

// ---- schede della volta precedente ----

let savedWorkspace = "";
let workspaceReady = false;
let opened = false;

function saveWorkspace() {
  // Finché non si apre nulla restano valide le schede della volta precedente.
  if (tabs.some((t) => t.session)) opened = true;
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
  reopen.textContent = found.length === 1 ? tr`Riapri ${label(found[0].s)}` : tr`Riapri le ${found.length} schede dell'ultima volta`;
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
    const text = { on: tr("Connesso"), wait: tr("Connessione in corso…"), off: tr("Non connesso") }[t.state];
    out.push(h("span", { className: `state ${t.state}` }, t.session ? text : t.title));
    if (t.session) out.push(h("span", {}, address(t.session)));
    if (t.session?.env) out.push(h("span", { className: `env ${t.session.env}` }, ENVS[t.session.env]));
    if (t.session && !t.session.id && !t.extra && t.live) {
      out.push(h("button", { type: "button", onclick: () => void saveTab(t).catch(fail) }, tr("Salva questa connessione")));
    }
    if (t.current?.recording) out.push(h("span", { className: "rec" }, tr("Video in registrazione")));
    const s = t.state === "on" ? stats.get(t) : null;
    if (s) {
      out.push(
        h("span", { title: `${s.cpus} CPU` }, tr`Carico ${s.load.toFixed(2)}`),
        h("span", {}, tr`RAM ${bytes(s.memUsed)} di ${bytes(s.memTotal)}`),
        h("span", {}, tr`Disco ${s.disk}`),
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
  // L'icona mostra il tema in uso: luna per lo scuro, sole per il chiaro.
  themeBtn.replaceChildren(icon(isLight() ? "sun" : "moon"));
  const pane = homeOpen ? null : active?.current;
  const n = pane?.memory.tape?.length ?? 0;
  tapeBtn.classList.toggle("taping", !!pane?.taping);
  tapeBtn.title = pane?.taping ? tr("Ferma e rivedi la registrazione") : tr("Registra le operazioni");
  tapeBtn.setAttribute("aria-label", tapeBtn.title);
  tapeBtn.replaceChildren(icon(pane?.taping ? "stop" : "record"), h("span", {}, pane?.taping ? tr`Ferma, ${n}` : tr("Registra")));
  storyBtn.disabled = homeOpen || !active?.current;
  storyBtn.setAttribute("aria-pressed", String(!homeOpen && !!active?.story));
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
      h("strong", {}, tr`Stai scrivendo in ${n} ${n === 1 ? tr("terminale") : tr("terminali")}`),
      h("button", { type: "button", onclick: () => setBroadcast(broadcast === "all" ? "tab" : "all") },
        broadcast === "all" ? tr("Solo questa scheda") : tr("Tutte le schede")),
      h("button", { type: "button", onclick: () => setBroadcast(null) }, tr("Interrompi")),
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
    if (homeOpen && /^(Key[DEFJ]|Arrow.*)$/.test(e.code)) return;
    if (digit) run = () => tabs[+digit[1] - 1] && activate(tabs[+digit[1] - 1]);
    else if (e.code === "KeyD" && isMac && e.shiftKey) run = () => split("column");
    else if (e.code === (isMac ? "Comma" : "KeyI")) run = openSettings;
    else if (e.code === "KeyE" && !isMac) run = () => split("column");
    else
      run = ({
        KeyN: () => guide(),
        KeyT: () => openTab(null),
        KeyO: () => goHome(!homeOpen),
        KeyW: () => homeOpen ? goHome(false) : active && (active.current && active.panes.length > 1 ? active.closePane(active.current) : askClose(active)),
        KeyD: () => split("row"),
        KeyF: () => active?.current?.find(),
        KeyK: palette,
        KeyJ: () => active?.current && active.toggleStory(),
        ...(active?.current && { ArrowUp: () => active?.current?.memory.jump(-1), ArrowDown: () => active?.current?.memory.jump(1) }),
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
    title: engine(ask.title),
    message: engine(ask.message),
    ok: ask.kind === "hostkey" ? tr("Mi fido, connetti") : tr("Continua"),
    signal: abort.signal,
    fields: [
      ...ask.fields.map((f, i) => ({
        name: String(i),
        label: f.label.replace(/:\s*$/, "") || tr("Risposta"),
        type: f.echo ? ("text" as const) : ("password" as const),
      })),
      ...(ask.canRemember ? [{ name: "remember", label: tr("Ricorda nel portachiavi"), type: "checkbox" as const }] : []),
    ],
  });
  done();
  set.delete(abort);
  if (!set.size) asking.delete(connId);
  const answer = r && { values: ask.fields.map((_, i) => r[i]), remember: !!r.remember };
  await invoke("prompt_reply", { id, answer });
});

void listen<string>("closed", (e) => tabs.find((t) => t.connId === e.payload)?.view?.lost?.());

void listen<string>("notice", (e) => toast(engine(e.payload), true));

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
  else toast(tr("Apri il pannello File di una sessione SSH per caricare i file."));
});

void getCurrentWindow().onCloseRequested(async (e) => {
  const n = tabs.filter((t) => t.session && t.live).length;
  const taping = tabs.some((t) => t.panes.some((p) => p.taping));
  if (!n && !taping) return;
  e.preventDefault();
  const r = await dialog({
    title: tr("Chiudere Shellhen?"),
    message: [n && (n === 1 ? tr("C'è una sessione attiva.") : tr`Ci sono ${n} sessioni attive.`), taping && tr("Una registrazione è in corso: chiudendo andrà persa.")].filter(Boolean).join(" "),
    ok: tr("Chiudi tutto"),
  });
  if (r) await getCurrentWindow().destroy();
});

applySettings();
void invoke("set_language", { english: lang === "en" }).catch(fail);
render();
reload().catch(fail).finally(loadWorkspace);
loadUsage().catch(fail);
loadRecipes().catch(fail);
loadRecordings().catch(fail);
refreshAi().catch(fail);
addEventListener("guide", (e) => openGuides((e as CustomEvent<string>).detail));
addEventListener("recordings", () => tabs.forEach((t) => t.story?.paint()));
resumeSettings();
