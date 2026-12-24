import { Channel, invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { bytes, isMac, isSsh, uid, write, type Entry, type Progress } from "./api";
import { dragEntries, folderAt, isOwnCopy, mark } from "./drag";
import { active, type Tab } from "./terminal";
import { settings } from "./settings";
import { confirm, dialog, fail, h, icon, iconButton, menu, toast } from "./ui";
import { engine, locale, tr } from "./i18n";

const join = (d: string, n: string) => (d.endsWith("/") ? d + n : `${d}/${n}`);
const parent = (p: string) => p.replace(/\/[^/]*\/?$/, "") || "/";
const quote = (p: string) => `'${p.replace(/'/g, `'\\''`)}'`;
const baseName = (p: string) => p.split(/[\\/]/).filter(Boolean).pop() ?? p;

let shown: { tab: Tab; connId: string } | null = null;
let entries: Entry[] = [];
let selected = new Set<string>();
let anchor = 0;
let request = 0;
const root = h("div", { className: "files" });
const pathInput = h("input", { className: "path", spellcheck: false, "aria-label": tr("Percorso remoto") });
const list = h("div", { className: "list", tabIndex: 0, role: "listbox", "aria-multiselectable": "true" });
const bar = h(
  "div",
  { className: "bar" },
  iconButton("up", tr("Cartella superiore"), () => shown && load(parent(shown.tab.path))),
  pathInput,
  iconButton("refresh", tr("Aggiorna"), () => load()),
  iconButton("upload", tr("Carica file"), (e) =>
    menu(e, [
      [tr("Carica file…"), () => pickUpload(false)],
      [tr("Carica cartella…"), () => pickUpload(true)],
      null,
      [tr("Nuova cartella…"), mkdir],
      [tr("Nuovo file…"), mkfile],
    ]),
  ),
);
root.append(bar, list);
pathInput.onkeydown = (e) => { if (e.key === "Enter") void load(pathInput.value.trim()); };

export function filesView(): HTMLElement {
  const t = active;
  if (!t || !isSsh(t.session)) {
    shown = null;
    return h("p", { className: "empty" }, tr("Apri una sessione SSH per vedere i suoi file."));
  }
  if (!t.connected) {
    shown = null;
    return h("p", { className: "empty" }, tr("In attesa della connessione…"));
  }
  if (shown?.tab !== t || shown.connId !== t.connId) {
    shown = { tab: t, connId: t.connId };
    list.replaceChildren();
    void load();
  }
  return root;
}

async function load(path?: string) {
  if (!shown) return;
  const { tab, connId } = shown;
  const mine = ++request;
  list.classList.add("busy");
  try {
    const r = await invoke<{ path: string; entries: Entry[] }>("sftp_list", { connId, path: path ?? tab.path });
    if (mine !== request) return;
    if (r.path !== tab.path) list.scrollTop = 0;
    tab.path = r.path;
    entries = r.entries;
    selected.clear();
    render();
  } catch (e) {
    if (mine === request) fail(e);
  } finally {
    if (mine === request) {
      pathInput.value = tab.path;
      list.classList.remove("busy");
    }
  }
}

function render() {
  const fmt = new Intl.DateTimeFormat(locale, { day: "2-digit", month: "short", year: "2-digit" });
  list.replaceChildren(
    ...entries.map((e, i) => {
      const row = h(
        "div",
        { className: "row", role: "option", title: `${e.path}\n${e.perms}` },
        icon(e.isDir ? "folder" : "file"),
        h("span", { className: e.isLink ? "name link" : "name" }, e.name),
        h("small", {}, e.isDir ? "" : bytes(e.size)),
        h("small", {}, e.mtime ? fmt.format(e.mtime * 1000) : ""),
      );
      row.onclick = (ev) => select(i, ev);
      row.onpointerdown = (ev) => {
        const connId = shown?.connId;
        if (connId) dragEntries(ev, {
          connId,
          begin: () => {
            if (!selected.has(e.path)) select(i, ev, true);
            return entries.filter((x) => selected.has(x.path));
          },
        });
      };
      row.ondblclick = () => openEntry(e);
      row.oncontextmenu = (ev) => {
        if (!selected.has(e.path)) select(i, ev, true);
        context(ev);
      };
      return row;
    }),
  );
  if (!entries.length) list.append(h("p", { className: "empty" }, tr("Cartella vuota. Trascina qui i file da caricare.")));
  paint();
}

function paint() {
  entries.forEach((e, i) => list.children[i]?.setAttribute("aria-selected", String(selected.has(e.path))));
}

function select(i: number, ev: MouseEvent, only = false) {
  if (!only && ev.shiftKey) {
    selected = new Set(entries.slice(Math.min(i, anchor), Math.max(i, anchor) + 1).map((e) => e.path));
  } else {
    const p = entries[i].path;
    if (!only && (isMac ? ev.metaKey : ev.ctrlKey)) selected.has(p) ? selected.delete(p) : selected.add(p);
    else selected = new Set([p]);
    anchor = i;
  }
  paint();
}

list.onkeydown = (e) => {
  const picked = entries.filter((x) => selected.has(x.path));
  if (e.key === "ArrowDown" || e.key === "ArrowUp") {
    if (!entries.length) return;
    const at = selected.size ? anchor + (e.key === "ArrowDown" ? 1 : -1) : 0;
    anchor = Math.min(entries.length - 1, Math.max(0, at));
    selected = new Set([entries[anchor].path]);
    paint();
    list.children[anchor].scrollIntoView({ block: "nearest" });
  } else if (e.key === "Enter" && picked.length === 1) openEntry(picked[0]);
  else if (e.key === "Backspace" && shown) void load(parent(shown.tab.path));
  else if (e.key === "Delete" && picked.length) void remove(picked);
  else if (e.key === "F2" && picked.length === 1) void rename(picked[0]);
  else return;
  e.preventDefault();
};

function openEntry(e: Entry) {
  if (e.isDir) void load(e.path);
  else if (shown) edit(shown.connId, e.path, load).catch(fail);
}

function context(ev: MouseEvent) {
  const picked = entries.filter((e) => selected.has(e.path));
  const one = picked.length === 1 ? picked[0] : null;
  menu(ev, [
    ...(one ? [[one.isDir ? tr("Apri") : tr("Modifica"), () => openEntry(one)] as [string, () => void]] : []),
    ...(one && !one.isDir && shown ? [[tr("Modifica con il tuo editor"), () => editOutside(shown!.connId, one.path, load)] as [string, () => void]] : []),
    [tr("Scarica…"), () => download(picked.map((e) => e.path))],
    ...(one
      ? ([
          null,
          [tr("Copia percorso"), () => writeText(one.path)],
          [tr("Inserisci nel terminale"), () => insert(quote(one.path))],
          [tr("Rinomina…"), () => rename(one)],
          [tr("Permessi…"), () => chmod(one)],
        ] as [string, () => void][])
      : []),
    null,
    [tr("Elimina…"), () => remove(picked)],
  ]);
}

function insert(text: string) {
  const p = shown?.tab.current;
  if (p?.live) {
    void write([p.id], text);
    p.term.focus();
  }
}

async function act(cmd: string, args: Record<string, unknown>) {
  if (!shown) return;
  try {
    await invoke(cmd, { connId: shown.connId, ...args });
  } catch (e) {
    fail(e);
  }
  await load();
}

async function askName(title: string, value = "") {
  const r = await dialog({ title, fields: [{ name: "n", label: tr("Nome"), value, required: true }] });
  const n = r?.n.trim();
  if (n && (n.includes("/") || n === "." || n === "..")) {
    fail(tr("Il nome non può contenere /"));
    return null;
  }
  return n || null;
}

async function mkdir() {
  const dir = shown?.tab.path;
  const n = await askName(tr("Nuova cartella"));
  if (n && dir) await act("sftp_mkdir", { path: join(dir, n) });
}

async function mkfile() {
  const dir = shown?.tab.path;
  const n = await askName(tr("Nuovo file"));
  if (!n || !dir) return;
  if (entries.some((e) => e.name === n)) return fail(tr`${n} esiste già`);
  await act("sftp_write_text", { path: join(dir, n), text: "" });
}

async function rename(e: Entry) {
  const n = await askName(tr("Rinomina"), e.name);
  if (n && n !== e.name) await act("sftp_rename", { from: e.path, to: join(parent(e.path), n) });
}

async function chmod(e: Entry) {
  const r = await dialog({
    title: tr("Permessi"),
    message: e.path,
    fields: [{ name: "m", label: tr("Valore ottale"), value: (e.mode ?? 0o644).toString(8), required: true, hint: tr("Es. 644 per i file, 755 per cartelle ed eseguibili") }],
  });
  if (!r) return;
  if (!/^[0-7]{3,4}$/.test(r.m)) return fail(tr("Servono 3 o 4 cifre da 0 a 7"));
  await act("sftp_chmod", { path: e.path, mode: parseInt(r.m, 8) });
}

async function remove(items: Entry[]) {
  const what = items.length === 1 ? items[0].name : tr`${items.length} elementi`;
  const dirs = items.some((e) => e.isDir && !e.isLink) ? tr(" Le cartelle vengono eliminate con tutto il contenuto.") : "";
  const connId = shown?.connId;
  if (!(await confirm(tr`Eliminare ${what}?`, tr`L'eliminazione dal server è definitiva.${dirs}`, tr("Elimina")))) return;
  for (const e of items) {
    try {
      await invoke("sftp_delete", { connId, path: e.path });
    } catch (x) {
      fail(x);
      break;
    }
  }
  await load();
}

// ---- trasferimenti ----

/** Trasferisce con avanzamento e annullamento; `true` se riuscito. */
export async function transfer(connId: string, upload: boolean, paths: string[], dest: string, quiet = false): Promise<boolean> {
  if (!paths.length) return false;
  let ok = false;
  const id = uid();
  const name = paths.length === 1 ? baseName(paths[0]) : tr`${paths.length} elementi`;
  const meter = h("progress", { max: 1 });
  const info = h("small", {}, tr("Preparazione…"));
  const row = h(
    "div",
    { className: "transfer" },
    h("span", { className: "name" }, `${upload ? "↑" : "↓"} ${name}`),
    iconButton("close", tr("Annulla trasferimento"), () => void invoke("transfer_cancel", { id })),
    meter,
    info,
  );
  document.getElementById("transfers")!.append(row);
  const start = performance.now();
  const onProgress = new Channel<Progress>();
  onProgress.onmessage = (p) => {
    meter.value = p.total ? p.done / p.total : 1;
    const speed = p.done / ((performance.now() - start) / 1000);
    info.textContent = tr`${bytes(p.done)} di ${bytes(p.total)}, ${bytes(speed)}/s`;
  };
  try {
    const p = await invoke<Progress>("sftp_transfer", { connId, id, upload, paths, dest, onProgress });
    const skipped = p.skipped ? tr` ${p.skipped} elementi saltati (link o file speciali).` : "";
    ok = true;
    if (!quiet || skipped) toast(tr`${upload ? tr("Caricato") : tr("Scaricato")} in ${baseName(dest) || dest}: ${name}, ${bytes(p.done)}.${skipped}`);
  } catch (e) {
    fail(e);
  } finally {
    row.remove();
  }
  return ok;
}

async function download(paths: string[]) {
  const dest = await open({ directory: true, title: tr("Scarica in") });
  if (dest && shown) await transfer(shown.connId, false, paths, dest);
}

async function pickUpload(directory: boolean) {
  const p = await open({ multiple: true, directory, title: tr("Carica sul server") });
  if (p) await upload(p);
}

export const hover = (x?: number, y?: number) => mark(list, entries, x, y);

export async function upload(paths: string[], x = -1, y = -1) {
  if (isOwnCopy(paths)) return;
  if (!shown) return;
  const { tab, connId } = shown;
  if (!tab.path) return fail(tr("Attendi che la cartella del server sia caricata"));
  const dest = folderAt(list, entries, x, y)?.folder?.path ?? tab.path;
  try {
    const there = dest === tab.path ? entries : (await invoke<{ entries: Entry[] }>("sftp_list", { connId, path: dest })).entries;
    await uploadTo(connId, paths, dest, there.map((e) => e.name));
  } catch (e) {
    return fail(e);
  }
  if (shown?.tab === tab && tab.path === dest) await load();
}

/** Carica in `dest`, chiedendo prima di sostituire qualcosa. */
export async function uploadTo(connId: string, paths: string[], dest: string, existing: string[]) {
  const names = new Set(existing);
  const clash = paths.map(baseName).filter((n) => names.has(n));
  if (clash.length) {
    const ok = await confirm(
      tr("Sostituire i file esistenti?"),
      tr`In ${dest} esistono già: ${clash.slice(0, 5).join(", ")}${clash.length > 5 ? "…" : ""}. I file con lo stesso nome verranno sovrascritti.`,
      tr("Sostituisci"),
    );
    if (!ok) return;
  }
  await transfer(connId, true, paths, dest);
}

export const canDrop = () => !!shown && root.isConnected;

// ---- editor esterno ----

/** Apre il file nell'editor dell'utente e ricarica sul server ogni salvataggio. */
export async function editOutside(connId: string, path: string, onSaved: () => void) {
  const id = uid();
  const info = h("small", {}, tr("Apertura…"));
  /** Chiuso dall'utente, non dalla connessione. */
  let mine = false;
  const force = h("button", { type: "button", hidden: true }, tr("Sostituisci sul server"));
  force.onclick = () => {
    force.hidden = true;
    void invoke("edit_force", { id });
  };
  const row = h("div", { className: "transfer" },
    h("span", { className: "name", title: path }, `✎ ${baseName(path)}`),
    iconButton("close", tr("Smetti di seguire il file"), () => { mine = true; void invoke("transfer_cancel", { id }); }),
    info, force);
  document.getElementById("transfers")!.append(row);
  const onEvent = new Channel<{ state: "open" | "saved" | "conflict" | "error" | "closed"; detail: string }>();
  onEvent.onmessage = ({ state, detail }) => {
    force.hidden = state !== "conflict";
    if (state === "open") info.textContent = tr("Ogni salvataggio va sul server");
    else if (state === "saved") {
      info.textContent = tr`Salvato sul server alle ${new Date().toLocaleTimeString(locale)}`;
      onSaved();
    } else if (state === "conflict") {
      info.textContent = tr`${engine(detail)}. La tua versione non è stata inviata.`;
      toast(`${baseName(path)}: ${engine(detail)}`, true);
    } else if (detail) {
      info.textContent = engine(detail);
      fail(detail);
    } else if (!mine) fail(tr`${baseName(path)} non è più collegato al server: i prossimi salvataggi restano su questo computer.`);
  };
  try {
    await invoke("edit_external", { connId, id, path, editor: settings.editor, onEvent });
  } catch (e) {
    fail(e);
  } finally {
    row.remove();
  }
}

// ---- editor ----

export async function edit(connId: string, path: string, onSaved: () => void) {
  const text = await invoke<string>("sftp_read_text", { connId, path });
  // Una textarea converte i fine riga in \n: si ripristinano al salvataggio.
  const lf = text.replace(/\r\n/g, "\n");
  const crlf = lf !== text;
  const mixed = lf.includes("\r") || (crlf && lf.replace(/\n/g, "\r\n") !== text);
  let saved = lf;
  const area = h("textarea", { spellcheck: false, readOnly: mixed, value: lf, "aria-label": path });
  const state = h("small", {}, mixed ? tr("Sola lettura: fine riga misti") : "");
  const saveBtn = h("button", { type: "button", className: "primary", disabled: true }, tr("Salva"));
  const closeBtn = h("button", { type: "button" }, tr("Chiudi"));
  const dirty = () => area.value !== saved;
  const save = async () => {
    const now = area.value;
    saveBtn.disabled = true;
    try {
      await invoke("sftp_write_text", { connId, path, text: crlf ? now.replace(/\n/g, "\r\n") : now });
      saved = now;
      state.textContent = tr("Salvato");
      onSaved();
    } catch (e) {
      fail(e);
    }
    saveBtn.disabled = !dirty();
  };
  const close = async () => {
    if (dirty() && !(await confirm(tr("Scartare le modifiche?"), tr`${path} ha modifiche non salvate.`, tr("Scarta")))) return;
    d.close();
  };
  const d = h(
    "dialog",
    { className: "editor" },
    h("header", {}, h("strong", {}, path), state, closeBtn, saveBtn),
    area,
  );
  area.oninput = () => {
    saveBtn.disabled = !dirty();
    state.textContent = dirty() ? tr("Modificato") : "";
  };
  d.onkeydown = (e) => {
    if ((e.metaKey || e.ctrlKey) && e.key === "s") {
      e.preventDefault();
      if (dirty()) void save();
    } else if (e.key === "Tab" && e.target === area && !mixed) {
      e.preventDefault();
      area.setRangeText("\t", area.selectionStart, area.selectionEnd, "end");
      area.dispatchEvent(new Event("input"));
    }
  };
  d.oncancel = (e) => { e.preventDefault(); void close(); };
  d.onclose = () => d.remove();
  saveBtn.onclick = () => void save();
  closeBtn.onclick = () => void close();
  document.body.append(d);
  d.showModal();
  area.focus();
  area.setSelectionRange(0, 0);
}
