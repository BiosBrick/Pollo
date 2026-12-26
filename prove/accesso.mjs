// Controlli di accessibilità da eseguire nella pagina, su ciò che si vede in quel momento.
// Trovano gli errori che un programma può riconoscere; un lettore di schermo vero resta indispensabile.
// Le due funzioni viaggiano come testo verso la pagina: devono bastare a se stesse.

/** Nomi, ruoli, comandi uno dentro l'altro e contrasto dei testi. Restituisce i problemi trovati. */
export function audit() {
  // Su un computer lento una finestra sta ancora comparendo, e i colori sono a metà strada.
  document.getAnimations().forEach((a) => { try { a.finish(); } catch { /* senza fine */ } });
  const out = new Set();
  const seen = (e) => e.checkVisibility?.({ opacityProperty: true, visibilityProperty: true }) ?? e.getClientRects().length > 0;
  const top = [...document.querySelectorAll("dialog:modal")].pop() ?? document.body;
  // xterm.js pensa da sé al proprio contenuto; l'anteprima delle impostazioni è solo un disegno.
  const all = [top, ...top.querySelectorAll("*")].filter((e) => seen(e) && !e.closest(".xterm, [aria-hidden=true]"));
  const who = (e) => `<${e.tagName.toLowerCase()}${e.id && `#${e.id}`}${[...e.classList].map((c) => `.${c}`).join("")}> ${(e.getAttribute("aria-label") ?? e.textContent ?? "").trim().slice(0, 40)}`;
  const bad = (what, e) => out.add(`${what}: ${who(e)}`);

  // ---- nomi e ruoli ----
  const text = (e) => [...e.childNodes].map((n) => (n.nodeType === 3 ? n.data : n.nodeType === 1 && n.getAttribute("aria-hidden") !== "true" ? n.getAttribute("aria-label") ?? text(n) : "")).join(" ").trim();
  const name = (e) => {
    const by = e.getAttribute("aria-labelledby")?.split(/\s+/).map((id) => document.getElementById(id)).filter(Boolean).map(text).join(" ");
    const label = [...(e.labels ?? [])].map(text).join(" ");
    const own = /^(INPUT|SELECT|TEXTAREA|DIALOG)$/.test(e.tagName) ? "" : text(e);
    return [by, e.getAttribute("aria-label"), label, own, e.alt, e.title, e.placeholder].map((t) => t?.trim()).find(Boolean) ?? "";
  };
  const PARENT = { tab: "tablist", option: "listbox", menuitem: "menu", row: "table, [role=grid]", listitem: "[role=list], ul, ol" };
  const NEEDS = { tab: "aria-selected", option: "aria-selected", combobox: "aria-expanded", separator: "aria-valuenow", slider: "aria-valuenow" };
  const ROLES = "alert alertdialog button checkbox combobox dialog grid group img link list listbox listitem menu menuitem meter none note option presentation progressbar radio radiogroup region row search separator slider status switch tab table tablist tabpanel textbox timer toolbar".split(" ");
  const FOCUS = 'a[href], button, input, select, textarea, summary, [tabindex]';
  const ids = new Map();
  for (const e of all) {
    const role = e.getAttribute("role");
    if (role && !ROLES.includes(role)) bad(`ruolo sconosciuto "${role}"`, e);
    const parent = PARENT[role];
    if (parent && !e.closest(/^[a-z]+$/.test(parent) ? `[role=${parent}]` : parent)) bad(`"${role}" fuori dal suo gruppo`, e);
    if (NEEDS[role] && !e.hasAttribute(NEEDS[role])) bad(`manca ${NEEDS[role]}`, e);
    for (const a of ["aria-labelledby", "aria-controls", "aria-describedby", "aria-activedescendant"]) {
      for (const id of e.getAttribute(a)?.split(/\s+/) ?? []) if (!document.getElementById(id)) bad(`${a} punta a un elemento che non c'è`, e);
    }
    if (e.id) ids.set(e.id, [...(ids.get(e.id) ?? []), e]);
    const acts = e.matches(FOCUS) || /^(button|tab|option|menuitem|switch|checkbox|radio|link|combobox|listbox|slider)$/.test(role ?? "");
    if ((acts || e.matches("dialog, img, svg[role=img], [role=img], [role=radiogroup]")) && !name(e)) bad("senza nome", e);
    if (e.matches("button, a, summary, [role=button], [role=tab], [role=option], [role=menuitem]")) {
      const inner = [...e.querySelectorAll(FOCUS)].find((x) => seen(x) && x.getAttribute("aria-hidden") !== "true");
      if (inner) bad("comando dentro un altro comando", e);
    }
    if (+e.getAttribute("tabindex") > 0) bad("tabindex cambia l'ordine naturale", e);
  }
  for (const [id, list] of ids) if (list.length > 1) out.add(`id ripetuto: ${id}`);
  if (!document.documentElement.lang) out.add("la pagina non dice la sua lingua");
  if (!document.title) out.add("la pagina non ha un titolo");

  // ---- contrasto ----
  const pen = Object.assign(document.createElement("canvas"), { width: 1, height: 1 }).getContext("2d", { willReadFrequently: true });
  const rgba = (color) => {
    pen.clearRect(0, 0, 1, 1);
    pen.fillStyle = color;
    pen.fillRect(0, 0, 1, 1);
    const [r, g, b, a] = pen.getImageData(0, 0, 1, 1).data;
    return [r, g, b, a / 255];
  };
  const over = ([r, g, b, a], under) => [r, g, b].map((v, i) => v * a + under[i] * (1 - a));
  const light = (c) => { const [r, g, b] = c.map((v) => { v /= 255; return v <= 0.03928 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4; }); return 0.2126 * r + 0.7152 * g + 0.0722 * b; };
  const ratio = (a, b) => { const [x, y] = [light(a), light(b)].sort((p, q) => q - p); return (x + 0.05) / (y + 0.05); };
  const behind = (e) => {
    const chain = [];
    for (let x = e; x; x = x.parentElement) chain.unshift(rgba(getComputedStyle(x).backgroundColor));
    return chain.reduce((under, c) => over(c, under), [255, 255, 255]);
  };
  for (const e of all) {
    if (e.closest(":disabled, svg, option") || ![...e.childNodes].some((n) => n.nodeType === 3 && n.data.trim())) continue;
    const s = getComputedStyle(e);
    // Testo solo per i lettori di schermo.
    if (s.clipPath !== "none") continue;
    const size = parseFloat(s.fontSize);
    if (size < 11) bad(`testo di ${size}px`, e);
    const bg = behind(e);
    let faded = 1;
    for (let x = e; x; x = x.parentElement) faded *= +getComputedStyle(x).opacity;
    const [r, g, b, a] = rgba(s.color);
    const c = ratio(over([r, g, b, a * faded], bg), bg);
    const need = size >= 24 || (size >= 18.6 && +s.fontWeight >= 700) ? 3 : 4.5;
    if (c < need) bad(`contrasto ${c.toFixed(2)} invece di ${need}`, e);
  }
  return [...out];
}

/** Ogni elemento raggiungibile con Tab deve mostrare di essere attivo. Alla fine il focus torna dov'era. */
export function auditFocus() {
  const out = new Set();
  // In una finestra che non è davanti nessun elemento mostra il focus: non si può giudicare.
  if (!document.hasFocus()) return [];
  const back = document.activeElement;
  const top = [...document.querySelectorAll("dialog:modal")].pop() ?? document.body;
  const marks = (e) => { const s = getComputedStyle(e); return s.outlineStyle !== "none" && parseFloat(s.outlineWidth) >= 1; };
  for (const e of top.querySelectorAll('button, input, select, textarea, summary, [tabindex="0"]')) {
    if (!e.getClientRects().length || e.disabled || e.tabIndex < 0 || e.closest(".xterm")) continue;
    e.focus({ focusVisible: true, preventScroll: true });
    if (document.activeElement !== e) continue;
    // Il contorno può stare sulla riga che lo contiene o sul disegno accanto; in un testo c'è il cursore.
    const near = [e, e.nextElementSibling, e.parentElement, e.closest(".row, .conn, .tokens")].filter(Boolean);
    if (!e.matches("textarea") && !near.some(marks)) out.add(`focus invisibile: <${e.tagName.toLowerCase()}${[...e.classList].map((c) => `.${c}`).join("")}> ${(e.ariaLabel ?? e.textContent).trim().slice(0, 40)}`);
  }
  back?.focus?.({ preventScroll: true });
  return [...out];
}
