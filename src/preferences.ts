// Pagina delle impostazioni: ogni scelta vale subito e si vede nell'anteprima.
import { getVersion } from "@tauri-apps/api/app";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import type { ITheme } from "@xterm/xterm";
import { bytes, explain, isMac } from "./api";
import { exportAll, importAll, KINDS, openVersions } from "./backup";
import { flushDiary } from "./remember";
import { ai, deleteModel, downloadModel, pace, pauseModel, speed, unfit } from "./ai";
import { colorTools } from "./colors";
import { shortcutList } from "./keyboard";
import { wordList } from "./words";
import { shown } from "./shortcuts";
import { ACCENTS, allSchemes, DEFAULT_SETTINGS, flushSettings, isLight, lightTerminal, SCHEMES, settings, terminalFont, terminalTheme, type Settings } from "./settings";
import { openReport } from "./report";
import { agree, showNews, updateNews, updateState } from "./updates";
import { askHelp } from "./trouble";
import { loadShells, sameShell, shellName, shells } from "./shells";
import { applySettings, openView, type View } from "./terminal";
import { folders } from "./sessions";
import { openLicenses } from "./tools";
import { confirm, fail, h, icon, toast, type IconName } from "./ui";
import { vaultRows } from "./secrets";
import { LANGUAGES, locale, tr } from "./i18n";
// Per ultimo: caricato prima di "sessions" fermerebbe l'avvio, perché i moduli si richiamano a vicenda.
import { reloadPage } from "./closing";

type Key = keyof Settings;
const set = <K extends Key>(k: K, v: Settings[K]) => {
  settings[k] = v;
  applySettings();
};

/** Caratteri a larghezza fissa presenti sul computer, riconosciuti dalla misura del testo. */
function installedFonts() {
  const names = ["JetBrains Mono", "SF Mono", "Menlo", "Monaco", "Fira Code", "Cascadia Code", "Cascadia Mono", "Consolas", "Source Code Pro",
    "Hack", "IBM Plex Mono", "Ubuntu Mono", "DejaVu Sans Mono", "Iosevka", "Courier New", "Andale Mono"];
  const c = document.createElement("canvas").getContext("2d");
  if (!c) return [];
  const width = (f: string) => { c.font = `40px ${f}`; return c.measureText("mmWli10@#").width; };
  const base = width("serif");
  return names.filter((n) => width(`"${n}", serif`) !== base);
}

/** I testi si leggono all'avvio: serve ricaricare la pagina. */
export async function applyLanguage() {
  await flushSettings();
  sessionStorage.settings = "1";
  if (await reloadPage()) return;
  sessionStorage.removeItem("settings");
  toast(tr("La nuova lingua sarà attiva al prossimo avvio."));
}

/** Pagina e aggiornamento dei controlli quando un valore cambia altrove. */
function page(): View {
  let find: HTMLInputElement | undefined;
  const refresh: (() => void)[] = [];
  const watch = (f: () => void) => { refresh.push(f); f(); };

  // ---- anteprima ----
  const preview = h("div", { className: "preview", "aria-hidden": "true" });
  watch(() => {
    const t = terminalTheme();
    const s = (color: keyof ITheme, text: string, bold = false) => {
      const e = h("span", {}, text);
      e.style.color = t[color] as string;
      if (bold) e.style.fontWeight = "700";
      return e;
    };
    const cur = h("span", { className: `cur is-${settings.cursor}` }, "\u00a0");
    cur.style.setProperty("--cur", t.cursor!);
    const prompt = () => [s("green", "anna@web", true), ":", s("blue", "~/api"), "$ "];
    const stamp = settings.memory && h("em", {}, h("b", {}, tr("1 riga cambiata")), (0.4).toLocaleString(locale) + " s");
    const screen = h("pre", {},
      h("div", {}, ...prompt(), "docker compose ps", stamp),
      h("div", {}, s("brightBlack", "NAME      STATUS       PORTS")),
      h("div", {}, "web       ", s("green", "healthy"), "      8080"),
      h("div", {}, "worker    ", s("yellow", "restarting"), "   -"),
      h("div", {}, "db        ", s("red", "exited (1)"), "   -"),
      h("div", {}, ...prompt(), cur));
    Object.assign(screen.style, { background: t.background, color: t.foreground, fontFamily: terminalFont(), fontSize: `${settings.fontSize}px` });
    preview.classList.toggle("paper", lightTerminal());
    preview.replaceChildren(h("div", { className: "chrome" }, h("i"), h("i"), h("i"), h("span", {}, "web")), screen);
  });

  // ---- controlli ----
  const row = (title: string, text: string, control: HTMLElement, wide = false) => {
    const label = control.matches("input, select") ? "label" : "div";
    return h(label, { className: wide ? "opt wide" : "opt" }, h("span", { className: "about" }, h("strong", {}, title), text && h("small", {}, text)), control);
  };
  const toggle = (k: "copyOnSelect" | "reconnect" | "memory" | "confirmPaste" | "serverClipboard" | "keepMeta" | "versions" | "images" | "screenReader" | "history" | "historyResult") => {
    const i = h("input", { type: "checkbox", className: "switch", role: "switch", onchange: () => set(k, i.checked) });
    watch(() => { i.checked = settings[k]; });
    return i;
  };
  /** Prima il sistema: se rifiuta, l'interruttore torna com'era. */
  const outside = h("input", { type: "checkbox", className: "switch", role: "switch", onchange: () => {
    const on = outside.checked;
    void invoke("links_enable", { on }).then(() => set("links", on)).catch((e) => { outside.checked = !on; fail(e); });
  } });
  watch(() => { outside.checked = settings.links; });
  /** Scelta tra schede illustrate: pulsanti di opzione veri, usabili da tastiera. */
  const cards = <K extends "theme" | "scheme" | "cursor" | "accent">(k: K, name: string, list: () => [string, string, HTMLElement][], cls: string, version: () => unknown = () => 0) => {
    const box = h("div", { className: `cards ${cls}`, role: "radiogroup", "aria-label": name });
    let drawn: unknown;
    watch(() => {
      if (drawn !== version()) {
        drawn = version();
        box.replaceChildren(...list().map(([value, text, art]) =>
          h("label", { title: text }, h("input", { type: "radio", name: `set-${k}`, value, onchange: () => set(k, value as Settings[K]) }), art, h("span", {}, text))));
      }
      for (const i of box.querySelectorAll("input")) i.checked = i.value === settings[k];
    });
    return box;
  };
  const select = (value: () => string, options: [string, string][], change: (v: string) => void) => {
    const i = h("select", {}, ...options.map(([v, t]) => h("option", { value: v }, t)));
    i.onchange = () => change(i.value);
    watch(() => { i.value = value(); });
    return i;
  };

  const mini = (kind: string) => h("div", { className: `mini ${kind}` }, h("i"), h("div", {}, h("b"), h("b"), h("b")));
  const swatch = (t: ITheme) => {
    const e = h("div", { className: "swatch" }, h("code", {}, "~ $"),
      h("div", {}, ...(["red", "yellow", "green", "cyan", "blue", "magenta"] as const).map((c) => {
        const d = h("i");
        d.style.background = t[c]!;
        return d;
      })));
    e.style.background = t.background!;
    e.style.color = t.foreground!;
    return e;
  };
  const autoSwatch = h("div", {});
  watch(() => autoSwatch.replaceChildren(swatch((isLight() ? SCHEMES.giorno : SCHEMES.notte).theme)));

  const size = h("output", {});
  const range = h("input", { type: "range", min: "8", max: "32", step: "1", "aria-label": tr("Dimensione del testo"), oninput: () => set("fontSize", +range.value) });
  watch(() => {
    range.value = String(settings.fontSize);
    range.style.setProperty("--fill", `${((settings.fontSize - 8) / 24) * 100}%`);
    size.textContent = `${settings.fontSize} px`;
  });

  // Si sceglie tra quelli installati; "Altro" serve per un nome non riconosciuto.
  const fonts = installedFonts();
  let custom = !!settings.fontFamily && !fonts.includes(settings.fontFamily);
  const font = h("select", { "aria-label": tr("Carattere del terminale") }, h("option", { value: "" }, tr("Predefinito")),
    ...fonts.map((f) => h("option", { value: f }, f)), h("option", { value: "*" }, tr("Altro…")));
  const fontName = h("input", { placeholder: tr("Nome del carattere"), "aria-label": tr("Nome del carattere"), onchange: () => set("fontFamily", fontName.value.trim()) });
  font.onchange = () => {
    custom = font.value === "*";
    set("fontFamily", custom ? "" : font.value);
    if (custom) fontName.focus();
  };
  watch(() => {
    if (settings.fontFamily) custom = !fonts.includes(settings.fontFamily);
    font.value = custom ? "*" : settings.fontFamily;
    fontName.hidden = !custom;
    if (document.activeElement !== fontName) fontName.value = settings.fontFamily;
  });

  const editor = h("input", {
    "aria-label": tr("Editor per i file dei server"),
    placeholder: isMac ? "TextEdit" : navigator.userAgent.includes("Windows") ? tr("Blocco note") : tr("Obbligatorio su Linux, es. /usr/bin/gedit"),
    onchange: () => set("editor", editor.value.trim()),
  });
  watch(() => { if (document.activeElement !== editor) editor.value = settings.editor; });
  const browse = async () => {
    const p = await open({ title: tr("Scegli l'editor"), defaultPath: isMac ? "/Applications" : undefined });
    if (typeof p === "string") set("editor", p);
  };

  // ---- evidenziazione ----
  const marked = h("div", { className: "chips" }, ...([["error", tr("Errori")], ["warning", tr("Avvisi")], ["ip", tr("Indirizzi IP")], ["date", tr("Date e ore")]] as const).map(([k, text]) => {
    const chip = h("button", { type: "button", className: "chip", onclick: () => set("highlight", settings.highlight.includes(k) ? settings.highlight.filter((x) => x !== k) : [...settings.highlight, k]) }, text);
    watch(() => chip.setAttribute("aria-pressed", String(settings.highlight.includes(k))));
    return chip;
  }));
  const words = wordList("", applySettings);
  watch(words.reload);

  // ---- registri automatici ----
  const folderChips = (k: "logFolders" | "historyFolders") => {
    const box = h("div", { className: "chips" });
    watch(() => {
      // "Clienti/Acme" si può accendere anche dalla cartella che la contiene.
      const all = folders().flatMap((f) => f.split("/").map((_, i, a) => a.slice(0, i + 1).join("/")));
      box.replaceChildren(...[...new Set([...all, ...settings[k]])].sort((a, b) => a.localeCompare(b)).map((f) => {
        const on = settings[k].includes(f);
        const chip = h("button", { type: "button", className: "chip", "aria-pressed": String(on), onclick: () => {
          set(k, on ? settings[k].filter((x) => x !== f) : [...settings[k], f]);
          [...box.querySelectorAll("button")].find((b) => b.textContent === f)?.focus();
        } }, f);
        return chip;
      }));
      if (!box.childElementCount) box.append(h("small", {}, tr("Nessuna cartella nel catalogo")));
    });
    return box;
  };
  const logged = folderChips("logFolders");
  const logDir = h("small", { className: "name" });
  watch(() => { logDir.textContent = logDir.title = settings.logDir || tr("Tra i dati di Shellhen"); });
  const pickDir = async () => {
    const p = await open({ title: tr("Cartella dei registri"), directory: true, defaultPath: settings.logDir || undefined });
    if (typeof p === "string") set("logDir", p);
  };
  const logName = h("input", { "aria-label": tr("Nome dei file"), placeholder: tr("{nome} {data} {ora}"), onchange: () => set("logName", logName.value.trim()) });
  watch(() => { if (document.activeElement !== logName) logName.value = settings.logName; });

  /** Ciò che resta fuori da un limite più stretto si elimina subito: prima si chiede. */
  const stricter = async (box: HTMLSelectElement, k: "historyDays" | "versionsCount" | "versionsDays" | "versionsMb", any: () => Promise<boolean>, usage: () => Promise<void>) => {
    const to = +box.value;
    const back = () => { box.value = String(settings[k]); };
    // Zero vuol dire per sempre.
    const less = (to || Infinity) < (settings[k] || Infinity);
    try {
      if (less && (await any())) {
        // Intanto vale ancora il limite di prima.
        back();
        if (!(await confirm(tr("Conservare di meno?"), tr("Ciò che supera il nuovo limite viene eliminato subito. Non si può recuperare."), tr("Elimina il resto")))) return;
      }
    } catch (e) { back(); throw e; }
    set(k, to);
    await usage();
  };

  // ---- versioni dei file ----
  const pastInfo = h("small", { role: "status" });
  /** Prima si salvano i limiti: il motore li legge dal file e li applica. */
  const pastUsage = async () => {
    await flushSettings();
    const [n, size] = await invoke<[number, number]>("past_usage").catch((e) => {
      pastInfo.textContent = explain(e);
      pastClear.disabled = false;
      throw e;
    });
    pastInfo.textContent = n ? (n === 1 ? tr`1 versione, ${bytes(size)}` : tr`${n} versioni, ${bytes(size)}`) : tr("Nessuna versione");
    pastClear.disabled = !n;
  };
  const pastClear = h("button", { type: "button", disabled: true, onclick: () => void (async () => {
    if (!(await confirm(tr("Eliminare tutte le versioni?"), tr("Vale per i file di tutti i server. I file sui server non cambiano, ma non potrai più tornare indietro."), tr("Elimina")))) return;
    await invoke("past_clear");
    await pastUsage();
  })().catch(fail) }, tr("Elimina tutte…"));
  const limit = (k: "versionsCount" | "versionsDays" | "versionsMb", name: string, values: number[], text: (n: number) => string) => {
    const s = select(() => String(settings[k]), [...new Set([...values, settings[k]])].sort((a, b) => a - b).map((n) => [String(n), text(n)]), () => void stricter(s, k, async () => (await invoke<[number, number]>("past_usage"))[0] > 0, pastUsage).catch(fail));
    s.setAttribute("aria-label", name);
    return s;
  };
  const pastLimits = h("div", { className: "limits" }, h("div", { className: "picker" },
    limit("versionsCount", tr("Versioni per file"), [5, 20, 50, 100], (n) => tr`${n} per file`),
    limit("versionsDays", tr("Durata delle versioni"), [7, 30, 90, 365], (n) => tr`${n} giorni`),
    limit("versionsMb", tr("Spazio per le versioni"), [50, 200, 1000, 5000], (n) => bytes(n * 1024 * 1024))));
  void pastUsage().catch(fail);

  // ---- cronologia dei comandi ----
  const whose = h("div", { className: "limits" }, select(() => (settings.historyAll ? "all" : "some"), [["all", tr("Tutte")], ["some", tr("Solo queste cartelle")]], (v) => set("historyAll", v === "all")));
  whose.querySelector("select")!.setAttribute("aria-label", tr("Connessioni della cronologia"));
  const remembering = folderChips("historyFolders");
  whose.append(remembering);
  watch(() => { remembering.hidden = settings.historyAll; });
  const kept = h("small", { role: "status" });
  /** Prima si salva la durata: il motore la legge dal file e la applica. */
  const historyUsage = async () => {
    await flushDiary();
    await flushSettings();
    const size = await invoke<number>("history_usage").catch((e) => {
      // Non si sa che cosa c'è: si può comunque eliminare.
      kept.textContent = explain(e);
      historyClear.disabled = false;
      throw e;
    });
    kept.textContent = size ? tr`Occupa ${bytes(size)}` : tr("Nessun comando conservato");
    historyClear.disabled = !size;
  };
  const historyClear = h("button", { type: "button", disabled: true, onclick: () => void (async () => {
    if (!(await confirm(tr("Eliminare tutta la cronologia?"), tr("Non si può recuperare. Sul server non cambia nulla."), tr("Elimina")))) return;
    await invoke("history_forget", { what: { kind: "all" } });
    await historyUsage();
  })().catch(fail) }, tr("Elimina tutta…"));
  void historyUsage().catch(fail);
  const historyLimit = select(() => String(settings.historyDays), [...new Set([30, 90, 365, 0, settings.historyDays])].map((n): [string, string] => [String(n), n ? tr`${n} giorni` : tr("Per sempre")]),
    () => void stricter(historyLimit, "historyDays", async () => { await flushDiary(); return (await invoke<number>("history_usage")) > 0; }, historyUsage).catch(fail));

  // ---- shell locale ----
  const shell = h("select", { "aria-label": tr("Shell dei terminali locali"), onchange: () => { set("shell", shell.value ? JSON.parse(shell.value) : null); set("shellArgs", ""); } });
  const paintShell = () => {
    // Quella scelta resta in elenco anche se non c'è più.
    const all = settings.shell && !shells.some((s) => sameShell(s, settings.shell)) ? [settings.shell, ...shells] : shells;
    shell.replaceChildren(h("option", { value: "" }, tr("Quella del sistema")), ...all.map((s) => h("option", { value: JSON.stringify(s) }, shellName(s))));
    shell.selectedIndex = 1 + all.findIndex((s) => sameShell(s, settings.shell));
  };
  const shellArgs = h("input", { "aria-label": tr("Argomenti della shell"), onchange: () => set("shellArgs", shellArgs.value.trim()) });
  const shellDir = h("input", { "aria-label": tr("Cartella iniziale"), placeholder: tr("La tua cartella"), onchange: () => set("shellDir", shellDir.value.trim()) });
  watch(() => {
    paintShell();
    shellArgs.disabled = !settings.shell;
    shellArgs.placeholder = settings.shell ? settings.shell.args.join(" ") || tr("Nessuno") : tr("Scegli prima la shell");
    if (document.activeElement !== shellArgs) shellArgs.value = settings.shellArgs;
    if (document.activeElement !== shellDir) shellDir.value = settings.shellDir;
  });
  void loadShells().then(paintShell).catch(fail);
  const browseDir = async () => {
    const p = await open({ title: tr("Cartella iniziale"), directory: true });
    if (typeof p === "string") set("shellDir", p);
  };

  const lines = [...new Set([1000, 10000, 50000, 200000, settings.scrollback])].sort((a, b) => a - b);
  const language = (v: string) => {
    set("language", v);
    void applyLanguage().catch(fail);
  };

  // Ridisegnato l'elenco, la ricerca in cima alla pagina va applicata di nuovo.
  const shortcuts = shortcutList(() => { if (find?.value) search(); });
  watch(shortcuts.reload);
  const colors = colorTools(() => { const s = allSchemes().find(([id]) => id === settings.scheme); return s ? (s[2] ? s[1].name : tr(s[1].name)) : tr("Automatico"); });
  watch(colors.reload);
  const forget = h("button", { type: "button", onclick: () => set("clipboardHosts", {}) });
  watch(() => {
    const n = Object.keys(settings.clipboardHosts).length;
    forget.hidden = !n;
    forget.textContent = n === 1 ? tr("Dimentica 1 risposta") : tr`Dimentica ${n} risposte`;
  });

  const version = h("small", {});
  void getVersion().then((v) => { version.textContent = tr`Versione ${v}`; }).catch(() => {});
  const reset = async () => {
    if (!(await confirm(tr("Ripristinare le impostazioni?"), tr("Tornano ai valori iniziali aspetto, terminale, scorciatoie ed editor. Connessioni, password, schemi importati, parole evidenziate, disposizioni, registri automatici e cronologia non cambiano."), tr("Ripristina")))) return;
    if (settings.links) await invoke("links_enable", { on: false });
    // La lingua resta: cambiarla qui sorprenderebbe e richiederebbe un riavvio.
    // Gli schemi importati sono della persona; registri, cronologia e versioni, chi li ha accesi o spenti di proposito non deve ritrovarli cambiati.
    const { language, custom, words, layouts, logFolders, logDir, logName, logDays, history, historyAll, historyFolders, historyDays, historyResult, versions, versionsCount, versionsDays, versionsMb, folders, linkConfig, updates } = settings;
    Object.assign(settings, DEFAULT_SETTINGS, { language, custom, words, layouts, logFolders, logDir, logName, logDays, history, historyAll, historyFolders, historyDays, historyResult, versions, versionsCount, versionsDays, versionsMb, folders, linkConfig, updates });
    applySettings();
  };

  // ---- versioni nuove ----
  const told = h("input", { type: "checkbox", className: "switch", role: "switch", onchange: () => void agree(told.checked).catch(fail) });
  const updates = h("small", { role: "status" });
  const whatsNew = h("button", { type: "button", onclick: () => { const n = updateNews(); if (n) showNews(n); } }, tr("Cosa cambia"));
  const latest = row(tr("Ultima versione"), "", h("span", { className: "inline" }, updates, whatsNew));
  const paintUpdates = () => { told.checked = settings.updates === "yes"; updates.textContent = updateState(); latest.hidden = !updates.textContent; whatsNew.hidden = !updateNews(); };
  watch(paintUpdates);
  addEventListener("updates", paintUpdates);

  // ---- AI ----
  const model = h("div", { className: "model" });
  const paintAi = () => {
    const act = (label: string, run: () => unknown, cls = "") => h("button", { type: "button", className: cls, onclick: () => void (async () => run())().catch(fail) }, label);
    const { phase, have, total } = ai;
    const left = speed > 0 ? (total - have) / speed : 0;
    const bar = h("i");
    bar.style.width = `${(have / Math.max(1, total)) * 100}%`;
    const amount = tr`${bytes(have)} di ${bytes(total)}`;
    const drop = async () => {
      if (await confirm(tr("Eliminare il modello?"), tr`Liberi ${bytes(have)}. Le guide già scritte restano; per scriverne altre o avere spiegazioni dovrai scaricarlo di nuovo.`, tr("Elimina"))) await deleteModel();
    };
    const [state, note, ...buttons]: [string, string, ...(HTMLElement | false)[]] =
      phase === "unsupported" ? [tr("Non disponibile su questo computer"), unfit()]
      : phase === "absent" ? [tr("Da scaricare"), [tr`${bytes(total)}, una volta sola. Consigliati 16 GB di memoria, minimo 8.`, pace()].filter(Boolean).join(" "), act(tr("Scarica il modello"), downloadModel, "primary")]
      : phase === "loading" ? [tr("Scaricamento in corso"), [amount, speed > 0 && `${bytes(speed)}/s`, left > 0 && (left < 90 ? tr("meno di due minuti") : tr`circa ${Math.round(left / 60)} minuti`)].filter(Boolean).join(", "), act(tr("Pausa"), pauseModel)]
      : phase === "paused" ? [tr("In pausa"), amount, act(tr("Elimina"), drop), act(tr("Riprendi"), downloadModel, "primary")]
      : phase === "checking" ? [tr("Controllo che il file sia integro"), tr("Pochi secondi")]
      : [tr("Pronto"), tr`Occupa ${bytes(have)}. Si accende solo quando scrivi una guida o chiedi una spiegazione, poi libera la memoria.`, act(tr("Elimina"), drop)];
    model.dataset.phase = phase;
    model.replaceChildren(
      h("div", { className: "ticket", "data-tone": phase === "ready" ? "green" : "violet" }, h("span", { className: "badge" }, icon("spark")),
        h("div", { className: "grow" }, h("strong", {}, `Gemma 4 E2B: ${state}`), h("small", { role: "status" }, note)), ...buttons),
      ...(["loading", "paused", "checking"].includes(phase) ? [h("div", { className: "meter" }, bar)] : []));
  };
  paintAi();
  addEventListener("ai", paintAi);

  const fastest = h("input", { type: "number", min: "0", step: "1", onchange: () => {
    set("maxSpeed", Math.min(10_000_000, Math.max(0, Math.round(+fastest.value) || 0)));
    void invoke("transfer_speed", { max: settings.maxSpeed * 1024 }).catch(fail);
  } });
  watch(() => { fastest.value = String(settings.maxSpeed); });

  const safe = vaultRows(row);

  // ---- sezioni ----
  const section = (id: string, name: IconName, title: string, ...rows: HTMLElement[]) => ({ id, name, title, el: h("section", { id: `set-${id}` }, h("h2", {}, title), h("div", { className: "group" }, ...rows)) });
  const sections = [
    section("look", "look", tr("Aspetto"),
      row(tr("Tema dell'app"), "", cards("theme", tr("Tema dell'app"), () => [["dark", tr("Scuro"), mini("dark")], ["light", tr("Chiaro"), mini("light")], ["system", tr("Come il sistema"), mini("both")]], "themes"), true),
      row(tr("Colore principale"), tr("Pulsanti, scheda attiva e selezione"), cards("accent", tr("Colore principale"), () => Object.entries(ACCENTS).map(([k, a]) => {
        const dot = h("i", { className: "dot" });
        dot.style.background = a.colors[0];
        return [k, tr(a.name), dot];
      }), "dots")),
      row(tr("Lingua"), "", select(() => settings.language, [["system", tr("Come il sistema")], ...LANGUAGES], language))),
    section("term", "term", tr("Terminale"),
      row(tr("Colori del terminale"), tr("Ogni connessione può averne di suoi: Modifica, poi Avanzate"), h("div", { className: "scheme-box" }, cards("scheme", tr("Colori del terminale"), () => [["auto", tr("Automatico"), autoSwatch],
        ...allSchemes().map(([k, s, own]): [string, string, HTMLElement] => [k, own ? s.name : tr(s.name), swatch(s.theme)])], "schemes", () => settings.custom), colors.el), true),
      row(tr("Dimensione del testo"), "", h("div", { className: "sized" }, h("small", {}, "A"), range, h("span", { className: "large" }, "A"), size)),
      row(tr("Carattere del terminale"), tr("Quelli a larghezza fissa trovati su questo computer"), h("div", { className: "fonts" }, font, fontName)),
      row(tr("Cursore"), "", cards("cursor", tr("Cursore"), () => (["block", "bar", "underline"] as const).map((c, i) =>
        [c, [tr("Blocco"), tr("Barra"), tr("Sottolineatura")][i], h("div", { className: "try" }, "ls", h("span", { className: `cur is-${c}` }, "\u00a0"))]), "cursors")),
      row(tr("Memoria dei comandi"), tr("Mostra la durata di ogni comando e, quando lo rilanci, cosa è cambiato. Resta solo in memoria, finché il terminale è aperto."), toggle("memory")),
      row(tr("Evidenzia nel terminale"), tr("Colora ciò che conta mentre leggi. Il testo copiato e le registrazioni restano uguali, e i programmi a tutto schermo non cambiano."), marked, true),
      row(tr("Parole da evidenziare"), tr("Valgono per tutti i terminali. Per una sola connessione: tasto destro nel terminale, Evidenzia parole."), words.el, true),
      row(tr("Mostra le immagini"), tr("Quelle che alcuni programmi disegnano nel terminale. Al massimo 64 MB per terminale: le più vecchie lasciano il posto."), toggle("images")),
      row(tr("Modalità per lettori di schermo"), tr`Il terminale legge ad alta voce ciò che appare, con VoiceOver, NVDA o Orca. Con ${shown("zone") || "—"} esci dal terminale e passi alla zona successiva.`, toggle("screenReader")),
      row(tr("Shell dei terminali locali"), tr("Per usarne un'altra una volta sola, premi i tre puntini accanto a \"Terminale locale\"."), shell),
      row(tr("Argomenti della shell"), tr("Al posto di quelli normali. Usa le virgolette se contengono spazi."), shellArgs),
      row(tr("Cartella iniziale"), tr("Dove si aprono i terminali locali"), h("div", { className: "picker" }, shellDir, h("button", { type: "button", onclick: () => void browseDir().catch(fail) }, tr("Sfoglia…")))),
      row(tr("Copia appena selezioni il testo"), "", toggle("copyOnSelect")),
      row(tr("Tasto destro"), tr("Con Maiusc si apre sempre il menu"), select(() => settings.rightClick, [["menu", tr("Apre il menu")], ["paste", tr("Incolla")]], (v) => set("rightClick", v as Settings["rightClick"]))),
      row(tr("Tasto centrale"), tr("Su Linux ci pensa già il sistema"), select(() => settings.middleClick, [["system", tr("Come il sistema")], ["paste", tr("Incolla la selezione")]], (v) => set("middleClick", v as Settings["middleClick"]))),
      row(tr("Chiedi conferma prima di incollare più righe"), tr("In Produzione la conferma c'è sempre"), toggle("confirmPaste")),
      ...(isMac ? [row(tr("Tasto Option come Meta"), tr("Per le scorciatoie di emacs e della shell. Con quel lato non scriverai più i caratteri speciali."),
        select(() => settings.optionMeta, [["no", tr("No")], ["left", tr("Solo sinistro")], ["right", tr("Solo destro")], ["both", tr("Entrambi")]], (v) => set("optionMeta", v as Settings["optionMeta"])))] : []),
      row(tr("Campanello"), tr("Quando un programma richiama l'attenzione"), select(() => settings.bell,
        [["none", tr("Niente")], ["flash", tr("Lampeggio")], ["sound", tr("Suono")], ["notify", tr("Avviso")]], (v) => set("bell", v as Settings["bell"]))),
      row(tr("I programmi del server possono copiare nei tuoi appunti"), tr("Per tmux e vim. Chiede il permesso la prima volta per ogni server; leggere i tuoi appunti non è mai permesso."), h("span", { className: "inline" }, forget, toggle("serverClipboard"))),
      row(tr("Righe conservate per terminale"), tr("Più righe occupano più memoria"), select(() => String(settings.scrollback), lines.map((n) => [String(n), n.toLocaleString(locale)]), (v) => set("scrollback", +v)))),
    section("conn", "cable", tr("Connessioni e file"),
      row(tr("Riconnetti da solo se cade la linea"), tr("Riprova fino a 8 volte, con attese sempre più lunghe"), toggle("reconnect")),
      row(tr("Conserva date e permessi dei file"), tr("Quando carichi, scarichi o sincronizzi. Un file sostituito sul server tiene i permessi che ha già."), toggle("keepMeta")),
      row(tr("Velocità massima dei trasferimenti"), tr("In KB al secondo, tutti insieme. 0 = nessun limite."), fastest),
      row(tr("Apri i collegamenti ssh:// e sftp://"), tr("Dai siti e dagli altri programmi. Vedi sempre l'indirizzo completo e decidi tu se connetterti."), outside),
      row(tr("Editor per i file dei server"), tr("Si apre quando modifichi un file remoto"), h("div", { className: "picker" }, editor, h("button", { type: "button", onclick: () => void browse().catch(fail) }, tr("Sfoglia…"))))),
    section("secrets", "shield", tr("Password e cassaforte"), ...safe.rows),
    section("backup", "history", tr("Copie di sicurezza"),
      row(tr("Versioni precedenti dei file dei server"), tr("Quando cambi un file da qui, la versione di prima resta su questo computer: cifrata, con la chiave insieme alle password salvate. Per una sola connessione: Modifica, Avanzate."), toggle("versions")),
      row(tr("Limiti delle versioni"), tr("Oltre il primo che si raggiunge se ne vanno le più vecchie. I file oltre 10 MB non si conservano."), pastLimits, true),
      row(tr("Versioni conservate"), tr("Per rivederle: tasto destro su un file, oppure il pulsante Versioni nell'editor."), h("span", { className: "inline" }, pastInfo, pastClear)),
      row(tr("Torna a una versione precedente"), tr("Si conservano le ultime 20 versioni e una al giorno per un mese. Prima di tornare indietro vedi che cosa cambia."),
        h("div", { className: "picker" }, ...(Object.keys(KINDS) as (keyof typeof KINDS)[]).map((k) => h("button", { type: "button", onclick: () => void openVersions(k).catch(fail) }, KINDS[k])))),
      row(tr("Esporta tutto"), tr("Connessioni, ricette, impostazioni e registrazioni in un solo file, per cambiare computer. Password e chiavi SSH non sono incluse."), h("button", { type: "button", onclick: () => void exportAll().catch(fail) }, tr("Esporta…"))),
      row(tr("Importa tutto"), tr("Da un file creato con Esporta tutto. Quello che hai già rimane."), h("button", { type: "button", onclick: () => void importAll().catch(fail) }, tr("Importa…"))),
      row(tr("Gli stessi dati su più computer"), tr("Un file cifrato in una cartella tua, su una chiavetta o su un tuo server. Nessun servizio in mezzo."), h("button", { type: "button", onclick: () => void import("./devices").then((m) => m.openDevices()).catch(fail) }, tr("Apri…"))),
      row(tr("Catalogo della squadra"), tr("Connessioni scritte da altri, in sola lettura: da un file, da Git, da un indirizzo o da un inventario Ansible."), h("button", { type: "button", onclick: () => void import("./team").then((m) => m.openTeam()).catch(fail) }, tr("Apri…")))),
    section("logs", "file", tr("Registri automatici"),
      row(tr("Cartelle da registrare"), tr("Ogni terminale aperto da queste cartelle scrive in un file di testo ciò che appare. Di base è spento. Per una sola connessione: Modifica, Avanzate."), logged, true),
      row(tr("Password e altri segreti"), tr("Quelli riconosciuti vengono coperti, ma nessuna regola li riconosce tutti. Ciò che scrivi senza vederlo, come una password, non finisce nel file."), h("span", {})),
      row(tr("Cartella dei registri"), "", h("div", { className: "log-dir" }, logDir, h("div", { className: "picker" },
        h("button", { type: "button", onclick: () => void pickDir().catch(fail) }, tr("Sfoglia…")),
        h("button", { type: "button", onclick: () => set("logDir", "") }, tr("Predefinito")),
        h("button", { type: "button", onclick: () => void invoke("log_folder", { dir: settings.logDir }).catch(fail) }, tr("Apri"))))),
      row(tr("Nome dei file"), tr("Puoi usare {nome}, {cartella}, {host}, {utente}, {data} e {ora}"), logName),
      row(tr("Conserva i registri"), tr("I più vecchi vengono eliminati all'apertura del successivo. Gli altri file della cartella non vengono toccati."),
        select(() => String(settings.logDays), [["0", tr("Per sempre")], ...[30, 90, 365].map((n): [string, string] => [String(n), tr`${n} giorni`])], (v) => set("logDays", +v)))),
    section("history", "search", tr("Cronologia dei comandi"),
      row(tr("Conserva i comandi che dai sui server"), tr("Per ritrovarli anche dopo mesi, dalla palette comandi. Restano su questo computer, cifrati, con la chiave insieme alle password salvate. Shellhen legge ciò che scrivi nel terminale: i file del server, come la cronologia della shell, non vengono mai letti."), toggle("history")),
      row(tr("Password e altri segreti"), tr("Quelli riconosciuti vengono coperti prima di salvare, ma nessuna regola li riconosce tutti. Un comando scritto con uno spazio davanti non viene conservato."), h("span", {})),
      row(tr("Per quali connessioni"), tr("Per una sola connessione: Modifica, Avanzate. I terminali di questo computer non sono compresi."), whose, true),
      row(tr("Segna anche se il comando è riuscito"), tr("Molte shell non lo dicono da sole: all'apertura del terminale si aggiunge una funzione che vale solo per quella sessione, senza cambiare file sul server. Lasciala spenta se usi apparati di rete."), toggle("historyResult")),
      row(tr("Conserva la cronologia"), tr("I comandi più vecchi vengono eliminati da soli."),
        historyLimit),
      row(tr("Comandi conservati"), tr("Spegnere la cronologia non elimina quelli già conservati."), h("span", { className: "inline" }, kept, historyClear))),
    section("ai", "spark", "AI",
      row(tr("Modello per guide e spiegazioni"), tr("Trasforma ciò che registri nel terminale in una guida, e spiega gli errori: tasto destro nel terminale, Spiega."), model, true),
      row(tr("Resta tutto qui"), tr("Il modello gira su questo computer, senza account. Dopo lo scaricamento funziona anche senza internet: registrazioni ed errori non vengono inviati a nessuno."), h("span", {})),
      row(tr("Da dove viene"), tr("Gemma 4 E2B è un modello di Google con licenza Apache 2.0, scaricato da Hugging Face. Shellhen non è affiliato a Google."), h("button", { type: "button", onclick: () => void invoke("open_link", { url: "https://huggingface.co/google/gemma-4-E2B-it-qat-q4_0-gguf" }).catch(fail) }, tr("Apri")))),
    section("keys", "keys", tr("Scorciatoie"), shortcuts.el),
    section("about", "info", tr("Informazioni"),
      row("Shellhen", tr("Versione beta sperimentale, fornita senza garanzie."), version),
      row(tr("Avvisami quando esce una versione nuova"), tr("Una volta al giorno Shellhen chiede a GitHub qual è l'ultima, senza dire nulla di te. Non installa niente da solo."), told),
      latest,
      row(tr("Aiuto"), tr("Pagine brevi, un compito o un errore alla volta. Si leggono anche senza internet."), h("button", { type: "button", onclick: () => askHelp() }, tr("Apri"))),
      row(tr("Codice sorgente e segnalazioni"), "github.com/BiosBrick/Shellhen", h("button", { type: "button", onclick: () => void invoke("open_link", { url: "https://github.com/BiosBrick/Shellhen" }).catch(fail) }, tr("Apri"))),
      row(tr("Rapporto per una segnalazione"), tr("Versione, sistema e ultimi errori, senza indirizzi, utenti e password. Lo leggi prima di copiarlo, e non parte niente da solo."), h("button", { type: "button", onclick: () => void openReport().catch(fail) }, tr("Copia il rapporto…"))),
      row(tr("Licenze di terze parti"), "", h("button", { type: "button", onclick: openLicenses }, tr("Mostra"))),
      row(tr("Impostazioni iniziali"), tr("Connessioni e password non cambiano"), h("button", { type: "button", onclick: () => void reset().catch(fail) }, tr("Ripristina")))),
  ];

  // L'interruttore dentro una riga con altri comandi ha bisogno del suo nome.
  forget.nextElementSibling!.setAttribute("aria-label", tr("I programmi del server possono copiare nei tuoi appunti"));

  const scroller = h("div", { className: "set-body" }, ...sections.map((s) => s.el));
  const links = sections.map((s) => h("button", { type: "button", onclick: () => {
    s.el.scrollIntoView({ behavior: matchMedia("(prefers-reduced-motion: reduce)").matches ? "auto" : "smooth" });
  } }, icon(s.name), s.title));
  const mark = () => {
    const top = scroller.getBoundingClientRect().top + 60;
    const end = scroller.scrollTop + scroller.clientHeight >= scroller.scrollHeight - 2;
    const seen = sections.flatMap((s, i) => (s.el.hidden ? [] : [i]));
    // In fondo alla pagina l'ultima sezione può non arrivare mai in cima.
    const reached = seen.filter((i) => sections[i].el.getBoundingClientRect().top <= top).length;
    const at = seen[end && scroller.scrollTop ? seen.length - 1 : Math.max(0, reached - 1)] ?? -1;
    links.forEach((l, i) => (i === at ? l.setAttribute("aria-current", "true") : l.removeAttribute("aria-current")));
  };
  scroller.onscroll = mark;

  const none = h("p", { className: "empty", hidden: true }, tr("Nessun risultato."));
  scroller.append(none);
  find = h("input", { type: "search", placeholder: tr("Cerca un'impostazione"), "aria-label": tr("Cerca un'impostazione"), oninput: () => search() });
  const search = () => {
    const q = find!.value.trim().toLowerCase();
    let any = false;
    for (const s of sections) {
      const whole = s.title.toLowerCase().includes(q);
      let some = false;
      for (const r of s.el.querySelectorAll<HTMLElement>(".opt")) {
        r.hidden = !whole && !r.textContent!.toLowerCase().includes(q);
        some ||= !r.hidden;
      }
      s.el.hidden = !some;
      any ||= some;
    }
    links.forEach((l, i) => { l.disabled = sections[i].el.hidden; });
    none.hidden = any;
    mark();
  };

  const update = () => refresh.forEach((f) => f());
  addEventListener("settings", update);
  return {
    el: h("div", { className: "view settings" },
      h("nav", { "aria-label": tr("Impostazioni") }, h("h1", {}, tr("Impostazioni")), find, ...links),
      h("div", { className: "set-main" }, preview, scroller)),
    live: false,
    start: mark,
    // Nel frattempo connessioni e ricette possono essere cambiate.
    focus: shortcuts.reload,
    dispose: () => { shortcuts.stop(); safe.dispose(); removeEventListener("settings", update); removeEventListener("ai", paintAi); removeEventListener("updates", paintUpdates); },
  };
}

/** `at`: sezione da mostrare subito. */
export function openSettings(at = "") {
  openView(tr("Impostazioni"), page);
  if (at) requestAnimationFrame(() => document.getElementById(`set-${at}`)?.scrollIntoView());
}

/** Dopo il cambio di lingua la finestra si ricarica: si torna dov'eri. */
export function resumeSettings() {
  if (!sessionStorage.settings) return;
  sessionStorage.removeItem("settings");
  openSettings();
}
