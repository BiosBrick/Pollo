// Cruscotto di un server: stato, processi, servizi, container e porte.
import { invoke } from "@tauri-apps/api/core";
import { writeText } from "@tauri-apps/plugin-clipboard-manager";
import { bytes, explain, label, uid, type Session } from "./api";
import { PercentChart } from "./chart";
import { settings } from "./settings";
import { active, openers, openExtra, openTab, type Tab, type View } from "./terminal";
import { confirm, fail, h, toast } from "./ui";
import { tr } from "./i18n";

type Page = "overview" | "processes" | "services" | "containers" | "ports" | "space";
const PAGES: Record<Page, string> = { overview: tr("Panoramica"), processes: tr("Processi"), services: tr("Servizi"), containers: tr("Container"), ports: tr("Porte"), space: tr("Spazio") };
const quote = (p: string) => `'${p.replace(/'/g, `'\\''`)}'`;

/** Divide l'istantanea nelle sezioni aperte da righe "@nome". */
function sections(text: string): Record<string, string[]> {
  const out: Record<string, string[]> = {};
  let now: string[] = [];
  for (const line of text.split("\n")) {
    const m = /^@(\w+)$/.exec(line);
    if (m) now = out[m[1]] = [];
    else if (line.trim()) now.push(line);
  }
  return out;
}

function uptime(seconds: number) {
  const d = Math.floor(seconds / 86400);
  const hours = Math.floor((seconds % 86400) / 3600);
  if (d) return tr`${d} ${d === 1 ? tr("giorno") : tr("giorni")} e ${hours} h`;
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

/** Legge l'output di `ss` o di `netstat`. */
function parsePorts(text: string): Port[] {
  const found = new Map<number, Port>();
  for (const line of text.split("\n")) {
    const f = line.trim().split(/\s+/);
    // In entrambi i formati l'indirizzo locale è il quarto campo.
    const m = /^(.*):(\d+)$/.exec(f[3] ?? "");
    if (!m) continue;
    const process = /users:\(\("([^"]+)"/.exec(line)?.[1] ?? /\s\d+\/([^\s:]+)/.exec(line)?.[1] ?? "";
    const p = { port: +m[2], address: m[1].replace(/^\[|\]$/g, "").replace(/%.*$/, ""), process };
    const old = found.get(p.port);
    if (!old || (loopback(old.address) && !loopback(p.address))) found.set(p.port, p);
  }
  return [...found.values()].sort((a, b) => a.port - b.port);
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
  let cpuBefore: { idle: number; total: number } | null = null;
  let netBefore: { t: number; rx: number; tx: number } | null = null;
  /** Porta del server -> porta locale già aperta. */
  const forwarded = new Map<number, number>();

  const cpu = new PercentChart("CPU");
  const ram = new PercentChart(tr("Memoria"));
  const net = h("strong", { className: "value small" }, "…");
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
    tile(tr("Rete"), net),
    tile(tr("Acceso da"), up, upNote),
    h("div", { className: "tile wide" }, h("span", { className: "what" }, tr("Dischi")), disks));

  function button(text: string, run: () => unknown, className = "") {
    return h("button", { type: "button", className, onclick: () => void (async () => run())().catch((e) => fail(explain(e))) }, text);
  }

  const read = (what: string) => invoke<string>("server_read", { connId: tab.connId, what });

  async function act(kind: string, target: string, action: string, ask?: string) {
    if (ask || s.env === "prod") {
      const prod = s.env === "prod" ? tr`\n\nAttenzione: ${label(s)} è in produzione.` : "";
      if (!(await confirm(ask ?? tr`Avviare ${target}?`, tr`Su ${label(s)}.${prod}`, tr("Conferma")))) return;
    }
    await invoke("server_act", { connId: tab.connId, kind, target, action });
    toast(tr("Fatto"));
    await refresh();
  }

  function showSnapshot(text: string) {
    const x = sections(text);
    const [os, host, kernel, cpus] = x.os?.length === 4 ? x.os : ["", ...(x.os ?? []), "", ""];
    title.textContent = [label(s), os || host].filter(Boolean).join(", ");
    const c = x.cpu?.[0]?.trim().split(/\s+/).slice(1, 9).map(Number);
    if (c?.length) {
      const total = c.reduce((a, b) => a + b, 0);
      const idle = c[3] + (c[4] ?? 0);
      if (cpuBefore && total > cpuBefore.total) cpu.add(100 * (1 - (idle - cpuBefore.idle) / (total - cpuBefore.total)), `${cpus || "?"} CPU`);
      cpuBefore = { idle, total };
    }
    const mem = Object.fromEntries((x.mem ?? []).map((l) => [l.split(":")[0], parseInt(l.split(":")[1]) * 1024]));
    if (mem.MemTotal) {
      const used = mem.MemTotal - (mem.MemAvailable ?? mem.MemFree);
      ram.add((100 * used) / mem.MemTotal, tr`${bytes(used)} di ${bytes(mem.MemTotal)}`);
    }
    const l = x.load?.[0]?.split(" ");
    load.textContent = l ? l[0] : tr("Non disponibile");
    loadNote.textContent = l ? tr`${l[1]} negli ultimi 5 minuti, ${l[2]} negli ultimi 15` : tr("Dettagli disponibili solo sui server Linux");
    let rx = 0;
    let tx = 0;
    for (const line of x.net ?? []) {
      const m = /^\s*([^:\s]+):\s*(.*)$/.exec(line);
      // Le interfacce virtuali conterebbero due volte lo stesso traffico.
      if (!m || /^(lo|docker|br-|veth|virbr|tun|tap|wg)/.test(m[1])) continue;
      const f = m[2].trim().split(/\s+/).map(Number);
      rx += f[0];
      tx += f[8];
    }
    const now = performance.now();
    if (netBefore && x.net?.length) {
      const sec = (now - netBefore.t) / 1000;
      net.textContent = `↓ ${bytes(Math.max(0, rx - netBefore.rx) / sec)}/s  ↑ ${bytes(Math.max(0, tx - netBefore.tx) / sec)}/s`;
    }
    netBefore = { t: now, rx, tx };
    const secs = parseFloat(x.up?.[0] ?? "");
    up.textContent = Number.isNaN(secs) ? tr("Non disponibile") : uptime(secs);
    upNote.textContent = kernel ? `Kernel ${kernel}` : "";
    const rows = (x.df ?? []).slice(1).map((line) => /^(\S+)\s+(\d+)\s+(\d+)\s+(\d+)\s+(\d+)%\s+(.*)$/.exec(line.trim()))
      .filter((m) => !!m && +m[2] > 0 && !/^(tmpfs|devtmpfs|overlay|shm|udev|efivarfs|\/dev\/loop)/.test(m[1])) as RegExpExecArray[];
    disks.replaceChildren(...rows.map((m) => {
      const pct = +m[5];
      const level = pct >= 95 ? tr("Quasi pieno") : pct >= 85 ? tr("Da tenere d'occhio") : "";
      return h("div", { className: `disk ${pct >= 95 ? "full" : pct >= 85 ? "high" : ""}` },
        h("span", { className: "name", title: m[1] }, m[6]),
        h("span", { className: "meter" }, h("i", { style: `width:${Math.min(100, pct)}%` })),
        h("small", {}, tr`${pct}%, liberi ${bytes(+m[4] * 1024)}${level ? `. ${level}` : ""}`));
    }));
    if (!rows.length) disks.append(h("small", {}, tr("Nessun dato")));
    return x;
  }

  function table(heads: string[], rows: (string | Node)[][], empty: string) {
    const q = filter.value.trim().toLowerCase();
    const shown = rows.filter((r) => r.some((c) => typeof c === "string" && c.toLowerCase().includes(q)));
    if (!shown.length) return h("p", { className: "empty" }, rows.length ? tr("Nessuna riga corrisponde al filtro.") : empty);
    return h("table", {},
      h("thead", {}, h("tr", {}, ...heads.map((t) => h("th", {}, t)))),
      h("tbody", {}, ...shown.map((r) => h("tr", {}, ...r.map((c) => h("td", {}, c))))));
  }
  const buttons = (...b: Node[]) => h("div", { className: "acts" }, ...b);

  /** Dati dell'ultima lettura, per ridisegnare quando cambia il filtro. */
  let draw: (() => Node) | null = null;
  const redraw = () => { if (draw) body.replaceChildren(draw()); };

  async function fill() {
    const mine = page;
    const now = turn;
    if (mine === "overview" || mine === "processes") {
      const text = await read("snapshot");
      if (turn !== now) return;
      const x = showSnapshot(text);
      if (mine === "overview") {
        if (body.firstChild !== overview) body.replaceChildren(overview);
        draw = null;
        return;
      }
      draw = () => table(["PID", tr("Utente"), tr("CPU media"), tr("Memoria"), tr("Programma"), ""],
        (x.ps ?? []).map((line) => {
          const f = line.trim().split(/\s+/);
          const cmd = f.slice(4).join(" ");
          return [f[0], f[1], `${f[2]}%`, `${f[3]}%`, cmd, buttons(
            button(tr("Termina"), () => act("process", f[0], "stop", tr`Terminare ${cmd} (${f[0]})?`)),
            button(tr("Forza"), () => act("process", f[0], "kill", tr`Forzare la chiusura di ${cmd} (${f[0]})? Il programma non potrà salvare i dati.`)))];
        }), tr("Elenco dei processi non disponibile su questo server."));
    } else if (mine === "services") {
      const text = await read("services");
      if (turn !== now) return;
      const states: Record<string, string> = { running: tr("In esecuzione"), exited: tr("Completato"), failed: tr("Non riuscito"), dead: tr("Fermo") };
      const rows = text.split("\n").map((l) => l.trim().split(/\s+/)).filter((f) => f.length >= 4 && f[1] !== "not-found")
        // Prima quelli con problemi.
        .sort((a, b) => +(b[3] === "failed") - +(a[3] === "failed") || +(b[3] === "running") - +(a[3] === "running"));
      draw = () => table([tr("Servizio"), tr("Stato"), tr("Descrizione"), ""], rows.map((f) => {
        const on = f[2] === "active";
        return [f[0].replace(/\.service$/, ""), states[f[3]] ?? f[3], f.slice(4).join(" "), buttons(
          button("Log", () => openTab(s, `journalctl -u ${quote(f[0])} -n 100 -f`)),
          ...(on
            ? [button(tr("Riavvia"), () => act("service", f[0], "restart", tr`Riavviare ${f[0]}?`)), button(tr("Ferma"), () => act("service", f[0], "stop", tr`Fermare ${f[0]}?`))]
            : [button(tr("Avvia"), () => act("service", f[0], "start"))]))];
      }), tr("Nessun servizio."));
    } else if (mine === "containers") {
      const text = await read("containers");
      if (turn !== now) return;
      const rows = text.split("\n").filter((l) => l.includes("\t")).map((l) => l.split("\t"));
      draw = () => table([tr("Container"), tr("Stato"), tr("Immagine"), ""], rows.map(([name, state, status, image]) => [name, status, image, buttons(
        button("Log", () => openTab(s, `docker logs -f --tail 200 ${quote(name)}`)),
        ...(state === "running"
          ? [
              button("Shell", () => openTab(s, `docker exec -it ${quote(name)} sh`)),
              button(tr("Riavvia"), () => act("container", name, "restart", tr`Riavviare ${name}?`)),
              button(tr("Ferma"), () => act("container", name, "stop", tr`Fermare ${name}?`)),
            ]
          : [button(tr("Avvia"), () => act("container", name, "start"))]))]), tr("Nessun container."));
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
      const list = parsePorts(await read("ports"));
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

  async function refresh() {
    if (loading || !tab.connected) return;
    loading = true;
    const mine = turn;
    try {
      await fill();
    } catch (e) {
      if (turn === mine) {
        draw = null;
        body.replaceChildren(h("p", { className: "empty" }, explain(e)));
      }
    } finally {
      if (turn === mine) loading = false;
    }
  }

  async function tick() {
    if (disposed) return;
    if (active === tab && !document.hidden && page === "overview") await refresh();
    timer = window.setTimeout(tick, 3000);
  }

  function go(p: Page) {
    page = p;
    turn++;
    loading = false;
    draw = null;
    filter.value = "";
    filter.hidden = p === "overview";
    [...nav.children].forEach((b, i) => b.setAttribute("aria-selected", String(Object.keys(PAGES)[i] === p)));
    body.replaceChildren(h("p", { className: "empty" }, tab.connected ? (p === "space" ? tr`Calcolo dello spazio in ${folder}. Può richiedere qualche minuto…` : tr("Lettura in corso…")) : tr("In attesa della connessione…")));
    void refresh();
  }

  async function connect(force = false) {
    again.hidden = true;
    forwarded.clear();
    try {
      await tab.connect(force);
      view.live = true;
      go(page);
    } catch (e) {
      view.live = false;
      body.replaceChildren(h("p", { className: "empty" }, explain(e)));
    }
    again.hidden = false;
    tab.changed();
  }

  filter.oninput = redraw;
  const view: View = {
    el: h("div", { className: "view dash" },
      h("header", {}, title, filter, button(tr("Aggiorna"), refresh), again, button(tr("Terminale"), () => openTab(s), "primary")),
      nav, body),
    live: false,
    start: () => {
      go("overview");
      void connect().then(() => { if (!disposed) void tick(); });
    },
    lost: () => {
      view.live = false;
      tab.changed();
      if (settings.reconnect) setTimeout(() => { if (!disposed && !view.live) void connect(true); }, 2000);
      else body.replaceChildren(h("p", { className: "empty" }, tr("Connessione interrotta.")));
    },
    dispose: () => { disposed = true; clearTimeout(timer); },
  };
  return view;
}

export const openServer = (s: Session) => openExtra(s, "Server", dashboard);
openers.server = openServer;
