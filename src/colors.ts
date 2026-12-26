// Schemi della persona nella pagina delle impostazioni: importare, copiare e ritoccare i colori.
import { uid } from "./api";
import { COLORS, hardToRead, parseSchemes, type Color, type Scheme } from "./schemes";
import { settings, terminalTheme } from "./settings";
import { applySettings } from "./terminal";
import { confirm, fail, h, toast } from "./ui";
import { tr } from "./i18n";

const NAMES: Record<Color, string> = {
  background: tr("Sfondo"), foreground: tr("Testo"), cursor: tr("Cursore"), selectionBackground: tr("Selezione"),
  black: tr("Nero"), red: tr("Rosso"), green: tr("Verde"), yellow: tr("Giallo"), blue: tr("Blu"), magenta: tr("Magenta"), cyan: tr("Ciano"), white: tr("Bianco"),
  brightBlack: tr("Nero chiaro"), brightRed: tr("Rosso chiaro"), brightGreen: tr("Verde chiaro"), brightYellow: tr("Giallo chiaro"),
  brightBlue: tr("Blu chiaro"), brightMagenta: tr("Magenta chiaro"), brightCyan: tr("Ciano chiaro"), brightWhite: tr("Bianco chiaro"),
};

const store = (custom: Record<string, Scheme>, scheme = settings.scheme) => {
  Object.assign(settings, { custom, scheme });
  applySettings();
};

/** `title`: nome dello schema in uso. */
export function colorTools(title: () => string): { el: HTMLElement; reload: () => void } {
  const mine = () => (Object.hasOwn(settings.custom, settings.scheme) ? settings.custom[settings.scheme] : undefined);
  const change = (part: Partial<Scheme>) => store({ ...settings.custom, [settings.scheme]: { ...mine()!, ...part } });

  const file = h("input", { type: "file", multiple: true, hidden: true, "aria-label": tr("Importa schemi di colori") });
  file.onchange = async () => {
    const files = [...(file.files ?? [])];
    // Svuotato subito: si deve poter riprovare lo stesso file dopo averlo corretto.
    file.value = "";
    try {
      const found: Scheme[] = [];
      for (const f of files) {
        if (f.size > 2_000_000) throw tr`${f.name} è troppo grande per essere uno schema di colori.`;
        found.push(...parseSchemes(await f.text(), f.name));
      }
      if (!found.length) return;
      const added = found.map((s) => [uid(), s] as const);
      store({ ...settings.custom, ...Object.fromEntries(added) }, added[0][0]);
      toast(added.length === 1 ? tr`Schema importato: ${found[0].name}` : tr`Schemi importati: ${added.length}`);
    } catch (e) {
      fail(e);
    }
  };

  const copy = () => {
    const theme = Object.fromEntries(COLORS.map((c) => [c, terminalTheme()[c]!])) as Scheme["theme"];
    const id = uid();
    store({ ...settings.custom, [id]: { name: tr`${title()} (copia)`, theme } }, id);
  };
  const remove = async () => {
    const [id, s] = [settings.scheme, mine()];
    if (!s || !(await confirm(tr`Eliminare ${s.name}?`, tr("Le connessioni che lo usano torneranno ai colori scelti qui."), tr("Elimina")))) return;
    const { [id]: _, ...rest } = settings.custom;
    store(rest, settings.scheme === id ? "auto" : settings.scheme);
  };

  const name = h("input", { "aria-label": tr("Nome dello schema"), onchange: () => { if (name.value.trim()) change({ name: name.value.trim() }); else reload(); } });
  const pickers = COLORS.map((c) => {
    const i = h("input", { type: "color", oninput: () => change({ theme: { ...mine()!.theme, [c]: i.value } }) });
    return [c, i] as const;
  });
  const warn = h("p", { className: "danger", role: "status" });
  const edit = h("div", { className: "color-edit" }, name, h("div", { className: "color-grid" }, ...pickers.map(([c, i]) => h("label", {}, i, h("span", {}, NAMES[c])))));
  const copyBtn = h("button", { type: "button", onclick: copy }, tr("Modifica una copia"));
  const removeBtn = h("button", { type: "button", onclick: () => void remove().catch(fail) }, tr("Elimina…"));

  function reload() {
    const s = mine();
    edit.hidden = removeBtn.hidden = !s;
    const theme = terminalTheme();
    warn.hidden = !hardToRead(theme);
    // Riscritto solo se cambia: chi usa un lettore di schermo non deve sentirlo a ogni ritocco.
    const text = warn.hidden ? "" : tr("Testo e sfondo sono troppo simili: si legge con fatica. Schiarisci uno dei due o scurisci l'altro.");
    if (warn.textContent !== text) warn.textContent = text;
    if (!s) return;
    if (document.activeElement !== name) name.value = s.name;
    for (const [c, i] of pickers) if (i.value !== s.theme[c]) i.value = s.theme[c];
  }
  return {
    el: h("div", { className: "colors" }, warn, h("div", { className: "row-actions" },
      h("span", {}, h("button", { type: "button", onclick: () => file.click() }, tr("Importa…")), copyBtn, removeBtn), h("small", {}, tr("File di Windows Terminal, iTerm2 o base16")), file), edit),
    reload,
  };
}
