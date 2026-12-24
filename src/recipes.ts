// Ricette: comandi riutilizzabili con variabili, inviati al terminale.
import { invoke } from "@tauri-apps/api/core";
import { uid, write } from "./api";
import { active, broadcast, targets } from "./terminal";
import { confirm, dialog, fail, h, iconButton, menu } from "./ui";
import { tr } from "./i18n";

export interface Recipe {
  id: string;
  name: string;
  command: string;
  run: boolean;
}

export let recipes: Recipe[] = [];
const list = h("div", { className: "list" });
const view = h(
  "div",
  { className: "sessions" },
  h("div", { className: "bar" }, h("small", { className: "grow" }, tr("Comandi pronti per il terminale attivo")), iconButton("plus", tr("Nuova ricetta"), () => void edit())),
  list,
);
export const recipesView = () => view;

export async function loadRecipes() {
  recipes = (await invoke<Recipe[] | null>("data_load", { name: "recipes" })) ?? [];
  render();
}

async function store(next: Recipe[]) {
  await invoke("data_save", { name: "recipes", value: next });
  recipes = next;
  render();
}

function render() {
  recipes.sort((a, b) => a.name.localeCompare(b.name));
  list.replaceChildren(
    ...recipes.map((r) => {
      const row = h(
        "div",
        { className: "row", tabIndex: 0, role: "button", title: r.command },
        iconButton("play", `${r.run ? tr("Esegui") : tr("Scrivi nel terminale")}: ${r.name}`, (e) => {
          e.stopPropagation();
          // Il secondo clic di un doppio clic non la esegue di nuovo.
          if (e.detail < 2) void cook(r).catch(fail);
        }),
        h("span", { className: "name" }, r.name),
        iconButton("edit", tr`Modifica ${r.name}`, (e) => { e.stopPropagation(); void edit(r); }),
      );
      row.ondblclick = (e) => (e.target as Element).closest("button") || void cook(r).catch(fail);
      row.onkeydown = (e) => { if (e.key === "Enter" && e.target === row) void cook(r).catch(fail); };
      row.oncontextmenu = (e) =>
        menu(e, [
          [r.run ? tr("Esegui") : tr("Scrivi nel terminale"), () => cook(r)],
          [tr("Modifica…"), () => edit(r)],
          null,
          [tr("Elimina…"), () => remove(r)],
        ]);
      return row;
    }),
  );
  if (!recipes.length) {
    list.append(h("p", { className: "empty" }, tr("Nessuna ricetta. Salva qui i comandi che usi spesso; con {{nome}} il valore ti viene chiesto ogni volta.")));
  }
}

/** Chiede le variabili e invia il comando al terminale attivo, o a tutti se attivo l'invio multiplo. */
export async function cook(r: Recipe) {
  const to = broadcast ? targets() : active?.current?.live ? [active.current] : [];
  if (!to.length) return fail(tr("Nessun terminale attivo"));
  const names = [...new Set([...r.command.matchAll(/\{\{\s*([^{}]+?)\s*\}\}/g)].map((m) => m[1]))];
  let text = r.command;
  if (names.length) {
    const v = await dialog({
      title: r.name,
      message: tr("I valori vengono inseriti così come li scrivi."),
      ok: r.run ? tr("Esegui") : tr("Scrivi"),
      fields: names.map((n, i) => ({ name: String(i), label: n, required: true })),
    });
    if (!v) return;
    text = text.replace(/\{\{\s*([^{}]+?)\s*\}\}/g, (_, n) => v[names.indexOf(n)]);
  }
  if (r.run) await write(to.map((p) => p.id), `${text.replace(/\r?\n/g, "\r")}\r`);
  // Come un incolla: più righe non partono da sole se la shell lo supporta.
  else to[0].term.paste(text);
  active?.current?.term.focus();
}

export async function edit(r?: Recipe) {
  const v = await dialog({
    title: r ? tr("Modifica ricetta") : tr("Nuova ricetta"),
    ok: tr("Salva"),
    fields: [
      { name: "name", label: tr("Nome"), value: r?.name, required: true },
      { name: "command", label: tr("Comando"), type: "area", value: r?.command, required: true, placeholder: tr("journalctl -u {{servizio}} -n 100"), hint: tr("{{nome}} diventa una domanda al momento dell'uso.") },
      { name: "run", label: tr("Esegui subito, senza aspettare Invio"), type: "checkbox", value: r?.run ? "1" : "" },
    ],
  });
  if (!v) return;
  const next: Recipe = { id: r?.id ?? uid(), name: v.name.trim(), command: v.command.trimEnd(), run: !!v.run };
  await store([...recipes.filter((x) => x.id !== next.id), next]).catch(fail);
}

async function remove(r: Recipe) {
  if (await confirm(tr`Eliminare ${r.name}?`, tr("La ricetta verrà rimossa."), tr("Elimina"))) {
    await store(recipes.filter((x) => x.id !== r.id));
  }
}
