// Finestra delle impostazioni.
import { open } from "@tauri-apps/plugin-dialog";
import { isMac } from "./api";
import { SCHEMES, settings, type Settings } from "./settings";
import { applySettings, tabs } from "./terminal";
import { dialog, fail, toast } from "./ui";
import { tr } from "./i18n";

export async function editSettings() {
  const r = await dialog({
    title: tr("Impostazioni"),
    ok: tr("Salva"),
    fields: [
      { name: "language", label: tr("Lingua"), type: "select", value: settings.language, options: [["system", tr("Come il sistema")], ["it", "Italiano"], ["en", "English"]] },
      { name: "theme", label: tr("Tema dell'app"), type: "select", value: settings.theme, options: [["dark", tr("Scuro")], ["light", tr("Chiaro")], ["system", tr("Come il sistema")]] },
      { name: "scheme", label: tr("Colori del terminale"), type: "select", value: settings.scheme, options: [["auto", tr("Come il tema dell'app")], ...Object.entries(SCHEMES).map(([k, s]) => [k, tr(s.name)] as [string, string])] },
      { name: "fontSize", label: tr("Dimensione del testo"), type: "number", value: String(settings.fontSize), required: true },
      { name: "fontFamily", label: tr("Carattere del terminale"), value: settings.fontFamily, placeholder: tr("Predefinito"), hint: tr("Nome di un carattere a larghezza fissa installato sul computer") },
      { name: "cursor", label: tr("Cursore"), type: "select", value: settings.cursor, options: [["block", tr("Blocco")], ["bar", tr("Barra")], ["underline", tr("Sottolineatura")]] },
      { name: "scrollback", label: tr("Righe conservate per terminale"), type: "number", value: String(settings.scrollback), required: true },
      { name: "copyOnSelect", label: tr("Copia appena selezioni il testo"), type: "checkbox", value: settings.copyOnSelect ? "1" : "" },
      { name: "reconnect", label: tr("Riconnetti da solo se cade la linea"), type: "checkbox", value: settings.reconnect ? "1" : "" },
      {
        name: "editor", label: tr("Editor per i file dei server"), value: settings.editor,
        placeholder: isMac ? "TextEdit" : navigator.userAgent.includes("Windows") ? tr("Blocco note") : tr("Obbligatorio su Linux, es. /usr/bin/gedit"),
        pick: { label: tr("Sfoglia…"), run: async () => {
          const p = await open({ title: tr("Scegli l'editor"), defaultPath: isMac ? "/Applications" : undefined });
          return typeof p === "string" ? p : null;
        } },
      },
    ],
  });
  if (!r) return;
  const size = +r.fontSize;
  const lines = +r.scrollback;
  if (!(size >= 8 && size <= 32)) return fail(tr("La dimensione del testo deve essere tra 8 e 32"));
  if (!Number.isInteger(lines) || lines < 100 || lines > 200000) return fail(tr("Le righe conservate devono essere tra 100 e 200000"));
  const newLanguage = r.language !== settings.language;
  Object.assign(settings, {
    language: r.language as Settings["language"],
    theme: r.theme as Settings["theme"], scheme: r.scheme, fontSize: size, fontFamily: r.fontFamily.trim(),
    cursor: r.cursor as Settings["cursor"], scrollback: lines, copyOnSelect: !!r.copyOnSelect, reconnect: !!r.reconnect,
    editor: r.editor.trim(),
  });
  applySettings();
  if (!newLanguage) return;
  // I testi si leggono all'avvio: ricaricare chiuderebbe le sessioni aperte.
  if (tabs.some((t) => t.live)) toast(tr("La nuova lingua sarà attiva al prossimo avvio: ora hai sessioni aperte."));
  else location.reload();
}
