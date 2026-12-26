// Ricette: comandi riutilizzabili con variabili, inviati al terminale.
import { invoke } from "@tauri-apps/api/core";
import { save as saveFile } from "@tauri-apps/plugin-dialog";
import { load, save } from "./data";
import { editRecipe } from "./editor";
import { exported, fill, imported, variables, type Recipe } from "./recipe-format";
import { active, broadcast, send, targets } from "./terminal";
import { typedSecrets } from "./tape";
import { confirm, dialog, fail, h, icon, iconButton, menu, toast } from "./ui";
import { tr } from "./i18n";

export type { Recipe };

export let recipes: Recipe[] = [];
const closed = new Set<string>(JSON.parse(localStorage.closedRecipes ?? "[]"));
const list = h("div", { className: "list" });
const more = iconButton("more", tr("Importa ed esporta"), () => {
  // Anche da tastiera il menu si apre sotto il pulsante.
  const r = more.getBoundingClientRect();
  menu(new MouseEvent("contextmenu", { clientX: r.left, clientY: r.bottom }), [
    [tr("Importa ricette…"), importRecipes],
    ...(recipes.length ? [[tr("Esporta tutte…"), () => exportRecipes(recipes)] as [string, () => unknown]] : []),
  ]);
});
const view = h(
  "div",
  { className: "sessions" },
  h("div", { className: "bar" }, h("small", { className: "grow" }, tr("Comandi pronti per il terminale attivo")), more, iconButton("plus", tr("Nuova ricetta"), () => void edit())),
  list,
);
export const recipesView = () => view;

export async function loadRecipes() {
  recipes = (await load<Recipe[]>("recipes")) ?? [];
  render();
}

async function store(next: Recipe[]) {
  let all = next;
  await save("recipes", next, (merged) => { all = merged; return true; });
  recipes = all;
  render();
}

export const recipeGroups = () => [...new Set(recipes.map((r) => r.group ?? "").filter(Boolean))].sort((a, b) => a.localeCompare(b));

function rowOf(r: Recipe) {
  const row = h(
    "div",
    { className: "row", "data-key": r.id, title: r.note ? `${r.note}\n\n${r.command}` : r.command },
    iconButton("play", `${r.run ? tr("Esegui") : tr("Scrivi nel terminale")}: ${r.name}`, (e) => {
      e.stopPropagation();
      // Il secondo clic di un doppio clic non la esegue di nuovo.
      if (e.detail < 2) void cook(r).catch(fail);
    }),
    h("span", { className: "name" }, r.name, r.note && h("small", { className: "recipe-note" }, r.note)),
    iconButton("edit", tr`Modifica ${r.name}`, (e) => { e.stopPropagation(); void edit(r); }),
  );
  row.ondblclick = (e) => (e.target as Element).closest("button") || void cook(r).catch(fail);
  row.oncontextmenu = (e) =>
    menu(e, [
      [r.run ? tr("Esegui") : tr("Scrivi nel terminale"), () => cook(r)],
      [tr("Modifica…"), () => edit(r)],
      [tr("Esporta…"), () => exportRecipes([r])],
      null,
      [tr("Elimina…"), () => remove(r)],
    ]);
  return row;
}

function render() {
  recipes.sort((a, b) => a.name.localeCompare(b.name));
  list.replaceChildren(
    ...recipeGroups().map((name) => {
      const inside = recipes.filter((r) => r.group === name);
      const title = h("summary", {}, name);
      title.oncontextmenu = (e) => menu(e, [[tr("Esporta il gruppo…"), () => exportRecipes(inside, name)]]);
      const box = h("details", { open: !closed.has(name) }, title, ...inside.map(rowOf));
      box.ontoggle = () => {
        box.open ? closed.delete(name) : closed.add(name);
        localStorage.closedRecipes = JSON.stringify([...closed]);
      };
      return box;
    }),
    ...recipes.filter((r) => !r.group).map(rowOf),
  );
  if (!recipes.length) {
    list.append(h("p", { className: "empty" }, tr("Nessuna ricetta. Salva qui i comandi che usi spesso; con {{nome}} il valore ti viene chiesto ogni volta.")));
  }
}

/** Chiede le variabili e invia il comando al terminale attivo, o a tutti se attivo l'invio multiplo. */
export async function cook(r: Recipe) {
  const to = broadcast ? targets() : active?.current?.live ? [active.current] : [];
  if (!to.length) return fail(tr("Nessun terminale attivo"));
  if (r.fresh) {
    // L'ha scritta qualcun altro: prima si legge tutta.
    const effect = r.run ? tr("Verrà eseguito subito.") : tr("Verrà scritto nel terminale e aspetterà il tuo Invio. Se ha più righe, alcune shell le eseguono subito.");
    if (!(await confirm(tr`Prima volta: controlla ${r.name}`, `${tr("Questa ricetta è stata importata. Ecco il comando completo:")}\n\n${r.command}\n\n${effect}`, tr("Ho letto, continua")))) return;
    await store(recipes.map((x) => (x.id === r.id ? { ...x, fresh: undefined } : x)));
  }
  const asked = variables(r.command);
  const values = new Map<string, string>();
  if (asked.length) {
    const v = await dialog({
      title: r.name,
      message: [r.note, tr("I valori vengono inseriti così come li scrivi.")].filter(Boolean).join("\n\n"),
      ok: r.run ? tr("Esegui") : tr("Scrivi"),
      fields: asked.map((x, i) => ({
        name: String(i), label: x.name, required: !x.empty, value: x.value,
        ...(x.secret && { type: "password" as const, hint: tr("Shellhen non la salva, ma fa parte del comando: il server può tenerla nella sua cronologia.") }),
        ...(x.options.length > 0 && { type: "select" as const, options: x.options.map((o): [string, string] => [o, o || tr("(vuoto)")]) }),
      })),
    });
    if (!v) return;
    asked.forEach((x, i) => {
      values.set(x.name, v[i]);
      // Il server ripete il comando sullo schermo: registri e registrazioni devono coprirla.
      if (x.secret) typedSecrets.add(v[i]);
    });
  }
  const text = fill(r.command, values);
  if (r.run) await send(to, `${text.replace(/\r?\n/g, "\r")}\r`);
  // Come un incolla: più righe non partono da sole se la shell lo supporta.
  else to[0].term.paste(text);
  active?.current?.term.focus();
}

export async function edit(r?: Recipe) {
  const next = await editRecipe(r, recipeGroups());
  if (!next) return;
  await store([...recipes.filter((x) => x.id !== next.id), next]).catch(fail);
}

async function remove(r: Recipe) {
  if (await confirm(tr`Eliminare ${r.name}?`, tr("La ricetta verrà rimossa."), tr("Elimina"))) {
    await store(recipes.filter((x) => x.id !== r.id));
  }
}

// ---- scambio con altri computer ----

async function exportRecipes(which: Recipe[], name = which.length === 1 ? which[0].name : tr("ricette")) {
  const path = await saveFile({ title: tr("Esporta ricette"), defaultPath: `${name.replace(/[^\p{L}\p{N}._-]+/gu, "-")}.json`, filters: [{ name: "JSON", extensions: ["json"] }] });
  if (!path) return;
  await invoke("text_export", { path, text: exported(which) });
  toast(tr`Ricette esportate: ${which.length}`);
}

function importRecipes() {
  // Il file lo legge la pagina: il motore non deve aprire percorsi qualsiasi.
  const input = h("input", { type: "file", accept: ".json,application/json" });
  const read = async () => {
    const file = input.files?.[0];
    if (!file) return;
    if (file.size > 2_000_000) throw tr("Il file è troppo grande per contenere ricette");
    preview(imported(await file.text()));
  };
  input.onchange = () => void read().catch(fail);
  input.click();
}

/** Mostra ogni comando per intero e lascia scegliere che cosa aggiungere. */
function preview(found: Recipe[]) {
  const have = new Set(recipes.map((r) => JSON.stringify([r.name, r.command])));
  const boxes = found.map((r) => {
    const twin = have.has(JSON.stringify([r.name, r.command]));
    return { r, twin, box: h("input", { type: "checkbox", className: "switch", checked: !twin, "aria-label": tr`Importa ${r.name}` }) };
  });
  const ok = h("button", { type: "submit", className: "primary" });
  const paint = () => {
    const n = boxes.filter((x) => x.box.checked).length;
    ok.textContent = tr`Importa ${n}`;
    ok.disabled = !n;
  };
  const form = h("form", {},
    h("p", {}, tr("Controlla i comandi prima di aggiungerli. Nessuno viene eseguito adesso e la prima volta che ne usi uno lo rivedrai per intero.")),
    h("div", { className: "taken" }, ...boxes.map(({ r, twin, box }) =>
      h("label", { className: "took-row" }, h("i", {}, icon("play")),
        h("div", {}, h("strong", {}, r.name), h("small", {}, [r.group, r.note, twin && tr("Ce l'hai già")].filter(Boolean).join(", ")), h("code", {}, r.command)), box))),
    h("footer", {}, h("span", { className: "grow" }), h("button", { type: "button", onclick: () => d.close() }, tr("Annulla")), ok));
  const d = h("dialog", { className: "wizard tape" },
    h("header", {}, h("h2", {}, tr("Importa ricette")), iconButton("close", tr("Chiudi"), () => d.close())), form);
  form.oninput = paint;
  form.onsubmit = async (e) => {
    e.preventDefault();
    const picked = boxes.filter((x) => x.box.checked).map((x) => x.r);
    try {
      await store([...recipes, ...picked]);
      d.close();
      toast(tr`Ricette importate: ${picked.length}`);
    } catch (err) {
      fail(err);
    }
  };
  d.onclose = () => d.remove();
  paint();
  document.body.append(d);
  d.showModal();
}
