// Elenco delle parole da evidenziare: per tutte le connessioni o per una sola.
import { cleanWords, HUES, MAX_LENGTH, MAX_WORDS, wordColors, type Hue } from "./marks";
import { settings, terminalTheme } from "./settings";
import { fail, h } from "./ui";
import { tr } from "./i18n";

const names: Record<Hue, string> = { yellow: tr("Giallo"), red: tr("Rosso"), green: tr("Verde"), cyan: tr("Ciano"), blue: tr("Blu"), magenta: tr("Viola") };

/** Parole che valgono per una connessione, comprese quelle generali. */
export const wordsFor = (id = "") => [...(id && Object.hasOwn(settings.words, id) ? cleanWords(settings.words[id]) : []), ...cleanWords(settings.words[""])];

/** `key`: id della connessione, vuoto = tutte. */
export function wordList(key: string, save: () => void) {
  const chips = h("div", { className: "chips" });
  const text = h("input", { maxLength: MAX_LENGTH, placeholder: tr("Parola o frase"), "aria-label": tr("Parola o frase") });
  const color = h("select", { "aria-label": tr("Colore") }, ...HUES.map((c) => h("option", { value: c }, names[c])));
  const list = () => (Object.hasOwn(settings.words, key) ? cleanWords(settings.words[key]) : []);
  const store = (words: ReturnType<typeof list>) => {
    const { [key]: _, ...rest } = settings.words;
    settings.words = words.length ? { ...rest, [key]: words } : rest;
    save();
    reload();
  };
  const add = () => {
    const t = text.value.trim();
    if (!t) return text.focus();
    const rest = list().filter((w) => w.text.toLowerCase() !== t.toLowerCase());
    if (rest.length >= MAX_WORDS) return fail(tr`Al massimo ${MAX_WORDS} parole`);
    store([...rest, { text: t, color: color.value as Hue }]);
    text.value = "";
    text.focus();
  };
  text.onkeydown = (e) => { if (e.key === "Enter") { e.preventDefault(); add(); } };
  const reload = () => {
    chips.replaceChildren(...list().map((w) => {
      const b = h("button", { type: "button", className: "chip word", title: tr`Togli ${w.text}`, "aria-label": tr`Togli ${w.text}`, onclick: () => { store(list().filter((x) => x.text !== w.text)); text.focus(); } }, w.text, h("span", { "aria-hidden": "true" }, " ×"));
      const { bg, fg } = wordColors(terminalTheme() as Parameters<typeof wordColors>[0], w.color);
      Object.assign(b.style, { background: bg, color: fg });
      return b;
    }));
    chips.hidden = !chips.childElementCount;
  };
  reload();
  return { el: h("div", { className: "words" }, chips, h("div", { className: "picker" }, text, color, h("button", { type: "button", onclick: add }, tr("Aggiungi")))), reload };
}

/** Finestra aperta dal terminale. */
export function editWords(id: string, title: string, save: () => void) {
  const close = h("button", { type: "button", className: "primary" }, tr("Fatto"));
  const d = h("dialog", { className: "word-box" },
    h("h2", {}, tr("Evidenzia parole")),
    h("p", {}, tr("Cambia solo ciò che vedi: il testo copiato e le registrazioni restano uguali.")),
    ...(id ? [h("h3", {}, tr`Solo in ${title}`), wordList(id, save).el] : []),
    h("h3", {}, tr("In tutti i terminali")), wordList("", save).el,
    h("menu", {}, close));
  close.onclick = () => d.close();
  d.onclose = () => d.remove();
  document.body.append(d);
  d.showModal();
  d.querySelector("input")?.focus();
}
