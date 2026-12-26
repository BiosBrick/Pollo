// Sincronizzazione di due cartelle: prima mostra le differenze, poi copia.
import { invoke } from "@tauri-apps/api/core";
import { bytes, explain, uid, type Report } from "./api";
import { follow, some } from "./files";
import { settings } from "./settings";
import type { Tab } from "./terminal";
import { fail, h, toast } from "./ui";
import { tr } from "./i18n";

interface Change {
  path: string;
  kind: "new" | "changed" | "older" | "link" | "clash";
  size: number;
  /** Dimensione e data di quello a destinazione: il motore controlla che sia ancora lui. */
  was: [number, number] | null;
}
interface Plan {
  changes: Change[];
  same: number;
  extra: number;
  impossible: number;
}

const KIND = { new: tr("Nuovo"), changed: tr("Modificato"), older: tr("Più recente a destinazione"), link: tr("Link, non viene toccato"), clash: tr("Il nome è già di un altro file") };

/** File di una copia non finita, da riproporre già scelti. */
const PENDING = "syncPending";
const pendingPaths = (key: string): string[] => {
  try {
    const p = JSON.parse(localStorage[PENDING] ?? "{}");
    return p.key === key ? p.paths : [];
  } catch {
    return [];
  }
};

export function syncDialog(tab: Tab, server: string, local: string, remote: string, prod: boolean, done: (up: boolean) => void) {
  const side = h("select", { "aria-label": tr("Direzione") },
    h("option", { value: "up" }, tr("Da questo computer al server")),
    h("option", { value: "down" }, tr("Dal server a questo computer")));
  const skip = h("input", { value: localStorage.syncSkip ?? ".git, node_modules, .DS_Store", spellcheck: false });
  const info = h("p", { role: "status" });
  const list = h("div", { className: "list sync-list" });
  const compare = h("button", { type: "button" }, tr("Confronta"));
  const go = h("button", { type: "button", className: "primary", disabled: true }, tr("Copia"));
  const close = h("button", { type: "button" }, tr("Chiudi"));
  let job = "";
  let boxes: { box: HTMLInputElement; c: Change }[] = [];

  const key = () => JSON.stringify([server, local, remote, side.value]);
  const picked = () => boxes.filter((b) => b.box.checked).map((b) => b.c);
  const count = () => {
    const p = picked();
    go.disabled = !p.length || !!job;
    go.textContent = p.length ? tr`Copia ${p.length} file, ${bytes(p.reduce((n, c) => n + c.size, 0))}` : tr("Copia");
  };
  const busy = (id: string) => {
    job = id;
    compare.disabled = side.disabled = skip.disabled = !!id;
    close.textContent = id ? tr("Annulla") : tr("Chiudi");
    boxes.forEach((b) => { b.box.disabled = !!id || b.c.kind === "link"; });
    count();
  };
  const reset = () => {
    boxes = [];
    list.replaceChildren();
    info.textContent = prod && side.value === "up" ? tr("Attenzione: questo server è in produzione.") : "";
    count();
  };

  async function plan() {
    reset();
    localStorage.syncSkip = skip.value;
    const id = uid();
    busy(id);
    info.textContent = tr("Confronto in corso…");
    try {
      const p = await invoke<Plan>("sync_plan", {
        connId: tab.connId, id, local, remote, upload: side.value === "up",
        skip: skip.value.split(",").map((x) => x.trim()).filter(Boolean),
      });
      const unfinished = new Set(pendingPaths(key()));
      const shown = p.changes.slice(0, 3000);
      boxes = shown.map((c) => {
        // Una copia più recente a destinazione si sovrascrive solo su scelta esplicita.
        const again = unfinished.has(c.path);
        const box = h("input", { type: "checkbox", checked: c.kind !== "link" && c.kind !== "clash" && (c.kind !== "older" || again), onchange: count });
        return { box, c };
      });
      list.replaceChildren(...boxes.map(({ box, c }) =>
        h("label", { className: "row" }, box, h("span", { className: "name", title: c.path }, c.path), h("small", {}, c.kind !== "link" && unfinished.has(c.path) ? tr("Copia interrotta") : KIND[c.kind]), h("small", {}, bytes(c.size)))));
      info.textContent = [
        p.changes.length ? tr`${p.changes.length} differenze` : tr("Le cartelle sono allineate"),
        p.changes.length > shown.length && tr`mostrate le prime ${shown.length}`,
        tr`${p.same} file uguali`,
        p.extra && tr`${p.extra} presenti solo a destinazione, non verranno toccati`,
        p.impossible && tr`${p.impossible} con un nome non ammesso su questo computer, non verranno copiati`,
        prod && side.value === "up" && tr("attenzione: questo server è in produzione"),
      ].filter(Boolean).join(". ") + ".";
    } catch (e) {
      info.textContent = explain(e);
    }
    busy("");
  }

  /** Da qui la copia continua tra i trasferimenti, con pausa e ripresa: la finestra non serve più. */
  async function run() {
    const picks = picked().map((c) => ({ path: c.path, new: c.kind === "new", was: c.was }));
    if (!picks.length || job) return;
    const up = side.value === "up";
    const mine = key();
    const pending = (paths: string[]) => { localStorage[PENDING] = JSON.stringify({ key: mine, paths }); };
    pending(picks.map((p) => p.path));
    d.close();
    const p = await follow(tab, `${up ? "↑" : "↓"} ${tr`Sincronizzazione di ${remote}`}`, (id, onProgress) =>
      invoke<Report>("sync_run", { connId: tab.connId, id, local, remote, upload: up, picks, keep: settings.keepMeta, onProgress }));
    done(up);
    if (!p) return;
    const left = [...p.failed.map((f) => f.path), ...p.ask];
    if (left.length) pending(left);
    else delete localStorage[PENDING];
    if (p.missed.length) fail(tr`Non copiati, perché a destinazione sono comparsi o cambiati dopo il confronto:\n${some(p.missed)}`);
    if (p.copied) toast(tr`Sincronizzati ${p.copied} file, ${bytes(p.done)}`);
  }

  compare.onclick = () => void plan();
  go.onclick = () => void run();
  side.onchange = reset;
  const stop = () => (job ? void invoke("transfer_cancel", { id: job }) : d.close());
  close.onclick = stop;
  const d = h("dialog", { className: "sync" },
    h("h2", {}, tr("Sincronizza cartelle")),
    h("p", {}, tr`Questo computer: ${local}\nServer: ${remote}`),
    h("label", { className: "field" }, h("span", {}, tr("Direzione")), side),
    h("label", { className: "field" }, h("span", {}, tr("Nomi da ignorare, separati da virgola")), skip),
    info, list,
    h("menu", {}, close, compare, go));
  d.oncancel = (e) => { e.preventDefault(); stop(); };
  d.onclose = () => d.remove();
  document.body.append(d);
  d.showModal();
  reset();
  void plan();
}
