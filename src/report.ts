// Rapporto da allegare a una segnalazione. Si vede tutto prima di copiarlo,
// e da qui non parte niente verso internet.
import { getVersion } from "@tauri-apps/api/app";
import { invoke } from "@tauri-apps/api/core";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { confirm, fail, h, toast } from "./ui";
import { engine, lang, tr } from "./i18n";

async function text() {
  const [version, [system, lines]] = await Promise.all([getVersion(), invoke<[string, string[]]>("diary_read")]);
  // Le righe sono "data ora testo": il testo si traduce, "{0}" è un valore mai scritto.
  const shown = lines.map((l) => { const at = l.indexOf("Z ") + 2; return l.slice(0, at) + engine(l.slice(at)).replace(/\{\d\}/g, "…"); });
  return [`Shellhen ${version}`, `${tr("Sistema")}: ${system}`, `${tr("Interfaccia")}: ${lang}, ${navigator.userAgent}`, "", `${tr("Ultimi eventi")}:`, ...(shown.length ? shown : [tr("Nessuno")])].join("\n");
}

export async function openReport() {
  const body = await text();
  const area = h("textarea", { className: "report", readOnly: true, rows: 16, value: body, "aria-label": tr("Testo del rapporto") });
  const act = (label: string, run: () => Promise<unknown>, className = ""): HTMLButtonElement => h("button", { type: "button", className, onclick: () => void run().catch(fail) }, label);
  const copy = act(tr("Copia il rapporto"), async () => { await writeText(body); d.close(); toast(tr("Rapporto copiato: incollalo nella segnalazione.")); }, "primary");
  const d: HTMLDialogElement = h("dialog", { className: "compare report-box" },
    h("h2", {}, tr("Rapporto per una segnalazione")),
    h("p", { className: "summary" }, tr("Leggilo prima di copiarlo. Indirizzi, utenti, password, comandi e risposte dei server non ci sono: al loro posto vedi \"…\". Niente parte da solo: lo invii tu, se vuoi.")),
    area,
    h("menu", {},
      act(tr("Cancella il registro"), async () => {
        if (!(await confirm(tr("Cancellare il registro degli eventi?"), tr("Il rapporto ripartirà da zero."), tr("Cancella")))) return;
        await invoke("diary_clear");
        d.close();
      }),
      act(tr("Chiudi"), async () => d.close()), copy));
  const back = document.activeElement as HTMLElement | null;
  d.onclose = () => { d.remove(); back?.focus(); };
  document.body.append(d);
  d.showModal();
  area.focus();
  area.setSelectionRange(0, 0);
}

/** Dopo una chiusura improvvisa il rapporto si propone, senza insistere. */
export async function offerReport() {
  if (await invoke<boolean>("diary_crashed")) toast(tr("L'ultima volta Shellhen si è chiuso all'improvviso. Se vuoi segnalarlo, il rapporto è pronto."), false, [tr("Vedi il rapporto"), openReport]);
}
