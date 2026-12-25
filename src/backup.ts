// Copie di sicurezza: file danneggiati, versioni precedenti, tutto in un file.
import { invoke } from "@tauri-apps/api/core";
import { open, save } from "@tauri-apps/plugin-dialog";
import { applyLanguage } from "./preferences";
import { loadRecipes } from "./recipes";
import { loadUsage, reload } from "./sessions";
import { flushSettings, loadSettings, settings, type Settings } from "./settings";
import { loadRecordings } from "./tape";
import { applySettings } from "./terminal";
import { confirm, dialog, fail, toast } from "./ui";
import { locale, tr } from "./i18n";
// Per ultimo: caricato prima di "sessions" fermerebbe l'avvio, perché i moduli si richiamano a vicenda.
import { reloadPage } from "./closing";

type Kind = "sessions" | "identities" | "recipes" | "settings";
interface Version { at: number; count: number }
export interface Diff {
  added: string[]; changed: string[]; removed: string[];
  /** Comandi che un'importazione farebbe partire a ogni connessione. */
  runs: { name: string; kind: "start" | "vars" | "proxy"; command: string }[];
}

export const KINDS: Record<Kind, string> = { sessions: tr("Connessioni"), identities: tr("Identità"), recipes: tr("Ricette"), settings: tr("Impostazioni") };
const PARTS: Record<string, string> = { ...KINDS, recordings: tr("Registrazioni") };
/** Tutte le voci: una mancante mostrerebbe un nome interno a chi deve decidere. */
const SETTING: Record<keyof Settings, string> = {
  language: tr("Lingua"), fontSize: tr("Dimensione del testo"), fontFamily: tr("Carattere del terminale"), theme: tr("Tema dell'app"),
  scheme: tr("Colori del terminale"), scrollback: tr("Righe conservate per terminale"), cursor: tr("Cursore"),
  copyOnSelect: tr("Copia appena selezioni il testo"), reconnect: tr("Riconnetti da solo se cade la linea"),
  links: tr("Apri i collegamenti ssh:// e sftp://"), updates: tr("Avvisami quando esce una versione nuova"), keepMeta: tr("Conserva date e permessi dei file"), maxSpeed: tr("Velocità massima dei trasferimenti"),
  shell: tr("Shell dei terminali locali"), shellArgs: tr("Argomenti della shell"), shellDir: tr("Cartella iniziale"),
  highlight: tr("Evidenzia nel terminale"), words: tr("Parole da evidenziare"), images: tr("Mostra le immagini"), follow: tr("Segui il terminale"),
  layouts: tr("Disposizioni"), custom: tr("Schemi importati"), keys: tr("Scorciatoie"), optionMeta: tr("Tasto Option come Meta"),
  rightClick: tr("Tasto destro"), middleClick: tr("Tasto centrale"), bell: tr("Campanello"), confirmPaste: tr("Chiedi conferma prima di incollare più righe"),
  serverClipboard: tr("I programmi del server possono copiare nei tuoi appunti"), clipboardHosts: tr("Permessi per gli appunti"),
  folders: tr("Valori delle cartelle"), linkConfig: tr("Collegamento a ~/.ssh/config"),
  logFolders: tr("Cartelle da registrare"), logDir: tr("Cartella dei registri"), logName: tr("Nome dei file"), logDays: tr("Conserva i registri"),
  editor: tr("Editor per i file dei server"), accent: tr("Colore principale"), memory: tr("Memoria dei comandi"), screenReader: tr("Modalità per lettori di schermo"),
  versions: tr("Versioni precedenti dei file dei server"), versionsCount: tr("Versioni per file"), versionsDays: tr("Durata delle versioni"), versionsMb: tr("Spazio per le versioni"),
  history: tr("Cronologia dei comandi"), historyAll: tr("Connessioni della cronologia"), historyFolders: tr("Cartelle della cronologia"), historyDays: tr("Durata della cronologia"), historyResult: tr("Esito dei comandi nella cronologia"),
};

const when = (v: Version, kind: Kind) => {
  const date = new Date(v.at).toLocaleString(locale, { dateStyle: "medium", timeStyle: "short" });
  return kind === "settings" ? date : tr`${date}, elementi: ${v.count}`;
};

/** Le differenze in parole; vuoto se non cambia nulla. */
export function describe(d: Diff, name: string): string {
  const list = (names: string[]) => {
    const all = name === "settings" ? names.map((n) => SETTING[n as keyof Settings] ?? n) : names;
    return all.slice(0, 10).join(", ") + (all.length > 10 ? tr` e altri ${all.length - 10}` : "");
  };
  return [
    d.added.length && tr`Si aggiungono (${d.added.length}): ${list(d.added)}`,
    d.changed.length && tr`Cambiano (${d.changed.length}): ${list(d.changed)}`,
    d.removed.length && tr`Vengono tolti (${d.removed.length}): ${list(d.removed)}`,
  ].filter(Boolean).join("\n");
}

/** I comandi per intero: chi importa deve poterli leggere prima. */
const commands = (d: Diff) => d.runs.map((r) => {
  const name = r.name.replace(/\s+/g, " ");
  const where = { start: tr`${name}, sul server appena connessi:`, vars: tr`${name}, variabili per la shell del server:`, proxy: tr`${name}, su questo computer per connettersi:` };
  return `${where[r.kind]}\n${r.command}`;
});

/** Rilegge tutto dopo un ripristino o un'importazione. */
export async function refresh() {
  const { language, links } = settings;
  await Promise.all([reload(), loadRecipes(), loadUsage(), loadRecordings(), loadSettings()]);
  dispatchEvent(new Event("recordings"));
  // Il sistema passa i collegamenti solo se glielo si dice: se non riesce, l'interruttore resta com'era.
  if (settings.links !== links) await invoke("links_enable", { on: settings.links }).catch((e) => { settings.links = links; fail(e); });
  applySettings();
  if (settings.language !== language) await applyLanguage();
}

/** All'avvio: per ogni file illeggibile propone l'ultima copia buona. */
export async function checkBackups() {
  for (const { name, last } of await invoke<{ name: Kind; last: Version | null }[]>("backup_check")) {
    const title = tr`File danneggiato o mancante: ${KINDS[name]}`;
    if (!last) {
      await dialog({ title, message: tr("Non c'è ancora una copia di sicurezza. Il file resta dov'è, nella cartella dei dati di Shellhen, e non viene sovrascritto."), cancel: tr("Chiudi") });
      continue;
    }
    const message = tr`L'ultima copia buona è questa: ${when(last, name)}. Il file danneggiato non viene eliminato: resta accanto, con un altro nome.`;
    if (!(await confirm(title, message, tr("Recupera la copia"), false))) continue;
    await invoke("backup_restore", { name, at: last.at });
    if (name !== "settings" || (await reloadPage())) continue;
    // Quelle in uso, al primo salvataggio, coprirebbero la copia appena recuperata.
    await loadSettings();
    applySettings();
  }
}

export async function openVersions(kind: Kind) {
  await flushSettings();
  const versions = await invoke<Version[]>("backup_list", { name: kind });
  if (!versions.length) return toast(tr("Non ci sono ancora versioni precedenti"));
  const r = await dialog({
    title: tr`Versioni precedenti: ${KINDS[kind]}`,
    ok: tr("Vedi che cosa cambia"),
    fields: [{ name: "at", label: tr("Versione"), type: "select", value: String(versions[0].at), options: versions.map((v) => [String(v.at), when(v, kind)]) }],
  });
  if (!r) return;
  const at = +r.at;
  const notes = [describe(await invoke<Diff>("backup_preview", { name: kind, at }), kind)];
  if (kind === "sessions") notes.push(tr("Le password eliminate insieme a una connessione non tornano: andranno scritte di nuovo."));
  if (kind === "sessions" || kind === "settings") notes.push(tr("Alle connessioni che tornano a un altro indirizzo, jump host o proxy si toglie la password salvata: era per quello di adesso."));
  notes.push(tr("La situazione di adesso resta tra le versioni precedenti."));
  if (!(await confirm(tr("Tornare a questa versione?"), notes.join("\n\n"), tr("Torna a questa versione"), false))) return;
  await invoke("backup_restore", { name: kind, at });
  await refresh();
  toast(tr("Versione ripristinata"));
}

const JSON_FILE = [{ name: "JSON", extensions: ["json"] }];

export async function exportAll() {
  await flushSettings();
  const path = await save({ title: tr("Esporta tutto"), defaultPath: "shellhen.json", filters: JSON_FILE });
  if (!path) return;
  await invoke("export_all", { path });
  toast(tr("Esportato tutto in un file. Password e chiavi SSH non sono incluse."));
}

export async function importAll() {
  await flushSettings();
  const path = await open({ title: tr("Importa tutto"), filters: JSON_FILE });
  if (!path) return;
  const parts = await invoke<Record<string, Diff>>("import_preview", { path });
  const text = Object.keys(PARTS).flatMap((k) => {
    const d = parts[k] && describe(parts[k], k);
    return d ? [`${PARTS[k]}\n${d}`] : [];
  });
  if (!text.length) return toast(tr("Il file non contiene nulla di nuovo"));
  const runs = Object.values(parts).flatMap(commands);
  if (runs.length) text.push([tr("Comandi che partono da soli. Importa solo se li riconosci:"), ...runs].join("\n\n"));
  text.push(tr("Shell, editor, collegamenti ssh://, conferma prima di incollare, permessi sugli appunti, cronologia dei comandi e durata di ciò che si conserva restano quelli di questo computer. Il file non accende cronologia e registri e non spegne le versioni dei file, nemmeno per una sola connessione. I tunnel nuovi non si avviano da soli e le ricette nuove si controllano la prima volta."));
  text.push(tr("Dal file non si accendono inoltro dell'agent, finestre X11, metodi vecchi, un altro agent SSH, appunti condivisi e programma esterno per i Desktop remoti: se ti servono li scegli tu. Una connessione che qui è in produzione ci resta."));
  text.push(tr("Le connessioni nuove, e quelle a cui il file cambia indirizzo, jump host o proxy, non usano identità e password di questo computer: se vuoi, le scegli dopo in Modifica, Accesso."));
  if (!(await confirm(tr("Importare questi dati?"), [...text, tr("Le password non sono nel file: andranno scritte alla prima connessione.")].join("\n\n"), tr("Importa"), false))) return;
  await invoke("import_all", { path });
  await refresh();
  toast(tr("Importazione completata"));
}
