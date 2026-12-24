// Pagina delle impostazioni: ogni scelta vale subito e si vede nell'anteprima.
import { getVersion } from "@tauri-apps/api/app";
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import type { ITheme } from "@xterm/xterm";
import { bytes, isMac } from "./api";
import { ai, deleteModel, downloadModel, pauseModel, speed } from "./ai";
import { ACCENTS, DEFAULT_SETTINGS, isLight, lightTerminal, SCHEMES, settings, terminalFont, terminalTheme, type Settings } from "./settings";
import { applySettings, openView, tabs, type View } from "./terminal";
import { openLicenses } from "./tools";
import { confirm, fail, h, icon, toast, type IconName } from "./ui";
import { locale, tr } from "./i18n";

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

/** Pagina e aggiornamento dei controlli quando un valore cambia altrove. */
function page(): View {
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
  const toggle = (k: "copyOnSelect" | "reconnect" | "memory") => {
    const i = h("input", { type: "checkbox", className: "switch", role: "switch", onchange: () => set(k, i.checked) });
    watch(() => { i.checked = settings[k]; });
    return i;
  };
  /** Scelta tra schede illustrate: pulsanti di opzione veri, usabili da tastiera. */
  const cards = <K extends "theme" | "scheme" | "cursor" | "accent">(k: K, name: string, list: [string, string, HTMLElement][], cls: string) => {
    const box = h("div", { className: `cards ${cls}`, role: "radiogroup", "aria-label": name },
      ...list.map(([value, text, art]) => {
        const i = h("input", { type: "radio", name: `set-${k}`, value, onchange: () => set(k, value as Settings[K]) });
        watch(() => { i.checked = settings[k] === value; });
        return h("label", { title: text }, i, art, h("span", {}, text));
      }));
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
  const range = h("input", { type: "range", min: "8", max: "32", step: "1", oninput: () => set("fontSize", +range.value) });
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

  const lines = [...new Set([1000, 10000, 50000, 200000, settings.scrollback])].sort((a, b) => a - b);
  const language = (v: string) => {
    set("language", v as Settings["language"]);
    // I testi si leggono all'avvio: ricaricare chiuderebbe le sessioni aperte.
    if (tabs.some((t) => t.live)) return toast(tr("La nuova lingua sarà attiva al prossimo avvio: ora hai sessioni aperte."));
    sessionStorage.settings = "1";
    location.reload();
  };

  const m = isMac ? "⌘" : "Ctrl+Shift+";
  const keys: [string, string][] = [
    [tr("Nuovo"), `${m}N`], [tr("Palette comandi"), `${m}K`], [tr("Memoria dei comandi"), `${m}J`], [tr("Comando precedente o successivo"), isMac ? "⌘↑ ⌘↓" : "Ctrl+Shift+↑ ↓"],
    [tr("Terminale locale"), `${m}T`], [tr("Le tue connessioni"), `${m}O`], [tr("Dividi a destra"), `${m}D`], [tr("Dividi in basso"), isMac ? "⌘⇧D" : `${m}E`],
    [tr("Cerca nel terminale"), `${m}F`], [tr("Chiudi pannello o scheda"), `${m}W`], [tr("Vai alla scheda da 1 a 9"), `${m}1…9`],
    [tr("Ingrandisci, riduci, ripristina il testo"), isMac ? "⌘+ ⌘− ⌘0" : "Ctrl+Shift + − 0"], [tr("Impostazioni"), isMac ? "⌘," : `${m}I`],
  ];

  const version = h("small", {});
  void getVersion().then((v) => { version.textContent = tr`Versione ${v}`; }).catch(() => {});
  const reset = async () => {
    if (!(await confirm(tr("Ripristinare le impostazioni?"), tr("Tornano ai valori iniziali aspetto, terminale ed editor. Connessioni e password non cambiano."), tr("Ripristina")))) return;
    // La lingua resta: cambiarla qui sorprenderebbe e richiederebbe un riavvio.
    Object.assign(settings, DEFAULT_SETTINGS, { language: settings.language });
    applySettings();
  };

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
      if (await confirm(tr("Eliminare il modello?"), tr`Liberi ${bytes(have)}. Le guide già scritte restano; per scriverne altre dovrai scaricarlo di nuovo.`, tr("Elimina"))) await deleteModel();
    };
    const [state, note, ...buttons]: [string, string, ...(HTMLElement | false)[]] =
      phase === "unsupported" ? [tr("Non disponibile su questo computer"), tr("Per ora funziona solo sui Mac con Apple Silicon.")]
      : phase === "absent" ? [tr("Da scaricare"), tr`${bytes(total)}, una volta sola. Consigliati 16 GB di memoria, minimo 8.`, act(tr("Scarica il modello"), downloadModel, "primary")]
      : phase === "loading" ? [tr("Scaricamento in corso"), [amount, speed > 0 && `${bytes(speed)}/s`, left > 0 && (left < 90 ? tr("meno di due minuti") : tr`circa ${Math.round(left / 60)} minuti`)].filter(Boolean).join(", "), act(tr("Pausa"), pauseModel)]
      : phase === "paused" ? [tr("In pausa"), amount, act(tr("Elimina"), drop), act(tr("Riprendi"), downloadModel, "primary")]
      : phase === "checking" ? [tr("Controllo che il file sia integro"), tr("Pochi secondi")]
      : [tr("Pronto"), tr`Occupa ${bytes(have)}. Si accende solo quando scrivi una guida, poi libera la memoria.`, act(tr("Elimina"), drop)];
    model.dataset.phase = phase;
    model.replaceChildren(
      h("div", { className: "ticket", "data-tone": phase === "ready" ? "green" : "violet" }, h("span", { className: "badge" }, icon("spark")),
        h("div", { className: "grow" }, h("strong", {}, `Gemma 4 E2B: ${state}`), h("small", { role: "status" }, note)), ...buttons),
      ...(["loading", "paused", "checking"].includes(phase) ? [h("div", { className: "meter" }, bar)] : []));
  };
  paintAi();
  addEventListener("ai", paintAi);

  // ---- sezioni ----
  const section = (id: string, name: IconName, title: string, ...rows: HTMLElement[]) => ({ id, name, title, el: h("section", { id: `set-${id}` }, h("h2", {}, title), h("div", { className: "group" }, ...rows)) });
  const sections = [
    section("look", "look", tr("Aspetto"),
      row(tr("Tema dell'app"), "", cards("theme", tr("Tema dell'app"), [["dark", tr("Scuro"), mini("dark")], ["light", tr("Chiaro"), mini("light")], ["system", tr("Come il sistema"), mini("both")]], "themes"), true),
      row(tr("Colore principale"), tr("Pulsanti, scheda attiva e selezione"), cards("accent", tr("Colore principale"), Object.entries(ACCENTS).map(([k, a]) => {
        const dot = h("i", { className: "dot" });
        dot.style.background = a.colors[0];
        return [k, tr(a.name), dot];
      }), "dots")),
      row(tr("Lingua"), "", select(() => settings.language, [["system", tr("Come il sistema")], ["it", "Italiano"], ["en", "English"]], language))),
    section("term", "term", tr("Terminale"),
      row(tr("Colori del terminale"), "", cards("scheme", tr("Colori del terminale"), [["auto", tr("Automatico"), autoSwatch],
        ...Object.entries(SCHEMES).map(([k, s]): [string, string, HTMLElement] => [k, tr(s.name), swatch(s.theme)])], "schemes"), true),
      row(tr("Dimensione del testo"), "", h("div", { className: "sized" }, h("small", {}, "A"), range, h("span", { className: "large" }, "A"), size)),
      row(tr("Carattere del terminale"), tr("Quelli a larghezza fissa trovati su questo computer"), h("div", { className: "fonts" }, font, fontName)),
      row(tr("Cursore"), "", cards("cursor", tr("Cursore"), (["block", "bar", "underline"] as const).map((c, i) =>
        [c, [tr("Blocco"), tr("Barra"), tr("Sottolineatura")][i], h("div", { className: "try" }, "ls", h("span", { className: `cur is-${c}` }, "\u00a0"))]), "cursors")),
      row(tr("Memoria dei comandi"), tr("Mostra la durata di ogni comando e, quando lo rilanci, cosa è cambiato. Resta solo in memoria, finché il terminale è aperto."), toggle("memory")),
      row(tr("Copia appena selezioni il testo"), "", toggle("copyOnSelect")),
      row(tr("Righe conservate per terminale"), tr("Più righe occupano più memoria"), select(() => String(settings.scrollback), lines.map((n) => [String(n), n.toLocaleString(locale)]), (v) => set("scrollback", +v)))),
    section("conn", "cable", tr("Connessioni e file"),
      row(tr("Riconnetti da solo se cade la linea"), tr("Riprova fino a 8 volte, con attese sempre più lunghe"), toggle("reconnect")),
      row(tr("Editor per i file dei server"), tr("Si apre quando modifichi un file remoto"), h("div", { className: "picker" }, editor, h("button", { type: "button", onclick: () => void browse().catch(fail) }, tr("Sfoglia…"))))),
    section("ai", "spark", "AI",
      row(tr("Modello per scrivere le guide"), tr("Trasforma ciò che registri nel terminale in una guida spiegata passo per passo."), model, true),
      row(tr("Resta tutto qui"), tr("Il modello gira su questo computer, senza account. Dopo lo scaricamento funziona anche senza internet, e le registrazioni non vengono inviate a nessuno."), h("span", {})),
      row(tr("Da dove viene"), tr("Gemma 4 E2B è un modello di Google con licenza Apache 2.0, scaricato da Hugging Face. Shellhen non è affiliato a Google."), h("button", { type: "button", onclick: () => void invoke("open_link", { url: "https://huggingface.co/google/gemma-4-E2B-it-qat-q4_0-gguf" }).catch(fail) }, tr("Apri")))),
    section("keys", "keys", tr("Scorciatoie"), ...keys.map(([t, k]) => row(t, "", h("kbd", {}, k)))),
    section("about", "info", tr("Informazioni"),
      row("Shellhen", tr("Versione beta sperimentale, fornita senza garanzie."), version),
      row(tr("Codice sorgente e segnalazioni"), "github.com/BiosBrick/Shellhen", h("button", { type: "button", onclick: () => void invoke("open_link", { url: "https://github.com/BiosBrick/Shellhen" }).catch(fail) }, tr("Apri"))),
      row(tr("Licenze di terze parti"), "", h("button", { type: "button", onclick: openLicenses }, tr("Mostra"))),
      row(tr("Impostazioni iniziali"), tr("Connessioni e password non cambiano"), h("button", { type: "button", onclick: () => void reset() }, tr("Ripristina")))),
  ];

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
  const find = h("input", { type: "search", placeholder: tr("Cerca un'impostazione"), "aria-label": tr("Cerca un'impostazione"), oninput: () => search() });
  const search = () => {
    const q = find.value.trim().toLowerCase();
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
    dispose: () => { removeEventListener("settings", update); removeEventListener("ai", paintAi); },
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
