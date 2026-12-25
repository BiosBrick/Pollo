// Cruscotto di un server: stato, processi, servizi, container e porte.
import { invoke } from "@tauri-apps/api/core";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { openSafe } from "./safe";
import { banner, enter, isAdmin, leave, raised, showLog, sure } from "./admin";
import { bytes, explain, label, uid, type Session } from "./api";
import { openCheckup } from "./checkup";
import { PercentChart } from "./chart";
import { edit } from "./files";
import { quote } from "./folder";
import { settings } from "./settings";
import { active, openers, openExtra, openTab, type Tab, type View } from "./terminal";
import { confirm, fail, h, helpButton, toast } from "./ui";
import { tr } from "./i18n";

type Page = "overview" | "processes" | "services" | "containers" | "ports" | "space" | "search";
const PAGES: Record<Page, string> = { overview: tr("Panoramica"), processes: tr("Processi"), services: tr("Servizi"), containers: tr("Container"), ports: tr("Porte"), space: tr("Spazio"), search: tr("Cerca nei file") };

/** Coppia di numeri: usata e totale per la memoria, ricevuti e inviati per la rete. */
interface Pair {
  a: number;
  b: number;
}
/** Stato del server già interpretato dal motore: `null` è ciò che il sistema non dice. */
interface Snapshot {
  system: string;
  os: string;
  kernel: string;
  cpus: number | null;
  uptime: number | null;
  load: number[] | null;
  cpu: { idle: number; total: number; instant: boolean } | null;
  mem: Pair | null;
  net: Pair | null;
  disks: { device: string; mount: string; percent: number; free: number }[];
  processes: { pid: number; user: string; cpu: number | null; mem: number | null; name: string }[];
}
interface Services {
  manager: "systemd" | "openrc" | "sysv" | "bsd" | "launchd";
  items: { name: string; state: string; on: boolean; description: string }[];
}
interface Container {
  engine: "docker" | "podman";
  name: string;
  state: string;
  status: string;
  image: string;
  project: string;
  cpu: string;
  mem: string;
}
interface Found {
  hits: { path: string; line: number; text: string }[];
  end: "done" | "limit" | "time" | "stopped";
}

function uptime(seconds: number) {
  const d = Math.floor(seconds / 86400);
  const hours = Math.floor((seconds % 86400) / 3600);
  if (d) return tr`${d} giorni e ${hours} h`;
  return hours ? tr`${hours} h e ${Math.floor((seconds % 3600) / 60)} min` : `${Math.floor(seconds / 60)} min`;
}

/** Porte note, per dire a cosa servono senza doverle ricordare. */
const KNOWN: Record<number, string> = {
  22: "SSH", 25: tr("Posta"), 53: "DNS", 80: "Web", 443: tr("Web sicuro"), 1433: "SQL Server", 3000: tr("App web"), 3306: tr("MySQL o MariaDB"),
  5173: "Vite", 5432: "PostgreSQL", 5672: "RabbitMQ", 6379: "Redis", 8000: tr("App web"), 8080: tr("App web"), 8443: tr("Web sicuro"),
  9000: tr("App web"), 9090: "Prometheus", 9200: "Elasticsearch", 11211: "Memcached", 27017: "MongoDB",
};
const HTTPS = new Set([443, 8443]);
const NOT_WEB = new Set([22, 25, 53, 1433, 3306, 5432, 5672, 6379, 11211, 27017]);

interface Port {
  port: number;
  address: string;
  process: string;
}

const loopback = (a: string) => a.startsWith("127.") || a === "::1";
const anyAddress = (a: string) => a === "*" || a === "0.0.0.0" || a === "::";

function dashboard(tab: Tab): View {
  const s = tab.session!;
  let page: Page = "overview";
  let timer = 0;
  let disposed = false;
  let loading = false;
  /** Cresce a ogni cambio pagina: le letture vecchie si riconoscono e si scartano. */
  let turn = 0;
  let folder = "/";
  let cpuBefore: Snapshot["cpu"] = null;
  let netBefore: ({ t: number } & Pair) | null = null;
  /** Porta del server -> porta locale già aperta. */
  const forwarded = new Map<number, number>();

  const cpu = new PercentChart("CPU");
  const ram = new PercentChart(tr("Memoria"));
  const net = h("strong", { className: "value small" }, "…");
  const netNote = h("small", {});
  const load = h("strong", { className: "value" }, "…");
  const loadNote = h("small", {});
  const up = h("strong", { className: "value small" }, "…");
  const upNote = h("small", {});
  const disks = h("div", { className: "disks" });
  const title = h("h2", { className: "grow" }, label(s));
  const body = h("div", { className: "body" });
  const filter = h("input", { type: "search", className: "filter", placeholder: tr("Filtra"), "aria-label": tr("Filtra l'elenco") });
  const again = button(tr("Riconnetti"), () => connect(true));
  const nav = h("nav", { className: "pages", role: "tablist" },
    ...(Object.keys(PAGES) as Page[]).map((p) =>
      h("button", { type: "button", role: "tab", onclick: () => go(p) }, PAGES[p])));
  const tile = (what: string, ...rest: Node[]) => h("div", { className: "tile" }, h("span", { className: "what" }, what), ...rest);
  const overview = h("div", { className: "tiles" },
    cpu.el, ram.el,
    tile(tr("Carico medio"), load, loadNote),
    tile(tr("Rete"), net, netNote),
    tile(tr("Acceso da"), up, upNote),
    h("div", { className: "tile wide" }, h("span", { className: "what" }, tr("Dischi")), disks));

  function button(text: string, run: () => unknown, className = "") {
    return h("button", { type: "button", className, onclick: () => void (async () => run())().catch((e) => fail(explain(e))) }, text);
  }

  // ---- modalità amministratore ----

  const strip = banner(() => { leave(tab.connId); paintAdmin(); go(page); });
  const toggle = button(tr("Amministratore"), async () => {
    if (isAdmin(tab.connId)) leave(tab.connId);
    else if (!tab.connected || !(await enter(s, tab.connId))) return;
    paintAdmin();
    go(page);
  });
  function paintAdmin() {
    strip.hidden = !isAdmin(tab.connId);
    toggle.setAttribute("aria-pressed", String(!strip.hidden));
  }
  paintAdmin();
  /** Nel terminale vede il proprio utente; da amministratore si legge qui, con la stessa password. */
  const log = (kind: string, name: string, command: string) => button("Log", () => (isAdmin(tab.connId) ? showLog(tab.connId, kind, name) : openTab(s, command)));

  const read = <T>(what: string) => invoke<T>("server_read", { connId: tab.connId, what, admin: what !== "snapshot" && isAdmin(tab.connId) });

  async function act(kind: string, target: string, action: string, ask?: string) {
    if (ask && !(await confirm(ask, tr`Su ${label(s)}.`, tr("Conferma")))) return;
    if (!(await sure(s, ask ?? tr`Avviare ${target}?`))) return;
    await invoke("server_act", { connId: tab.connId, kind, target, action, admin: isAdmin(tab.connId) });
    toast(tr("Fatto"));
    await refresh();
  }

  function showSnapshot(x: Snapshot) {
    const why = tr`${x.os || tr("Questo sistema")} non fornisce questo dato`;
    title.textContent = [label(s), x.os].filter(Boolean).join(", ");
    const c = x.cpu;
    if (!c) cpu.missing(why);
    else {
      const note = `${x.cpus ?? "?"} CPU`;
      if (c.instant) cpu.add(100 * (1 - c.idle / c.total), note);
      else if (cpuBefore && c.total > cpuBefore.total) cpu.add(100 * (1 - (c.idle - cpuBefore.idle) / (c.total - cpuBefore.total)), note);
      cpuBefore = c;
    }
    if (x.mem) ram.add((100 * x.mem.a) / x.mem.b, tr`${bytes(x.mem.a)} di ${bytes(x.mem.b)}`);
    else ram.missing(why);
    load.textContent = x.load ? x.load[0].toFixed(2) : tr("Non disponibile");
    loadNote.textContent = x.load ? tr`${x.load[1].toFixed(2)} negli ultimi 5 minuti, ${x.load[2].toFixed(2)} negli ultimi 15` : why;
    const now = performance.now();
    if (!x.net) net.textContent = tr("Non disponibile");
    else {
      if (netBefore) {
        const sec = (now - netBefore.t) / 1000;
        net.textContent = `↓ ${bytes(Math.max(0, x.net.a - netBefore.a) / sec)}/s  ↑ ${bytes(Math.max(0, x.net.b - netBefore.b) / sec)}/s`;
      }
      netBefore = { t: now, ...x.net };
    }
    netNote.textContent = x.net ? "" : why;
    up.textContent = x.uptime === null ? tr("Non disponibile") : uptime(x.uptime);
    upNote.textContent = x.kernel ? `Kernel ${x.kernel}` : "";
    disks.replaceChildren(...x.disks.map((d) => {
      const pct = d.percent;
      const level = pct >= 95 ? tr("Quasi pieno") : pct >= 85 ? tr("Da tenere d'occhio") : "";
      return h("div", { className: `disk ${pct >= 95 ? "full" : pct >= 85 ? "high" : ""}` },
        h("span", { className: "name", title: d.device }, d.mount),
        h("span", { className: "meter" }, h("i", { style: `width:${Math.min(100, pct)}%` })),
        h("small", {}, tr`${pct}%, liberi ${bytes(d.free)}${level ? `. ${level}` : ""}`));
    }));
    if (!x.disks.length) disks.append(h("small", {}, tr("Il server non ha risposto alla richiesta sui dischi.")));
  }

  function table(heads: string[], rows: (string | Node)[][], empty: string) {
    const q = filter.value.trim().toLowerCase();
    const shown = rows.filter((r) => r.some((c) => typeof c === "string" && c.toLowerCase().includes(q)));
    if (!shown.length) return h("p", { className: "empty" }, rows.length ? tr("Nessuna riga corrisponde al filtro.") : empty);
    return grid(heads, shown);
  }
  function grid(heads: string[], rows: (string | Node)[][]) {
    return h("table", {},
      h("thead", {}, h("tr", {}, ...heads.map((t) => h("th", {}, t)))),
      h("tbody", {}, ...rows.map((r) => h("tr", {}, ...r.map((c) => h("td", {}, c))))));
  }
  const note = (text: string) => h("p", {}, h("small", {}, text));
  const buttons = (...b: Node[]) => h("div", { className: "acts" }, ...b);

  /** Dati dell'ultima lettura, per ridisegnare quando cambia il filtro. */
  let draw: (() => Node) | null = null;
  const redraw = () => { if (draw) body.replaceChildren(draw()); };

  async function fill() {
    const mine = page;
    const now = turn;
    if (mine === "search") {
      if (body.firstChild !== search) body.replaceChildren(search);
      if (!where.value) {
        // Si parte dalla cartella personale: cercare in tutto il disco è lento.
        const home = await invoke<{ path: string }>("sftp_list", { connId: tab.connId, path: "" }).then((r) => r.path, () => "/");
        where.value ||= home;
      }
      return;
    }
    if (mine === "overview" || mine === "processes") {
      const x = await read<Snapshot>("snapshot");
      if (turn !== now) return;
      showSnapshot(x);
      if (mine === "overview") {
        if (body.firstChild !== overview) body.replaceChildren(overview);
        draw = null;
        return;
      }
      const percent = (n: number | null) => (n === null ? "—" : `${n}%`);
      draw = () => h("div", {},
        table(["PID", tr("Utente"), tr("CPU media"), tr("Memoria"), tr("Programma"), ""],
          x.processes.map((p) => [String(p.pid), p.user, percent(p.cpu), percent(p.mem), p.name, buttons(
            button(tr("Termina"), () => act("process", String(p.pid), "stop", tr`Terminare ${p.name} (${p.pid})?`)),
            button(tr("Forza"), () => act("process", String(p.pid), "kill", tr`Forzare la chiusura di ${p.name} (${p.pid})? Il programma non potrà salvare i dati.`)))]),
          tr("Elenco dei processi non disponibile su questo server.")),
        x.processes.some((p) => p.mem === null) && note(tr("La versione ridotta di ps di questo server non dice quanta memoria usa ogni programma. Con il pacchetto procps il dato compare.")));
    } else if (mine === "services") {
      const { manager, items } = await read<Services>("services");
      if (turn !== now) return;
      const states: Record<string, string> = { running: tr("In esecuzione"), exited: tr("Completato"), failed: tr("Non riuscito"), dead: tr("Fermo"), unknown: tr("Sconosciuto") };
      const NOTES: Record<Services["manager"], string> = {
        systemd: "",
        openrc: tr("Servizi di OpenRC. I loro log sono di solito nei file dentro /var/log."),
        sysv: tr("Servizi gestiti con gli script di avvio. I loro log sono di solito nei file dentro /var/log."),
        bsd: tr("Si vedono i servizi abilitati all'avvio. I loro log sono di solito nei file dentro /var/log."),
        launchd: tr("Servizi di macOS del tuo utente. Qui si possono solo guardare: per avviarli o fermarli serve launchctl nel terminale."),
      };
      // Prima quelli con problemi.
      items.sort((a, b) => +(b.state === "failed") - +(a.state === "failed") || +(b.state === "running") - +(a.state === "running"));
      draw = () => h("div", {}, table([tr("Servizio"), tr("Stato"), tr("Descrizione"), ""], items.map((x) => [
        x.name.replace(/\.service$/, ""), states[x.state] ?? x.state, x.description, buttons(
          ...(manager === "systemd" ? [log("service", x.name, `journalctl -u ${quote(x.name)} -n 100 -f`)] : []),
          ...(manager === "launchd" ? []
            : x.on || x.state === "unknown"
              ? [button(tr("Riavvia"), () => act("service", x.name, "restart", tr`Riavviare ${x.name}?`)), button(tr("Ferma"), () => act("service", x.name, "stop", tr`Fermare ${x.name}?`))]
              : [button(tr("Avvia"), () => act("service", x.name, "start"))]))]), tr("Nessun servizio.")),
        NOTES[manager] && note(NOTES[manager]));
    } else if (mine === "containers") {
      const { items, problems } = await read<{ items: Container[]; problems: string[] }>("containers");
      if (turn !== now) return;
      const projects = [...new Set(items.map((c) => c.project))].sort((a, b) => +!a - +!b || a.localeCompare(b));
      const several = new Set(items.map((c) => c.engine)).size > 1;
      const rows = (list: Container[]) => list.map((c) => [c.name, c.status, c.cpu || "—", c.mem || "—", c.image, ...(several ? [c.engine === "docker" ? "Docker" : "Podman"] : []), buttons(
        log(c.engine, c.name, `${c.engine} logs -f --tail 200 ${quote(c.name)}`),
        ...(c.state === "running"
          ? [
              button("Shell", () => {
                const command = `${c.engine} exec -it ${quote(c.name)} sh`;
                openTab(s, isAdmin(tab.connId) ? raised(command) : command);
              }),
              button(tr("Riavvia"), () => act(c.engine, c.name, "restart", tr`Riavviare ${c.name}?`)),
              button(tr("Ferma"), () => act(c.engine, c.name, "stop", tr`Fermare ${c.name}?`)),
            ]
          : [button(tr("Avvia"), () => act(c.engine, c.name, "start"))]))]);
      const heads = [tr("Container"), tr("Stato"), "CPU", tr("Memoria"), tr("Immagine"), ...(several ? [tr("Motore")] : []), ""];
      draw = () => {
        const q = filter.value.trim().toLowerCase();
        const match = (c: Container) => [c.name, c.status, c.image, c.project].some((t) => t.toLowerCase().includes(q));
        const groups = projects.map((p) => [p, items.filter((c) => c.project === p && match(c))] as const).filter(([, list]) => list.length);
        return h("div", {},
          ...groups.flatMap(([p, list]) => [
            ...(projects.some(Boolean) ? [h("h3", {}, p ? tr`Progetto ${p}` : tr("Senza progetto"))] : []),
            grid(heads, rows(list))]),
          !groups.length && h("p", { className: "empty" }, items.length ? tr("Nessuna riga corrisponde al filtro.") : tr("Nessun container.")),
          ...problems.map(note),
          items.some((c) => c.engine === "podman") && !isAdmin(tab.connId) && note(tr("Podman mostra solo i container del tuo utente.")));
      };
    } else if (mine === "space") {
      const at = folder;
      const text = await invoke<string>("server_usage", { connId: tab.connId, path: at });
      if (turn !== now) return;
      const rows = text.split("\n").map((l) => /^(\d+)\t(.*)$/.exec(l)).filter((m) => !!m).map((m) => ({ kb: +m![1], path: m![2] }));
      const total = rows.find((x) => x.path === at)?.kb ?? rows[0]?.kb ?? 0;
      const open = (path: string) => { folder = path; go("space"); };
      draw = () => {
        const q = filter.value.trim().toLowerCase();
        const inner = rows.filter((x) => x.path !== at && x.path.toLowerCase().includes(q));
        return h("div", {},
          h("div", { className: "crumbs" },
            at !== "/" && button(tr("Cartella superiore"), () => open(at.replace(/\/[^/]*$/, "") || "/")),
            h("strong", { className: "name grow" }, at), h("span", {}, bytes(total * 1024))),
          h("div", { className: "disks" }, ...inner.map((x) => {
            const pct = total ? (100 * x.kb) / total : 0;
            return h("button", { type: "button", className: "disk", title: x.path, onclick: () => open(x.path) },
              h("span", { className: "name" }, x.path.slice(at === "/" ? 1 : at.length + 1)),
              h("span", { className: "meter" }, h("i", { style: `width:${pct}%` })),
              h("small", {}, `${bytes(x.kb * 1024)}, ${pct < 1 ? tr("meno dell'1") : Math.round(pct)}%`));
          })),
          !inner.length && h("p", { className: "empty" }, q ? tr("Nessuna cartella corrisponde al filtro.") : tr("Nessuna sottocartella.")),
          h("small", {}, tr("Sono escluse le cartelle che il tuo utente non può leggere e gli altri dischi.")));
      };
    } else {
      const list = await read<Port[]>("ports");
      if (turn !== now) return;
      draw = () => table([tr("Porta"), tr("Servizio"), tr("Visibile da"), ""], list.map((p) => {
        const local = forwarded.get(p.port);
        const kind = [KNOWN[p.port], p.process].filter(Boolean).join(", ");
        return [
          local ? `${p.port} → localhost:${local}` : String(p.port), kind || tr("Sconosciuto"),
          loopback(p.address) ? tr("Solo dal server") : anyAddress(p.address) ? tr("Tutta la rete") : p.address,
          buttons(
            ...(NOT_WEB.has(p.port) ? [] : [button(tr("Apri nel browser"), async () => invoke("open_local", { port: await forward(p), https: HTTPS.has(p.port) }))]),
            button(tr("Copia indirizzo locale"), async () => {
              const at = `localhost:${await forward(p)}`;
              await writeText(at);
              toast(tr`${at} copiato. Funziona finché tieni aperta questa scheda.`);
            })),
        ];
      }), tr("Nessuna porta in ascolto."));
    }
    redraw();
  }

  // ---- ricerca nei file ----

  let runId = "";
  const where = h("input", { required: true, "aria-label": tr("Cartella") });
  const what = h("input", { required: true, placeholder: tr("Testo da cercare"), "aria-label": tr("Testo da cercare") });
  const seek = h("button", { type: "submit", className: "primary" }, tr("Cerca"));
  const halt = h("button", { type: "button", hidden: true, onclick: () => stopSearch() }, tr("Interrompi"));
  const outcome = h("p", { role: "status" });
  const hits = h("div", {});
  const search = h("div", { className: "in-files" },
    h("form", { onsubmit: (e: Event) => { e.preventDefault(); void runSearch(); } }, what, where, seek, halt), outcome, hits);

  function stopSearch() {
    if (runId) void invoke("fleet_cancel", { runId });
  }

  async function runSearch() {
    const text = what.value;
    const path = where.value.trim();
    if (runId || !text) return;
    const connId = tab.connId;
    runId = uid();
    seek.disabled = true;
    halt.hidden = false;
    hits.replaceChildren();
    outcome.textContent = tr("Ricerca in corso…");
    try {
      const r = await invoke<Found>("server_grep", { connId, runId, path, text });
      const n = r.hits.length;
      const count = n ? (n === 1 ? tr("1 risultato") : tr`${n} risultati`) : r.end === "done" ? tr("Nessun file contiene questo testo") : tr("Nessun risultato finora");
      const ends = { done: "", limit: tr("Mi sono fermato qui: restringi la ricerca per vedere il resto."), time: tr("Tempo scaduto dopo un minuto: prova con una cartella più piccola."), stopped: tr("Ricerca interrotta.") };
      outcome.textContent = [`${count}.`, ends[r.end]].filter(Boolean).join(" ");
      hits.replaceChildren(
        ...r.hits.map((x) => h("button", { type: "button", className: "hit", title: x.path, onclick: () => void openAt(x.path, x.line).catch((e) => fail(explain(e))) },
          h("span", {}, x.path.startsWith(`${path.replace(/\/+$/, "")}/`) ? x.path.slice(path.replace(/\/+$/, "").length + 1) : x.path, h("small", {}, `:${x.line}`)),
          h("code", {}, ...marked(x.text, text)))),
        note(tr("Sono esclusi i file che il tuo utente non può leggere, quelli binari e le cartelle .git, .svn, .hg e node_modules.")));
    } catch (e) {
      outcome.textContent = explain(e);
    } finally {
      runId = "";
      seek.disabled = false;
      halt.hidden = true;
    }
  }

  /** Evidenzia il testo trovato. */
  function marked(line: string, text: string): (string | Node)[] {
    const low = (t: string) => t.replace(/[A-Z]/g, (c) => c.toLowerCase());
    const at = low(line).indexOf(low(text));
    return at < 0 ? [line] : [line.slice(0, at), h("mark", {}, line.slice(at, at + text.length)), line.slice(at + text.length)];
  }

  /** Apre il file nell'editor, con la riga trovata selezionata e in vista. */
  async function openAt(path: string, line: number) {
    await edit(tab, path, () => {}, line);
  }

  /** Porta sul computer dell'utente una porta del server, una volta sola. */
  async function forward(p: Port): Promise<number> {
    const known = forwarded.get(p.port);
    if (known) return known;
    const targetHost = anyAddress(p.address) ? "localhost" : p.address;
    const local = await invoke<number>("tunnel_start", {
      connId: tab.connId, spec: { id: uid(), kind: "local", listenPort: 0, targetHost, targetPort: p.port },
    });
    forwarded.set(p.port, local);
    redraw();
    return local;
  }

  const sorry = (e: unknown) => {
    const text = explain(e);
    body.replaceChildren(h("p", { className: "empty" }, text, helpButton(text)));
  };

  async function refresh() {
    if (loading || !tab.connected) return;
    loading = true;
    const mine = turn;
    try {
      await fill();
    } catch (e) {
      if (turn === mine) {
        draw = null;
        sorry(e);
      }
    } finally {
      if (turn === mine) loading = false;
    }
  }

  /** Tiene la storia di CPU e memoria anche mentre si guarda altro, con meno richieste. */
  let sampled = 0;
  async function tick() {
    if (disposed) return;
    if (active === tab && !document.hidden && page === "overview") await refresh();
    else if (tab.connected && Date.now() - sampled > 15_000) {
      sampled = Date.now();
      await read<Snapshot>("snapshot").then(showSnapshot).catch(() => {});
    }
    timer = window.setTimeout(tick, 3000);
  }

  function go(p: Page) {
    page = p;
    turn++;
    loading = false;
    draw = null;
    filter.value = "";
    filter.hidden = p === "overview" || p === "search";
    [...nav.children].forEach((b, i) => b.setAttribute("aria-selected", String(Object.keys(PAGES)[i] === p)));
    body.replaceChildren(h("p", { className: "empty" }, tab.connected ? (p === "space" ? tr`Calcolo dello spazio in ${folder}. Può richiedere qualche minuto…` : tr("Lettura in corso…")) : tr("In attesa della connessione…")));
    void refresh();
  }

  async function connect(force = false) {
    again.hidden = true;
    forwarded.clear();
    try {
      await tab.connect(force);
      paintAdmin();
      view.live = true;
      go(page);
    } catch (e) {
      paintAdmin();
      view.live = false;
      sorry(e);
    }
    again.hidden = false;
    tab.changed();
  }

  filter.oninput = redraw;
  const view: View = {
    el: h("div", { className: "view dash" },
      h("header", {}, title, filter, toggle, button(tr("Modifica sicura…"), () => (tab.connected ? openSafe(s, tab.connId) : undefined)), button(tr("Aggiorna"), refresh), again, button(tr("Controlla…"), () => openCheckup([s.id])), button(tr("Terminale"), () => openTab(s), "primary")),
      nav, strip, body),
    live: false,
    start: () => {
      go("overview");
      void connect().then(() => { if (!disposed) void tick(); });
    },
    lost: () => {
      view.live = false;
      tab.changed();
      if (settings.reconnect) setTimeout(() => { if (!disposed && !view.live) void connect(true); }, 500);
      else body.replaceChildren(h("p", { className: "empty" }, tr("Connessione interrotta.")));
    },
    dispose: () => { disposed = true; clearTimeout(timer); stopSearch(); },
  };
  return view;
}

export const openServer = (s: Session) => openExtra(s, "Server", dashboard);
openers.server = openServer;
