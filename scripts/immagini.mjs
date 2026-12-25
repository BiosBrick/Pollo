// Le immagini delle pagine d'aiuto, fatte nel browser con dati inventati: non serve compilare l'app.
//   npm run immagini                rifà le immagini in docs/guide, poi controlla l'aiuto
//   npm run immagini -- --verifica  controlla soltanto: pagine leggibili, errori che portano alla loro pagina
import assert from "node:assert/strict";
import { readFileSync, writeFileSync } from "node:fs";
import { setTimeout as wait } from "node:timers/promises";
import { audit, auditFocus } from "../prove/accesso.mjs";
import { stage } from "../prove/velocita/pagina.mjs";

const only = process.argv.includes("--verifica");
const en = readFileSync("src/en.ts", "utf8");
/** Il testo sullo schermo nella lingua scelta: la chiave è quella italiana. */
const word = (lang, text) => {
  if (lang === "it") return text;
  const m = en.match(new RegExp(`"${text.replace(/[.*+?^$()|[\]\\]/g, "\\$&")}": "([^"]+)"`));
  if (!m) throw new Error(`Manca la traduzione di: ${text}`);
  return m[1];
};

const data = readFileSync(new URL("../prove/guida/motore-finto.js", import.meta.url), "utf8");
let s;

/** Una scheda con i gesti che servono, nella lingua scelta. */
async function start(lang) {
  const page = await s.open(`#${lang}`);
  await page.call("Emulation.setDeviceMetricsOverride", { width: 1160, height: 680, deviceScaleFactor: 1.5, mobile: false });
  await page.call("Emulation.setEmulatedMedia", { features: [{ name: "prefers-color-scheme", value: "light" }, { name: "prefers-reduced-motion", value: "reduce" }] });
  await s.until(page, () => document.querySelectorAll("#home .conn").length >= 2, 90);
  const see = (selector, text = "") => s.until(page, `() => [...document.querySelectorAll(${JSON.stringify(selector)})].some((x) => x.checkVisibility() && x.textContent.includes(${JSON.stringify(text)}))`, 15);
  const click = async (selector, text = "", kind = "click") => {
    await see(selector, text);
    await page.run((q, t, k) => {
      const all = [...document.querySelectorAll(q)].filter((x) => x.checkVisibility() && x.textContent.includes(t));
      const el = all.find((x) => x.textContent.trim() === t) ?? all[0];
      const at = el.getBoundingClientRect();
      if (k === "click") el.click();
      else el.dispatchEvent(new MouseEvent(k, { bubbles: true, cancelable: true, clientX: at.x + 5, clientY: at.y + 5 }));
    }, selector, text, kind);
  };
  return { ...page, see, click, t: (text) => word(lang, text) };
}

/** Ogni immagine: come arrivare alla schermata, e quale parte tenere. */
const SCENES = {
  "upload-site": async (p) => {
    await p.click("#home .conn", p.t("Sito del negozio"));
    await p.see(".commander .row", "stile.css");
    await p.see(".commander .row", "index.html");
    await p.run(() => {
      const row = [...document.querySelectorAll(".commander .row")].find((x) => x.textContent.includes("stile.css"));
      for (const n of ["pointerdown", "mousedown", "pointerup", "mouseup", "click"]) row.dispatchEvent(new MouseEvent(n, { bubbles: true, cancelable: true }));
    });
  },
  "sign-in-key": async (p) => {
    await p.click(`#tools button[aria-label^="${p.t("Chiavi SSH")}"]`);
    await p.see(".keys", "id_ed25519");
  },
  "database-tunnel": async (p) => {
    await p.click("#side-tabs button", p.t("Tunnel"));
    await p.click("button", p.t("Tutti i tunnel"));
    await p.click("button", p.t("Nuovo tunnel…"));
    await p.click("dialog button", p.t("Continua"));
    await p.click("dialog button", "PostgreSQL");
    return "dialog";
  },
  "record-guide": async (p) => {
    await p.click("#home button", p.t("Guide"));
    await p.see(".guide", "git pull");
  },
  "error-host-key": async (p) => {
    await p.click("#home .conn", p.t("Server del database"));
    await s.until(p, () => window.guida.calls.some(([c]) => c === "connect"));
    await p.run(() => {
      const { connId } = window.guida.calls.find(([c]) => c === "connect")[1];
      window.guida.emit("prompt", { id: "p1", connId, ask: { kind: "hostchange", title: "La chiave di 192.0.2.20:22 è cambiata", message: "", fields: [], canRemember: false,
        change: { algorithm: "ssh-ed25519", known: [[12, "SHA256:Zp4mYt0c8QkXr2vN7sLhB1wEo5uGdJ9iKf3aTqRx6Ws"]], new: "SHA256:9sVdH2eKq7LmXc4PzRt8WnYb0JfAu5GoIi1TrEx3QyM" } } });
    });
    await p.see("dialog.keychange");
    return "dialog";
  },
};

/** I nomi delle connessioni sono dati inventati, non testi dell'app. */
const NAMES = { "Sito del negozio": "Shop website", "Server del database": "Database server" };

async function images(lang) {
  for (const [name, go] of Object.entries(SCENES)) {
    const p = await start(lang);
    p.t = (text) => (lang === "en" && NAMES[text]) || word(lang, text);
    const part = await go(p);
    await wait(600);
    // Un errore del motore finto finirebbe nell'immagine senza che nessuno se ne accorga.
    assert.deepEqual(await p.run(() => [...document.querySelectorAll(".toast.error")].map((t) => t.textContent)), [], `${lang}/${name}`);
    const clip = part && (await p.run((q) => { const r = document.querySelector(q).getBoundingClientRect(); return { x: r.x, y: r.y, width: r.width, height: r.height, scale: 1 }; }, part));
    const shot = await p.call("Page.captureScreenshot", { format: "webp", quality: 82, ...(clip && { clip }) });
    writeFileSync(`docs/guide/${lang}/${name}.webp`, Buffer.from(shot.data, "base64"));
    await p.close();
    console.log(`${lang}/${name}.webp`);
  }
}

/** L'aiuto si legge, si percorre e si apre dagli errori. */
async function check(lang) {
  const p = await start(lang);
  const title = () => p.run(() => document.querySelector(".help-page h1")?.textContent);
  await p.click("#home button", p.t("Aiuto"));
  await p.see(".help .tape-list button");
  const pages = await p.run(() => [...document.querySelectorAll(".help .tape-list button")].map((b) => b.textContent));
  for (const name of pages) {
    await p.click(".help .tape-list button", name);
    assert.equal(await title(), name);
    // Immagini caricate, niente segni di Markdown rimasti, niente che esca di lato.
    const bad = await p.run(async () => {
      const el = document.querySelector(".help-page");
      await Promise.all([...el.querySelectorAll("img")].map((i) => i.decode().catch(() => {})));
      return [...[...el.querySelectorAll("img")].filter((i) => !i.naturalWidth).map((i) => i.alt), ...(/\*\*|\]\(|```/.test(el.textContent) ? ["segni"] : []), ...(el.scrollWidth > el.clientWidth ? ["largo"] : [])];
    });
    assert.deepEqual(bad, [], name);
  }
  for (const theme of ["dark", "light"]) {
    await p.run((t) => { document.documentElement.dataset.theme = t; }, theme);
    await wait(300);
    assert.deepEqual([...(await p.run(audit)), ...(await p.run(auditFocus))], [], `accessibilità, ${theme}`);
  }
  const refused = /^# (.+)/.exec(readFileSync(`docs/guide/${lang}/error-refused.md`, "utf8"))[1];
  // Da una pagina a un'altra, senza uscire dall'app.
  await p.click(".help .tape-list button", pages[0]);
  await p.click(".help-page a", await p.run(() => document.querySelector(".help-page a").textContent));
  assert.notEqual(await title(), pages[0]);
  await p.close();

  // Un accesso che non riesce porta alla sua pagina, dal terminale e dal gestore file.
  for (const [name, view, button] of [["Server del database", ".xterm", ".help-bar button"], ["Sito del negozio", ".commander", ".commander .help-button"]]) {
    const e = await start(lang);
    await e.run(() => { window.guida.refuse = "192.0.2.20:22: Connection refused (os error 61)"; });
    await e.click("#home .conn", lang === "en" ? NAMES[name] : name);
    await e.see(view);
    await e.click(button, e.t("Come risolvere"));
    await e.see(".help-page h1", refused);
    await e.close();
  }

  // Sopra una domanda l'aiuto è una finestra, e la domanda resta.
  const q = await start(lang);
  q.t = (text) => (lang === "en" && NAMES[text]) || word(lang, text);
  await SCENES["error-host-key"](q);
  await q.click(".keychange button", q.t("Come risolvere"));
  await q.see(".help-over h1", pages.find((x) => /chiave del server|server key/i.test(x)));
  assert.deepEqual([...(await q.run(audit))], [], "accessibilità, finestra dell'aiuto");
  await q.click(".help-over header button");
  await s.until(q, () => !document.querySelector(".help-over") && !!document.querySelector(".keychange:modal"), 5);
  await q.close();
  console.log(`${lang}: ${pages.length} pagine, tre errori aperti dal messaggio`);
}

// Una pagina nuova per i controlli: deve trovare le immagini appena fatte.
for (const job of only ? [check] : [images, check]) {
  s = await stage("", data);
  try {
    for (const lang of ["it", "en"]) await job(lang);
  } finally {
    await s.close();
  }
}
