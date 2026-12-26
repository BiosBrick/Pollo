// Il catalogo della squadra: connessioni scritte da altri, in sola lettura. Il motore legge e
// confronta; qui si sceglie da dove, e si vede che cosa cambia prima di dire sì.
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { uid } from "./api";
import { shown } from "./devices";
import { engine, locale, tr } from "./i18n";
import { FIELDS } from "./import";
import { cleanFolder, reload } from "./sessions";
import { flushSettings } from "./settings";
import { confirm, dialog, fail, h, iconButton, toast } from "./ui";

export type Kind = "file" | "git" | "https" | "command";
export interface Source { id: string; name: string; kind: Kind; at: string; path: string; branch: string; folder: string; auto: boolean; updated: number }
interface Change { name: string; fields: [string, unknown, unknown][]; moved: boolean }
export interface Plan {
  added: [string, string][]; changed: Change[]; removed: string[]; kept: string[]; identities: Record<string, string[]>; left: Record<string, string[]>;
  problems: { line: number; name: string; reason: string }[]; passwords: number; count: number; stamp: string; news: boolean;
}

const KINDS: Record<Kind, string> = { file: tr("Un file di questo computer o di una cartella di rete"), git: tr("Un file in un repository Git"), https: tr("Un indirizzo https"), command: tr("Ciò che scrive un comando") };
const LEFT: Record<string, string> = {
  command: tr("Comandi da eseguire appena connessi"), vars: tr("Variabili per la shell"), agent: tr("Inoltro dell'agent"), x11: tr("Finestre X11"),
  tunnels: tr("Tunnel"), key: tr("Chiavi e certificati"), proxy: tr("Proxy che avviano un programma"),
};

export const nothing = (p: Plan) => !p.added.length && !p.changed.length && !p.removed.length && !p.kept.length;

const list = (title: string, items: (string | Node)[][], open = items.length < 12) =>
  !!items.length && h("details", { open }, h("summary", {}, `${title}: ${items.length}`), h("ul", {}, ...items.map((x) => h("li", {}, ...x))));
const few = (names: string[]) => names.slice(0, 6).join(", ") + (names.length > 6 ? ", …" : "");

function review(s: Source, p: Plan): Promise<boolean> {
  return new Promise((resolve) => {
    let yes = false;
    const none = nothing(p);
    const change = (c: Change) => [h("strong", {}, c.name), ...c.fields.map(([f, a, b]) => h("small", {}, `${FIELDS[f] ?? f}: ${shown(f, a)} → ${shown(f, b)}`)),
      ...(c.moved ? [h("small", { className: "warn" }, tr("Porta a un altro server, o ci arriva per un'altra strada: la password salvata e l'identità non valgono più."))] : []),
      ...(c.fields.some(([f, a, b]) => f === "env" && a === "prod" && b !== "prod") ? [h("small", { className: "warn" }, tr("Non è più in produzione, quindi chiede meno conferme."))] : [])];
    const form = h("form", {},
      h("p", {}, none ? tr`Connessioni nella sorgente: ${p.count}. Il tuo catalogo è già uguale.` : tr`Connessioni nella sorgente: ${p.count}. Finché non confermi non cambia nulla.`),
      list(tr("Cambiano"), p.changed.map(change)),
      list(tr("Nuove"), p.added.map(([name, at]) => [h("strong", {}, name), " ", at])),
      list(tr("Vengono tolte con la loro password salvata: nella sorgente non ci sono più"), p.removed.map((n) => [n])),
      list(tr("Non sono più nella sorgente, ma hanno qualcosa di tuo o servono a un'altra: restano e diventano tue"), p.kept.map((n) => [n])),
      ...Object.entries(p.identities).map(([i, names]) => h("p", { className: "said" }, tr`Entreranno con la tua identità ${i}, che hai scelto per la cartella: ${few(names)}`)),
      !!p.passwords && h("p", { className: "said" }, tr`Connessioni con una password nella sorgente: ${p.passwords}. Shellhen non le legge: ognuno usa la sua.`),
      list(tr("Non si prendono da una sorgente"), Object.entries(p.left).map(([k, names]) => [`${LEFT[k] ?? k}: ${few(names)}`]), false),
      list(tr("Da controllare"), p.problems.map((x) => [h("strong", {}, [x.line && tr`riga ${x.line}`, x.name].filter(Boolean).join(", ")), " ", engine(x.reason)])),
      h("menu", {}, h("button", { type: "button", onclick: () => d.close() }, none ? tr("Chiudi") : tr("Annulla")), !none && h("button", { type: "submit", className: "primary" }, tr("Aggiorna il catalogo"))));
    const back = document.activeElement as HTMLElement | null;
    const d = h("dialog", { className: "wizard import share" }, h("header", {}, h("h2", {}, s.name), iconButton("close", tr("Chiudi"), () => d.close())), h("div", { className: "stage" }, form));
    form.onsubmit = (e) => { e.preventDefault(); yes = true; d.close(); };
    d.onclose = () => { d.remove(); back?.focus(); resolve(yes); };
    document.body.append(d);
    d.showModal();
  });
}

/** Legge la sorgente con una finestra per interrompere; `null` se interrotta. */
async function read(s: Source): Promise<Plan | null> {
  const runId = uid();
  let stopped = false;
  const d = h("dialog", {}, h("form", { method: "dialog" }, h("h2", {}, s.name), h("p", { role: "status" }, tr("Lettura in corso…")), h("menu", {}, h("button", { type: "submit" }, tr("Interrompi")))));
  d.onclose = () => { stopped = true; void invoke("fleet_cancel", { runId }).catch(fail); };
  document.body.append(d);
  d.showModal();
  try {
    return await invoke<Plan>("team_check", { id: s.id, runId });
  } catch (e) {
    if (stopped) return null;
    throw e;
  } finally {
    d.onclose = null;
    d.close();
    d.remove();
  }
}

export async function update(s: Source) {
  const plan = await read(s);
  if (!plan || !(await review(s, plan))) return;
  await invoke("team_apply", { id: s.id, stamp: plan.stamp });
  await reload();
  toast(tr`Catalogo aggiornato: ${s.name}`);
}

/** All'avvio, solo per le sorgenti che lo chiedono: dice se c'è qualcosa, e non cambia nulla. */
export async function checkTeams() {
  for (const s of await invoke<Source[]>("team_list")) {
    if (!s.auto || s.kind === "command") continue;
    try {
      const p = await invoke<Plan>("team_check", { id: s.id, runId: uid() });
      if (p.news && !nothing(p)) toast(tr`Ci sono novità nel catalogo ${s.name}`, false, [tr("Vedi"), () => update(s)]);
    } catch (e) {
      toast(tr`${s.name}: ${engine(e)}. Le connessioni di prima restano.`, true, [tr("Apri"), openTeam]);
    }
  }
}

const EMPTY: Source = { id: "", name: "", kind: "file", at: "", path: "", branch: "", folder: "", auto: false, updated: 0 };

async function edit(old: Source): Promise<Source | null> {
  let s = old;
  for (let error = ""; ;) {
    const is = (...k: Kind[]) => (v: Record<string, string>) => k.includes(v.kind as Kind);
    const at = (kind: Kind) => (s.kind === kind ? s.at : "");
    const r = await dialog({
      title: old.id ? tr("Modifica il catalogo") : tr("Catalogo della squadra"), ok: tr("Salva e controlla"),
      message: error || tr("Una sorgente che qui si legge e basta. Prima di ogni aggiornamento vedi che cosa cambia. Ognuno usa la propria identità; password, chiavi e comandi non si prendono mai da lì."),
      fields: [
        { name: "name", label: tr("Nome"), value: s.name, required: true, placeholder: tr("Server dell'ufficio") },
        { name: "kind", label: tr("Da dove"), type: "select", value: s.kind, options: Object.entries(KINDS) },
        { name: "file", label: "File", value: at("file"), required: true, when: is("file"), hint: tr("CSV, inventario Ansible, ssh_config, un file di Shellhen o quelli di altri programmi"), pick: { label: tr("Sfoglia…"), run: () => open({ title: tr("Catalogo della squadra") }) } },
        { name: "git", label: "Repository", value: at("git"), required: true, when: is("git"), placeholder: tr("git@example.com:squadra/server.git"), hint: tr("Si usa il programma git di questo computer, con gli accessi che ha già") },
        { name: "path", label: tr("File nel repository"), value: s.path, required: true, when: is("git"), placeholder: tr("server/elenco.csv") },
        { name: "branch", label: tr("Ramo"), value: s.branch, when: is("git"), hint: tr("Vuoto = quello predefinito") },
        { name: "https", label: tr("Indirizzo"), value: at("https"), required: true, when: is("https"), placeholder: "https://example.com/server.csv" },
        { name: "command", label: tr("Comando"), value: at("command"), required: true, when: is("command"), placeholder: "ansible-inventory --list", hint: tr("Parte su questo computer, solo quando controlli tu") },
        { name: "folder", label: tr("Cartella"), value: s.folder, hint: tr("Contiene solo queste connessioni. Vuota = il nome del catalogo") },
        { name: "auto", label: tr("Controlla a ogni avvio"), type: "checkbox", value: s.auto ? "1" : "", when: is("file", "git", "https"), hint: tr("Avvisa se c'è qualcosa di nuovo. Non cambia nulla da solo") },
      ],
    });
    if (!r) return null;
    const kind = r.kind as Kind;
    s = { ...s, name: r.name, kind, at: r[kind], path: kind === "git" ? r.path : "", branch: kind === "git" ? r.branch : "", folder: cleanFolder(r.folder), auto: !!r.auto && kind !== "command" };
    if (kind === "command" && s.at !== at0(old) && !(await confirm(tr("Eseguire questo comando su questo computer?"), `${s.at}\n\n${tr("Parte ora, e poi ogni volta che controlli il catalogo.")}`, tr("Esegui")))) { error = ""; continue; }
    try {
      return await invoke<Source>("team_save", { source: s });
    } catch (e) {
      error = engine(e);
    }
  }
}
const at0 = (s: Source) => (s.kind === "command" ? s.at : "");

export async function openTeam(): Promise<void> {
  const all = await invoke<Source[]>("team_list");
  const start = async (s: Source) => {
    const saved = await edit(s);
    if (saved) await update(saved);
  };
  if (!all.length) return start(EMPTY);
  const act = (work: () => Promise<unknown>) => () => { d.close(); void work().catch(fail); };
  const drop = async (s: Source) => {
    if (!(await confirm(tr`Togliere il catalogo ${s.name}?`, tr("Le sue connessioni restano e diventano tue: puoi cambiarle o eliminarle."), tr("Togli")))) return;
    await flushSettings();
    await invoke("team_remove", { id: s.id });
    await reload();
  };
  const when = (s: Source) => (s.updated ? tr`Aggiornato: ${new Date(s.updated).toLocaleString(locale, { dateStyle: "medium", timeStyle: "short" })}` : tr("Mai aggiornato"));
  const back = document.activeElement as HTMLElement | null;
  const d = h("dialog", { className: "wizard import share" }, h("header", {}, h("h2", {}, tr("Catalogo della squadra")), iconButton("close", tr("Chiudi"), () => d.close())), h("div", { className: "stage" },
    h("ul", { className: "teams" }, ...all.map((s) => h("li", {}, h("strong", {}, s.name), h("small", {}, s.kind === "git" ? `${s.at}, ${s.path}` : s.at), h("small", {}, when(s)),
      h("div", { className: "picker" },
        h("button", { type: "button", className: "primary", "aria-label": tr`Controlla ${s.name}`, onclick: act(() => update(s)) }, tr("Controlla")),
        h("button", { type: "button", "aria-label": tr`Modifica ${s.name}`, onclick: act(() => start(s)) }, tr("Modifica…")),
        h("button", { type: "button", "aria-label": tr`Togli ${s.name}`, onclick: act(() => drop(s)) }, tr("Togli…")))))),
    h("menu", {}, h("button", { type: "button", onclick: act(() => start(EMPTY)) }, tr("Aggiungi un altro…")), h("button", { type: "button", onclick: () => d.close() }, tr("Chiudi")))));
  d.onclose = () => { d.remove(); back?.focus(); };
  document.body.append(d);
  d.showModal();
}
