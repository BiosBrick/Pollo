// Editor dei file remoti, in una scheda. Si carica solo quando si apre un file:
// all'avvio CodeMirror non pesa.
import { invoke } from "@tauri-apps/api/core";
import { StreamLanguage, type StreamParser } from "@codemirror/language";
import { gotoLine, openSearchPanel } from "@codemirror/search";
import { Compartment } from "@codemirror/state";
import { EditorView } from "@codemirror/view";
import { badge, denied, sure } from "./admin";
import { isMac } from "./api";
import { askDirect, askName, baseName, clash, join, parent, type Saved } from "./files";
import { openPast } from "./past";
import { activate, openFileTab, tabs, type Tab, type View } from "./terminal";
import { setup } from "./code-text";
import { endings, languageOf, type Language } from "./text-format";
import { confirm, fail, h, icon } from "./ui";
import { tr } from "./i18n";

interface Opened {
  text: string;
  mark: string;
  mode: number | null;
  encoding: string;
}

const ENCODINGS: Record<string, string> = { "utf-8": "UTF-8", "utf-8-bom": "UTF-8 BOM", "utf-16le": "UTF-16LE", "utf-16be": "UTF-16BE", latin1: "ISO-8859-1" };

const clike = () => import("@codemirror/legacy-modes/mode/clike");
const script = () => import("@codemirror/legacy-modes/mode/javascript");
/** Ogni linguaggio è un file a parte, letto la prima volta che serve. */
const LANGUAGES: Record<Language, [name: string, load: () => Promise<StreamParser<unknown>>]> = {
  c: ["C", async () => (await clike()).c], cmake: ["CMake", async () => (await import("@codemirror/legacy-modes/mode/cmake")).cmake],
  cpp: ["C++", async () => (await clike()).cpp], csharp: ["C#", async () => (await clike()).csharp],
  css: ["CSS", async () => (await import("@codemirror/legacy-modes/mode/css")).css], diff: ["Diff", async () => (await import("@codemirror/legacy-modes/mode/diff")).diff],
  dockerfile: ["Dockerfile", async () => (await import("@codemirror/legacy-modes/mode/dockerfile")).dockerFile], go: ["Go", async () => (await import("@codemirror/legacy-modes/mode/go")).go],
  html: ["HTML", async () => (await import("@codemirror/legacy-modes/mode/xml")).html], java: ["Java", async () => (await clike()).java],
  javascript: ["JavaScript", async () => (await script()).javascript], json: ["JSON", async () => (await script()).json],
  lua: ["Lua", async () => (await import("@codemirror/legacy-modes/mode/lua")).lua], nginx: ["nginx", async () => (await import("@codemirror/legacy-modes/mode/nginx")).nginx],
  perl: ["Perl", async () => (await import("@codemirror/legacy-modes/mode/perl")).perl], powershell: ["PowerShell", async () => (await import("@codemirror/legacy-modes/mode/powershell")).powerShell],
  properties: ["INI", async () => (await import("@codemirror/legacy-modes/mode/properties")).properties], python: ["Python", async () => (await import("@codemirror/legacy-modes/mode/python")).python],
  ruby: ["Ruby", async () => (await import("@codemirror/legacy-modes/mode/ruby")).ruby], rust: ["Rust", async () => (await import("@codemirror/legacy-modes/mode/rust")).rust],
  shell: ["Shell", async () => (await import("@codemirror/legacy-modes/mode/shell")).shell], sql: ["SQL", async () => (await import("@codemirror/legacy-modes/mode/sql")).standardSQL],
  toml: ["TOML", async () => (await import("@codemirror/legacy-modes/mode/toml")).toml], typescript: ["TypeScript", async () => (await script()).typescript],
  xml: ["XML", async () => (await import("@codemirror/legacy-modes/mode/xml")).xml], yaml: ["YAML", async () => (await import("@codemirror/legacy-modes/mode/yaml")).yaml],
};

const opened = new Map<Tab, { path: () => string; admin: () => boolean; go: (line: number) => void }>();
/** Lo stesso file aperto da un'altra scheda dello stesso server è lo stesso file. */
const find = (from: Tab, path: string, admin: boolean) =>
  [...opened].find(([t, f]) => tabs.includes(t) && f.path() === path && f.admin() === admin && (t.from === from.host || (!!t.session?.id && t.session.id === from.session?.id)));

const READ = (admin: boolean) => (admin ? "admin_read_text" : "sftp_read_text");

/** `line`: riga da mostrare selezionata, da 1. */
export async function openFile(from: Tab, path: string, onSaved: () => void, line = 0, admin = false): Promise<void> {
  const there = find(from, path, admin);
  if (there) return there[1].go(line);
  if (admin && !(await sure(from.session, tr`Aprire ${path} come amministratore?`))) return;
  let first: Opened;
  try {
    first = await invoke<Opened>(READ(admin), { connId: from.host.connId, path });
  } catch (e) {
    if (admin || !denied(e)) throw e;
    if (await confirm(tr("Aprire come amministratore?"), tr`Il tuo utente non può leggere ${path}.`, tr("Apri come amministratore"), false)) await openFile(from, path, onSaved, line, true);
    return;
  }
  // Un secondo doppio clic può essere arrivato durante la lettura.
  const twin = find(from, path, admin);
  if (twin) return twin[1].go(line);
  let go = (_: number) => {};
  openFileTab(from, baseName(path), (tab) => {
    const e = editor(tab, path, first, onSaved, admin);
    go = e.go;
    opened.set(tab, { path: e.path, admin: e.admin, go: (n) => { e.show(); e.go(n); } });
    return e.view;
  });
  go(line);
}

function editor(tab: Tab, path: string, file: Opened, onSaved: () => void, admin: boolean) {
  let base = file.mark;
  let direct = false;
  let busy = false;
  let lost = false;
  let was = false;
  /** La scheda da cui è stato aperto presta la connessione; se è stata chiusa serve la propria. */
  const conn = async () => {
    if (tab.host !== tab) return tab.host.connId;
    tab.automatic = false;
    await tab.connect(lost);
    lost = false;
    return tab.connId;
  };

  const state = h("small", { role: "status" });
  const title = h("code", { className: "name" }, path);
  const root = badge();
  root.hidden = !admin;
  const button = (name: "search" | "history", text: string, run: () => unknown) =>
    h("button", { type: "button", className: "quiet", onclick: () => void (async () => run())().catch(fail) }, icon(name), text);
  const saveBtn = h("button", { type: "button", className: "primary", disabled: true, onclick: () => void save(), title: isMac ? "⌘S" : "Ctrl+S" }, tr("Salva"));
  const place = h("button", { type: "button", title: `${tr("Vai alla riga")} (${isMac ? "⌘L" : "Ctrl+L"})`, onclick: () => gotoLine(view) });
  const facts = h("span", {});
  const lang = new Compartment();
  let eol = "\n";
  let version = 0;

  /** Prepara l'editor per un testo appena letto dal server. */
  const load = (f: Opened) => {
    file = f;
    base = f.mark;
    const s = setup(f.text, path, lang.of([]), [{ key: "Mod-s", run: () => { if (dirty()) void save(); return true; } }], (_, doc) => paint(doc));
    eol = s.eol;
    const language = languageOf(path, f.text);
    const now = ++version;
    if (language) void LANGUAGES[language][1]().then((p) => { if (now === version) view.dispatch({ effects: lang.reconfigure(StreamLanguage.define(p)) }); }).catch(fail);
    const { mixed } = endings(f.text);
    facts.textContent = [ENCODINGS[f.encoding] ?? f.encoding, mixed ? tr("Fine riga misti") : { "\n": "LF (Unix)", "\r\n": "CRLF (Windows)", "\r": "CR (Mac)" }[eol], language ? LANGUAGES[language][0] : tr("Testo semplice")].join("  ·  ");
    return s.state;
  };
  const view = new EditorView();
  view.setState(load(file));
  let saved = view.state.doc;
  const dirty = () => !view.state.doc.eq(saved);

  const paint = (doc = true) => {
    const at = view.state.selection.main.head;
    const row = view.state.doc.lineAt(at);
    place.textContent = tr`Riga ${row.number}, colonna ${at - row.from + 1}`;
    if (!doc) return;
    const now = dirty();
    saveBtn.disabled = busy || !now;
    if (now !== was) {
      state.textContent = now ? tr("Modificato") : "";
      was = now;
      tab.changed();
    }
  };

  async function save() {
    if (busy) return;
    busy = true;
    saveBtn.disabled = true;
    const now = view.state.doc;
    try {
      if (await send(now.sliceString(0, now.length, eol))) {
        saved = now;
        was = dirty();
        state.textContent = was ? tr("Modificato") : tr("Salvato");
        onSaved();
      }
    } catch (e) {
      if (admin || !denied(e)) fail(e);
      else if (await confirm(tr("Salvare come amministratore?"), tr`Il tuo utente non può scrivere ${path}. Proprietario e permessi del file restano quelli di adesso.`, tr("Salva come amministratore"), false)) {
        admin = true;
        root.hidden = busy = false;
        return save();
      }
    }
    busy = false;
    saveBtn.disabled = !dirty();
    tab.changed();
  }

  /** `true` se il testo è sul server. Ogni risposta vale solo per la versione appena mostrata. */
  async function send(text: string): Promise<boolean> {
    // La scheda cambia file solo a salvataggio riuscito.
    if (admin && !(await sure(tab.session, tr`Salvare ${path} come amministratore?`))) return false;
    let [to, from, over] = [path, base, direct];
    for (;;) {
      const r = await invoke<Saved>(admin ? "admin_write_text" : "sftp_write_text", { connId: await conn(), path: to, text, encoding: file.encoding, base: from, mode: file.mode, direct: over });
      if (r.state === "saved") {
        [path, base, direct] = [to, r.mark, over];
        title.textContent = path;
        tab.name = baseName(path);
        return true;
      }
      if (r.state === "direct") {
        if (!(await askDirect([to]))) return false;
        over = true;
        continue;
      }
      if (r.state === "exists") fail(tr`${baseName(to)} esiste già`);
      const what = r.state === "exists" ? "other" : await clash(to, r.text, text.replace(/\r\n?/g, "\n"), r.state === "gone");
      if (what === "force") from = r.mark;
      else if (what === "other") {
        const n = await askName(tr("Salva con un altro nome"), baseName(to));
        if (!n) return false;
        [to, from, over] = [join(parent(to), n), "", false];
      } else {
        if (what === "reload") await reload();
        return false;
      }
    }
  }

  async function reload() {
    const f = await invoke<Opened>(READ(admin), { connId: await conn(), path });
    view.setState(load(f));
    saved = view.state.doc;
    paint();
    state.textContent = tr("Ricaricato dal server");
    view.focus();
  }

  const el = h("div", { className: "code-tab" },
    h("header", {}, root, title, state,
      button("search", tr("Cerca e sostituisci"), () => openSearchPanel(view)),
      button("history", tr("Versioni"), () => openPast(conn, path, async () => {
        onSaved();
        // Con modifiche in sospeso il testo resta: al salvataggio si vedranno le differenze.
        if (!dirty()) await reload();
      }, admin ? tab : null)), saveBtn),
    view.dom, h("footer", {}, place, facts));
  // Fuori dal testo i tasti di CodeMirror non arrivano.
  el.addEventListener("keydown", (e) => {
    if (e.defaultPrevented || !(isMac ? e.metaKey : e.ctrlKey) || e.altKey || e.shiftKey) return;
    const run = { s: () => dirty() && void save(), f: () => openSearchPanel(view), l: () => gotoLine(view) }[e.key];
    if (!run) return;
    e.preventDefault();
    run();
  });
  paint();

  return {
    path: () => path,
    admin: () => admin,
    show: () => activate(tab),
    go: (n: number) => {
      if (n > 0) {
        const l = view.state.doc.line(Math.min(n, view.state.doc.lines));
        view.dispatch({ selection: { anchor: l.from, head: l.to }, effects: EditorView.scrollIntoView(l.from, { y: "center" }) });
      }
      view.focus();
    },
    view: {
      el,
      get live() { return tab.host === tab ? tab.connected && !lost : tab.host.live; },
      get busy() { return busy; },
      get unsaved() { return dirty(); },
      focus: () => { view.requestMeasure(); view.focus(); },
      lost: () => { lost = true; tab.changed(); },
      dispose: () => { opened.delete(tab); view.destroy(); },
    } satisfies View,
  };
}
