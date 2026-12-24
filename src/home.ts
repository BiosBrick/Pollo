// Home: il catalogo delle connessioni, con filtri e azioni su più voci.
import { invoke } from "@tauri-apps/api/core";
import { address, ENVS, isSsh, label, parseTarget, protocol, type Session } from "./api";
import { openFleet } from "./fleet";
import { openGuides } from "./guides";
import {
  ago, allSessions, allTags, changeHooks, cleanFolder, folders, haystack, importConfig,
  parseTags, removeSessions, sessionMenu, tone, updateSessions, usage,
} from "./sessions";
import { openHooks, openSession, openTab } from "./terminal";
import { dialog, fail, h, icon, iconButton, type IconName } from "./ui";
import { GOALS, guide, tiles } from "./wizard";
import { tr } from "./i18n";

const search = h("input", { type: "search", className: "big", spellcheck: false, placeholder: tr("Cerca per nome, indirizzo, etichetta o nota. Oppure scrivi utente@host"), "aria-label": tr("Cerca nel catalogo") });
const sort = h("select", { "aria-label": tr("Ordina") },
  h("option", { value: "folder" }, tr("Per cartella")),
  h("option", { value: "recent" }, tr("Usate di recente")),
  h("option", { value: "count" }, tr("Più usate")),
  h("option", { value: "name" }, tr("Per nome")));
sort.value = localStorage.catalogSort ?? "folder";
const total = h("small", {});
const chips = h("div", { className: "chips" });
const body = h("div", { className: "catalog" });
const bulk = h("div", { className: "bulk", hidden: true });
/** Pulsante "riapri schede", riempito da main. */
export const reopen = h("button", { type: "button", hidden: true });

const filters = new Set<string>();
const selected = new Set<string>();
let selecting = false;
let ping: Record<string, number | null> = {};

const button = (text: string, run: () => unknown, className = "") =>
  h("button", { type: "button", className, onclick: () => void (async () => run())().catch(fail) }, text);
const withIcon = (name: IconName, b: HTMLButtonElement) => { b.prepend(icon(name)); return b; };
const pick = button(tr("Seleziona"), () => {
  selecting = !selecting;
  selected.clear();
  render();
});
const check = button(tr("Verifica quali rispondono"), probe);

export const home = h(
  "div",
  { id: "home" },
  h("header", {},
    h("div", { className: "hello" }, h("h1", {}, tr("Le tue connessioni")), total),
    reopen,
    withIcon("book", button(tr("Guide"), () => openGuides())),
    withIcon("term", button(tr("Terminale locale"), () => openTab(null))),
    withIcon("plus", button(tr("Nuovo"), () => guide(), "primary"))),
  h("div", { className: "tools" }, h("label", { className: "seek" }, icon("search"), search), sort, pick, check),
  chips, bulk, body,
);

function passes(s: Session) {
  const q = search.value.trim().toLowerCase();
  if (!q.split(/\s+/).every((w) => haystack(s).includes(w))) return false;
  // Filtri dello stesso tipo si sommano, di tipo diverso si restringono.
  const by = (kind: string, values: string[]) => {
    const on = [...filters].filter((f) => f.startsWith(`${kind}:`));
    return !on.length || on.some((f) => values.includes(f.slice(kind.length + 1)));
  };
  return by("env", [s.env]) && by("type", [protocol(s)]) && by("tag", s.tags);
}

function card(s: Session) {
  const u = usage[s.id];
  const box = h("input", { type: "checkbox", checked: selected.has(s.id), "aria-label": tr`Seleziona ${label(s)}` });
  const toggle = () => {
    selected.has(s.id) ? selected.delete(s.id) : selected.add(s.id);
    render();
  };
  box.onclick = (e) => { e.stopPropagation(); toggle(); };
  const star = iconButton("star", s.favorite ? tr("Togli dai preferiti") : tr("Aggiungi ai preferiti"), (e) => {
    e.stopPropagation();
    void updateSessions([{ ...s, favorite: !s.favorite }]).catch(fail);
  });
  star.setAttribute("aria-pressed", String(s.favorite));
  star.classList.add("star");
  const ms = ping[s.id];
  const el = h(
    "div",
    { className: "conn", tabIndex: 0, role: "button", title: s.notes },
    h("div", { className: "top" },
      h("span", { className: "badge" }, selecting ? box : icon(["vnc", "rdp"].includes(protocol(s)) ? "screen" : protocol(s) === "serial" ? "cable" : s.openWith === "files" ? "folder" : "term")),
      h("div", { className: "who" }, h("strong", { className: "name" }, label(s)), h("small", { className: "name" }, address(s))),
      star,
      iconButton("more", tr`Altre azioni per ${label(s)}`, (e) => { e.stopPropagation(); sessionMenu(e, s); })),
    s.notes && h("small", { className: "name" }, s.notes.split("\n")[0]),
    h("div", { className: "meta" },
      s.env && h("span", { className: `env ${s.env}` }, ENVS[s.env]),
      ...s.tags.map((t) => h("span", { className: "tag" }, t)),
      s.id in ping && h("span", { className: ms === null ? "state down" : "state on" }, ms === null ? tr("Non risponde") : tr`Risponde, ${ms} ms`),
      u && h("small", { className: "when" }, ago(u.last))),
  );
  el.onclick = () => (selecting ? toggle() : openSession(s));
  el.onkeydown = (e) => { if (e.key === "Enter" && e.target === el) el.click(); };
  el.oncontextmenu = (e) => sessionMenu(e, s);
  if (s.env) el.dataset.env = s.env;
  el.dataset.tone = tone(s);
  return el;
}

function section(title: string, list: Session[]) {
  return h("section", {}, h("h2", {}, title), h("div", { className: "grid" }, ...list.map(card)));
}

function render() {
  if (home.hidden) return;
  const all = allSessions();
  for (const id of selected) if (!all.some((s) => s.id === id)) selected.delete(id);
  const types = [...new Set(all.map(protocol))];
  const names = { ssh: "SSH", telnet: "Telnet", serial: tr("Seriale"), vnc: "VNC", rdp: tr("Desktop remoto") };
  const options: [string, string][] = [
    ...Object.entries(ENVS).filter(([k]) => all.some((s) => s.env === k)).map(([k, v]) => [`env:${k}`, v] as [string, string]),
    ...(types.length > 1 ? types.map((t) => [`type:${t}`, names[t]] as [string, string]) : []),
    ...allTags().map((t) => [`tag:${t}`, t] as [string, string]),
  ];
  for (const f of filters) if (!options.some(([k]) => k === f)) filters.delete(f);
  chips.replaceChildren(
    ...options.map(([key, text]) => {
      const b = button(text, () => { filters.has(key) ? filters.delete(key) : filters.add(key); render(); }, "chip");
      b.setAttribute("aria-pressed", String(filters.has(key)));
      return b;
    }),
    ...(filters.size ? [button(tr("Togli filtri"), () => { filters.clear(); render(); }, "chip clear")] : []),
  );

  const found = all.filter(passes);
  const byName = (a: Session, b: Session) => label(a).localeCompare(label(b));
  const byLast = (a: Session, b: Session) => (usage[b.id]?.last ?? 0) - (usage[a.id]?.last ?? 0) || byName(a, b);
  const out: Node[] = [];
  const quick = parseTarget(search.value);
  if (quick) out.push(button(tr`Connetti a ${address(quick)}`, () => { search.value = ""; openTab(quick); }, "primary quick"));
  if (sort.value !== "folder") {
    const order = { recent: byLast, name: byName, count: (a: Session, b: Session) => (usage[b.id]?.count ?? 0) - (usage[a.id]?.count ?? 0) || byName(a, b) }[sort.value]!;
    if (found.length) out.push(section(sort.selectedOptions[0].text, [...found].sort(order)));
  } else {
    if (!search.value && !filters.size) {
      const fav = found.filter((s) => s.favorite).sort(byName);
      const recent = found.filter((s) => !s.favorite && usage[s.id]).sort(byLast).slice(0, 4);
      if (fav.length) out.push(section(tr("Preferite"), fav));
      if (recent.length && all.length > 8) out.push(section(tr("Recenti"), recent));
    }
    const groups = new Map<string, Session[]>();
    for (const s of [...found].sort(byName)) groups.set(s.folder, [...(groups.get(s.folder) ?? []), s]);
    for (const [name, list] of [...groups].sort(([a], [b]) => a.localeCompare(b))) {
      out.push(section(name ? name.split("/").join(" / ") : groups.size > 1 ? tr("Senza cartella") : tr("Tutte"), list));
    }
  }
  if (!all.length && !quick) {
    out.push(h("div", { className: "first" },
      h("h2", {}, tr("Aggiungi la prima connessione")),
      h("p", {}, tr("Rispondi a poche domande: resta tutto qui, così la prossima volta basta un clic.")),
      tiles(GOALS, (t) => guide(t.value)),
      button(tr("Importa da ~/.ssh/config"), importConfig)));
  } else if (!found.length && !quick) out.push(h("p", { className: "empty" }, tr("Nessuna connessione corrisponde alla ricerca.")));
  body.replaceChildren(...out);

  const prod = all.filter((s) => s.env === "prod").length;
  total.textContent = [all.length && (all.length === 1 ? tr("1 connessione") : tr`${all.length} connessioni`), prod && tr`${prod} in produzione`].filter(Boolean).join(", ");
  search.closest("label")!.hidden = !all.length;
  pick.hidden = check.hidden = sort.hidden = !all.length;
  pick.textContent = selecting ? tr("Fine selezione") : tr("Seleziona");
  bulk.hidden = !selecting;
  const list = all.filter((s) => selected.has(s.id));
  const off = !list.length;
  const actions: [string, () => unknown, boolean?][] = [
    [tr("Apri"), () => { if (list.length > 10) return fail(tr("Apri al massimo 10 connessioni insieme")); list.forEach((s) => openSession(s)); }],
    [tr("Esegui un comando…"), () => openFleet(list.filter(isSsh).map((s) => s.id)), !list.some(isSsh)],
    [tr("Sposta…"), () => move(list)],
    [tr("Etichette…"), () => tag(list)],
    [tr("Ambiente…"), () => environment(list)],
    [tr("Elimina…"), () => removeSessions(list)],
  ];
  bulk.replaceChildren(
    h("strong", {}, tr`${list.length} selezionate`),
    button(tr("Seleziona tutte"), () => { found.forEach((s) => selected.add(s.id)); render(); }),
    ...actions.map(([text, run, no]) => { const b = button(text, run); b.disabled = off || !!no; return b; }),
  );
}

async function move(list: Session[]) {
  const r = await dialog({ title: tr`Sposta ${list.length} connessioni`, ok: tr("Sposta"), fields: [{ name: "f", label: tr("Cartella"), value: list[0].folder, suggest: folders(), placeholder: tr("Clienti/Acme"), hint: tr("Vuota = nessuna cartella") }] });
  if (r) await updateSessions(list.map((s) => ({ ...s, folder: cleanFolder(r.f) })));
}

async function tag(list: Session[]) {
  const r = await dialog({
    title: tr("Etichette"),
    ok: tr("Applica"),
    fields: [
      { name: "add", label: tr("Aggiungi"), placeholder: "web, database", hint: allTags().length ? tr`Già usate: ${allTags().slice(0, 12).join(", ")}` : undefined },
      { name: "del", label: tr("Togli") },
    ],
  });
  if (!r) return;
  const del = new Set(parseTags(r.del));
  await updateSessions(list.map((s) => ({ ...s, tags: [...new Set([...s.tags, ...parseTags(r.add)])].filter((t) => !del.has(t)) })));
}

async function environment(list: Session[]) {
  const r = await dialog({ title: tr("Ambiente"), ok: tr("Applica"), fields: [{ name: "e", label: tr("Ambiente"), type: "select", value: list[0].env, options: [["", tr("Non indicato")], ...Object.entries(ENVS)] }] });
  if (r) await updateSessions(list.map((s) => ({ ...s, env: r.e as Session["env"] })));
}

async function probe() {
  // Dietro un jump host la prova diretta non direbbe nulla di utile.
  const list = allSessions().filter((s) => passes(s) && !s.jump && protocol(s) !== "serial");
  check.disabled = true;
  check.textContent = tr("Verifica in corso…");
  try {
    ping = await invoke("probe", { targets: list.map(({ id, host, port }) => ({ id, host, port })) });
  } finally {
    check.disabled = false;
    check.textContent = tr("Verifica quali rispondono");
  }
  render();
}

search.oninput = render;
search.onkeydown = (e) => {
  if (e.key !== "Enter") return;
  const quick = parseTarget(search.value);
  const found = allSessions().filter(passes);
  if (quick) { search.value = ""; openTab(quick); }
  else if (search.value && found.length === 1) openSession(found[0]);
};
sort.onchange = () => { localStorage.catalogSort = sort.value; render(); };
changeHooks.push(render);
openHooks.push(() => queueMicrotask(render));

export function showHome(on: boolean) {
  const was = home.hidden;
  home.hidden = !on;
  if (on && was) {
    render();
    search.focus();
  }
}
