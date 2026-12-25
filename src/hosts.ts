// Colonna con i server da scegliere, per Flotta e log.
import { address, ENVS, isSsh, label, type Session } from "./api";
import { envOf } from "./defaults";
import { redraw } from "./access";
import { Picks } from "./picks";
import { allSessions, allTags, changeHooks } from "./sessions";
import { h } from "./ui";
import { tr } from "./i18n";

export interface Hosts {
  el: HTMLElement;
  chosen(): Session[];
  /** Sceglie proprio questi. */
  only(ids: string[]): void;
  dispose(): void;
}

export function hostList(onChange: () => void, empty: string): Hosts {
  const picks = new Picks();
  const tags = h("div", { className: "chips", role: "group", "aria-label": tr("Gruppi per etichetta") });
  const list = h("div", { className: "hosts" });
  const ssh = () => allSessions().filter(isSsh);
  const chosen = () => picks.from(ssh());

  function paint() {
    const all = ssh();
    const on = new Set(chosen().map((s) => s.id));
    const mine = new Set(all.flatMap((s) => s.tags));
    tags.replaceChildren(...allTags().filter((t) => mine.has(t)).map((t) =>
      h("button", { type: "button", className: "chip", "data-key": t, "aria-pressed": String(picks.tags.has(t)), title: tr("Tutti i server con questa etichetta, anche quelli che la riceveranno"),
        onclick: () => { picks.tag(t, ssh()); update(); } }, `${t} ${all.filter((s) => s.tags.includes(t)).length}`)));
    tags.hidden = !tags.children.length;
    const folders = new Map<string, Session[]>();
    for (const s of all) folders.set(s.folder, [...(folders.get(s.folder) ?? []), s]);
    list.replaceChildren(...[...folders].sort(([a], [b]) => a.localeCompare(b)).map(([name, items]) => {
      const n = items.filter((s) => on.has(s.id)).length;
      const every = h("input", { type: "checkbox", checked: n === items.length, "data-key": `/${name}`, onchange: () => { picks.set(items, every.checked); update(); } });
      every.indeterminate = n > 0 && n < items.length;
      return h("fieldset", {}, h("legend", {}, h("label", { className: "inline" }, every, name || tr("Senza cartella"))), ...items.map((s) => {
        const box = h("input", { type: "checkbox", checked: on.has(s.id), "data-key": s.id, onchange: () => { picks.set([s], box.checked); update(); } });
        return h("label", { className: "inline", title: address(s) }, box, h("span", {}, label(s)), envOf(s) === "prod" && h("small", { className: "prod" }, ENVS.prod));
      }));
    }));
    if (!all.length) list.append(h("p", { className: "empty" }, empty));
  }
  const update = () => { redraw(el, paint); onChange(); };
  const el = h("div", {}, tags, list);
  changeHooks.push(update);
  paint();
  return {
    el, chosen,
    only: (ids) => { picks.only(ids); update(); },
    dispose: () => { const i = changeHooks.indexOf(update); if (i >= 0) changeHooks.splice(i, 1); },
  };
}
