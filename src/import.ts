// Importazione da altri programmi: si vede prima che cosa entra, si sceglie, e
// si può tornare indietro.
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { address, label, type Session } from "./api";
import { engine, tr } from "./i18n";
import { cleanFolder, folders, reload } from "./sessions";
import { flushSettings, settings } from "./settings";
import { dialog, fail, h, iconButton, toast } from "./ui";

export interface Item {
  session: Session;
  state: "new" | "same" | "different";
  existing: string | null;
  changes: string[];
  needs: "" | "password" | "key";
  note: string;
}
interface Problem { file: string; line: number; name: string; reason: string }
/** Opzioni di ssh_config non applicate, con i loro host. */
type Skipped = Record<string, string[]>;
interface Found { items: Item[]; problems: Problem[]; passwords: number; skipped: Skipped }
interface Undo { added: Session[]; before: Session[]; after: Session[] }

/** Che cosa fare di una riga: aggiungerla, aggiornare quella che c'è, o niente. */
export type Choice = "add" | "update" | "";
export interface Row { item: Item; choice: Choice; folder: string }

export const startRows = (items: Item[]): Row[] =>
  items.map((item) => ({ item, choice: item.state === "new" ? "add" : "", folder: item.session.folder }));

/** Chi passa da un altro server lo porta con sé, se non c'è già. */
export function withJumps(rows: Row[]): Row[] {
  const out = rows.map((r) => ({ ...r }));
  for (let again = true; again;) {
    again = false;
    for (const r of out.filter((x) => x.choice)) {
      const jump = out.find((x) => !x.choice && x.item.state === "new" && x.item.session.id === r.item.session.jump);
      if (jump) { jump.choice = "add"; again = true; }
    }
  }
  return out;
}

/** Ciò che il motore deve aggiungere o aggiornare; `inside` è la cartella che contiene le nuove. */
export const picks = (rows: Row[], inside: string) =>
  withJumps(rows).filter((r) => r.choice).map((r) => ({
    session: { ...r.item.session, folder: cleanFolder(`${inside}/${r.folder}`) },
    into: r.choice === "update" ? r.item.existing : null,
  }));

export const FIELDS: Record<string, string> = {
  name: tr("Nome"), host: tr("Indirizzo"), port: tr("Porta"), user: tr("Nome utente"), auth: tr("Accesso"), keyPath: tr("Chiave privata"), jump: tr("Passa da (jump host)"),
  identity: tr("Identità"), certificate: tr("Certificato"), agent: tr("Chiave dell'agent"), agentKey: tr("Chiave dell'agent"), proxy: "Proxy", tunnels: tr("Tunnel"), notes: tr("Note"), tags: tr("Etichette"), env: tr("Ambiente"), startCommand: tr("Comando iniziale"),
  folder: tr("Cartella"), protocol: tr("Tipo"), tls: tr("Connessione protetta"), base: tr("Cartella di partenza"), region: tr("Regione"),
  viewer: tr("Dove si apre"), keyboard: tr("Tastiera"), shareClipboard: tr("Condividi gli appunti"),
};
const where = (p: Problem) => [p.file, p.line && tr`riga ${p.line}`, p.name].filter(Boolean).join(", ");

/** L'ultima importazione: si annulla finché l'app resta aperta. */
let last: Undo | null = null;
export const undoable = () => !!last;

export async function undoImport() {
  if (!last) return;
  const undo = last;
  await invoke("import_undo", { undo });
  last = null;
  await reload();
  toast(tr("Importazione annullata: il catalogo è come prima"));
}

export async function importFiles() {
  const paths = await open({
    title: tr("Importa da altri programmi"), multiple: true,
    filters: [{ name: tr("PuTTY, WinSCP, FileZilla, Remmina, CSV, Shellhen"), extensions: ["reg", "ini", "xml", "remmina", "csv", "tsv", "txt", "json"] }, { name: tr("Tutti i file"), extensions: ["*"] }],
  });
  if (paths?.length) await preview(paths);
}

const skippedRows = (skipped: Skipped) =>
  Object.entries(skipped).map(([what, hosts]) => `${what}: ${hosts.slice(0, 4).join(", ")}${hosts.length > 4 ? ", …" : ""}`);

/** Da ~/.ssh/config: collegate al file, oppure una volta sola scegliendo che cosa. */
export async function importConfig() {
  const r = await dialog({
    title: tr("Importa da ~/.ssh/config"),
    message: tr("Shellhen legge il file e non lo modifica mai."),
    ok: tr("Continua"),
    fields: [{
      name: "link", type: "checkbox", value: settings.linkConfig ? "1" : "", label: tr("Tieni le connessioni collegate al file"),
      hint: tr("Quando il file cambia si aggiornano da sole, nella cartella ssh_config. Note, etichette e preferiti restano tuoi. Una connessione tolta dal file resta nel catalogo, scollegata."),
    }],
  });
  if (!r) return;
  const on = !!r.link;
  if (!on && !settings.linkConfig) return preview([]);
  const { count, skipped } = await invoke<{ count: number; skipped: Skipped }>("link_ssh_config", { on });
  settings.linkConfig = on;
  await flushSettings();
  await reload();
  if (!on) return preview([]);
  toast(tr`Connessioni collegate al file: ${count}`);
  const rows = skippedRows(skipped);
  if (rows.length) {
    await dialog({
      title: tr("Righe non applicate"), ok: tr("Ho capito"), cancel: tr("Chiudi"),
      message: `${tr("Shellhen non usa queste opzioni del file. Accanto ci sono gli host che le hanno:")}\n\n${rows.join("\n")}`,
    });
  }
}

async function preview(paths: string[]) {
  const found = await invoke<Found>("import_read", { paths });
  if (!found.items.length && !found.problems.length) return toast(tr("Nessun nuovo host da importare"));
  const picked = await choose(startRows(found.items), found);
  if (!picked?.length) return;
  last = await invoke<Undo>("import_apply", { picks: picked });
  await reload();
  result(last, found.items);
}

function choose(rows: Row[], found: Found): Promise<ReturnType<typeof picks> | null> {
  return new Promise((resolve) => {
    let out: ReturnType<typeof picks> | null = null;
    const inside = h("input", { placeholder: tr("Clienti/Acme") });
    inside.setAttribute("list", "import-folders");
    const ok = h("button", { type: "submit", className: "primary" });
    const all = h("input", { type: "checkbox", "aria-label": tr("Tutte le nuove") });
    const count = (s: Item["state"]) => rows.filter((r) => r.item.state === s).length;
    const lines = rows.map((r) => {
      const s = r.item.session;
      const { state } = r.item;
      const box = h("input", { type: "checkbox", "aria-label": tr`Importa ${label(s)}`, disabled: state === "same", hidden: state === "different" });
      box.onchange = () => { r.choice = box.checked ? "add" : ""; paint(); };
      const what = h("select", { "aria-label": tr`Che cosa fare di ${label(s)}` },
        h("option", { value: "" }, tr("Lascia com'è")), h("option", { value: "update" }, tr("Aggiorna quella che ho")), h("option", { value: "add" }, tr("Aggiungi come nuova")));
      what.onchange = () => { r.choice = what.value as Choice; paint(); };
      const folder = h("input", { value: r.folder, "aria-label": tr`Cartella di ${label(s)}` });
      folder.setAttribute("list", "import-folders");
      folder.oninput = () => { r.folder = folder.value; };
      const changed = r.item.changes.map((c) => FIELDS[c] ?? tr("Avanzate"));
      const el = h("tr", { "data-state": state },
        h("td", {}, box),
        h("td", {}, h("strong", {}, label(s)), h("small", {}, address(s)),
          r.item.note && h("small", { className: "warn" }, engine(r.item.note)),
          s.proxy.kind === "command" && h("small", { className: "warn" }, tr`Passa da un programma di questo computer: ${s.proxy.command}`),
          s.startCommand && h("small", { className: "warn" }, tr`Appena si apre esegue: ${s.startCommand}`),
          !!s.envVars.length && h("small", { className: "warn" }, tr`Variabili per la shell del server: ${s.envVars.join(", ")}`),
          s.agentForward && h("small", { className: "warn" }, tr("Inoltra l'agent: finché sei connesso, quel server può usare le tue chiavi")),
          s.x11 && h("small", { className: "warn" }, tr("Può aprire finestre X11 su questo computer")),
          !["", "none"].includes(s.agent) && h("small", { className: "warn" }, tr`Usa questo agent SSH: ${s.agent}`),
          r.item.changes.some((c) => ["host", "port", "jump", "proxy"].includes(c)) && h("small", { className: "warn" }, tr("Porta a un altro server, o ci arriva per un'altra strada: la password salvata e l'identità non valgono più.")),
          s.keep && h("small", {}, tr("Tieni in esecuzione"))),
        h("td", {}, folder),
        h("td", {}, h("span", { className: `mark ${state}` }, { new: tr("Nuova"), same: tr("Già presente"), different: tr("Diversa") }[state]),
          state === "different" && h("small", {}, [...new Set(changed)].join(", ")), state === "different" && what));
      return { r, box, folder, el };
    });
    const paint = () => {
      const now = withJumps(rows);
      now.forEach((r, i) => {
        // Il server da cui passa un'altra scelta non si può lasciare fuori.
        lines[i].box.checked = r.choice === "add";
        lines[i].folder.disabled = r.choice !== "add";
        lines[i].el.classList.toggle("off", !r.choice);
      });
      const n = now.filter((r) => r.choice).length;
      const fresh = now.filter((r) => r.item.state === "new");
      const on = fresh.filter((r) => r.choice).length;
      all.checked = !!on && on === fresh.length;
      all.indeterminate = !!on && on < fresh.length;
      all.disabled = !fresh.length;
      ok.textContent = n === 1 ? tr("Importa 1 connessione") : tr`Importa ${n} connessioni`;
      ok.disabled = !n;
    };
    all.onchange = () => { for (const r of rows) if (r.item.state === "new") r.choice = all.checked ? "add" : ""; paint(); };
    const { problems, passwords } = found;
    const skipped = skippedRows(found.skipped);
    const form = h("form", {},
      h("p", {}, tr`Nuove: ${count("new")}. Già presenti: ${count("same")}. Diverse: ${count("different")}. Finché non confermi non cambia nulla.`),
      !!passwords && h("p", { className: "said" }, tr`Connessioni con una password nel file: ${passwords}. Shellhen non le legge e non le decifra: le scriverai tu al primo accesso.`),
      !!rows.length && h("label", { className: "field" }, h("span", {}, tr("Metti le nuove dentro la cartella")), inside, h("small", {}, tr("Vuota = le cartelle restano quelle scritte nella tabella"))),
      !!rows.length && h("div", { className: "rows" }, h("table", {}, h("thead", {}, h("tr", {}, h("th", {}, all), h("th", {}, tr("Connessione")), h("th", {}, tr("Cartella")), h("th", {}, tr("Stato")))), h("tbody", {}, ...lines.map((l) => l.el)))),
      !!problems.length && h("details", { open: problems.length < 6 || !rows.length }, h("summary", {}, tr`Non importate o da controllare: ${problems.length}`),
        h("ul", {}, ...problems.map((p) => h("li", {}, h("strong", {}, where(p)), " ", engine(p.reason))))),
      !!skipped.length && h("details", {}, h("summary", {}, `${tr("Righe non applicate")}: ${skipped.length}`),
        h("p", {}, tr("Shellhen non usa queste opzioni del file. Accanto ci sono gli host che le hanno:")), h("ul", {}, ...skipped.map((x) => h("li", {}, x)))),
      h("datalist", { id: "import-folders" }, ...folders().map((value) => h("option", { value }))),
      h("menu", {}, h("button", { type: "button", onclick: () => d.close() }, rows.length ? tr("Annulla") : tr("Chiudi")), !!rows.length && ok));
    const d = h("dialog", { className: "wizard import" },
      h("header", {}, h("h2", {}, tr("Che cosa importare")), iconButton("close", tr("Chiudi"), () => d.close())), h("div", { className: "stage" }, form));
    form.onsubmit = (e) => {
      e.preventDefault();
      out = picks(rows, inside.value);
      d.close();
    };
    d.onclose = () => { d.remove(); resolve(out); };
    paint();
    document.body.append(d);
    d.showModal();
  });
}

/** Com'è andata, che cosa manca per collegarsi, e il modo di tornare indietro. */
function result(undo: Undo, items: Item[]) {
  // Il nuovo id non è quello del file: si ritrovano per indirizzo e nome.
  const key = (s: Session) => JSON.stringify([s.protocol, s.host, s.port, s.user, s.name]);
  const need = new Map(items.map((i) => [key(i.session), i.needs]));
  const list = (k: Item["needs"], text: string) => {
    const all = undo.added.filter((s) => need.get(key(s)) === k);
    return !!all.length && h("details", { open: all.length < 8 }, h("summary", {}, `${text}: ${all.length}`),
      h("ul", {}, ...all.map((s) => h("li", {}, h("strong", {}, label(s)), label(s) === address(s) ? "" : ` ${address(s)}`, k === "key" && h("small", {}, ` ${s.keyPath}`)))));
  };
  const back = h("button", { type: "button", onclick: () => { d.close(); void undoImport().catch(fail); } }, tr("Annulla l'importazione"));
  const d = h("dialog", { className: "imported" }, h("form", { method: "dialog" },
    h("h2", {}, tr("Importazione completata")),
    h("p", {}, tr`Aggiunte: ${undo.added.length}. Aggiornate: ${undo.after.length}.`),
    list("password", tr("Chiederanno la password, se una chiave di questo computer non basta")),
    list("key", tr("Aspettano un file di chiave che qui non c'è: sceglilo in Modifica, Accesso")),
    h("menu", {}, back, h("button", { type: "submit", className: "primary" }, tr("Fatto")))));
  d.onclose = () => d.remove();
  document.body.append(d);
  d.showModal();
}
