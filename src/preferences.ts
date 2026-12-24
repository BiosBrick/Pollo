// Finestra delle impostazioni.
import { open } from "@tauri-apps/plugin-dialog";
import { isMac } from "./api";
import { SCHEMES, settings, type Settings } from "./settings";
import { applySettings } from "./terminal";
import { dialog, fail } from "./ui";

export async function editSettings() {
  const r = await dialog({
    title: "Impostazioni",
    ok: "Salva",
    fields: [
      { name: "theme", label: "Tema dell'app", type: "select", value: settings.theme, options: [["dark", "Scuro"], ["light", "Chiaro"], ["system", "Come il sistema"]] },
      { name: "scheme", label: "Colori del terminale", type: "select", value: settings.scheme, options: [["auto", "Come il tema dell'app"], ...Object.entries(SCHEMES).map(([k, s]) => [k, s.name] as [string, string])] },
      { name: "fontSize", label: "Dimensione del testo", type: "number", value: String(settings.fontSize), required: true },
      { name: "fontFamily", label: "Carattere del terminale", value: settings.fontFamily, placeholder: "Predefinito", hint: "Nome di un carattere a larghezza fissa installato sul computer" },
      { name: "cursor", label: "Cursore", type: "select", value: settings.cursor, options: [["block", "Blocco"], ["bar", "Barra"], ["underline", "Sottolineatura"]] },
      { name: "scrollback", label: "Righe conservate per terminale", type: "number", value: String(settings.scrollback), required: true },
      { name: "copyOnSelect", label: "Copia appena selezioni il testo", type: "checkbox", value: settings.copyOnSelect ? "1" : "" },
      { name: "reconnect", label: "Riconnetti da solo se cade la linea", type: "checkbox", value: settings.reconnect ? "1" : "" },
      {
        name: "editor", label: "Editor per i file dei server", value: settings.editor,
        placeholder: isMac ? "TextEdit" : navigator.userAgent.includes("Windows") ? "Blocco note" : "Obbligatorio su Linux, es. /usr/bin/gedit",
        pick: { label: "Sfoglia…", run: async () => {
          const p = await open({ title: "Scegli l'editor", defaultPath: isMac ? "/Applications" : undefined });
          return typeof p === "string" ? p : null;
        } },
      },
    ],
  });
  if (!r) return;
  const size = +r.fontSize;
  const lines = +r.scrollback;
  if (!(size >= 8 && size <= 32)) return fail("La dimensione del testo deve essere tra 8 e 32");
  if (!Number.isInteger(lines) || lines < 100 || lines > 200000) return fail("Le righe conservate devono essere tra 100 e 200000");
  Object.assign(settings, {
    theme: r.theme as Settings["theme"], scheme: r.scheme, fontSize: size, fontFamily: r.fontFamily.trim(),
    cursor: r.cursor as Settings["cursor"], scrollback: lines, copyOnSelect: !!r.copyOnSelect, reconnect: !!r.reconnect,
    editor: r.editor.trim(),
  });
  applySettings();
}
