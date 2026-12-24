// Flotta: un comando su molti server, con le risposte uguali raggruppate.
import { Channel, invoke } from "@tauri-apps/api/core";
import { explain, address, isSsh, label, uid, type Session } from "./api";
import { allSessions } from "./sessions";
import { openView, otherConns, type Tab, type View } from "./terminal";
import { confirm, fail, h } from "./ui";
import { tr } from "./i18n";

interface Event {
  sessionId: string;
  state: "connecting" | "running" | "done" | "error";
  code: number | null;
  output: string;
}

/** Server già selezionati quando si arriva dal catalogo. */
let preset: Set<string> | null = null;

function fleetView(tab: Tab): View {
  const picks = new Map<string, HTMLInputElement>();
  const hosts = h("div", { className: "hosts" });
  const command = h("textarea", { rows: 3, spellcheck: false, placeholder: "uptime", "aria-label": tr("Comando") });
  // Domande comuni che non cambiano nulla sui server.
  const ideas = h("div", { className: "chips" }, ...([[tr("Da quanto è acceso"), "uptime"], [tr("Spazio su disco"), "df -h"], [tr("Memoria"), "free -h"], [tr("Versione del sistema"), "cat /etc/os-release"], [tr("Servizi in errore"), "systemctl --failed --no-pager"]]).map(([t, c]) =>
    h("button", { type: "button", className: "chip", title: c, onclick: () => { command.value = c; command.focus(); } }, t)));
  const limit = h("input", { type: "number", value: "60", min: "1", max: "3600", "aria-label": tr("Tempo massimo in secondi") });
  const go = h("button", { type: "button", className: "primary" }, tr("Esegui"));
  const stop = h("button", { type: "button", hidden: true }, tr("Interrompi"));
  const summary = h("p", { className: "summary", role: "status" });
  const results = h("div", { className: "results" });
  let runId = "";
  let targets: Session[] = [];
  let state = new Map<string, Event>();

  const chosen = () => allSessions().filter((s) => picks.get(s.id)?.checked);
  const count = () => {
    const n = chosen().length;
    go.textContent = n ? tr`Esegui su ${n} server` : tr("Esegui");
    go.disabled = !n || !!runId;
  };

  function fill() {
    const was = preset ?? new Set([...picks].filter(([, i]) => i.checked).map(([id]) => id));
    preset = null;
    picks.clear();
    const folders = new Map<string, Session[]>();
    for (const s of allSessions().filter(isSsh)) folders.set(s.folder, [...(folders.get(s.folder) ?? []), s]);
    hosts.replaceChildren(
      ...[...folders].sort(([a], [b]) => a.localeCompare(b)).map(([name, items]) => {
        const all = h("input", { type: "checkbox" });
        const boxes = items.map((s) => {
          const box = h("input", { type: "checkbox", checked: was.has(s.id) });
          box.onchange = () => { sync(); count(); };
          picks.set(s.id, box);
          return h("label", { className: "inline", title: address(s) }, box, label(s));
        });
        const mine = items.map((s) => picks.get(s.id)!);
        const sync = () => {
          const n = mine.filter((b) => b.checked).length;
          all.checked = n === mine.length;
          all.indeterminate = n > 0 && n < mine.length;
        };
        all.onchange = () => { mine.forEach((b) => { b.checked = all.checked; }); count(); };
        sync();
        return h("fieldset", {}, h("legend", {}, h("label", { className: "inline" }, all, name || tr("Senza cartella"))), ...boxes);
      }),
    );
    if (!picks.size) hosts.append(h("p", { className: "empty" }, tr("Salva almeno una sessione SSH per usare la Flotta.")));
    count();
  }

  function render() {
    const groups = new Map<string, Event[]>();
    const waiting: Event[] = [];
    for (const e of state.values()) {
      if (e.state === "done" || e.state === "error") {
        const key = JSON.stringify([e.state, e.code, e.output]);
        groups.set(key, [...(groups.get(key) ?? []), e]);
      } else waiting.push(e);
    }
    const name = (id: string) => label(targets.find((s) => s.id === id)!);
    const done = state.size - waiting.length;
    const bad = [...state.values()].filter((e) => e.state === "error" || (e.state === "done" && e.code !== 0)).length;
    summary.textContent = targets.length
      ? tr`${done} di ${targets.length} completati${bad ? tr`, ${bad} con errori` : ""}${groups.size > 1 ? tr`, ${groups.size} risposte diverse` : ""}`
      : "";
    // Prima i gruppi piccoli: di solito sono le eccezioni da guardare.
    const ordered = [...groups.values()].sort((a, b) => a.length - b.length);
    results.replaceChildren(
      ...ordered.map((g) => {
        const { state: st, code, output } = g[0];
        const ok = st === "done" && code === 0;
        return h(
          "details",
          { open: true, className: ok ? "result" : "result bad" },
          h("summary", {},
            h("strong", {}, `${g.length} ${g.length === 1 ? "server" : tr("server uguali")}`),
            ` ${g.map((e) => name(e.sessionId)).join(", ")}`,
            h("small", {}, st === "error" ? tr(" Errore") : ok ? "" : tr` Codice ${code ?? tr("sconosciuto")}`)),
          h("pre", {}, (st === "error" ? explain(output) : output.trimEnd()) || tr("(nessun output)")),
        );
      }),
      ...waiting.map((e) =>
        h("p", { className: "empty" }, `${name(e.sessionId)}: ${e.state === "connecting" ? tr("connessione…") : tr("in esecuzione…")}`)),
    );
  }

  async function run() {
    const cmd = command.value.trim();
    const list = chosen();
    if (!cmd || !list.length || runId) return;
    const names = list.slice(0, 8).map(label).join(", ") + (list.length > 8 ? "…" : "");
    const prod = list.filter((s) => s.env === "prod").length;
    const warn = prod ? tr`\n\nAttenzione: ${prod} ${prod === 1 ? tr("è") : tr("sono")} in produzione.` : "";
    if (!(await confirm(tr`Eseguire su ${list.length} server?`, `${cmd}\n\n${names}${warn}`, tr("Esegui")))) return;
    targets = list;
    state = new Map(list.map((s) => [s.id, { sessionId: s.id, state: "connecting", code: null, output: "" }]));
    const id = (runId = uid());
    otherConns.add(id);
    view.live = true;
    stop.hidden = false;
    count();
    render();
    tab.changed();
    let queued = false;
    const onEvent = new Channel<Event>();
    onEvent.onmessage = (e) => {
      if (runId !== id) return;
      state.set(e.sessionId, e);
      if (queued) return;
      queued = true;
      requestAnimationFrame(() => { queued = false; render(); });
    };
    try {
      await invoke("fleet_run", { runId: id, sessions: list, command: cmd, timeoutSecs: Math.round(+limit.value) || 60, onEvent });
    } catch (e) {
      fail(e);
    }
    otherConns.delete(id);
    dispatchEvent(new CustomEvent("conn-ended", { detail: id }));
    for (const e of state.values()) {
      if (e.state !== "done" && e.state !== "error") state.set(e.sessionId, { ...e, state: "error", output: tr("Interrotto") });
    }
    runId = "";
    view.live = false;
    stop.hidden = true;
    count();
    render();
    tab.changed();
  }

  go.onclick = () => void run();
  stop.onclick = () => void invoke("fleet_cancel", { runId });
  command.onkeydown = (e) => {
    if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) { e.preventDefault(); void run(); }
  };
  const view: View = {
    el: h(
      "div",
      { className: "view fleet" },
      h("aside", {}, h("h2", {}, tr("Flotta")), h("small", {}, tr("Un comando su più server insieme")), hosts),
      h("section", {},
        h("div", { className: "field" }, h("span", {}, tr("Comando")), command), ideas,
        h("div", { className: "actions" }, h("label", { className: "inline" }, tr("Tempo massimo"), limit, tr("secondi")), stop, go),
        summary, results),
    ),
    live: false,
    focus: () => { fill(); command.focus(); },
    dispose: () => { if (runId) void invoke("fleet_cancel", { runId }); },
  };
  return view;
}

export function openFleet(ids?: string[]) {
  preset = ids ? new Set(ids) : null;
  openView(tr("Flotta"), fleetView);
}
