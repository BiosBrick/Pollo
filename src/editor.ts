// Finestre "Modifica connessione" e "Nuovo tunnel", con lo stile di "Nuovo".
import { open } from "@tauri-apps/plugin-dialog";
import { address, emptySession, ENVS, isSsh, label, parseTarget, PORTS, protocol, uid, type Protocol, type Session, type TunnelSpec } from "./api";
import { ago, allSessions, allTags, cleanFolder, copySsh, folders, parseTags, removeSessions, saveSession, tone, usage } from "./sessions";
import type { Recipe } from "./recipes";
import { openSession } from "./terminal";
import { confirm, fail, h, icon, iconButton, type IconName } from "./ui";
import { BAUDS, field, portPicker, tester } from "./wizard";
import { tr } from "./i18n";

let groups = 0;
/** Scelta tra poche voci con icona: pulsanti di opzione veri, usabili da tastiera. */
function segs<T extends string>(name: string, list: [value: T, text: string, icon?: IconName][], value: T, cls = "") {
  const group = `segs-${++groups}`;
  const inputs = list.map(([v]) => h("input", { type: "radio", name: group, value: v, checked: v === value }));
  const el = h("div", { className: `segs ${cls}`, role: "radiogroup", "aria-label": name },
    ...list.map(([v, text, ic], i) => h("label", { "data-value": v }, inputs[i], h("span", {}, ic && icon(ic), text))));
  return {
    el,
    get value() { return inputs.find((i) => i.checked)!.value as T; },
    set value(v: T) { for (const i of inputs) i.checked = i.value === v; },
  };
}

/** Interruttore con spiegazione. */
function toggle(text: string, hint: string, on: boolean) {
  const input = h("input", { type: "checkbox", className: "switch", role: "switch", checked: on });
  return { input, el: h("label", { className: "flip" }, h("span", {}, h("strong", {}, text), hint && h("small", {}, hint)), input) };
}

/** Etichette come gettoni: Invio o virgola aggiunge, Canc toglie l'ultima. */
function tagInput(start: string[], onChange: () => void) {
  let list = [...start];
  const input = h("input", { placeholder: tr("Scrivi e premi Invio"), "aria-label": tr("Etichette") });
  const box = h("div", { className: "tokens" });
  const more = h("div", { className: "chips" });
  const paint = () => {
    box.replaceChildren(...list.map((t) => h("span", { className: "token" }, t, iconButton("close", tr`Togli ${t}`, () => { list = list.filter((x) => x !== t); changed(); }))), input);
    more.replaceChildren(...allTags().filter((t) => !list.includes(t)).slice(0, 8).map((t) => h("button", { type: "button", className: "chip", onclick: () => { list.push(t); changed(); } }, `+ ${t}`)));
  };
  const changed = () => { paint(); onChange(); };
  const commit = () => {
    const found = parseTags(input.value);
    input.value = "";
    if (!found.length) return;
    list = [...new Set([...list, ...found])];
    changed();
    input.focus();
  };
  input.onkeydown = (e) => {
    if ((e.key === "Enter" && input.value.trim()) || e.key === ",") { e.preventDefault(); commit(); }
    else if (e.key === "Backspace" && !input.value && list.length) { list.pop(); changed(); input.focus(); }
  };
  paint();
  // Ciò che è scritto ma non ancora confermato vale lo stesso.
  return { el: h("div", {}, box, more), get value() { return [...new Set([...list, ...parseTags(input.value)])]; } };
}

/** Percorso disegnato: da questo computer fino alla destinazione. */
function route(stops: [IconName, string][]) {
  return h("ol", { className: "route" }, ...stops.map(([i, t]) => h("li", {}, icon(i), h("span", {}, t))));
}

/** Mostra o nasconde un blocco; nascosto non conta per i controlli del modulo. */
const show = (el: HTMLElement, on: boolean) => {
  el.hidden = !on;
  for (const i of el.querySelectorAll<HTMLInputElement>("input, select, textarea")) i.disabled = !on;
};

const glyph = (p: Protocol): IconName => (p === "vnc" || p === "rdp" ? "screen" : p === "serial" ? "cable" : p === "telnet" ? "globe" : "term");

export function editSession(s: Session = emptySession(), ok = tr("Salva")): Promise<Session | null> {
  return new Promise((resolve) => {
    let result: Session | null = null;
    const start = protocol(s);
    const quiet = (name: IconName, text: string, run: () => unknown, cls = "") =>
      h("button", { type: "button", className: `quiet ${cls}`, onclick: () => void (async () => run())().catch(fail) }, icon(name), text);

    // ---- connessione ----
    const kind = segs<Protocol>(tr("Tipo"), [["ssh", "SSH", "term"], ["vnc", "VNC", "screen"], ["rdp", "RDP", "screen"], ["telnet", "Telnet", "globe"], ["serial", tr("Cavo"), "cable"]], start, "kinds");
    const about = h("small", { className: "kind-note" });
    const host = h("input", { value: start === "serial" ? "" : s.host, required: true, placeholder: tr("server.esempio.it") });
    const port = h("input", { type: "number", min: "1", max: "65535", value: s.id || s.port !== PORTS[start] ? String(s.port || "") : "" });
    const user = h("input", { value: s.user });
    const name = h("input", { value: s.name, placeholder: tr("Il mio sito") });
    const device = portPicker(start === "serial" ? s.host : "", () => paint());
    const baud = h("select", {}, ...[...new Set([...BAUDS, s.baud || 115200])].sort((a, b) => a - b).map((b) => h("option", { value: String(b) }, `${b} baud`)));
    baud.value = String(s.baud || 115200);

    // ---- accesso ----
    const auth = segs<Session["auth"]>(tr("Accesso"), [["auto", tr("Automatico"), "star"], ["password", "Password", "keys"], ["key", tr("File di chiave"), "key"]], s.auth);
    const authNote = h("small", { className: "kind-note" });
    const keyPath = h("input", { value: s.keyPath, required: true, placeholder: "~/.ssh/id_ed25519" });
    const browse = async () => {
      const p = await open({ title: tr("Chiave privata") });
      if (typeof p === "string") { keyPath.value = p; paint(); }
    };
    const secret = h("input", { type: "password", placeholder: s.id ? tr("Lascia vuoto per non cambiarla") : tr("Facoltativa") });
    const forget = toggle(tr("Dimentica quella salvata"), tr("Ti verrà chiesta alla prossima connessione"), false);

    // ---- catalogo ----
    const folder = h("input", { value: s.folder, placeholder: tr("Clienti/Acme") });
    const known = h("div", { className: "chips" }, ...folders().slice(0, 8).map((f) => h("button", { type: "button", className: "chip", onclick: () => { folder.value = f; paint(); } }, f)));
    const env = segs<Session["env"]>(tr("Ambiente"), [["", tr("Nessuno")], ["dev", ENVS.dev], ["test", ENVS.test], ["prod", ENVS.prod]], s.env, "envs");
    const tags = tagInput(s.tags, () => paint());
    const favorite = toggle(tr("Tra i preferiti"), tr("In cima alla schermata iniziale"), s.favorite);
    const notes = h("textarea", { rows: 3, value: s.notes, placeholder: tr("Referente, scadenze, istruzioni. Non scrivere qui le password.") });

    // ---- avanzate ----
    const openWith = segs<string>(tr("Quando la apri mostra"), [["terminal", tr("Terminale"), "term"], ["files", tr("File"), "folder"], ["server", tr("Cruscotto"), "pulse"]], s.openWith || "terminal");
    const command = h("input", { value: s.startCommand, placeholder: "cd /var/www" });
    const jump = h("select", {}, h("option", { value: "" }, tr("Connessione diretta")),
      ...allSessions().filter((x) => isSsh(x) && x.id !== s.id).map((x) => h("option", { value: x.id }, label(x))));
    jump.value = s.jump;
    const x11 = toggle(tr("Mostra qui le finestre grafiche (X11)"), tr("Attivalo solo per server fidati."), s.x11);
    const agent = toggle(tr("Inoltra ssh-agent"), tr("Il server potrà usare le tue chiavi finché sei connesso."), s.agentForward);

    const make = (): Session => {
      const type = kind.value;
      const serial = type === "serial";
      return {
        ...s,
        protocol: type, baud: +baud.value, x11: x11.input.checked, agentForward: agent.input.checked,
        host: serial ? device.value : host.value.trim(), port: serial ? 0 : port.value ? +port.value : PORTS[type],
        user: ["ssh", "rdp", "vnc"].includes(type) ? user.value.trim() : "", name: name.value.trim(), folder: cleanFolder(folder.value),
        env: env.value, tags: tags.value, favorite: favorite.input.checked, notes: notes.value.trim(),
        startCommand: command.value.trim(), openWith: openWith.value as Session["openWith"],
        auth: auth.value, keyPath: keyPath.value.trim(), jump: serial ? "" : jump.value,
      };
    };

    // ---- scheda a lato ----
    const badge = h("span", { className: "badge" });
    const shown = h("strong", { className: "name" });
    const where = h("small", { className: "name" });
    const pills = h("div", { className: "meta" });
    const path = h("div", {});
    const live = tester(make);
    const u = usage[s.id];
    const copy = quiet("copy", tr("Copia comando ssh"), () => copySsh(make()));
    const aside = h("aside", {},
      h("div", { className: "ticket" }, badge, h("div", {}, shown, where)), pills, live.el, path,
      u && h("p", {}, u.count === 1 ? tr`Aperta una volta, ${ago(u.last)}` : tr`Aperta ${u.count} volte, l'ultima ${ago(u.last)}`),
      copy);

    const fHost = field(tr("Indirizzo"), host);
    const fPort = field(tr("Porta"), port);
    const fUser = field(tr("Nome utente"), user);
    const fDevice = field(tr("Porta seriale"), device.el, tr("Se ne vedi più di una, scollega e ricollega il cavo: scelgo quella giusta."));
    const fBaud = field(tr("Velocità"), baud, tr("Se vedi caratteri strani, prova un'altra velocità."));
    const fAuth = h("div", { className: "field" }, h("span", {}, tr("Come entri")), auth.el, authNote);
    const fKey = h("div", { className: "field" }, h("span", {}, tr("Chiave privata")), h("div", { className: "picker" }, keyPath, h("button", { type: "button", onclick: () => void browse().catch(fail) }, tr("Sfoglia…"))));
    const fSecret = field(tr("Password o passphrase"), secret, tr("Salvata nel portachiavi del sistema, mai su file."));
    const noAccess = h("p", { className: "empty" }, tr("Per questo tipo di connessione non serve altro: se occorre una password ti verrà chiesta."));
    const fOpen = h("div", { className: "field" }, h("span", {}, tr("Quando la apri mostra")), openWith.el);
    const fCommand = field(tr("Comando iniziale"), command, tr("Scritto da solo nel terminale appena si apre"));
    const fJump = field(tr("Passa da (jump host)"), jump, tr("Per i server raggiungibili solo attraverso un altro"));
    const noMore = h("p", { className: "empty" }, tr("Nessuna opzione avanzata per questo tipo di connessione."));

    const pages: [IconName, string, HTMLElement][] = [
      ["cable", tr("Connessione"), h("section", {}, h("div", { className: "field" }, h("span", {}, tr("Tipo")), kind.el, about), h("div", { className: "pair" }, fHost, fPort), fDevice, fBaud, fUser, field(tr("Nome"), name))],
      ["key", tr("Accesso"), h("section", {}, fAuth, fKey, fSecret, forget.el, noAccess)],
      ["star", tr("Catalogo"), h("section", {}, field(tr("Cartella"), folder, tr("Usa / per creare sottocartelle")), known,
        h("div", { className: "field" }, h("span", {}, tr("Ambiente")), env.el, h("small", {}, tr("In Produzione l'app chiede conferma prima delle operazioni rischiose."))),
        h("div", { className: "field" }, h("span", {}, tr("Etichette")), tags.el), favorite.el, field(tr("Note"), notes))],
      ["gear", tr("Avanzate"), h("section", {}, fOpen, fCommand, fJump, x11.el, agent.el, noMore)],
    ];
    const tabs = pages.map(([i, text], n) => h("button", { type: "button", role: "tab", onclick: () => go(n) }, icon(i), text));
    const go = (n: number) => {
      pages.forEach(([, , el], i) => { el.hidden = i !== n; });
      tabs.forEach((t, i) => t.setAttribute("aria-selected", String(i === n)));
    };

    const NOTES: Record<Protocol, string> = {
      ssh: tr("Terminale, file e cruscotto di un server."), vnc: tr("Il desktop di un Mac o di un PC Linux."), rdp: tr("Il desktop di un PC Windows."),
      telnet: tr("Per apparati vecchi: il traffico non è cifrato."), serial: tr("Router, schede elettroniche e apparati seriali."),
    };
    const AUTH: Record<Session["auth"], string> = {
      auto: tr("Prova le chiavi del computer e poi la password."), password: tr("Usa solo la password."), key: tr("Usa una chiave precisa. Sotto puoi scrivere la sua passphrase."),
    };

    function paint() {
      const type = kind.value;
      const ssh = type === "ssh";
      const serial = type === "serial";
      show(fHost, !serial);
      show(fPort, !serial);
      show(fDevice, serial);
      show(fBaud, serial);
      show(fUser, ssh || type === "rdp" || type === "vnc");
      user.required = ssh;
      user.placeholder = ssh ? "root" : tr("Facoltativo");
      port.placeholder = String(PORTS[type]);
      about.textContent = NOTES[type];
      show(fAuth, ssh);
      show(fKey, ssh && auth.value === "key");
      show(fSecret, ssh || type === "vnc");
      show(forget.el, !!s.id && (ssh || type === "vnc"));
      noAccess.hidden = ssh || type === "vnc";
      authNote.textContent = AUTH[auth.value];
      show(fOpen, ssh);
      show(fCommand, ssh);
      show(fJump, !serial);
      show(x11.el, ssh);
      show(agent.el, ssh);
      noMore.hidden = !serial;

      const now = make();
      aside.dataset.tone = tone(now);
      badge.replaceChildren(icon(ssh && now.openWith === "files" ? "folder" : glyph(type)));
      shown.textContent = now.name || now.host || tr("La tua connessione");
      where.textContent = now.host ? address(now) : tr("server.esempio.it");
      pills.replaceChildren(...(now.env ? [h("span", { className: `env ${now.env}` }, ENVS[now.env])] : []), ...now.tags.map((t) => h("span", { className: "tag" }, t)));
      copy.hidden = !ssh || !now.host || !now.user;

      // Il percorso segue tutti i passaggi, anche quelli del jump host.
      const hops: [IconName, string][] = [];
      const seen = new Set([s.id]);
      for (let j = allSessions().find((x) => x.id === now.jump); j && !seen.has(j.id); j = allSessions().find((x) => x.id === j!.jump)) {
        seen.add(j.id);
        hops.unshift(["fleet", label(j)]);
      }
      path.replaceChildren(...(hops.length ? [route([["screen", tr("Questo computer")], ...hops, [glyph(type), now.name || now.host || "…"]])] : []));
      if (serial) device.plugged ? live.say("good", tr("Dispositivo collegato")) : live.say("wait", tr("Collega il cavo: compare qui da solo"));
      else if (hops.length) live.say("", tr("Passa da un altro server: la prova si fa al momento di connettersi"));
      else live.paint();
    }

    const spread = () => {
      const t = parseTarget(host.value);
      if (!t) return;
      kind.value = protocol(t);
      host.value = t.host;
      if (t.user) user.value = t.user;
      port.value = t.port === PORTS[protocol(t)] ? "" : String(t.port);
      paint();
    };
    host.onchange = spread;
    host.onpaste = () => setTimeout(spread);

    // ---- finestra ----
    const save = h("button", { type: "submit", className: "primary" }, ok);
    const both = h("button", { type: "submit" }, tr("Salva e connetti"));
    const form = h("form", { className: "details", noValidate: true },
      h("div", { className: "pages-body" }, ...pages.map(([, , el]) => el)), aside,
      h("footer", {},
        s.id && quiet("copy", tr("Duplica"), async () => { if (await leave()) void editSession({ ...structuredClone(s), id: "", name: tr`${label(s)} (copia)` }).catch(fail); }),
        s.id && quiet("trash", tr("Elimina"), async () => { await removeSessions([s]); if (!allSessions().some((x) => x.id === s.id)) d.close(); }, "bad"),
        h("span", { className: "grow" }), s.id && both, save));
    const d = h("dialog", { className: "wizard edit" },
      h("header", {}, h("h2", {}, s.id ? tr("Modifica connessione") : tr("Nuova connessione")), iconButton("close", tr("Chiudi"), () => void leave())),
      h("nav", { role: "tablist" }, ...tabs), h("div", { className: "stage" }, form));

    const first = JSON.stringify(make());
    const leave = async () => {
      const dirty = JSON.stringify(make()) !== first || secret.value || forget.input.checked;
      if (dirty && !(await confirm(tr("Scartare le modifiche?"), tr("Quello che hai cambiato non è stato salvato."), tr("Scarta")))) return false;
      d.close();
      return true;
    };
    d.oncancel = (e) => { if (e.target === d) { e.preventDefault(); void leave(); } };
    d.onclose = (e) => {
      if (e.target !== d) return;
      d.remove();
      resolve(result);
    };
    form.oninput = paint;
    form.onsubmit = async (e) => {
      e.preventDefault();
      spread();
      // Il campo da correggere può stare in un'altra sezione.
      const wrong = [...form.querySelectorAll<HTMLInputElement>("input, select, textarea")].find((i) => !i.checkValidity());
      if (wrong) {
        go(pages.findIndex(([, , el]) => el.contains(wrong)));
        wrong.reportValidity();
        return;
      }
      if (kind.value === "serial" && !device.value) return fail(tr("Collega un dispositivo seriale e riprova"));
      const connect = e.submitter === both;
      save.disabled = both.disabled = true;
      result = await saveSession(make(), secret.value ? secret.value : forget.input.checked ? "" : null);
      save.disabled = both.disabled = false;
      if (!result) return;
      d.close();
      if (connect) openSession(result);
    };
    go(0);
    paint();
    document.body.append(d);
    d.showModal();
    (s.id ? name : host).focus();
  });
}

/** Chiede i dati di un tunnel, mostrando la strada che faranno. */
export function newTunnel(server: string): Promise<TunnelSpec | null> {
  return new Promise((resolve) => {
    let result: TunnelSpec | null = null;
    const kind = segs<TunnelSpec["kind"]>(tr("Tipo"), [["local", tr("Verso il server")], ["remote", tr("Verso di me")], ["dynamic", tr("Tutto il traffico")]], "local");
    const note = h("small", { className: "kind-note" });
    const listen = h("input", { type: "number", min: "0", max: "65535", placeholder: tr("Automatica") });
    const host = h("input", { value: "localhost", required: true });
    const port = h("input", { type: "number", min: "1", max: "65535", required: true, placeholder: "80" });
    const ready = h("div", { className: "chips" }, ...([["Web", 80], ["PostgreSQL", 5432], ["MySQL", 3306], ["Redis", 6379], ["Grafana", 3000]] as const).map(([t, n]) =>
      h("button", { type: "button", className: "chip", onclick: () => { port.value = String(n); paint(); } }, `${t} ${n}`)));
    const target = h("div", {}, h("div", { className: "pair" }, field(tr("Host di destinazione"), host), field(tr("Porta"), port)), ready);
    const way = h("div", {});
    const sum = h("p", {});
    const NOTES = {
      local: tr("Apri sul tuo computer un servizio che gira sul server, per esempio un database."),
      remote: tr("Fai raggiungere al server un servizio che gira sul tuo computer."),
      dynamic: tr("Naviga attraverso il server con un proxy SOCKS5."),
    };
    function paint() {
      const k = kind.value;
      const at = listen.value && listen.value !== "0" ? listen.value : tr("porta automatica");
      const to = `${host.value || "…"}:${port.value || "…"}`;
      show(target, k !== "dynamic");
      note.textContent = NOTES[k];
      const me: [IconName, string] = ["screen", k === "remote" ? to : `localhost, ${at}`];
      const srv: [IconName, string] = ["fleet", k === "remote" ? `${server}, ${at}` : server];
      way.replaceChildren(route(k === "remote" ? [srv, me] : k === "local" ? [me, srv, ["cable", to]] : [me, srv, ["globe", tr("Internet, visto dal server")]]));
      sum.textContent = k === "remote" ? tr("Chi si collega a quella porta del server arriva al tuo computer.") : k === "local" ? tr("Il traffico viaggia cifrato dentro la connessione SSH.") : tr("Imposta il proxy nel browser con l'indirizzo che vedrai nell'elenco.");
    }
    const form = h("form", { className: "details" },
      h("div", {}, h("div", { className: "field" }, h("span", {}, tr("Direzione")), kind.el, note), target,
        field(tr("Porta in ascolto"), listen, tr("Vuota = scelta automaticamente"))),
      h("aside", { "data-tone": "green" }, h("div", { className: "ticket" }, h("span", { className: "badge" }, icon("cable")), h("div", {}, h("strong", { className: "name" }, tr("La strada dei dati")), h("small", { className: "name" }, server))), way, sum),
      h("footer", {}, h("button", { type: "submit", className: "primary" }, tr("Avvia"))));
    const d = h("dialog", { className: "wizard" },
      h("header", {}, h("h2", {}, tr("Nuovo tunnel")), iconButton("close", tr("Chiudi"), () => d.close())), h("div", { className: "stage" }, form));
    form.oninput = paint;
    form.onsubmit = (e) => {
      e.preventDefault();
      result = { id: uid(), kind: kind.value, listenPort: +listen.value || 0, targetHost: host.value.trim(), targetPort: +port.value || 0 };
      d.close();
    };
    d.onclose = () => { d.remove(); resolve(result); };
    paint();
    document.body.append(d);
    d.showModal();
    port.focus();
  });
}

/** Crea o modifica una ricetta, mostrando subito che cosa verrà chiesto. */
export function editRecipe(r?: Recipe): Promise<Recipe | null> {
  return new Promise((resolve) => {
    let result: Recipe | null = null;
    const name = h("input", { value: r?.name ?? "", required: true, placeholder: tr("Log del servizio") });
    const command = h("textarea", { rows: 5, spellcheck: false, className: "code", value: r?.command ?? "", required: true, placeholder: tr("journalctl -u {{servizio}} -n 100") });
    const run = toggle(tr("Esegui subito, senza aspettare Invio"), tr("Altrimenti il comando viene solo scritto nel terminale"), !!r?.run);
    const shown = h("strong", { className: "name" });
    const mode = h("small", { className: "name" });
    const preview = h("pre", { className: "recipe" });
    const asks = h("p", {});
    const paint = () => {
      shown.textContent = name.value.trim() || tr("La tua ricetta");
      mode.textContent = run.input.checked ? tr("Parte subito") : tr("Aspetta il tuo Invio");
      const text = command.value || command.placeholder;
      // Le parti dispari sono i nomi delle variabili.
      const parts = text.split(/\{\{\s*([^{}]+?)\s*\}\}/);
      preview.replaceChildren(...parts.map((p, i) => (i % 2 ? h("mark", {}, p) : p)));
      const names = [...new Set(parts.filter((_, i) => i % 2))];
      asks.textContent = names.length ? tr`Ti chiederò: ${names.join(", ")}` : tr("Non chiede nulla: il comando è sempre lo stesso.");
    };
    const variable = h("button", { type: "button", className: "chip", onclick: () => {
      const word = command.value.slice(command.selectionStart, command.selectionEnd) || tr("nome");
      const at = command.selectionStart + 2;
      command.setRangeText(`{{${word}}}`);
      command.focus();
      command.setSelectionRange(at, at + word.length);
      paint();
    } }, tr("+ Parte che cambia"));
    const form = h("form", { className: "details" },
      h("div", {}, field(tr("Nome"), name), field(tr("Comando"), command, tr("{{nome}} diventa una domanda al momento dell'uso.")), h("div", { className: "chips" }, variable), run.el),
      h("aside", { "data-tone": "violet" }, h("div", { className: "ticket" }, h("span", { className: "badge" }, icon("play")), h("div", {}, shown, mode)), preview, asks),
      h("footer", {}, h("button", { type: "submit", className: "primary" }, tr("Salva"))));
    const d = h("dialog", { className: "wizard" },
      h("header", {}, h("h2", {}, r ? tr("Modifica ricetta") : tr("Nuova ricetta")), iconButton("close", tr("Chiudi"), () => d.close())), h("div", { className: "stage" }, form));
    form.oninput = paint;
    form.onsubmit = (e) => {
      e.preventDefault();
      result = { id: r?.id ?? uid(), name: name.value.trim(), command: command.value.trimEnd(), run: run.input.checked };
      d.close();
    };
    d.onclose = () => { d.remove(); resolve(result); };
    paint();
    document.body.append(d);
    d.showModal();
    name.focus();
  });
}
