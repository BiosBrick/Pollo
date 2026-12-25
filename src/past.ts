// Versioni precedenti di un file remoto: quando è cambiato, che cosa, e come tornare indietro.
import { invoke } from "@tauri-apps/api/core";
import { sure } from "./admin";
import { bytes, type Session } from "./api";
import { askDirect, baseName, type Saved } from "./files";
import { settings } from "./settings";
import { diff, diffRows } from "./story";
import { fail, h, toast } from "./ui";
import { locale, tr } from "./i18n";

interface Timeline {
  path: string;
  /** Com'è ora sul server, da ridare al motore; vuoto se non c'è più. */
  now: string;
  text: string | null;
  touched: boolean;
  big: boolean;
  versions: { at: number; why: string; size: number }[];
}

const WHY: Record<string, string> = {
  editor: tr("Prima di una modifica nell'editor"), external: tr("Prima di una modifica con il tuo editor"), upload: tr("Prima di un caricamento"),
  sync: tr("Prima di una sincronizzazione"), restore: tr("Prima di un ripristino"),
};
const when = (at: number) => new Date(at).toLocaleString(locale, { day: "numeric", month: "short", year: "numeric", hour: "2-digit", minute: "2-digit" });
const lines = (t: string) => t.replace(/\r\n?/g, "\n").split("\n");

/** `conn` dà la connessione da usare in quel momento; `admin` è il server, se si lavora come amministratore. */
export async function openPast(conn: () => string | Promise<string>, path: string, onRestored: () => unknown, admin: { session: Session | null } | null = null) {
  const t = await invoke<Timeline>("past_list", { connId: await conn(), path, admin: !!admin });
  if (!t.versions.length) {
    return toast(!settings.versions ? tr("Le versioni precedenti sono spente nelle Impostazioni") : t.big ? tr("Dei file oltre 10 MB non si conservano versioni")
      : tr("Nessuna versione precedente. Se ne conserva una ogni volta che cambi il file da qui."));
  }
  let direct = false;
  const close = () => w.close();
  const body = h("div", { className: "lines", tabIndex: 0, role: "region", "aria-label": tr("Che cosa cambia") });
  const note = h("small", { role: "status" });
  const back = h("button", { type: "button", className: "primary", onclick: () => void restore().catch(fail).finally(() => { back.disabled = false; }) }, tr("Ripristina"));
  let at = t.versions[0].at;
  const show = async () => {
    const mine = at;
    note.textContent = "";
    const text = await invoke<string | null>("past_text", { connId: await conn(), path: t.path, at: mine }).catch((e) => { fail(e); return null; });
    if (mine !== at) return;
    const d = text === null || (t.text === null && t.now) ? null : diff(lines(t.text ?? ""), lines(text));
    const n = (k: string) => d?.filter((l) => l[0] === k).length ?? 0;
    note.textContent = !d ? tr("Le differenze non si possono mostrare: il file è troppo lungo o non è un testo.")
      : n("+") + n("-") ? tr`Ripristinando tornano le righe in verde (${n("+")}) e se ne vanno quelle in rosso (${n("-")}).` : tr("È uguale al file che c'è ora sul server.");
    body.replaceChildren(...(d ? diffRows(d) : []));
  };
  const restore = async () => {
    back.disabled = true;
    if (admin && !(await sure(admin.session, tr`Ripristinare ${path} come amministratore?`))) return;
    const r = await invoke<Saved>("past_restore", { connId: await conn(), path: t.path, at, now: t.now, direct, admin: !!admin });
    if (r.state === "saved") {
      close();
      toast(tr`${baseName(path)} è tornato alla versione del ${when(at)}`);
      return void (await onRestored());
    }
    if (r.state === "direct") {
      if (!(await askDirect([path]))) return;
      direct = true;
      return restore();
    }
    close();
    fail(tr("Qualcuno ha cambiato il file in questo momento: non l'ho toccato. Ecco com'è ora."));
    await openPast(conn, path, onRestored, admin);
  };
  const warn = !t.now ? tr("Il file non è più sul server: verrà creato di nuovo.")
    : t.touched ? tr("Dopo l'ultima modifica fatta da qui, il file è stato cambiato anche in un altro modo. Ripristinando perdi anche quella modifica: guardala qui sotto.")
    : "";
  const w = h("dialog", { className: "compare past", "aria-label": tr("Versioni precedenti") },
    h("h2", {}, tr("Versioni precedenti")),
    h("code", {}, t.path),
    warn && h("p", { className: "warn" }, warn),
    t.big && h("p", { className: "warn" }, tr("Il file attuale supera 10 MB: ripristinando non ne resterà una copia.")),
    h("div", { className: "columns" },
      h("div", { className: "dates", role: "radiogroup", "aria-label": tr("Versione") }, ...t.versions.map((v) => h("label", {},
        h("input", { type: "radio", name: "past", checked: v.at === at, onchange: () => { at = v.at; void show().catch(fail); } }),
        h("span", {}, h("strong", {}, when(v.at)), h("small", {}, `${WHY[v.why] ?? v.why}, ${bytes(v.size)}`))))),
      body),
    note,
    h("menu", {}, h("button", { type: "button", onclick: close }, tr("Chiudi")), back));
  w.onclose = () => w.remove();
  document.body.append(w);
  w.showModal();
  w.querySelector("input")!.focus();
  await show();
}
