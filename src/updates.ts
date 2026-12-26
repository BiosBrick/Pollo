// Versioni nuove: la domanda, una volta sola, e l'avviso quando ne esce una.
// Chiede e ricorda il motore, che senza un sì non fa partire nulla (update.rs).
import { invoke } from "@tauri-apps/api/core";
import { reachable } from "./access";
import { flushSettings, settings } from "./settings";
import { applySettings } from "./terminal";
import { fail, h, icon, iconButton, toast } from "./ui";
import { locale, tr } from "./i18n";

interface News {
  version: string;
  notes: string;
  link: string;
  manager: "" | "brew" | "aur";
}
interface Seen {
  at: number;
  ok: boolean;
  news: News | null;
}

let seen: Seen | null = null;

/** Il motore decide se è il giorno giusto: qui si può chiedere quando si vuole. */
export async function lookForUpdates() {
  // Il motore legge la risposta dal file.
  await flushSettings();
  seen = settings.updates === "yes" ? await invoke<Seen | null>("update_look") : null;
  dispatchEvent(new Event("updates"));
  const news = seen?.news;
  // Dalla pagina iniziale si vede già.
  if (news && localStorage.updateTold !== news.version && document.getElementById("home")?.hidden) {
    localStorage.updateTold = news.version;
    toast(tr`È uscita la versione ${news.version} di Shellhen.`, false, [tr("Cosa cambia"), () => showNews(news)]);
  }
}

export async function agree(yes: boolean) {
  settings.updates = yes ? "yes" : "no";
  applySettings();
  await lookForUpdates();
}

/** Come sta andando, per le impostazioni. */
export function updateState(): string {
  if (settings.updates !== "yes" || !seen) return "";
  if (seen.news) return tr`È uscita la versione ${seen.news.version}`;
  const day = new Date(seen.at * 1000).toLocaleDateString(locale);
  return seen.ok ? tr`Hai l'ultima versione. Controllato il ${day}` : tr`GitHub non ha risposto. Provato il ${day}`;
}
export const updateNews = () => (settings.updates === "yes" ? seen?.news ?? null : null);

export function showNews(n: News) {
  const how = { brew: tr("L'hai installata con Homebrew: aggiornala da lì, con questo comando."), aur: tr("L'hai installata da AUR: aggiornala con lo stesso programma."), "": tr("Scarica il pacchetto dalla pagina e installalo sopra quello che hai: connessioni e impostazioni restano.") }[n.manager];
  const d: HTMLDialogElement = h("dialog", { className: "compare report-box" },
    h("h2", {}, `Shellhen ${n.version}`),
    h("p", { className: "summary" }, how),
    n.manager === "brew" && h("pre", {}, "brew upgrade --cask shellhen"),
    h("textarea", { className: "report", readOnly: true, rows: 14, value: n.notes || tr("Le note sono nella pagina della versione."), "aria-label": tr("Cosa cambia") }),
    h("menu", {},
      h("button", { type: "button", onclick: () => d.close() }, tr("Chiudi")),
      h("button", { type: "button", className: "primary", onclick: () => void invoke("open_link", { url: n.link }).catch(fail) }, tr("Apri la pagina"))));
  const back = document.activeElement as HTMLElement | null;
  d.onclose = () => { d.remove(); back?.focus(); };
  document.body.append(d);
  d.showModal();
}

/** Per la pagina iniziale: la domanda finché non c'è una risposta, poi la versione nuova finché non la si chiude. */
export function updateCard(paint: () => void): HTMLElement | null {
  // La scheda sparisce con il pulsante premuto: chi usa la tastiera riparte dall'inizio della pagina.
  const leave = () => {
    paint();
    const home = document.getElementById("home");
    if (home) reachable(home)[0]?.focus();
  };
  const card = (title: string, text: string, ...buttons: HTMLElement[]) =>
    h("div", { className: "same-key", role: "note", "data-key": "update" }, icon("info"), h("div", { className: "grow" }, h("strong", {}, title), h("small", {}, text)), ...buttons);
  if (!settings.updates) {
    const reply = (yes: boolean, label: string) => h("button", { type: "button", onclick: () => { void agree(yes).catch(fail); leave(); } }, label);
    return card(tr("Vuoi sapere quando esce una versione nuova?"),
      tr("È utile soprattutto quando si corregge un problema di sicurezza. Con un sì, una volta al giorno Shellhen chiede a GitHub qual è l'ultima versione, senza dire nulla di te o dei tuoi server. Come ogni sito, GitHub vede l'indirizzo della tua rete. Con un no non parte niente."),
      reply(false, tr("No, grazie")), reply(true, tr("Sì, avvisami")));
  }
  const news = updateNews();
  if (!news || localStorage.updateHidden === news.version) return null;
  return card(tr`È uscita la versione ${news.version}`, tr("Leggi cosa cambia e decidi tu quando aggiornare."),
    h("button", { type: "button", onclick: () => showNews(news) }, tr("Cosa cambia")),
    iconButton("close", tr("Non ora"), () => { localStorage.updateHidden = news.version; leave(); }));
}
