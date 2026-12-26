// Controllo dei server: che cosa non va, spiegato, e che cosa è cambiato. Si guarda soltanto:
// i comandi stanno nel motore e si vedono qui; ogni rimedio lo avvia la persona, nel terminale.
import { invoke } from "@tauri-apps/api/core";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { redraw } from "./access";
import { badge } from "./admin";
import { address, explain, label, uid, type Session } from "./api";
import { envOf } from "./defaults";
import { hostList } from "./hosts";
import { changes, PARTS, portrait, type Portrait } from "./portrait";
import { risks } from "./risks";
import { examine, type Answer, type Finding, type Report } from "./rules";
import { compose, openView, otherConns, type Tab, type View } from "./terminal";
import { confirm, fail, h, helpButton, icon, iconButton, toast } from "./ui";
import { locale, tr } from "./i18n";

let preset: string[] | null = null;
const when = (at: number) => new Date(at).toLocaleString(locale, { dateStyle: "medium", timeStyle: "short" });
/** Server guardati nello stesso momento. */
const TOGETHER = 6;

interface Look { session: Session; state: "waiting" | "running" | "done" | "error"; note: string; report?: Report; now?: Portrait; at: number; raised: boolean; /** Date dei ritratti di prima. */ past: number[]; /** Com'è adesso sullo schermo. */ el?: HTMLElement; /** Aggiorna solo l'elenco di ciò con cui si può confrontare. */ others?: () => void }

function checkupView(tab: Tab): View {
  const owner = uid();
  const hosts = hostList(() => count(), tr("Salva almeno una sessione SSH per usare il controllo."));
  const raised = h("input", { type: "checkbox" });
  const go = h("button", { type: "button", className: "primary" });
  const stop = h("button", { type: "button", hidden: true }, tr("Interrompi"));
  const status = h("p", { className: "summary", role: "status" });
  const results = h("div", { className: "results" });
  const commands = h("div", { className: "commands" });
  let looks: Look[] = [];
  let runs: string[] | null = null;
  let halted = false;

  function count() {
    const n = hosts.chosen().length;
    go.textContent = n ? tr`Controlla ${n} server` : tr("Controlla");
    go.disabled = !n || !!runs;
  }

  // ---- un server ----

  /** Un comando da leggere, copiare o scrivere nel terminale di quel server. Non parte da solo. */
  const command = (s: Session, cmd: string) => [
    h("div", { className: "code" }, h("pre", {}, cmd), iconButton("copy", tr("Copia il comando"), () => void writeText(cmd).then(() => toast(tr("Copiato")), fail))),
    ...risks(cmd).map((w) => h("p", { className: "danger" }, icon("warn"), w)),
    h("button", { type: "button", onclick: () => void Promise.resolve(compose(s, cmd)).catch(fail) }, tr("Scrivi nel terminale")),
  ];
  const LEVELS: Record<Finding["level"], [string, "warn" | "info"]> = { bad: [tr("Da sistemare"), "warn"], warn: [tr("Da tenere d'occhio"), "warn"], info: [tr("Da sapere"), "info"] };

  const card = (s: Session, f: Finding) => h("details", { className: `finding ${f.level}` },
    h("summary", {}, icon(LEVELS[f.level][1]), h("strong", {}, f.title), h("small", {}, LEVELS[f.level][0])),
    h("h4", {}, tr("Perché conta")), h("p", {}, f.why),
    h("h4", {}, tr("Per guardare meglio")), ...command(s, f.look),
    h("h4", {}, tr("Come si sistema")), h("p", {}, f.fix), ...(f.run ? command(s, f.run) : []));

  function gaps(s: Session, r: Report) {
    if (!r.gaps.length) return "";
    return h("details", { className: "gaps", open: true }, h("summary", {}, r.gaps.length === 1 ? tr("Una cosa non controllata") : tr`${r.gaps.length} cose non controllate`),
      h("ul", {}, ...r.gaps.map((g) => h("li", {}, h("strong", {}, g.what), ` ${g.why}`,
        g.hand && h("div", { className: "code" }, h("pre", {}, g.hand), iconButton("term", tr("Scrivi nel terminale"), () => void Promise.resolve(compose(s, g.hand!)).catch(fail)))))));
  }

  /** Il confronto con un altro giorno, o con un altro server. */
  function versus(l: Look) {
    const now = l.now!;
    const body = h("div", {});
    const pick = h("select", { "aria-label": tr("Confronta con") });
    const show = async () => {
      const asked = pick.value;
      const other = pick.value.startsWith("s") ? looks.find((x) => x.session.id === pick.value.slice(1)) : undefined;
      const was = other ? other.now! : await invoke<Portrait>("picture_load", { id: l.session.id, at: +pick.value.slice(1) });
      // Intanto si può aver scelto altro.
      if (asked !== pick.value) return;
      // Con un altro server si legge "là" e "qui", non "prima" e "dopo".
      const [gone, fresh] = other ? [tr`Solo su ${label(other.session)}`, tr`Solo su ${label(l.session)}`] : [tr("Non c'è più"), tr("Nuovo")];
      const c = changes(was, now);
      const list = (title: string, cls: string, rows: string[]) => rows.length > 0 && h("div", {}, h("small", { className: cls }, title), h("ul", {}, ...rows.slice(0, 200).map((x) => h("li", {}, x)), rows.length > 200 && h("li", {}, tr`e altri ${rows.length - 200}`)));
      const name = (p: string) => PARTS.find(([k]) => k === p)![1];
      body.replaceChildren(
        !other && was.address !== now.address ? h("p", { className: "danger" }, icon("warn"), tr`Quel giorno la connessione portava a ${was.address}: può essere un altro server.`) : "",
        c.list.length ? "" : h("p", {}, other ? tr("Nessuna differenza in ciò che si vede.") : tr("Da allora non è cambiato nulla di ciò che si vede.")),
        ...c.list.map((x) => {
          const n = x.added.length + x.removed.length + x.changed.length;
          return h("details", { open: n <= 12 }, h("summary", {}, `${name(x.part)}: ${n}`),
            list(fresh, "add", x.added), list(gone, "del", x.removed),
            list(tr("Diverso"), "", x.changed.map(([k, a, b]) => (x.part === "files" ? k : `${k}: ${a || "—"} → ${b || "—"}`))));
        }),
        c.missing.length ? h("p", {}, h("small", {}, tr`Non confrontati, perché uno dei due non lo dice: ${c.missing.map(name).join(", ")}.`)) : "",
        c.skipped ? h("p", {}, h("small", {}, tr`Voci non confrontate perché una delle due volte non si potevano leggere: ${c.skipped}.`)) : "");
    };
    pick.onchange = () => void show().catch(fail);
    const drop = h("button", { type: "button", onclick: () => void (async () => {
      if (!(await confirm(tr`Eliminare i ritratti di ${label(l.session)}?`, tr("Il server non viene toccato."), tr("Elimina")))) return;
      await invoke("picture_forget", { id: l.session.id });
      l.past = [];
      l.others!();
      // Il pulsante non c'è più: la tastiera resta lì accanto.
      (bar.hidden ? l.el!.querySelector("summary") : pick)?.focus();
    })().catch(fail) }, tr("Elimina i ritratti…"));
    const first = h("p", {}, tr("Questo è il primo ritratto: pacchetti, servizi, porte, utenti, lavori programmati e impronte dei file di configurazione. Resta su questo computer, cifrato, e al prossimo controllo vedrai le differenze."));
    const bar = h("div", { className: "actions" }, h("label", { className: "inline" }, tr("Rispetto a"), pick), drop);
    let known = "";
    l.others = () => {
      const all = [...l.past.map((at) => [`d${at}`, when(at)]), ...looks.filter((x) => x !== l && x.now).map((x) => [`s${x.session.id}`, label(x.session)])];
      first.hidden = all.length > 0;
      bar.hidden = body.hidden = !all.length;
      drop.hidden = !l.past.length;
      const now = all.map(([v]) => v).join(" ");
      if (now === known) return;
      known = now;
      // La scelta fatta resta, se c'è ancora.
      const was = pick.value;
      pick.replaceChildren(...all.map(([value, text]) => h("option", { value }, text)));
      pick.value = all.some(([v]) => v === was) ? was : (all[0]?.[0] ?? "");
      if (pick.value && pick.value !== was) void show().catch(fail);
    };
    l.others();
    return h("section", { className: "versus-box" }, h("h3", {}, tr("Che cosa è cambiato")), first, bar, body);
  }

  function result(l: Look, open: boolean) {
    const r = l.report;
    const n = (k: Finding["level"]) => r!.findings.filter((f) => f.level === k).length;
    const sum = l.state === "error" ? tr("Non controllato") : l.state === "running" ? tr("Controllo in corso…") : l.state === "waiting" ? tr("In attesa")
      : [n("bad") && tr`${n("bad")} da sistemare`, n("warn") && tr`${n("warn")} da tenere d'occhio`].filter(Boolean).join(", ") || (r!.gaps.length ? tr("Nessun problema in ciò che ho potuto controllare") : tr("Tutto a posto"));
    if (!r) return h("div", { className: l.state === "error" ? "result bad" : "result", "data-key": l.session.id }, h("p", {}, h("strong", {}, label(l.session)), ` ${sum}`), l.note && h("p", { className: "said" }, l.note, helpButton(l.note)));
    return h("details", { className: n("bad") ? "result bad" : "result", open, "data-key": l.session.id },
      h("summary", {}, h("strong", {}, label(l.session)), h("small", {}, ` ${sum}`)),
      l.raised && badge(),
      ...r.findings.map((f) => card(l.session, f)),
      r.fine.length > 0 && h("p", { className: "fine" }, icon("check"), tr`A posto: ${r.fine.join(", ")}`),
      gaps(l.session, r),
      l.now && versus(l));
  }

  /** `l`: il solo server cambiato. Degli altri resta tutto com'è: voci aperte, confronto scelto e posto della tastiera. */
  function render(l?: Look) {
    const done = looks.filter((x) => x.state === "done" || x.state === "error");
    status.textContent = !looks.length ? "" : runs ? tr`${done.length} di ${looks.length} controllati` : halted ? tr`Interrotto: ${done.length} di ${looks.length} controllati` : tr`Controllo finito il ${when(Date.now())}`;
    const draw = (x: Look) => (x.el = result(x, looks.length === 1 || !!(x.el as HTMLDetailsElement | undefined)?.open));
    if (l) {
      const old = l.el!;
      redraw(results, () => old.replaceWith(draw(l)));
      if (l.now) for (const x of looks) if (x !== l) x.others?.();
      return;
    }
    if (runs) return results.replaceChildren(...looks.map(draw));
    // Finito: i più gravi in cima. Si spostano, non si rifanno.
    const score = (x: Look) => (x.state === "error" ? 1000 : (x.report?.findings.filter((f) => f.level === "bad").length ?? -1) * 100 + (x.report?.findings.length ?? 0));
    const order = [...looks].sort((a, b) => score(b) - score(a));
    if (looks.length < 6) for (const x of order) if (x.report?.findings.some((f) => f.level === "bad")) (x.el as HTMLDetailsElement).open = true;
    if (order.every((x, i) => x.el === results.children[i])) return;
    const at = document.activeElement as HTMLElement | null;
    const mine = results.contains(at);
    results.append(...order.map((x) => x.el!));
    if (mine) at!.focus({ preventScroll: true });
  }

  // ---- esecuzione ----

  async function look(l: Look) {
    l.state = "running";
    render(l);
    const runId = uid();
    runs!.push(runId);
    try {
      const answers = await invoke<Answer[]>("checkup_look", { runId, owner, session: l.session, raised: l.raised });
      l.report = examine(answers);
      l.now = portrait(answers, address(l.session));
      l.at = Date.now();
      l.state = "done";
      l.past = (await invoke<Record<string, number[]>>("picture_list"))[l.session.id] ?? [];
      // Un ritratto vuoto farebbe sembrare tutto nuovo la volta dopo.
      if (Object.keys(l.now.parts).length) await invoke("picture_save", { id: l.session.id, at: l.at, picture: l.now });
    } catch (e) {
      if (l.state === "done") fail(e);
      else { l.state = "error"; l.note = explain(String(e)); }
    }
  }

  async function start() {
    const list = hosts.chosen();
    if (!list.length || runs) return;
    const prod = list.filter((s) => envOf(s) === "prod");
    if (raised.checked && prod.length && !(await confirm(tr("Guardare come amministratore in produzione?"),
      `${prod.slice(0, 8).map(label).join(", ")}${prod.length > 8 ? "…" : ""}\n\n${tr("Gli stessi comandi, che guardano soltanto, partono con i permessi dell'amministratore.")}`, tr("Continua"), false))) return;
    if (runs) return;
    runs = [];
    halted = false;
    looks = list.map((session) => ({ session, state: "waiting", note: "", at: 0, raised: raised.checked, past: [] }));
    otherConns.add(owner);
    view.live = true;
    stop.hidden = false;
    // «Controlla» si spegne: la tastiera passa a ciò che serve adesso.
    if ([go, document.body].includes(document.activeElement as HTMLElement)) stop.focus();
    count();
    render();
    tab.changed();
    const queue = [...looks];
    await Promise.all(Array.from({ length: TOGETHER }, async () => {
      for (let l = queue.shift(); l && !halted; l = queue.shift()) { await look(l); render(l); }
    }));
    otherConns.delete(owner);
    dispatchEvent(new CustomEvent("conn-ended", { detail: owner }));
    runs = null;
    view.live = false;
    const at = document.activeElement === stop;
    stop.hidden = true;
    count();
    if (at) go.focus();
    render();
    tab.changed();
  }
  const cancel = () => {
    halted = true;
    for (const runId of runs ?? []) void invoke("fleet_cancel", { runId });
  };
  go.onclick = () => void start().catch(fail);
  stop.onclick = cancel;

  /** I comandi si leggono prima di partire, non dopo. */
  void invoke<[string, string][]>("checkup_commands").then((all) => commands.append(...all.map(([, c]) => h("pre", {}, c)))).catch(fail);
  const view: View = {
    el: h("div", { className: "view fleet checkup" },
      h("aside", {}, h("h2", {}, tr("Controllo dei server")), h("small", {}, tr("Che cosa non va, spiegato")), hosts.el),
      h("section", {},
        h("p", {}, tr("Guarda dischi, servizi, aggiornamenti, certificati, porte e accesso come root. Non cambia nulla sul server; i rimedi li avvii tu. Tutto resta su questo computer.")),
        h("div", { className: "actions" }, h("label", { className: "inline", title: tr("Vede anche i certificati, i lavori programmati e i programmi che il tuo utente non può leggere.") }, raised, tr("Guarda come amministratore")), h("span", { className: "grow" }), stop, go),
        h("details", { className: "commands-box" }, h("summary", {}, tr("I comandi che partono, sempre gli stessi")), commands),
        status, results)),
    live: false,
    focus: () => { if (preset) hosts.only(preset); preset = null; count(); },
    dispose: () => {
      cancel();
      hosts.dispose();
      otherConns.delete(owner);
      return invoke("pool_close", { owner });
    },
  };
  return view;
}

/** `ids`: server già scelti. */
export function openCheckup(ids?: string[]) {
  preset = ids ?? null;
  openView(tr("Controllo dei server"), checkupView);
}
