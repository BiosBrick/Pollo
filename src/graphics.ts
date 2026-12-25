// Finestre grafiche dei server (X11): il programma che le mostra si controlla prima di connettersi,
// si avvia da solo se c'è già, altrimenti una guida porta fino alla finestra di prova.
import { invoke } from "@tauri-apps/api/core";
import { engine, tr } from "./i18n";
import { dialog, fail, h, icon, toast } from "./ui";

interface Status {
  state: "ready" | "installed" | "missing";
  /** Vuoto su Linux: lì è una parte del sistema. */
  program: string;
  page: string;
}

const status = () => invoke<Status>("x11_status");
/** Punti per pollice: servono al programma per non fare finestre minuscole su uno schermo denso. */
const start = () => invoke("x11_start", { dpi: Math.round(devicePixelRatio * 96) });

/** Che cosa manca, in una frase. */
export const missing = (s: Status) => (s.program
  ? tr`Per vedere le finestre grafiche dei server serve ${s.program}, un programma gratuito che su questo computer non c'è.`
  : tr("Per vedere le finestre grafiche dei server serve una sessione X11 oppure XWayland: installa il pacchetto xwayland, poi esci e rientra nella sessione."));

/** Già chiesto: riconnettendosi o aprendo altre schede non si insiste. */
let asked = false;

/** Da chiamare prima di connettersi. Le finestre sono un di più: qualunque cosa vada storta ci si connette lo stesso. */
export async function prepareGraphics() {
  try {
    const s = await status();
    if (s.state === "ready") return;
    if (s.state === "installed") {
      toast(tr`Avvio ${s.program} per le finestre grafiche…`);
      return void (await start());
    }
    if (asked) return;
    asked = true;
    const go = await dialog({ title: tr("Finestre grafiche"), message: missing(s), ok: s.page ? tr("Guidami") : undefined, cancel: tr("Connetti senza") });
    if (go) await openGraphics();
  } catch (e) {
    fail(e);
  }
}

/** La guida: installa, avvia, prova. Finisce quando la persona la chiude. */
export function openGraphics(): Promise<void> {
  return new Promise((done) => {
    let now: Status | null = null;
    let busy = false;
    let shown = false;
    const button = (text: string, run: () => Promise<unknown>) => h("button", {
      type: "button", onclick: async () => {
        busy = true;
        say("");
        paint();
        await run().catch((e) => { shown = false; say(engine(e), true); });
        busy = false;
        await look();
        // Il pulsante premuto si è spento: la tastiera passa al prossimo passo.
        if (d.open && !d.contains(document.activeElement)) (parts.find((p) => p.act.matches(".primary:not(:disabled)"))?.act ?? close).focus();
      },
    }, text);
    const page = button(tr("Apri la pagina ufficiale"), () => invoke("open_link", { url: now!.page }));
    const run = button(tr("Avvia"), start);
    const test = button(tr("Apri la finestra di prova"), async () => {
      say(tr("Apertura…"));
      await invoke("x11_try", { title: tr("Prova di Shellhen"), text: tr("Funziona! Chiudi pure questa finestra.") });
      shown = true;
      say(tr("La finestra di prova si è aperta: è tutto pronto. Se non la vedi, cercala dietro le altre."));
    });
    const note = h("p", { className: "summary", role: "status" });
    const say = (text: string, bad = false) => { note.textContent = text; note.classList.toggle("bad", bad); };
    const step = (title: HTMLElement, text: HTMLElement, act: HTMLElement) => {
      const mark = h("span", { className: "badge" });
      return { mark, el: h("li", {}, mark, h("div", {}, title, text), act), title, text, act: act as HTMLButtonElement };
    };
    const parts = [
      step(h("strong", {}), h("small", {}), page),
      step(h("strong", {}), h("small", {}, tr("Se il computer chiede il permesso di usare la rete puoi rifiutare: Shellhen lo raggiunge senza.")), run),
      step(h("strong", {}, tr("Prova")), h("small", {}, tr("Si apre una piccola finestra, con lo stesso controllo di accesso usato per i server.")), test),
    ];
    const intro = h("p", {});

    function paint() {
      if (!now) return;
      const at = shown ? 3 : { missing: 0, installed: 1, ready: 2 }[now.state];
      const { program } = now;
      intro.textContent = program ? tr`I programmi grafici di un server Linux si aprono qui grazie a ${program}.` : missing(now);
      parts[0].title.textContent = tr`Installa ${program}`;
      parts[1].title.textContent = tr`Avvia ${program}`;
      parts[0].text.textContent = program === "VcXsrv" ? tr("È gratuito. Scegli il file vcxsrv-64 che finisce in .installer.exe, senza la parola debug. Appena è installato questa pagina va avanti da sola.")
        : tr("È gratuito. Appena è installato questa pagina va avanti da sola.");
      // Su Linux non c'è nulla da scaricare né da avviare.
      parts[0].el.hidden = parts[1].el.hidden = !program;
      parts.forEach((p, i) => {
        p.mark.replaceChildren(i < at ? icon("check") : program ? String(i + 1) : icon("screen"));
        p.el.dataset.tone = i < at ? "green" : i === at ? "yellow" : "blue";
        p.el.classList.toggle("off", i > at);
        p.act.classList.toggle("primary", i === at);
        // Prova e pagina si possono ripetere; avviare due volte no.
        p.act.disabled = busy || i > at || (i === 1 && at > 1);
      });
    }
    async function look() {
      if (busy) return;
      const s = await status().catch(() => null);
      if (busy) return;
      if (!s) return paint();
      now = s;
      if (s.state !== "ready") shown = false;
      paint();
    }

    const close = h("button", { type: "button", onclick: () => d.close() }, tr("Chiudi"));
    const d = h("dialog", { className: "graphics" }, h("h2", {}, tr("Finestre grafiche dei server")), intro, h("ol", {}, ...parts.map((p) => p.el)), note, h("menu", {}, close));
    // L'installazione avviene fuori da qui: ci si accorge da soli quando è finita.
    const timer = setInterval(() => { if (now?.state !== "ready") void look(); }, 2000);
    d.onclose = () => { clearInterval(timer); d.remove(); done(); };
    document.body.append(d);
    d.showModal();
    void look();
  });
}
