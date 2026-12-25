// Dati inventati per le immagini delle pagine d'aiuto, sopra il motore finto di prove/velocita.
// La lingua arriva dall'indirizzo della pagina: #it oppure #en.
(() => {
  const it = location.hash !== "#en";
  const base = window.__TAURI_INTERNALS__;
  const session = (id, name, folder, host, user, env, openWith) => ({
    id, name, folder, protocol: "ssh", host, port: 22, user, auth: "auto", keyPath: "", certificate: "", agent: "", agentKey: "", identity: "", jump: "", startCommand: "", openWith, notes: "", env,
    tags: [], favorite: id === "web", tunnels: [], proxy: { kind: "", host: "", port: 0, user: "", command: "" }, legacy: false, linked: false, x11: false, agentForward: false, keepalive: 0, baud: 115200,
    dataBits: 8, parity: "", stopBits: 1, flow: "", pasteDelay: 0, scheme: "", termType: "", envVars: [], log: "", versions: "", keep: false,
  });
  // Indirizzi riservati agli esempi (RFC 5737).
  const sessions = [
    session("web", it ? "Sito del negozio" : "Shop website", "", "192.0.2.10", "anna", "", "files"),
    session("db", it ? "Server del database" : "Database server", "", "192.0.2.20", "anna", "", "terminal"),
  ];
  const file = (dir, name, size, isDir = false) => ({ name, path: `${dir}/${name}`, isDir, isLink: false, size, mtime: 1.767e9 - size, perms: isDir ? "drwxr-xr-x" : "-rw-r--r--", mode: isDir ? 0o755 : 0o644 });
  const here = "/Users/anna/sito", there = "/home/anna/public_html";
  const step = (title, text, cmd, check, out) => ({ title, text, cmd, check, out });
  const guide = it
    ? ["Aggiornare il sito", "Mettere online la versione nuova del sito.", [
      step("Entrare nella cartella del sito", "Tutti i comandi seguenti partono da qui.", "cd /var/www/sito", false, []),
      step("Scaricare la versione nuova", "Prende le ultime modifiche.", "git pull", true, ["Updating 4f1c2ab..9d03e77", "Fast-forward", " index.html | 12 ++++++------"]),
      step("Ricaricare il server web", "Le pagine nuove sono visibili subito.", "sudo systemctl reload nginx", false, [])]]
    : ["Update the website", "Put the new version of the website online.", [
      step("Go to the website folder", "All the commands below start from here.", "cd /var/www/site", false, []),
      step("Download the new version", "It gets the latest changes.", "git pull", true, ["Updating 4f1c2ab..9d03e77", "Fast-forward", " index.html | 12 ++++++------"]),
      step("Reload the web server", "The new pages are visible right away.", "sudo systemctl reload nginx", false, [])]];
  const acts = guide[2].map((s, i) => ({ cmd: s.cmd, code: 0, took: 400, at: 1.767e12 + i * 6e4, out: s.out, keep: true }));
  const commands = {
    data_load: ({ name }) => ({
      settings: { language: it ? "it" : "en", reopen: false },
      recordings: [{ id: "r1", name: guide[0], where: sessions[0].name, at: 1.767e12, acts, guide: { title: guide[0], goal: guide[1], steps: guide[2], by: "plain", made: 1.767e12 } }],
    })[name] ?? null,
    sessions_list: () => sessions,
    local_list: () => ({ path: here, entries: [file(here, it ? "immagini" : "images", 0, true), file(here, "contatti.html", 4210), file(here, "index.html", 9340), file(here, "stile.css", 2875)] }),
    sftp_list: () => ({ path: there, entries: [file(there, it ? "immagini" : "images", 0, true), file(there, "index.html", 9120)] }),
    place_info: () => ({ byShell: false, commands: true }),
    keys_list: () => [{ name: "id_ed25519", path: "/Users/anna/.ssh/id_ed25519", kind: "ssh-ed25519", fingerprint: "SHA256:Zp4mYt0c8QkXr2vN7sLhB1wEo5uGdJ9iKf3aTqRx6Ws", public: "ssh-ed25519 AAAA esempio" }],
  };
  const functions = new Map(), events = new Map();
  window.guida = {
    /** Errore con cui rispondono le prossime connessioni. */
    refuse: "",
    calls: [],
    emit(name, payload) { for (const id of events.get(name) ?? []) functions.get(id)?.({ event: name, id: 0, payload }); },
  };
  window.__TAURI_INTERNALS__ = {
    ...base,
    transformCallback(f, once) {
      const id = base.transformCallback(f, once);
      functions.set(id, f);
      return id;
    },
    async invoke(cmd, args = {}, options) {
      window.guida.calls.push([cmd, args]);
      if (cmd === "plugin:event|listen") events.set(args.event, [...(events.get(args.event) ?? []), args.handler]);
      if (cmd === "connect" && window.guida.refuse) throw window.guida.refuse;
      return commands[cmd]?.(args) ?? base.invoke(cmd, args, options);
    },
  };
})();
