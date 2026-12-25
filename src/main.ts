import { nextZone, redraw, splitter } from "./access";
import { refreshAi } from "./ai";
import { openGuides } from "./guides";
import { loadRecordings } from "./tape";
import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { address, bytes, emptySession, ENVS, isMac, isSsh, label, parseTarget, type Prompt, type Session, type Stats } from "./api";
import { checkBackups, exportAll, importAll } from "./backup";
import { openFiles } from "./commander";
import { keepPage, onClose } from "./closing";
import { load, save } from "./data";
import "./desktop";
import { envOf } from "./defaults";
import { openDetails } from "./details";
import { canDrop, filesView, hover, upload } from "./files";
import { openFleet } from "./fleet";
import { openLogs } from "./logs";
import { agentsReady, openAgents } from "./agents";
import { openCheckup } from "./checkup";
import { openExplain } from "./explain";
import { openHistory } from "./history";
import { home, reopen, showHome } from "./home";
import { askKeyChange } from "./hostkey";
import { cleanName, readSaved, type Saved } from "./layout";
import { restoreWindow } from "./place";
import { openIdentities } from "./identity";
import { importConfig, importFiles, undoImport, undoable } from "./import";
import { keptOf, loadKept } from "./keep";
import { explainTmux, LEFTOVERS, openLeftovers } from "./leftovers";
import { openPalette } from "./palette";
import { capture, pressed, setActions, shown, withKeys, type Action } from "./shortcuts";
import { cook, edit as editRecipe, loadRecipes, recipes, recipesView } from "./recipes";
import { openServer } from "./server";
import { allSessions, copySsh, editSession, folders, openFolder, loadUsage, menuExtras, reload, saveTab, sessionsView, tunnelsView } from "./sessions";
import { openSettings, resumeSettings } from "./preferences";
import { rememberLabel, startVault, toggleLock, vault } from "./secrets";
import { isLight, settings } from "./settings";
import { loadShells, sameShell, shellName, shells } from "./shells";
import { offerReport, openReport } from "./report";
import { exportSessions, openKeys, openLicenses } from "./tools";
import { openTunnels, startAutoTunnels, tunnelAlert, tunnelHooks } from "./tunnels";
import { takeRequests } from "./links";
import { lookForUpdates } from "./updates";
import {
  activate, activateHooks, active, applySettings, askClose, broadcast, closeHooks, moveTab, openSession, openTab, setBroadcast,
  guests, otherConns, setOnChange, tabOf, tabs, targets, type Tab,
} from "./terminal";
import { dialog, drag, fail, h, icon, iconButton, menu, stay, toast, type MenuItem } from "./ui";
import { askHelp } from "./trouble";
import { guide } from "./wizard";
import { engine, engineStep, tr } from "./i18n";

const $ = (id: string) => document.getElementById(id)!;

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
const widen = (x: number) => { side.style.width = `${Math.min(innerWidth * 0.6, Math.max(200, x))}px`; };
const widened = () => { localStorage.sideWidth = side.offsetWidth; };
$("side-grip").onpointerdown = (e) => drag(e, (ev) => widen(ev.clientX), widened);
splitter($("side-grip"), tr("Larghezza della barra laterale"), true, () => (side.offsetWidth / innerWidth) * 100, (step) => { widen(side.offsetWidth + step * 20); widened(); });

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
    ? [[tr("Gestisci i file"), () => openFiles(s)], [tr("Cruscotto del server"), () => openServer(s)], [tr("Controllo del server"), () => openCheckup([s.id])],
      ...(s.keep || keptOf(s) ? [[tr("Lavori aperti sul server"), () => openLeftovers(s)] as MenuItem] : []), [tr("Copia comando ssh"), () => copySsh(s)],
      [tr("Connetti mostrando ogni passo"), () => openTab(s, "", undefined, "", true)]]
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

/** Tutte le azioni: le usano la palette, le scorciatoie e la pagina che le cambia. */
function actions(): Action[] {
  const pane = active?.current;
  const at = (i: number): Action => {
    const t = tabs[i];
    return { id: `tab:${i + 1}`, title: t ? tr`Vai a ${t.title}` : "", name: tr`Vai alla scheda ${i + 1}`, hint: tr("Scheda"), hidden: !t || t === active, run: () => activate(t) };
  };
  return [
    { id: "guides", title: tr("Registrazioni e guide"), run: () => openGuides() },
    ...allSessions().map((s) => ({ id: `open:${s.id}`, title: label(s), hint: s.folder || tr("Connessione"), run: () => openSession(s) })),
    ...allSessions().filter(isSsh).flatMap((s) => [
      { id: `files:${s.id}`, title: tr`File di ${label(s)}`, hint: tr("Gestore file"), run: () => openFiles(s) },
      { id: `server:${s.id}`, title: tr`Cruscotto di ${label(s)}`, hint: "Server", run: () => openServer(s) },
    ]),
    ...Array.from({ length: Math.max(9, tabs.length) }, (_, i) => at(i)),
    ...recipes.map((r) => ({ id: `recipe:${r.id}`, title: r.name, hint: tr("Ricetta"), run: () => cook(r) })),
    { id: "right", here: true, title: tr("Dividi a destra"), run: () => split("row") },
    { id: "down", here: true, title: tr("Dividi in basso"), run: () => split("column") },
    { id: "tab-left", title: tr("Sposta la scheda a sinistra"), hidden: !active, run: () => shift(-1) },
    { id: "tab-right", title: tr("Sposta la scheda a destra"), hidden: !active, run: () => shift(1) },
    { id: "tab-rename", title: tr("Rinomina la scheda…"), hidden: !active, run: () => active && renameTab(active) },
    { id: "tab-pin", title: active?.pinned ? tr("Non fissare più la scheda") : tr("Fissa la scheda"), name: tr("Fissa la scheda"), hidden: !active, run: () => active && pinTab(active) },
    { id: "tab-copy", title: tr("Duplica la scheda"), hidden: !active || (!!active.view && !active.session), run: () => active && duplicate(active) },
    { id: "layout-save", title: tr("Salva la disposizione…"), run: saveLayout },
    ...Object.keys(settings.layouts).map((n) => ({ id: `layout:${n}`, title: tr`Apri la disposizione ${n}`, hint: tr("Disposizione"), run: () => openLayout(n) })),
    { id: "layout-delete", title: tr("Elimina una disposizione…"), hidden: !Object.keys(settings.layouts).length, run: deleteLayout },
    ...branches().map((f) => ({ id: `folder:${f}`, title: tr`Apri tutta la cartella ${f}`, hint: tr("Cartella"), run: () => openFolder(f) })),
    { id: "words", here: true, title: tr("Evidenzia parole…"), run: () => active?.current?.words() },
    { id: "find", here: true, title: tr("Cerca nel terminale"), run: () => active?.current?.find() },
    { id: "story", here: true, title: tr("Memoria dei comandi"), run: () => active?.toggleStory() },
    { id: "explain", here: true, title: tr("Spiega l'errore…"), run: () => pane && openExplain(pane) },
    { id: "history", title: tr("Cerca nella cronologia dei comandi…"), run: () => openHistory(homeOpen ? undefined : active?.current ?? undefined) },
    { id: "previous", here: true, title: tr("Comando precedente"), run: () => active?.current?.memory.jump(-1) },
    { id: "next", here: true, title: tr("Comando successivo"), run: () => active?.current?.memory.jump(1) },
    { id: "tape", here: true, title: pane?.taping ? tr("Ferma e rivedi la registrazione") : tr("Registra le operazioni…"), name: tr("Registra le operazioni"), run: () => active?.current?.tape() },
    { id: "video", here: true, title: pane?.recording ? tr("Ferma il video") : tr("Registra un video (.cast)…"), name: tr("Registra un video (.cast)…"), run: () => active?.current?.record() },
    { id: "cast", here: true, title: broadcast ? tr("Smetti di scrivere in più terminali") : tr("Scrivi in più terminali"), name: tr("Scrivi in più terminali"), run: () => setBroadcast(broadcast ? null : "tab") },
    ...(pane?.serialItems() ?? []).map(([title, run], i) => ({ id: `serial:${i}`, here: true, title, run })),
    { id: "local", title: tr("Terminale locale"), run: () => openTab(null) },
    ...shells.map((s) => ({ id: `shell:${s.program}:${s.distro}`, title: tr`Terminale locale: ${shellName(s)}`, run: () => openTab(null, "", s) })),
    { id: "home", title: tr("Le tue connessioni"), run: () => goHome(), press: () => goHome(!homeOpen) },
    { id: "close", title: tr("Chiudi pannello o scheda"), run: closeHere },
    { id: "new", title: tr("Nuovo"), run: () => guide() },
    { id: "form", title: tr("Nuova connessione, modulo completo"), run: () => editSession() },
    { id: "recipe", title: tr("Nuova ricetta"), run: () => editRecipe() },
    { id: "fleet", title: tr("Flotta: un comando su più server"), run: () => openFleet() },
    { id: "logs", title: tr("Log di più server insieme"), run: () => openLogs() },
    { id: "checkup", title: tr("Controllo dei server"), run: () => openCheckup() },
    { id: "agents", title: tr("Agenti AI"), hidden: !agentsReady, run: openAgents },
    { id: "ssh-keys", title: tr("Chiavi SSH"), run: openKeys },
    { id: "side-files", title: tr("Mostra i file del server"), run: () => show("files") },
    { id: "side-tunnels", title: tr("Mostra i tunnel"), run: () => show("tunnels") },
    { id: "tunnels", title: tr("Tutti i tunnel"), run: openTunnels },
    { id: "identities", title: tr("Identità"), run: () => void openIdentities() },
    { id: "vault", title: vault.locked ? tr("Sblocca la cassaforte") : tr("Blocca la cassaforte"), name: tr("Blocca o sblocca la cassaforte"), hidden: vault.place !== "vault", run: toggleLock },
    { id: "zone", title: tr("Vai alla zona successiva: barra laterale, schede, contenuto"), run: zone },
    { id: "reader", title: settings.screenReader ? tr("Spegni la modalità per lettori di schermo") : tr("Accendi la modalità per lettori di schermo"), name: tr("Modalità per lettori di schermo"), run: () => { settings.screenReader = !settings.screenReader; applySettings(); toast(settings.screenReader ? tr("Modalità per lettori di schermo accesa") : tr("Modalità per lettori di schermo spenta")); } },
    { id: "palette", title: tr("Palette comandi"), hidden: true, run: palette },
    { id: "settings", title: tr("Impostazioni"), run: () => openSettings() },
    { id: "theme", title: tr("Tema chiaro o scuro"), run: toggleTheme },
    { id: "bigger", title: tr("Ingrandisci il testo"), run: () => zoom(1) },
    { id: "smaller", title: tr("Riduci il testo"), run: () => zoom(-1) },
    { id: "normal", title: tr("Dimensione normale del testo"), run: () => zoom(0) },
    { id: "ssh-config", title: tr("Importa da ~/.ssh/config"), run: importConfig },
    { id: "import", title: tr("Importa da altri programmi…"), run: importFiles },
    { id: "import-undo", title: tr("Annulla l'ultima importazione"), hidden: !undoable(), run: undoImport },
    { id: "kept", title: tr("Lavori aperti sul server"), here: true, hidden: !isSsh(active?.session), run: () => isSsh(active?.session) && openLeftovers(active.session) },
    { id: "export", title: tr("Esporta sessioni su file"), run: exportSessions },
    { id: "export-all", title: tr("Esporta tutto"), run: exportAll },
    { id: "import-all", title: tr("Importa tutto"), run: importAll },
    { id: "devices", title: tr("Gli stessi dati su più computer"), run: async () => (await import("./devices")).openDevices() },
    { id: "team", title: tr("Catalogo della squadra"), run: async () => (await import("./team")).openTeam() },
    { id: "help", title: tr("Aiuto"), run: () => askHelp() },
    { id: "report", title: tr("Rapporto per una segnalazione"), run: openReport },
    { id: "licenses", title: tr("Licenze di terze parti"), run: openLicenses },
  ];
}
setActions(actions);

/** Il terminale tiene per sé quasi tutti i tasti: da qui se ne esce, e ci si torna. */
const zone = () => nextZone([side, $("tabbar"), $("work"), $("status")], (z) => {
  const term = z === $("work") && !homeOpen ? active?.current?.term : undefined;
  term?.focus();
  return !!term;
});

function closeHere() {
  if (homeOpen) return goHome(false);
  if (active) return active.current && active.panes.length > 1 ? active.closePane(active.current) : askClose(active);
}

function palette() {
  openPalette(
    actions().filter((a) => !a.hidden && (!a.here || active?.current)).map((a) => ({ ...a, keys: shown(a.id) })),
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
const storyBtn = iconButton("history", "", () => active?.current && active.toggleStory());
const homeBtn = iconButton("home", "", () => goHome(!homeOpen));
$("tabbar").prepend(homeBtn);
const searchBtn = iconButton("search", "", palette);
const fleetBtn = iconButton("fleet", "", () => openFleet());
const keyBtn = iconButton("key", "", openKeys);
const newBtn = iconButton("plus", "", () => guide());
const rightBtn = iconButton("right", "", () => split("row"));
const downBtn = iconButton("down", "", () => split("column"));
const gearBtn = iconButton("gear", "", () => openSettings());
/** Le scorciatoie possono cambiare: i suggerimenti dei pulsanti si riscrivono. */
const paintTips = () => {
  for (const [b, text, id] of [
    [storyBtn, tr("Memoria dei comandi"), "story"], [homeBtn, tr("Le tue connessioni"), "home"], [searchBtn, tr("Palette comandi"), "palette"],
    [newBtn, tr("Nuovo"), "new"], [rightBtn, tr("Dividi a destra"), "right"], [downBtn, tr("Dividi in basso"), "down"], [gearBtn, tr("Impostazioni"), "settings"],
    [fleetBtn, tr("Flotta: un comando su più server"), "fleet"], [keyBtn, tr("Chiavi SSH"), "ssh-keys"], [castBtn, tr("Scrivi in più terminali"), "cast"], [themeBtn, tr("Tema chiaro o scuro"), "theme"],
  ] as const) {
    b.title = withKeys(text, id);
    b.setAttribute("aria-label", b.title);
  }
};
$("tools").append(
  tapeBtn,
  searchBtn,
  fleetBtn,
  keyBtn,
  newBtn,
  rightBtn,
  downBtn,
  castBtn,
  storyBtn,
  themeBtn,
  gearBtn,
);

let moving: Tab | null = null;
/** Trascina una scheda: cambia posto appena supera la metà di quella accanto. */
function dragTab(e: PointerEvent, t: Tab) {
  if (e.button !== 0 || (e.target as Element).closest("button")) return;
  drag(e, (ev) => {
    if (!moving && Math.abs(ev.clientX - e.clientX) < 6) return;
    moving = t;
    const boxes = [...$("tabs").children].map((x) => x.getBoundingClientRect());
    const to = tabs.filter((x, i) => x !== t && boxes[i] && boxes[i].left + boxes[i].width / 2 < ev.clientX).length;
    if (to !== tabs.indexOf(t)) moveTab(t, to);
  }, () => {
    if (!moving) return;
    moving = null;
    render();
  });
}

const shift = (by: number) => active && moveTab(active, tabs.indexOf(active) + by);
const pinTab = (t: Tab) => {
  t.pinned = !t.pinned;
  moveTab(t, tabs.indexOf(t));
};
const duplicate = (t: Tab) => openTab(t.session, "", t.shell);
async function renameTab(t: Tab) {
  const r = await dialog({ title: tr("Rinomina la scheda"), ok: tr("Salva"), fields: [{ name: "n", label: tr("Nome"), value: t.custom, placeholder: t.title, hint: tr("Vuoto = il nome della connessione") }] });
  if (!r) return;
  t.custom = cleanName(r.n);
  t.changed();
}

const keys = new WeakMap<Tab, string>();
let count = 0;

function tabButton(t: Tab) {
  // Lo stato è un pallino colorato: il lettore di schermo ha bisogno delle parole.
  const state = t.session && { on: "", wait: tr("Connessione in corso…"), off: tr("Non connesso"), mute: tr("Il server non risponde") }[t.state];
  const legacy = t.connected && t.info.some((i) => i.legacy);
  const close = iconButton("close", tr`Chiudi ${t.title}`, (e) => { e.stopPropagation(); void askClose(t); });
  // Un comando dentro una scheda confonde i lettori di schermo: con la tastiera si chiude con Canc.
  close.tabIndex = -1;
  close.ariaHidden = "true";
  const el = h(
    "div",
    { className: `tab ${t.state}${t.activity ? " activity" : ""}${t.pinned ? " pinned" : ""}${t === moving ? " moving" : ""}`, role: "tab", tabIndex: 0, "aria-selected": String(t === active && !homeOpen), title: t.title },
    h("i", {}),
    h("span", {}, t.title),
    t.panes.some((p) => p.log && !p.log.broken) && h("em", { className: "logging", role: "img", title: tr("Registro automatico attivo"), "aria-label": tr("Registro automatico attivo") }, icon("file")),
    legacy && h("em", { className: "old", role: "img", title: tr("Compatibilità con i dispositivi vecchi: questa connessione è meno protetta"), "aria-label": tr("Compatibilità con i dispositivi vecchi: questa connessione è meno protetta") }, icon("warn")),
    t.pinned ? h("em", { className: "pin", role: "img", title: tr("Fissata"), "aria-label": tr("Fissata") }, icon("pin")) : close,
  );
  el.onpointerdown = (e) => dragTab(e, t);
  if (!keys.has(t)) keys.set(t, String(++count));
  el.dataset.key = keys.get(t);
  el.ariaLabel = [t.title, state, t.pinned && tr("Fissata"), legacy && tr("Compatibilità con i dispositivi vecchi: questa connessione è meno protetta"), t.activity && tr("nuova attività")].filter(Boolean).join(", ");
  el.setAttribute("aria-keyshortcuts", "Delete");
  el.onclick = () => activate(t);
  el.onkeydown = (e) => {
    if (e.target !== el || !["Enter", " ", "Delete"].includes(e.key)) return;
    e.preventDefault();
    if (e.key === "Delete") void askClose(t);
    else activate(t);
  };
  el.onauxclick = (e) => { if (e.button === 1) void askClose(t); };
  el.oncontextmenu = (e) =>
    menu(e, [
      ...(t.session && !t.session.id && !t.extra ? [[tr("Salva nel catalogo…"), () => saveTab(t)] as MenuItem] : []),
      ...(t.session ? menuExtras.flatMap((f) => f(t.session!)) : []),
      ...(t.connected && t.info.length ? [[tr("Dettagli della connessione"), () => openDetails(t.title, t.info)] as MenuItem] : []),
      ...(t.view && !t.session ? [] : [[t.extra ? tr("Apri terminale") : tr("Duplica"), () => duplicate(t)] as MenuItem]),
      [tr("Rinomina…"), () => renameTab(t), shown("tab-rename")],
      [t.pinned ? tr("Non fissare più") : tr("Fissa"), () => pinTab(t), shown("tab-pin")],
      [tr("Salva la disposizione…"), saveLayout, shown("layout-save")],
      null,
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
  if (tabs.some((t) => t.session) || (tabs.length && savedWorkspace === "[]")) opened = true;
  if (!workspaceReady || !opened) return;
  const list = describe();
  const now = JSON.stringify(list);
  if (now === savedWorkspace) return;
  savedWorkspace = now;
  save("workspace", list).catch(fail);
}

/** Le schede aperte, com'è utile ritrovarle. Le pagine dell'app, come le impostazioni, e i file aperti nell'editor non contano. */
const describe = (): Saved[] => tabs.filter((t) => (t.session || !t.view) && !t.from && t.name !== LEFTOVERS).map((t) => ({
  ...(t.session?.id ? { id: t.session.id } : t.session ? { session: t.session } : { shell: { program: t.shell?.program ?? "", distro: t.shell?.distro ?? "" } }),
  ...(t.extra && { kind: t.name as "File" | "Server" }),
  ...(t.custom && { name: t.custom }), ...(t.pinned && { pinned: true }), ...(t.shape && { panes: t.shape }), ...(t.keeps.some(Boolean) && { keep: t.keeps }),
}));

const sessionOf = (e: Saved): Session | undefined => e.id ? allSessions().find((x) => x.id === e.id) : e.session && { ...emptySession(), ...e.session, id: "" };

async function openSaved(list: Saved[]) {
  if (list.some((e) => e.shell?.program) && !shells.length) await loadShells();
  for (const e of list) {
    const s = sessionOf(e);
    if (!s && !e.shell) continue;
    if (s && e.kind) (e.kind === "File" ? openFiles : openServer)(s);
    // Si avvia solo un programma trovato su questo computer, non uno scritto nel file.
    else openTab(s ?? null, "", e.shell && shells.find((x) => sameShell(x, { ...x, ...e.shell })), e.keep?.[0]);
    const t = active!;
    t.custom = e.name ?? "";
    t.pinned = !!e.pinned;
    t.arrange(e.panes, e.keep);
    moveTab(t, tabs.indexOf(t));
  }
  const lost = list.filter((e) => e.id && !sessionOf(e)).length;
  if (lost) toast(lost === 1 ? tr("Una connessione non è più nel catalogo.") : tr`${lost} connessioni non sono più nel catalogo.`, true);
}

// ---- disposizioni ----

const branches = () => [...new Set(folders().flatMap((f) => f.split("/").map((_, i, a) => a.slice(0, i + 1).join("/"))))];
const layoutNames = () => Object.keys(settings.layouts).sort((a, b) => a.localeCompare(b));

async function saveLayout() {
  // I lavori sul server sono di questa volta: una disposizione apre terminali nuovi.
  const list = describe().map(({ keep, ...e }) => e);
  if (!list.length) return fail(tr("Apri prima le schede da ritrovare."));
  const r = await dialog({
    title: tr("Salva la disposizione"), ok: tr("Salva"),
    message: tr`Schede, pannelli divisi e nomi (${list.length} schede). La riapri dalla pagina delle connessioni o dalla palette.`,
    fields: [{ name: "n", label: tr("Nome"), required: true, placeholder: tr("Controllo del mattino"), suggest: layoutNames(), hint: tr("Con un nome già usato sostituisce quella che c'era") }],
  });
  const name = cleanName(r?.n);
  if (!name) return;
  settings.layouts = Object.fromEntries([...Object.entries(settings.layouts).filter(([k]) => k !== name), [name, structuredClone(list)]]);
  applySettings();
  toast(tr`Disposizione salvata: ${name}`);
}

const openLayout = (name: string) => openSaved(readSaved(Object.hasOwn(settings.layouts, name) ? settings.layouts[name] : []));

async function deleteLayout() {
  const names = layoutNames();
  const r = await dialog({ title: tr("Elimina una disposizione"), ok: tr("Elimina"), danger: true, message: tr("Le connessioni restano nel catalogo."), fields: [{ name: "n", label: tr("Disposizione"), type: "select", value: names[0], options: names.map((n) => [n, n]) }] });
  if (!r) return;
  settings.layouts = Object.fromEntries(Object.entries(settings.layouts).filter(([k]) => k !== r.n));
  applySettings();
}

const layoutBtn = h("button", { type: "button", hidden: true, onclick: (e: MouseEvent) => menu(e, [
  ...layoutNames().map((n): MenuItem => [n, () => openLayout(n)]),
  null,
  [tr("Salva la disposizione…"), saveLayout],
  [tr("Elimina una disposizione…"), deleteLayout],
]) }, tr("Disposizioni"));
reopen.after(layoutBtn);

async function loadWorkspace() {
  const all = readSaved(await load("workspace").catch(() => null));
  savedWorkspace = JSON.stringify(all);
  const found = all.filter((e) => e.shell || sessionOf(e));
  reopen.hidden = !found.length;
  const only = found[0] && sessionOf(found[0]);
  reopen.textContent = found.length === 1 ? tr`Riapri ${found[0].name ?? (only ? label(only) : tr("Terminale locale"))}` : tr`Riapri le ${found.length} schede dell'ultima volta`;
  reopen.onclick = () => {
    reopen.hidden = true;
    void openSaved(found).catch(fail);
  };
  workspaceReady = true;
}

$("work").append(home);

tunnelHooks.push(() => renderStatus());
const stats = new WeakMap<Tab, Stats | null>();

function renderStatus() {
  const out: (Node | string)[] = [];
  const alert = tunnelAlert();
  if (alert) out.push(alert);
  const t = homeOpen ? null : active;
  if (t) {
    const text = { on: tr("Connesso"), wait: tr("Connessione in corso…"), off: tr("Non connesso"), mute: tr("Il server non risponde") }[t.state];
    out.push(h("span", { className: `state ${t.state}` }, t.session ? text : t.title));
    if (t.session) out.push(h("span", {}, address(t.session)));
    if (t.connected && t.info.length) out.push(h("button", { type: "button", onclick: () => openDetails(t.title, t.info) }, tr("Dettagli")));
    const env = t.session && envOf(t.session);
    if (env) out.push(h("span", { className: `env ${env}` }, ENVS[env]));
    if (t.session && !t.session.id && !t.extra && t.live) {
      out.push(h("button", { type: "button", onclick: () => void saveTab(t).catch(fail) }, tr("Salva questa connessione")));
    }
    if (t.current?.recording) out.push(h("span", { className: "rec" }, tr("Video in registrazione")));
    const pane = t.current;
    if (pane?.live && pane.keep && isSsh(t.session)) {
      const s = t.session;
      out.push(pane.kept
        ? h("button", { type: "button", title: tr("Se cade la linea o chiudi Shellhen, i programmi vanno avanti"), onclick: () => openLeftovers(s) }, tr("Continua sul server"))
        : h("button", { type: "button", className: "tunnel-alert", onclick: () => void explainTmux() }, tr("Si ferma con la linea: manca tmux")));
    }
    const log = t.current?.log;
    if (log && !log.broken) {
      out.push(h("button", { type: "button", title: log.path, onclick: () => void invoke("log_folder", { dir: settings.logDir }).catch(fail) }, tr("Registro automatico attivo")));
    }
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
  paintTips();
  homeBtn.setAttribute("aria-pressed", String(homeOpen));
  // L'icona mostra il tema in uso: luna per lo scuro, sole per il chiaro.
  layoutBtn.hidden = !Object.keys(settings.layouts).length;
  themeBtn.replaceChildren(icon(isLight() ? "sun" : "moon"));
  const pane = homeOpen ? null : active?.current;
  const n = pane?.memory.tape?.length ?? 0;
  tapeBtn.classList.toggle("taping", !!pane?.taping);
  tapeBtn.title = withKeys(pane?.taping ? tr("Ferma e rivedi la registrazione") : tr("Registra le operazioni"), "tape");
  tapeBtn.setAttribute("aria-label", tapeBtn.title);
  tapeBtn.replaceChildren(icon(pane?.taping ? "stop" : "record"), h("span", {}, pane?.taping ? tr`Ferma, ${n}` : tr("Registra")));
  storyBtn.disabled = homeOpen || !active?.current;
  storyBtn.setAttribute("aria-pressed", String(!homeOpen && !!active?.story));
  saveWorkspace();
  redraw($("tabs"), () => $("tabs").replaceChildren(...tabs.map(tabButton)));
  [...$("side-tabs").children].forEach((b, i) =>
    b.setAttribute("aria-selected", String(Object.keys(views)[i] === view)),
  );
  const body = views[view][1]();
  $("side-body").ariaLabel = views[view][0];
  if ($("side-body").firstChild !== body) $("side-body").replaceChildren(body);
  const bar = $("broadcast");
  bar.hidden = !broadcast;
  castBtn.setAttribute("aria-pressed", String(!!broadcast));
  if (broadcast) {
    const n = targets().length;
    bar.replaceChildren(
      icon("cast"),
      h("strong", {}, tr`Stai scrivendo in ${n} terminali`),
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
    if (capture.on || document.querySelector("dialog[open]")) return;
    const ids = pressed(e);
    if (!ids.length) return;
    // Se l'azione adesso non è possibile il tasto prosegue verso il terminale.
    const run = actions().find((a) => ids.includes(a.id) && (a.here ? !homeOpen && active?.current : !a.id.startsWith("tab:") || tabs[+a.id.slice(4) - 1]));
    if (!run) return;
    e.preventDefault();
    e.stopPropagation();
    void (async () => (run.press ?? run.run)())().catch(fail);
  },
  true,
);

// ---- eventi dal motore ----

let asked: Promise<void> = Promise.resolve();
const asking = new Map<string, Set<AbortController>>();
addEventListener("conn-ended", (e) => asking.get((e as CustomEvent<string>).detail)?.forEach((a) => a.abort()));
closeHooks.push((t) => asking.get(t.connId)?.forEach((a) => a.abort()));

void listen<Prompt>("prompt", async ({ payload: { id, connId, ask } }) => {
  if (!tabOf(connId) && !otherConns.has(connId)) return invoke("prompt_reply", { id, answer: null });
  const abort = new AbortController();
  const set = asking.get(connId) ?? new Set();
  asking.set(connId, set.add(abort));
  // Con più server insieme le domande si mostrano una alla volta.
  const turn = asked;
  let done!: () => void;
  asked = new Promise((ok) => { done = ok; });
  await turn;
  const r = abort.signal.aborted ? null : ask.kind === "hostchange" ? (await askKeyChange(ask, abort.signal)) ? {} as Record<string, string> : null : await dialog({
    title: engine(ask.title),
    message: ask.kind === "command"
      ? `${tr("Questa connessione passa da un programma del tuo computer:")}\n\n${ask.message}\n\n${tr("Potrà fare tutto quello che puoi fare tu, quindi approvalo solo se lo riconosci. Non verrà chiesto di nuovo finché il comando non cambia.")}`
      : engine(ask.message),
    ok: ask.kind === "hostkey" ? tr("Mi fido, connetti") : ask.kind === "certificate" ? tr("Mi fido, connetti") : ask.kind === "command" ? tr("Esegui") : ask.kind === "open" ? tr("Connetti senza protezione") : tr("Continua"),
    // Il fuoco parte da Annulla.
    danger: ["command", "certificate", "open"].includes(ask.kind),
    signal: abort.signal,
    fields: [
      ...ask.fields.map((f, i) => ({
        name: String(i),
        label: engine(f.label.replace(/:\s*$/, "")) || tr("Risposta"),
        type: f.echo ? ("text" as const) : ("password" as const),
      })),
      ...(ask.canRemember ? [{ name: "remember", type: "checkbox" as const, ...(ask.kind === "admin"
        ? { label: tr("Ricordala finché resto connesso"), hint: tr("Resta solo in memoria. Altrimenti viene chiesta a ogni operazione.") }
        : { label: rememberLabel() }) }] : []),
    ],
  });
  done();
  set.delete(abort);
  if (!set.size) asking.delete(connId);
  const answer = r && { values: ask.fields.map((_, i) => r[i]), remember: !!r.remember };
  await invoke("prompt_reply", { id, answer });
});

void listen<string>("closed", (e) => tabOf(e.payload)?.closed());
void listen<[string, { text: string; values: string[] }]>("step", ({ payload: [id, s] }) => tabOf(id)?.step(engineStep(s.text, s.values)));
void listen<[string, number]>("silence", ({ payload: [id, secs] }) => tabOf(id)?.quiet(secs));
// La rete è tornata, è cambiata, o il computer si è risvegliato.
void listen("catalog", () => void reload().catch(fail));
void listen("network", () => [...tabs, ...guests].forEach((t) => t.network()));

void listen<string>("notice", (e) => toast(engine(e.payload), true));

/** Dispositivi di sicurezza che aspettano di essere toccati: l'avviso resta finché serve. */
const touches = new Map<string, () => void>();
void listen<[string, string, boolean]>("touch", ({ payload: [id, who, on] }) => {
  const key = `${id} ${who}`;
  touches.get(key)?.();
  touches.delete(key);
  if (on) touches.set(key, stay(tr`Tocca il dispositivo di sicurezza per entrare come ${who}. Se serve un PIN lo chiede l'agent, non Shellhen.`));
});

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

void getCurrentWindow().onCloseRequested(onClose);
keepPage();

applySettings();
void restoreWindow().catch(fail);
/** Voci del menu di macOS, che sta fuori dalla pagina. */
const MENU = ["Esci da Shellhen", "Informazioni su Shellhen", "Nascondi Shellhen", "Nascondi altre", "Mostra tutte", "Modifica", "Annulla", "Taglia", "Copia", "Incolla", "Seleziona tutto", "Finestra", "Contrai", "Schermo intero"];
void invoke("set_language", { labels: { ...Object.fromEntries(MENU.map((k) => [k, tr(k)])), Ripristina: tr("Ripristina azione") } }).catch(fail);
render();
startVault().catch(fail);
// Prima si recuperano i file danneggiati, poi si leggono.
void checkBackups().catch(fail).then(() => {
  // Le connessioni collegate si allineano al file prima di mostrarle.
  const linked = settings.linkConfig ? invoke("link_ssh_config", { on: true }).catch(fail) : Promise.resolve();
  linked.then(reload).catch(fail).finally(loadWorkspace).then(() => {
    startAutoTunnels().catch(fail);
    takeRequests().catch(fail);
    void import("./devices").then((m) => m.startDevices()).catch(fail);
    void import("./team").then((m) => m.checkTeams()).catch(fail);
  });
  loadRecipes().catch(fail);
});
loadUsage().catch(fail);
loadKept().catch(fail);
loadRecordings().catch(fail);
refreshAi().catch(fail);
loadShells().catch(fail);
offerReport().catch(fail);
lookForUpdates().catch(fail);
// Chi lascia l'app aperta per giorni: il motore chiede comunque una volta al giorno.
setInterval(() => void lookForUpdates().catch(fail), 3_600_000);
addEventListener("explain", (e) => {
  const { pane, memory, step } = (e as CustomEvent).detail;
  const at = pane ?? tabs.flatMap((t) => t.panes).find((p) => p.memory === memory);
  if (at) openExplain(at, step);
});
addEventListener("guide", (e) => openGuides((e as CustomEvent<string>).detail));
// Le pagine d'aiuto si caricano solo quando servono.
addEventListener("help", (e) => void import("./help").then((m) => m.openHelp((e as CustomEvent<string>).detail || undefined)).catch(fail));
addEventListener("recordings", () => tabs.forEach((t) => t.story?.paint()));
resumeSettings();
