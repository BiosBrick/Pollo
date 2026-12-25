// Come si comporta il testo nell'editor: righe, rientri, ricerca, colori e tasti.
import { defaultKeymap, history, historyKeymap, indentLess, indentMore } from "@codemirror/commands";
import { bracketMatching, indentUnit, syntaxHighlighting } from "@codemirror/language";
import { gotoLine, search, searchKeymap } from "@codemirror/search";
import { EditorState, type Extension } from "@codemirror/state";
import { drawSelection, EditorView, highlightActiveLine, highlightActiveLineGutter, highlightSpecialChars, keymap, lineNumbers } from "@codemirror/view";
import { classHighlighter } from "@lezer/highlight";
import { isLight } from "./settings";
import { endings, indentOf, languageOf } from "./text-format";
import { tr } from "./i18n";

/** Testi di CodeMirror, che altrimenti sono in inglese. */
export const phrases = () => ({
  Find: tr("Cerca"), Replace: tr("Sostituisci con"), next: tr("Successivo"), previous: tr("Precedente"), all: tr("Seleziona tutti"),
  "match case": tr("Maiuscole"), regexp: tr("Espressione regolare"), "by word": tr("Parola intera"), replace: tr("Sostituisci"), "replace all": tr("Sostituisci tutti"),
  close: tr("Chiudi"), "current match": tr("risultato attuale"), "on line": tr("alla riga"), "replaced match on line $": tr("sostituito alla riga $"), "replaced $ matches": tr("$ sostituzioni"),
  "Go to line": tr("Vai alla riga"), go: tr("Vai"), "Control character": tr("Carattere di controllo"), "Selection deleted": tr("Selezione eliminata"),
});

/** Il testo comune a ogni file: numeri di riga, ricerca, colori e tasti. */
export function setup(text: string, path: string, language: Extension, keys: { key: string; run: () => boolean }[], changed: (v: EditorView, doc: boolean) => void): { state: EditorState; eol: string } {
  const { eol, mixed } = endings(text);
  const unit = indentOf(text, languageOf(path, text));
  const tab = (v: EditorView) => v.state.selection.ranges.some((r) => !r.empty) ? indentMore(v) : (v.dispatch(v.state.replaceSelection(unit), { scrollIntoView: true, userEvent: "input" }), true);
  const state = EditorState.create({
    doc: text,
    extensions: [
      // Con fine riga misti i caratteri restano nel testo, visibili: nessuno viene cambiato di nascosto.
      mixed ? EditorState.lineSeparator.of("\n") : [],
      lineNumbers(), highlightActiveLineGutter(), highlightActiveLine(), highlightSpecialChars(), history(), drawSelection(), bracketMatching(),
      search({ top: true }), indentUnit.of(unit), EditorState.tabSize.of(4), syntaxHighlighting(classHighlighter), language,
      EditorState.phrases.of(phrases()),
      EditorView.contentAttributes.of({ "aria-label": path, "aria-description": tr("Per uscire dal testo premi Esc e poi Tab") }),
      EditorView.theme({}, { dark: !isLight() }),
      keymap.of([...keys, { key: "Mod-l", run: gotoLine }, { key: "Tab", run: tab, shift: indentLess }, ...searchKeymap, ...historyKeymap, ...defaultKeymap]),
      EditorView.updateListener.of((u) => { if (u.docChanged || u.selectionSet) changed(u.view, u.docChanged); }),
    ],
  });
  return { state, eol };
}
