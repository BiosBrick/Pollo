// Identità: un utente e il suo modo di entrare, per molte connessioni. E i valori delle cartelle.
import { invoke } from "@tauri-apps/api/core";
import { open } from "@tauri-apps/plugin-dialog";
import { ENVS, isSsh, label, uid, type Proxy, type Session } from "./api";
import { catalog, findIdentity, folderIdentity, identityOf, pinned, twins, type Defaults, type Identity } from "./defaults";
import { agentPicker, segs, show, toggle } from "./editor";
import { COMMAND_HINT, noProxy, proxyKinds, tidyProxy } from "./proxy";
import { reload, updateSessions } from "./sessions";
import { flushSettings, loadSettings, settings } from "./settings";
import { tabs } from "./terminal";
import { confirm, dialog, fail, h, icon, iconButton, toast } from "./ui";
import { field } from "./wizard";
import { managerPicker, savedNote } from "./secrets";
import { tr } from "./i18n";

const names = (list: string[], max = 10) => list.slice(0, max).join(", ") + (list.length > max ? tr` e altri ${list.length - max}` : "");
const users = (id: string) => catalog.sessions.filter((s) => identityOf(s)?.id === id);
const foldersOf = (id: string) => Object.keys(settings.folders).filter((f) => settings.folders[f].identity === id).sort();
const count = (n: number) => (n === 1 ? tr("1 connessione") : tr`${n} connessioni`);

/** Come entra, in poche parole. */
export function wayOf(i: Pick<Identity, "auth" | "keyPath">): string {
  if (i.auth === "key") return tr`Chiave ${i.keyPath}`;
  return { auto: tr("Chiavi del computer, poi la password"), password: "Password", agent: "Agent" }[i.auth || "auto"];
}

/** `adopt`: connessioni che da ora la useranno. Restituisce l'identità salvata. */
export function editIdentity(i: Partial<Identity> = {}, adopt: Session[] = []): Promise<Identity | null> {
  return new Promise((resolve) => {
    let result: Identity | null = null;
    // Uno solo per tutta la finestra: riprovando si salva la stessa, non un'altra uguale.
    const id = i.id || uid();
    /** Com'è nel catalogo, per salvare solo ciò che cambia. */
    let base = i.id ? (i as Identity) : null;
    const name = h("input", { value: i.name ?? "", required: true, placeholder: tr("Accesso ai server web") });
    const user = h("input", { value: i.user ?? "", required: true, placeholder: "root" });
    const auth = segs<Session["auth"]>(tr("Accesso"), [["auto", tr("Automatico"), "star"], ["password", "Password", "keys"], ["key", tr("File di chiave"), "key"], ["agent", "Agent", "chip"]], i.auth || "auto");
    const keyPath = h("input", { value: i.keyPath ?? "", required: true, placeholder: "~/.ssh/id_ed25519" });
    const browse = async () => {
      const p = await open({ title: tr("Chiave privata") });
      if (typeof p === "string") keyPath.value = p;
    };
    const certificate = h("input", { value: i.certificate ?? "", placeholder: tr("Facoltativo") });
    const agent = agentPicker(i.agent ?? "", i.agentKey ?? "", () => {});
    const secret = h("input", { type: "password", placeholder: i.id ? tr("Lascia vuoto per non cambiarla") : tr("Facoltativa") });
    const manager = managerPicker(i.id ? `identity:${i.id}` : "", secret);
    const forget = toggle(tr("Dimentica quella salvata"), tr("Ti verrà chiesta alla prossima connessione"), false);
    const fKey = h("div", { className: "field" }, h("span", {}, tr("Chiave privata")), h("div", { className: "picker" }, keyPath, h("button", { type: "button", onclick: () => void browse().catch(fail) }, tr("Sfoglia…"))));
    const fCert = field(tr("Certificato"), certificate, tr("Serve solo se ti hanno dato un file che finisce in -cert.pub. Accanto alla chiave si trova da solo."));
    const fSecret = field(tr("Password o passphrase"), secret, savedNote());
    const paint = () => {
      show(fKey, auth.value === "key");
      show(fCert, auth.value === "key");
      show(agent.el, auth.value === "agent");
      show(fSecret, auth.value !== "agent");
      secret.disabled ||= manager.given();
      show(forget.el, !!i.id && auth.value !== "agent");
      if (auth.value === "agent") agent.need();
    };
    const used = i.id ? users(i.id) : [];
    const ok = h("button", { type: "submit", className: "primary" }, tr("Salva"));
    const d = h("dialog", { className: "identity" }, h("form", { method: "dialog", oninput: paint },
      h("h2", {}, i.id ? tr("Modifica identità") : tr("Nuova identità")),
      !!used.length && h("p", {}, tr`La usano: ${names(used.map(label))}. Il cambiamento vale per tutte, dalla prossima connessione.`),
      !!adopt.length && h("p", {}, tr`Da ora la useranno: ${names(adopt.map(label))}.`),
      field(tr("Nome"), name), field(tr("Nome utente"), user),
      h("div", { className: "field" }, h("span", {}, tr("Come entri")), auth.el), fKey, fCert, agent.el, fSecret, manager.el, forget.el,
      h("menu", {}, h("button", { type: "button", onclick: () => d.close() }, tr("Annulla")), ok)));
    d.querySelector("form")!.onsubmit = async (e) => {
      e.preventDefault();
      const [a, k] = auth.value === "agent" ? agent.value : ["", ""];
      const key = auth.value === "key";
      const identity: Identity = {
        id, name: name.value.trim(), user: user.value.trim(), auth: auth.value,
        keyPath: key ? keyPath.value.trim() : "", certificate: key ? certificate.value.trim() : "", agent: a, agentKey: k,
      };
      if (!identity.name || !identity.user) return fail(tr("Servono un nome e un utente"));
      ok.disabled = true;
      let saved: Identity | null;
      try {
        saved = await invoke<Identity>("identity_save", {
          identity, base, adopt: adopt.map((s) => s.id),
          secret: auth.value === "agent" ? null : secret.value ? secret.value : forget.input.checked ? "" : null,
        });
        await reload().catch(fail);
      } catch (e) {
        fail(e);
        await reload().catch(fail);
        // Se manca solo il portachiavi l'identità è comunque salvata. Una che c'era già lo è solo se ha preso le modifiche.
        const now = findIdentity(id);
        const changed = (Object.keys(identity) as (keyof Identity)[]).filter((k) => identity[k] !== base?.[k]);
        saved = now && changed.length && changed.every((k) => now[k] === identity[k]) ? now : null;
      }
      // Le schede aperte la useranno alla prossima riconnessione.
      if (saved) for (const t of tabs) if (t.session && adopt.some((s) => s.id === t.session!.id)) t.session.identity = id;
      // C'è già, anche se la voce del gestore non si salva e la finestra resta aperta.
      if (saved) result = base = saved;
      const done = saved && (await manager.save(`identity:${id}`).then(() => true, (e) => void fail(e)));
      ok.disabled = false;
      if (done) d.close();
      // Un pulsante spento perde il fuoco.
      else if (!d.contains(document.activeElement)) ok.focus();
    };
    d.onclose = (e) => { if (e.target === d) { d.remove(); resolve(result); } };
    paint();
    document.body.append(d);
    d.showModal();
    name.focus();
  });
}

/** Prima dice chi la usa; quelle connessioni tengono il suo utente e la sua chiave. */
async function remove(i: Identity) {
  const used = users(i.id);
  const at = foldersOf(i.id);
  const text = [
    used.length ? tr`La usano (${used.length}): ${names(used.map(label), Infinity)}. Terranno lo stesso utente e la stessa chiave, ognuna per conto suo; la password salvata va scritta di nuovo.` : tr("Non la usa nessuna connessione."),
    at.length && tr`È l'identità di queste cartelle: ${names(at)}.`,
  ].filter(Boolean).join("\n\n");
  if (!(await confirm(tr`Eliminare l'identità ${i.name}?`, text, tr("Elimina")))) return;
  await flushSettings();
  try {
    const changed = await invoke<Session[]>("identity_delete", { id: i.id });
    for (const { id, user, auth, keyPath, certificate, agent, agentKey } of changed) {
      for (const t of tabs) if (t.session?.id === id) Object.assign(t.session, { user, auth, keyPath, certificate, agent, agentKey, identity: "" });
    }
    toast(tr`Eliminata: ${i.name}`);
  } finally {
    // Il motore ha tolto l'identità anche dalle cartelle.
    await loadSettings();
    await reload();
  }
}

const keyOf = (g: Session[]) => JSON.stringify([g[0].user, g[0].keyPath || g[0].agentKey]);

async function gather(g: Session[]) {
  const { user, auth, keyPath, certificate, agent, agentKey } = g[0];
  const i = await editIdentity({ name: user, user, auth, keyPath, certificate, agent, agentKey }, g);
  if (i) toast(tr`Ora usano ${i.name}: ${count(g.length)}`);
}

function tip(g: Session[], done: () => void, later?: () => void) {
  const { auth, keyPath, user } = g[0];
  return h("div", { className: "same-key", role: "note" }, icon("key"),
    h("div", { className: "grow" }, h("strong", {}, auth === "key" ? tr`${count(g.length)} con la stessa chiave ${keyPath}` : tr`${count(g.length)} con la stessa chiave dell'agent`),
      h("small", {}, tr`Entrano tutte come ${user}. Con un'identità le cambi in un posto solo.`)),
    h("button", { type: "button", onclick: () => void gather(g).then(done).catch(fail) }, tr("Crea un'identità…")),
    later && iconButton("close", tr("Non ora"), later));
}

/** Per la schermata iniziale: una proposta sola, finché non la si chiude. */
export function suggestion(paint: () => void): HTMLElement | null {
  const no: string[] = JSON.parse(localStorage.noIdentity ?? "[]");
  const g = twins(catalog.sessions).find((x) => !no.includes(keyOf(x)));
  return g ? tip(g, () => {}, () => { localStorage.noIdentity = JSON.stringify([...no, keyOf(g)]); paint(); }) : null;
}

/** Elenco delle identità; termina quando si chiude. */
export function openIdentities(): Promise<void> {
  return new Promise((resolve) => {
    const list = h("div", { className: "keys" });
    const then = (run: () => Promise<unknown>) => () => void run().catch(fail).finally(paint);
    function paint() {
      const all = [...catalog.identities].sort((a, b) => a.name.localeCompare(b.name));
      list.replaceChildren(
        ...twins(catalog.sessions).map((g) => tip(g, paint)),
        ...all.map((i) => {
          const at = foldersOf(i.id);
          return h("div", { className: "card", "data-tone": "violet" }, h("span", { className: "badge" }, icon("key")),
            h("div", { className: "grow" }, h("strong", {}, i.name), h("small", {}, `${i.user}, ${wayOf(i)}`),
              h("small", {}, [count(users(i.id).length), at.length && tr`cartelle: ${names(at)}`].filter(Boolean).join(", "))),
            iconButton("edit", tr`Modifica ${i.name}`, then(() => editIdentity(i))), iconButton("trash", tr`Elimina ${i.name}`, then(() => remove(i))));
        }),
        ...(all.length ? [] : [h("p", { className: "empty" }, tr("Non ce ne sono ancora. Quando cambi utente o chiave qui, cambia per tutte le connessioni che la usano."))]));
    }
    const d = h("dialog", { className: "identity" }, h("form", { method: "dialog" },
      h("h2", {}, tr("Identità")), h("p", {}, tr("Un utente e il suo modo di entrare, per più connessioni.")), list,
      h("menu", {}, h("button", { type: "button", onclick: then(() => editIdentity()) }, tr("Nuova identità…")), h("button", { type: "submit", className: "primary" }, tr("Chiudi")))));
    d.onclose = (e) => { if (e.target === d) { d.remove(); resolve(); } };
    paint();
    document.body.append(d);
    d.showModal();
  });
}

/** Valori predefiniti di una cartella e di quelle al suo interno. */
export async function editFolder(folder: string) {
  const now: Partial<Defaults> = Object.hasOwn(settings.folders, folder) ? settings.folders[folder] : {};
  const p = { ...noProxy(), ...now.proxy };
  const inside = folder.includes("/");
  const unset = inside ? tr("Come la cartella che la contiene") : tr("Non indicato");
  const network = (v: Record<string, string>) => v.kind === "socks5" || v.kind === "http";
  // Una voce che non c'è più resta visibile: altrimenti salvando sparirebbe in silenzio.
  const gone = (id: string | undefined, all: { id: string }[], text: string): [string, string][] => (id && id !== "none" && !all.some((x) => x.id === id) ? [[id, text]] : []);
  const hosts = catalog.sessions.filter(isSsh);
  const r = await dialog({
    title: tr`Valori di ${folder}`,
    message: tr("Valgono per le connessioni di questa cartella e di quelle al suo interno, se non ne scelgono altri."),
    ok: tr("Salva"),
    fields: [
      { name: "identity", label: tr("Identità"), type: "select", value: now.identity ?? "", hint: catalog.identities.length ? undefined : tr("Per crearne una cerca Identità nella palette comandi."),
        options: [["", unset], ...(inside ? [["none", tr("Nessuna")] as [string, string]] : []), ...catalog.identities.map((i) => [i.id, i.name] as [string, string]), ...gone(now.identity, catalog.identities, tr("Un'identità che non c'è più"))] },
      { name: "jump", label: tr("Passa da (jump host)"), type: "select", value: now.jump ?? "",
        options: [["", unset], ...(inside ? [["none", tr("Connessione diretta")] as [string, string]] : []), ...hosts.map((s) => [s.id, label(s)] as [string, string]), ...gone(now.jump, hosts, tr("Un server che non c'è più"))] },
      { name: "env", label: tr("Ambiente"), type: "select", value: now.env ?? "", options: [["", unset], ...(inside ? [["none", tr("Nessuno")] as [string, string]] : []), ...Object.entries(ENVS)] },
      { name: "color", label: tr("Colore"), type: "select", value: now.color ?? "", hint: tr("Il rosso resta alle connessioni in produzione."),
        options: [["", inside ? unset : tr("Automatico")], ["blue", tr("Blu")], ["green", tr("Verde")], ["violet", tr("Viola")], ["yellow", tr("Giallo")], ["pink", tr("Rosa")]] },
      { name: "kind", label: "Proxy", type: "select", value: p.kind, hint: tr("Per le connessioni SSH che non passano da un jump host."), options: proxyKinds(unset) },
      { name: "host", label: tr("Indirizzo del proxy"), value: p.host, required: true, when: network },
      { name: "port", label: tr("Porta"), type: "number", value: String(p.port || ""), required: true, when: network },
      { name: "user", label: tr("Nome utente"), value: p.user, hint: tr("Solo se il proxy lo chiede. La password la scrivi alla prima connessione."), when: network },
      { name: "command", label: tr("Comando"), value: p.command, required: true, hint: COMMAND_HINT, when: (v) => v.kind === "command" },
    ],
  });
  if (!r) return;
  const proxy = tidyProxy({ kind: r.kind as Proxy["kind"], host: r.host, port: +r.port, user: r.user, command: r.command });
  const chosen = Object.fromEntries(Object.entries({ identity: r.identity, jump: r.jump, env: r.env, color: r.color, proxy: proxy.kind && proxy }).filter(([, v]) => v)) as Partial<Defaults>;
  const before = catalog.sessions.map((s): [Session, Identity | null] => [s, identityOf(s)]);
  const { [folder]: _, ...others } = settings.folders;
  settings.folders = Object.keys(chosen).length ? { ...others, [folder]: chosen } : others;
  await flushSettings();
  // Tolta l'identità della cartella, chi la usava continua a usarla.
  const kept = pinned(before);
  if (kept.length) await updateSessions(kept);
  else await reload();
  toast(tr("Valori della cartella salvati"));
  const i = r.identity !== now.identity ? findIdentity(r.identity) : null;
  if (!i) return;
  const list = catalog.sessions.filter((s) => isSsh(s) && !s.linked && !s.identity && (s.folder === folder || s.folder.startsWith(`${folder}/`)) && folderIdentity(s.folder) === i.id);
  if (list.length && (await confirm(tr`Usare ${i.name} anche per le connessioni che ci sono già?`, tr`Entrerebbero come ${i.user}, al posto del loro accesso (${list.length}): ${names(list.map(label))}.`, tr("Usala"), false))) {
    await updateSessions(list.map((s) => ({ ...s, identity: "folder" })));
  }
}
