// Ricerca nella cronologia dei comandi. Un comando trovato si scrive soltanto: l'Invio resta alla persona.
import { invoke } from "@tauri-apps/api/core";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { point } from "./access";
import { label } from "./api";
import { openSettings } from "./preferences";
import { day, flushDiary, type Entry } from "./remember";
import { allSessions } from "./sessions";
import { settings } from "./settings";
import { duration } from "./story";
import { outcome } from "./tape";
import { compose, type Pane } from "./terminal";
import { dialog, fail, h, iconButton, toast } from "./ui";
import { locale, tr } from "./i18n";

type Hit = Entry & { times: number };
interface Found { hits: Hit[]; total: number; servers: Record<string, string>; /** Gruppi di comandi che non si leggono. */ unread: number }

/** `pane`: il terminale in vista, dove scrivere ciò che si sceglie. */
export async function openHistory(pane?: Pane) {
  if (document.querySelector("dialog[open]")) return;
  await flushDiary();
  const text = h("input", { type: "search", spellcheck: false, placeholder: tr("Parole del comando"), role: "combobox", "aria-expanded": "true", "aria-controls": "history-list", "aria-label": tr("Parole del comando") });
  const server = h("select", { "aria-label": "Server" });
  const result = h("select", { "aria-label": tr("Esito") }, ...[["", tr("Qualsiasi esito")], ["ok", tr("Riusciti")], ["failed", tr("Non riusciti")], ["unknown", tr("Esito sconosciuto")]].map(([v, t]) => h("option", { value: v }, t)));
  const from = h("input", { type: "date" });
  const to = h("input", { type: "date" });
  const list = h("div", { id: "history-list", role: "listbox", "aria-label": tr("Comandi trovati") });
  const note = h("p", { className: "summary", role: "status" });
  const unread = h("p", { className: "said", role: "status", hidden: true });
  let hits: Hit[] = [];
  let at = 0;
  let turn = 0;
  let timer = 0;

  const nameOf = (id: string, was: string) => { const s = allSessions().find((x) => x.id === id); return s ? label(s) : was; };
  const here = pane?.live ? pane : undefined;

  const paint = () => {
    [...list.children].forEach((e, i) => e.setAttribute("aria-selected", String(i === at)));
    point(text, hits.length ? list.children[at] : undefined);
    list.children[at]?.scrollIntoView({ block: "nearest" });
    for (const b of [go, copy, drop]) b.disabled = !hits.length;
  };

  async function search() {
    const mine = ++turn;
    const f = await invoke<Found>("history_find", { query: { text: text.value, server: server.value, from: day(from.value), to: day(to.value, 1), result: result.value } });
    // Una risposta vecchia può arrivare dopo quella nuova.
    if (mine !== turn) return;
    hits = f.hits;
    at = 0;
    const was = server.value;
    server.replaceChildren(h("option", { value: "" }, tr("Tutti i server")), ...Object.entries(f.servers).map(([id, n]) => [id, nameOf(id, n)]).sort((a, b) => a[1].localeCompare(b[1])).map(([id, n]) => h("option", { value: id }, n)));
    server.value = was in f.servers ? was : "";
    list.replaceChildren(...hits.map((x, i) => {
      const facts = [nameOf(x.server, x.name), new Date(x.at).toLocaleString(locale, { dateStyle: "medium", timeStyle: "short" }), typeof x.took === "number" && duration(x.took), x.times > 1 && tr`${x.times} volte`].filter(Boolean).join(", ");
      const row = h("div", { className: "row", role: "option", title: x.cmd }, h("code", {}, x.cmd), h("small", {}, x.code ? h("b", { className: "failed" }, outcome(x.code)) : "", facts));
      row.onclick = () => { at = i; paint(); };
      row.ondblclick = () => write();
      return row;
    }));
    note.textContent = f.total > hits.length ? tr`${f.total} comandi: ecco i ${hits.length} più recenti. Aggiungi una parola per restringere.` : f.total === 1 ? tr("1 comando") : f.total ? tr`${f.total} comandi` : "";
    unread.hidden = !f.unread;
    unread.textContent = f.unread ? tr("Una parte della cronologia non si può leggere, quindi qui manca: la chiave nel portachiavi è cambiata, o il file è danneggiato.") : "";
    if (!hits.length) {
      const empty = !Object.keys(f.servers).length;
      list.append(h("p", { className: "empty" }, !empty ? tr("Nessun risultato.")
        : settings.history ? tr("Ancora nessun comando. Da adesso quelli che dai sui server scelti compaiono qui.")
        : tr("La cronologia dei comandi è spenta. Se la accendi, i comandi che dai restano su questo computer, cifrati, e li ritrovi da qui.")));
    }
    paint();
  }
  const later = () => { clearTimeout(timer); timer = window.setTimeout(() => void search().catch(fail), 60); };

  function write() {
    const x = hits[at];
    if (!x) return;
    d.close();
    const s = allSessions().find((y) => y.id === x.server);
    const done = here ? here.put(x.cmd) : s ? compose(s, x.cmd) : (toast(tr("Questa connessione non c'è più: ho copiato il comando.")), writeText(x.cmd));
    void Promise.resolve(done).catch(fail);
  }

  async function remove() {
    const x = hits[at];
    if (!x) return;
    const name = nameOf(x.server, x.name);
    const r = await dialog({
      title: tr("Che cosa elimino?"), ok: tr("Elimina"), danger: true, message: tr("Non si può recuperare. Sul server non cambia nulla."),
      fields: [{ name: "kind", label: tr("Dalla cronologia"), type: "select", value: "command", options: [["command", tr`Questo comando su ${name}, tutte le volte`], ["server", tr`Tutti i comandi di ${name}`], ["all", tr("Tutta la cronologia")]] }],
    });
    if (!r) return;
    await invoke("history_forget", { what: { kind: r.kind, cmd: x.cmd, server: x.server } });
    text.focus();
    await search();
  }

  const go = h("button", { type: "button", className: "primary", onclick: write }, here ? tr`Scrivi in ${here.tab.title}` : tr("Scrivi nel terminale"));
  const copy = h("button", { type: "button", onclick: () => void writeText(hits[at].cmd).then(() => toast(tr("Copiato"))).catch(fail) }, tr("Copia"));
  const drop = h("button", { type: "button", onclick: () => void remove().catch(fail) }, tr("Elimina…"));
  const d: HTMLDialogElement = h("dialog", { className: "history", "aria-label": tr("Cronologia dei comandi") },
    h("header", {}, h("h2", {}, tr("Cronologia dei comandi")), iconButton("gear", tr("Impostazioni della cronologia"), () => { d.close(); openSettings("history"); }), iconButton("close", tr("Chiudi"), () => d.close())),
    text, h("div", { className: "filters" }, server, result, h("label", {}, tr("Dal"), from), h("label", {}, tr("Al"), to)),
    list, note, unread, h("menu", {}, drop, h("span", { className: "grow" }), copy, go),
    h("p", {}, h("small", {}, tr("Il comando viene solo scritto: lo esegui tu con Invio."))));
  text.oninput = later;
  for (const i of [server, result, from, to]) i.onchange = later;
  text.onkeydown = (e) => {
    if (e.key === "ArrowDown") at = Math.min(hits.length - 1, at + 1);
    else if (e.key === "ArrowUp") at = Math.max(0, at - 1);
    else if (e.key === "Enter") { e.preventDefault(); return write(); }
    else return;
    e.preventDefault();
    paint();
  };
  const back = document.activeElement as HTMLElement | null;
  d.onclose = () => { clearTimeout(timer); turn++; d.remove(); back?.focus(); };
  document.body.append(d);
  d.showModal();
  text.focus();
  paint();
  await search();
}
