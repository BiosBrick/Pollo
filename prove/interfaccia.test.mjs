// I percorsi principali dell'app, nell'ordine in cui li farebbe una persona.
// Ogni prova parte da dove finisce la precedente: se una fallisce le altre si saltano.
import assert from "node:assert/strict";
import { randomInt } from "node:crypto";
import { readdirSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { join } from "node:path";
import { after, before, test } from "node:test";
import { audit, auditFocus } from "./accesso.mjs";
import { KEYS, mac, read, start, until } from "./ambiente.mjs";

const mod = mac ? [KEYS.meta] : [KEYS.ctrl, KEYS.shift];
let env, page, broken = false;

before(async () => {
  env = await start();
  page = env.page;
  // La lingua del sistema cambia da un computer all'altro.
  await page.find("button", "");
  await page.run(() => { localStorage.settings = JSON.stringify({ language: "it" }); });
  await page.reload();
  await page.see("Aggiungi la prima connessione");
});
after(() => env?.stop());

const prova = (name, f) => test(name, async (t) => {
  if (broken) return t.skip("una prova precedente è fallita");
  try {
    await f();
    // Dove finisce ogni prova si controlla anche l'accessibilità, nei due temi.
    for (const theme of ["dark", "light"]) {
      const before = await page.run((t) => { const r = document.documentElement; const old = r.dataset.theme ?? ""; r.dataset.theme = t; return old; }, theme);
      await new Promise((r) => setTimeout(r, 300));
      // Su un computer lento i colori sono ancora a metà strada tra un tema e l'altro.
      await page.run(() => document.getAnimations().forEach((a) => { try { a.finish(); } catch { /* senza fine */ } }));
      const bad = [...(await page.run(audit)), ...(await page.run(auditFocus))];
      await page.run((t) => { document.documentElement.dataset.theme = t; }, before);
      assert.deepEqual(bad, [], `accessibilità, tema ${theme}`);
    }
  } catch (e) {
    broken = true;
    console.error(await page.screenshot(name).then((p) => `Schermata: ${p}`, (x) => `Schermata non riuscita: ${x.message}`));
    console.error(env.logs());
    throw e;
  }
});

/** Un comando nel terminale attivo; il segno finale si forma solo eseguendolo. */
let count = 0;
async function command(text) {
  const n = ++count;
  await page.write(`${text}; echo fine-$((${n}+1000))`);
  await page.press(KEYS.enter);
  await until(`fine di: ${text}`, async () => (await page.terminal()).includes(`fine-${n + 1000}`));
}

prova("nuova connessione e impronta del server", async () => {
  await page.click("button", "Comandare un server");
  await page.click("dialog button", "Server o VPS a noleggio");
  await page.type("dialog input", "Indirizzo", "127.0.0.1");
  await page.type("dialog input", "Nome utente", env.ssh.user);
  await page.type("dialog input", "Come vuoi chiamarla?", "Prova");
  await page.click("dialog summary", "Porta diversa");
  await page.type("dialog input[type=number]", "", String(env.ssh.port));
  await page.click("dialog button", "Salva e connetti");
  await page.see(env.ssh.finger);
  await page.click("dialog button", "Mi fido, connetti");
  await until("prompt del server", async () => (await page.terminal()).includes("prova$"));
  assert.match(read(env.home, ".ssh/known_hosts"), new RegExp(`127\\.0\\.0\\.1\\]:${env.ssh.port} ssh-ed25519 `));
});

prova("terminale", async () => {
  await command("echo ciao > saluto.txt");
  assert.equal(read(env.remote, "saluto.txt"), "ciao\n");
});

prova("terminale diviso", async () => {
  await page.click("button", "Dividi a destra");
  await until("due pannelli", async () => (await page.run(() => document.querySelectorAll(".pane").length)) === 2);
  await until("prompt del secondo pannello", async () => (await page.terminal()).includes("prova$"));
  await command("echo due > secondo.txt");
  assert.equal(read(env.remote, "secondo.txt"), "due\n");
  await page.press(...mod, "w");
  await until("un pannello", async () => (await page.run(() => document.querySelectorAll(".pane").length)) === 1);
});

prova("il terminale regge sequenze casuali", async () => {
  // Pezzi veri mescolati a byte a caso; il seme permette di ripetere un errore.
  const seed = +(process.env.PROVE_SEME ?? randomInt(1, 2 ** 31));
  console.log(`PROVE_SEME=${seed}`);
  let x = seed;
  const rnd = (n) => { x ^= x << 13; x ^= x >>> 17; x ^= x << 5; return (x >>> 0) % n; };
  const parts = ["\x1b[", "\x1b]", "\x1bP", "\x1b\\", "\x07", ";", "?", "0", "9999999999", "h", "l", "m", "H", "J", "r", "\x1b[?1049h", "\x1b[?1049l", "\x1b]7133;", "\x1b]8;;", "\r\n", "à", "🐔"];
  const out = Array.from({ length: 40000 }, () => (rnd(3) ? Buffer.from(parts[rnd(parts.length)]) : Buffer.from([rnd(256)])));
  writeFileSync(join(env.remote, "casuale.bin"), Buffer.concat(out));
  // Senza eco, e buttando via le risposte del terminale: non sono comandi.
  writeFileSync(join(env.remote, "casuale.sh"), "s=$(stty -g); stty -icanon -echo min 0 time 10; cat casuale.bin; cat > /dev/null; stty \"$s\"; printf '\\033c'\n");
  await command("sh casuale.sh");
  await command("echo vivo > dopo.txt");
  assert.equal(read(env.remote, "dopo.txt"), "vivo\n");
});

prova("tunnel", async () => {
  const web = createServer((_, r) => r.end("dal tunnel")).listen(0, "127.0.0.1");
  try {
    await until("server di prova", () => web.listening);
    await page.click("[role=tab]", "Tunnel");
    await page.click("button", "Nuovo tunnel…");
    await page.type("dialog input", "Host di destinazione", "127.0.0.1");
    await page.type("dialog input[placeholder='80']", "", String(web.address().port));
    await page.click("dialog button", "Avvia");
    const port = await until("porta del tunnel", () => page.run(() => /localhost:(\d+) →/.exec(document.querySelector(".tunnel")?.innerText)?.[1]));
    const r = await fetch(`http://127.0.0.1:${port}/`, { signal: AbortSignal.timeout(10000) });
    assert.equal(await r.text(), "dal tunnel");
  } finally {
    web.closeAllConnections();
    web.close();
  }
});

prova("riconnessione dopo una caduta", async () => {
  env.ssh.drop();
  // Se il terminale era aperto da più di 30 secondi l'app riprova subito, senza attesa.
  await until("avviso della caduta", async () => /Nuovo tentativo tra|Riconnessione…/.test(await page.terminal()));
  await until("connessione rifatta", () => page.run(() => document.querySelector("#status .state")?.classList.contains("on")), 30);
  await page.click(".xterm-screen");
  await command("echo tornato > ritorno.txt");
  assert.equal(read(env.remote, "ritorno.txt"), "tornato\n");
});

prova("caricamento di un file", async () => {
  writeFileSync(join(env.home, "da-caricare.txt"), "prima versione\n");
  await page.click("[role=tab]", "Sessioni");
  await page.press(...mod, "k");
  await page.type("dialog input", "", "File di Prova");
  await page.press(KEYS.enter);
  await page.click("[aria-label='Questo computer'] [role=option]", "da-caricare.txt");
  await page.click("button", "Carica →");
  await page.find("[aria-label=Prova] [role=option]", "da-caricare.txt");
  assert.equal(read(env.remote, "da-caricare.txt"), "prima versione\n");
});

prova("modifica di un file sul server", async () => {
  await page.click("[aria-label=Prova] [role=option]", "da-caricare.txt");
  await page.press(KEYS.enter);
  await page.type(".code-tab .cm-content", "", "seconda versione");
  await page.see("Modificato");
  await page.click(".code-tab button", "Salva");
  await until("file salvato", () => read(env.remote, "da-caricare.txt") === "seconda versione");
  await page.see("Salvato");
  assert.deepEqual(readdirSync(env.remote).filter((f) => f.includes("da-caricare")), ["da-caricare.txt"]);
});

prova("file cambiato da altri mentre lo modifichi", async () => {
  writeFileSync(join(env.remote, "da-caricare.txt"), "versione di un altro\n");
  await page.type(".code-tab .cm-content", "", "la mia versione");
  await page.click(".code-tab button", "Salva");
  await page.see("Il file sul server non è più quello che avevi aperto");
  assert.equal(read(env.remote, "da-caricare.txt"), "versione di un altro\n");
  await page.click("dialog button", "Salva comunque");
  await until("file salvato", () => read(env.remote, "da-caricare.txt") === "la mia versione");
  await page.see("Salvato");
  await page.press(...mod, "w");
  await until("editor chiuso", () => page.run(() => !document.querySelector(".code-tab")?.getClientRects().length));
});

prova("un comando con la Flotta", async () => {
  await page.click("button", "Flotta");
  await page.click(".fleet .hosts label", "Prova");
  await page.type(".fleet textarea", "Comando", "echo flotta > flotta.txt; echo da-$((40+2))");
  await page.click(".fleet button", "Esegui su 1 server");
  // Prima della conferma sul server non succede niente.
  await page.find("dialog button", "Esegui");
  assert.ok(!readdirSync(env.remote).includes("flotta.txt"));
  await page.click("dialog button", "Esegui");
  await until("risposta del server", () => page.run(() => document.querySelector(".fleet .results")?.textContent.includes("da-42")));
  assert.equal(read(env.remote, "flotta.txt"), "flotta\n");
});

prova("una registrazione diventa una guida", async () => {
  await page.click("#tabs [role=tab]", "Prova");
  await page.click(".xterm-screen");
  await page.click("button", "Registra");
  await page.type("dialog input", "Che cosa stai per fare?", "Saluto registrato");
  // Senza la riga che chiede l'esito alla shell: la sh delle prove cambia da un sistema all'altro.
  await page.click("dialog input[type=checkbox]", "Riconosci i comandi falliti");
  await page.click("dialog button", "Registra");
  await until("fuoco sul terminale", () => page.run(() => !!document.activeElement?.closest(".xterm")));
  await command("echo registrato > registrato.txt");
  await page.click("button", "Ferma");
  await page.see("Registrazione finita");
  await page.click("dialog button", "Salva e crea la guida");
  await page.click("button", "Guida semplice, senza AI");
  await until("guida con il comando", () => page.run(() => [...document.querySelectorAll(".guides .code pre")].some((e) => e.textContent.includes("echo registrato > registrato.txt"))));
});

prova("solo tastiera", async () => {
  // Dalla schermata iniziale a un secondo terminale senza mai usare il mouse.
  await page.press(...mod, "n");
  await page.see("Cosa vuoi fare?");
  assert.deepEqual(await page.run(audit), [], "accessibilità della procedura");
  const focus = () => page.run(() => document.activeElement?.closest("label, button, summary")?.innerText ?? "");
  const goTo = async (text) => {
    for (let i = 0; i < 40; i++) {
      if ((await focus()).includes(text)) return;
      await page.press(KEYS.tab);
    }
    throw new Error(`Con Tab non si arriva a "${text}"`);
  };
  await goTo("Comandare un server");
  await page.press(KEYS.enter);
  await goTo("Un altro computer");
  await page.press(KEYS.enter);
  await goTo("Indirizzo");
  // Un comando ssh intero riempie da solo utente e porta.
  await page.write(`ssh ${env.ssh.user}@127.0.0.1 -p ${env.ssh.port}`);
  await goTo("Come vuoi chiamarla?");
  await page.write("Tastiera");
  await goTo("Salva e connetti");
  await page.press(KEYS.enter);
  await until("nuovo terminale", async () => (await page.run(() => document.querySelector("[role=tab][aria-selected=true][title]")?.title)) === "Tastiera" && (await page.terminal()).includes("prova$"));
  await command("echo tasti > tastiera.txt");
  assert.equal(read(env.remote, "tastiera.txt"), "tasti\n");
});

prova("cambio di lingua", async () => {
  // Con sessioni aperte l'app non si ricarica: prima si chiudono tutte.
  const open = () => page.run(() => document.querySelectorAll("#tabs [role=tab]").length);
  for (let n = await open(); n; n = await open()) {
    await page.press(...mod, "w");
    await until("scheda chiusa", async () => {
      if (await page.run(() => !!document.querySelector("dialog[open]"))) await page.click("dialog button", "Chiudi");
      return (await open()) < n;
    });
  }
  await page.click("button", "Impostazioni");
  await page.see("Come il sistema");
  assert.deepEqual([...(await page.run(audit)), ...(await page.run(auditFocus))], [], "accessibilità delle impostazioni");
  await until("scelta della lingua", () => page.run(() => {
    const s = [...document.querySelectorAll("select")].find((e) => [...e.options].some((o) => o.value === "en"));
    if (!s) return false;
    s.value = "en";
    // Dopo la risposta: la pagina si ricarica subito e porterebbe via anche questo script.
    setTimeout(() => s.dispatchEvent(new Event("change", { bubbles: true })));
    return true;
  }));
  await until("interfaccia in inglese", () => page.run(() => document.documentElement.lang === "en" && document.body.innerText.includes("Sessions")));
  assert.ok(!(await page.text()).includes("Sessioni"));
});
