// Sincronizzazione di due cartelle: prima mostra le differenze, poi copia.
import { Channel, invoke } from "@tauri-apps/api/core";
import { bytes, explain, uid, type Progress } from "./api";
import { fail, h, toast } from "./ui";
import { tr } from "./i18n";

interface Change {
  path: string;
  kind: "new" | "changed" | "older" | "link";
  size: number;
}
interface Plan {
  changes: Change[];
  same: number;
  extra: number;
}

const KIND = { new: tr("Nuovo"), changed: tr("Modificato"), older: tr("Più recente a destinazione"), link: tr("Link, non viene toccato") };

/** File di una copia non finita: a destinazione possono essere tronchi. */
const PENDING = "syncPending";
const pendingPaths = (key: string): string[] => {
  try {
    const p = JSON.parse(localStorage[PENDING] ?? "{}");
    return p.key === key ? p.paths : [];
  } catch {
    return [];
  }
};

export function syncDialog(connId: string, server: string, local: string, remote: string, prod: boolean, done: (up: boolean) => void) {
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
        connId, id, local, remote, upload: side.value === "up",
        skip: skip.value.split(",").map((x) => x.trim()).filter(Boolean),
      });
      const unfinished = new Set(pendingPaths(key()));
      const shown = p.changes.slice(0, 3000);
      boxes = shown.map((c) => {
        // Una copia più recente a destinazione si sovrascrive solo su scelta esplicita.
        const again = unfinished.has(c.path);
        const box = h("input", { type: "checkbox", checked: c.kind !== "link" && (c.kind !== "older" || again), onchange: count });
        return { box, c };
      });
      list.replaceChildren(...boxes.map(({ box, c }) =>
        h("label", { className: "row" }, box, h("span", { className: "name", title: c.path }, c.path), h("small", {}, c.kind !== "link" && unfinished.has(c.path) ? tr("Copia interrotta") : KIND[c.kind]), h("small", {}, bytes(c.size)))));
      info.textContent = [
        p.changes.length ? tr`${p.changes.length} differenze` : tr("Le cartelle sono allineate"),
        p.changes.length > shown.length && tr`mostrate le prime ${shown.length}`,
        tr`${p.same} file uguali`,
        p.extra && tr`${p.extra} presenti solo a destinazione, non verranno toccati`,
        prod && side.value === "up" && tr("attenzione: questo server è in produzione"),
      ].filter(Boolean).join(". ") + ".";
    } catch (e) {
      info.textContent = explain(e);
    }
    busy("");
  }

  async function run() {
    const paths = picked().map((c) => c.path);
    if (!paths.length || job) return;
    const up = side.value === "up";
    const id = uid();
    busy(id);
    const onProgress = new Channel<Progress>();
    onProgress.onmessage = (p) => { if (job === id) info.textContent = tr`${bytes(p.done)} di ${bytes(p.total)}: ${p.file}`; };
    localStorage[PENDING] = JSON.stringify({ key: key(), paths });
    try {
      const p = await invoke<Progress>("sync_run", { connId, id, local, remote, upload: up, paths, onProgress });
      delete localStorage[PENDING];
      busy("");
      done(up);
      d.close();
      toast(tr`Sincronizzati ${paths.length} file, ${bytes(p.done)}`);
    } catch (e) {
      busy("");
      done(up);
      fail(explain(e));
      info.textContent = tr("Interrotto: l'ultimo file può essere incompleto a destinazione. Premi Confronta e copia di nuovo.");
    }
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
