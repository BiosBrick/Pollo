// Motore finto per misurare la pagina da sola: risponde ai comandi di Tauri con dati inventati.
// Viaggia come testo verso il browser, prima di ogni altro script.
(() => {
  const FILES = 20000, CONNECTIONS = 2000, BLOCK = 65536;
  const session = (i) => ({
    id: `c${i}`, name: `server-${i}`, folder: i % 7 ? `Clienti/Gruppo ${i % 40}` : "", protocol: "ssh", host: `10.0.${i >> 8}.${i & 255}`, port: 22, user: "anna",
    auth: "auto", keyPath: "", certificate: "", agent: "", agentKey: "", identity: "", jump: "", startCommand: "", openWith: "", notes: i % 5 ? "" : `Nota ${i}`, env: ["", "dev", "test", "prod"][i % 4],
    tags: i % 3 ? ["web"] : ["db", "backup"], favorite: i % 200 === 0, tunnels: [], proxy: { kind: "", host: "", port: 0, user: "", command: "" },
    legacy: false, linked: false, x11: false, agentForward: false, keepalive: 0, baud: 115200, dataBits: 8, parity: "", stopBits: 1, flow: "", pasteDelay: 0,
    scheme: "", termType: "", envVars: [], log: "", versions: "", keep: false,
  });
  const files = Array.from({ length: FILES }, (_, i) => ({
    name: `documento-${i}.txt`, path: `/dati/documento-${i}.txt`, isDir: i < 50, isLink: false, size: i * 37, mtime: 1.7e9 + i * 60, perms: "-rw-r--r--", mode: 0o644,
  }));
  // Righe di registro, con colori e lunghezze diverse.
  let text = "";
  for (let i = 0; text.length < BLOCK; i++) text += `\x1b[90m2026-01-0${1 + (i % 9)} 10:${10 + (i % 50)}:07\x1b[0m \x1b[${31 + (i % 6)}mservizio[${i}]\x1b[0m richiesta ${(i * 7919) % 100000} da 10.0.${i % 256}.7 in ${i % 900} ms${" .".repeat(i % 30)}\r\n`;
  const block = new TextEncoder().encode(text.slice(0, BLOCK - 2) + "\r\n").buffer;

  const callbacks = new Map(), events = new Map(), terms = new Map();
  let ids = 0;
  const send = (t, message) => callbacks.get(t.channel)?.({ index: t.index++, message });
  const say = (t, s) => send(t, new TextEncoder().encode(s).buffer);
  const commands = {
    data_load: ({ name }) => (name === "settings" ? { language: "it", reopen: false } : null),
    sessions_list: () => (location.hash === "#catalogo" ? Array.from({ length: CONNECTIONS }, (_, i) => session(i)) : []),
    sftp_list: ({ path }) => ({ path: path || "/dati", entries: files }),
    requests_take: () => finto.requests.splice(0),
    shell_open: ({ termId, onOutput }) => {
      const t = { channel: onOutput.id, index: 0, acked: 0, sent: 0, total: 0 };
      terms.set(termId, t);
      setTimeout(() => say(t, "prova$ "));
      return "";
    },
    term_ack: ({ id, bytes }) => {
      const t = terms.get(id);
      t.acked += bytes;
      t.pour?.();
    },
    ai_status: () => ({ phase: "unsupported" }),
  };
  const LISTS = /^(backup_check|shells_list|conn_info|requests_take|keep_list|tunnels_list|identities_list|team_list|keys_list|agents_list|serial_ports)$/;
  const finto = (window.finto = {
    requests: [],
    open(n) {
      for (let i = 0; i < n; i++) finto.requests.push({ kind: "target", address: { user: "anna", host: `prova-${++ids}`, port: 22 } });
      for (const id of events.get("requests") ?? []) callbacks.get(id)?.({ event: "requests", id: 0, payload: null });
    },
    get terms() { return [...terms.values()].filter((t) => t.index).length; },
    /** Manda `bytes` all'ultimo terminale, con lo stesso limite in volo del motore vero. */
    pour: (bytes) => new Promise((done) => {
      const t = [...terms.values()].at(-1);
      Object.assign(t, { sent: 0, acked: 0 });
      t.pour = () => {
        while (t.sent < bytes && t.sent - t.acked < 1024 * 1024) { t.sent += BLOCK; send(t, block.slice(0)); }
        if (t.acked >= bytes) { t.pour = null; done(); }
      };
      t.pour();
    }),
  });
  window.__TAURI_EVENT_PLUGIN_INTERNALS__ = { unregisterListener() {} };
  window.__TAURI_INTERNALS__ = {
    metadata: { currentWindow: { label: "main" }, currentWebview: { windowLabel: "main", label: "main" } },
    transformCallback: (f) => (callbacks.set(++ids, f), ids),
    unregisterCallback: (id) => callbacks.delete(id),
    async invoke(cmd, args = {}) {
      if (cmd === "plugin:event|listen") {
        events.set(args.event, [...(events.get(args.event) ?? []), args.handler]);
        return args.handler;
      }
      if (/available_monitors/.test(cmd)) return [];
      if (/is_(fullscreen|minimized|maximized)$/.test(cmd)) return false;
      return commands[cmd]?.(args) ?? (LISTS.test(cmd) ? [] : null);
    },
  };
})();
