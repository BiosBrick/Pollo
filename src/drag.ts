// Trascinamento dei file: tra i pannelli, sulle sottocartelle e fuori dall'app.
import { invoke } from "@tauri-apps/api/core";
import type { Entry } from "./api";
import { transfer } from "./files";
import { indexOf } from "./rows";
import { fail, h, toast } from "./ui";
import { tr } from "./i18n";

/** Punto di rilascio dentro un elenco: una sua cartella, oppure l'elenco intero (`null`). */
export function folderAt(list: HTMLElement, entries: Entry[], x: number, y: number): { folder: Entry | null } | null {
  const at = document.elementFromPoint(x, y);
  if (!at || !list.contains(at)) return null;
  const e = entries[indexOf(at.closest(".row"))];
  return { folder: e?.isDir ? e : null };
}

/** Evidenzia dove finirebbero i file e scorre l'elenco vicino ai bordi. Senza coordinate pulisce. */
export function mark(list: HTMLElement, entries: Entry[], x?: number, y?: number) {
  const to = x === undefined || y === undefined ? null : folderAt(list, entries, x, y);
  list.classList.toggle("target", !!to && !to.folder);
  const i = to?.folder ? entries.indexOf(to.folder) : -1;
  for (const r of list.children) r.classList.toggle("into", i >= 0 && indexOf(r) === i);
  if (!to) return;
  const box = list.getBoundingClientRect();
  if (y! < box.top + 24) list.scrollTop -= 12;
  else if (y! > box.bottom - 24) list.scrollTop += 12;
}

// ---- verso le altre applicazioni ----

/** Copie scaricate e non ancora consegnate: servono se si rilascia prima che siano pronte. */
let ready: { key: string; at: number; paths: Promise<string[] | null> } | null = null;
/** Cartella delle copie, per riconoscerle se tornano nella finestra. */
let root = "";
export const isOwnCopy = (paths: string[]) => !!root && paths.some((p) => p.startsWith(root));

async function copy(connId: string, items: Entry[]): Promise<string[] | null> {
  const dir = await invoke<{ root: string; dir: string }>("drag_dir");
  root = dir.root;
  // I nomi veri possono essere diversi da quelli del server.
  const r = await transfer(connId, false, items.map((e) => e.path), dir.dir, true);
  return r?.saved.length ? r.saved : null;
}

/** I percorsi locali da consegnare. I file del server vanno prima scaricati. */
function prepare(connId: string | undefined, items: Entry[]): Promise<string[] | null> {
  if (!connId) return Promise.resolve(items.map((e) => e.path));
  const key = JSON.stringify([connId, items.map((e) => [e.path, e.size, e.mtime])]);
  if (ready?.key !== key || Date.now() - ready.at > 300_000) {
    const mine = { key, at: Date.now(), paths: copy(connId, items).catch((e) => (fail(e), null)) };
    ready = mine;
    void mine.paths.then((p) => {
      mine.at = Date.now();
      if (!p && ready === mine) ready = null;
    });
  }
  return ready.paths;
}

interface Source {
  /** Seleziona, se serve, e restituisce gli elementi trascinati. */
  begin(): Entry[];
  /** Presente se i file sono su un server. */
  connId?: string;
  /** Restituisce dove finirebbero rilasciandoli lì, da mostrare accanto al puntatore. */
  over?(x: number, y: number): string | undefined;
  drop?(x: number, y: number): void;
  clear?(): void;
}

/** Da chiamare alla pressione del mouse su una riga. */
export function dragEntries(start: PointerEvent, src: Source) {
  if (start.button !== 0) return;
  let items: Entry[] = [];
  let ghost: HTMLElement | null = null;
  let held = true;
  let outside = false;
  let asked = false;
  const name = () => (items.length === 1 ? items[0].name : tr`${items.length} elementi`);

  const stop = () => {
    held = false;
    removeEventListener("pointermove", move);
    removeEventListener("pointerup", up);
    removeEventListener("pointercancel", stop);
    removeEventListener("keydown", key, true);
    ghost?.remove();
    src.clear?.();
  };
  const leave = async () => {
    if (asked) return;
    asked = true;
    if (src.connId) ghost!.textContent = tr`${name()}: preparazione, tieni premuto…`;
    const paths = await prepare(src.connId, items);
    if (!paths) return stop();
    if (!held) {
      if (outside) toast(tr`${name()}: copia pronta. Trascina di nuovo fuori dalla finestra per consegnarla.`);
      return;
    }
    ghost!.textContent = name();
    // Rientrato nel frattempo: si riproverà alla prossima uscita.
    if (!outside) return void (asked = false);
    stop();
    // Il sistema prende il controllo del mouse fino al rilascio.
    if (src.connId) ready = null;
    await invoke("drag_out", { paths }).catch(fail);
  };
  const move = (ev: PointerEvent) => {
    if (!ghost) {
      if (Math.hypot(ev.clientX - start.clientX, ev.clientY - start.clientY) < 6) return;
      items = src.begin();
      if (!items.length) return stop();
      ghost = h("div", { className: "ghost" }, name());
      document.body.append(ghost);
    }
    outside = ev.clientX < 0 || ev.clientY < 0 || ev.clientX >= innerWidth || ev.clientY >= innerHeight;
    const to = outside ? undefined : src.over?.(ev.clientX, ev.clientY);
    if (!outside && src.over) ghost.textContent = to ? `${name()} → ${to}` : name();
    ghost.style.left = `${Math.max(4, Math.min(ev.clientX + 12, innerWidth - ghost.offsetWidth - 4))}px`;
    ghost.style.top = `${Math.max(4, Math.min(ev.clientY + 8, innerHeight - ghost.offsetHeight - 4))}px`;
    if (outside) {
      src.clear?.();
      void leave();
    }
  };
  const up = (ev: PointerEvent) => {
    const drop = !!ghost && !outside;
    stop();
    if (drop) src.drop?.(ev.clientX, ev.clientY);
  };
  const key = (ev: KeyboardEvent) => {
    if (ev.key !== "Escape" || !ghost) return;
    ev.preventDefault();
    ev.stopPropagation();
    outside = false;
    stop();
  };
  addEventListener("pointermove", move);
  addEventListener("pointerup", up);
  addEventListener("pointercancel", stop);
  addEventListener("keydown", key, true);
}
