// Prove del controllo dei server: una per regola, poi i ritratti e i loro confronti.
import assert from "node:assert/strict";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { after, test } from "node:test";
import { createServer } from "vite";

// Quel poco di pagina che i moduli toccano quando vengono caricati.
const element = () => ({ style: {}, append() {}, appendChild: (x) => x, setAttribute() {}, remove() {}, matches: () => false, showPopover() {} });
const calls = [];
Object.assign(globalThis, {
  window: globalThis, self: globalThis, localStorage: { settings: JSON.stringify({ language: "it" }) },
  addEventListener() {}, removeEventListener() {}, dispatchEvent() {},
  matchMedia: () => ({ matches: false, addEventListener() {} }),
  document: { documentElement: {}, body: element(), createElement: element, createElementNS: element, querySelectorAll: () => [], addEventListener() {} },
  __TAURI_INTERNALS__: {
    async invoke(cmd, args) {
      calls.push([cmd, args]);
      return null;
    },
  },
});
// Da Node 21 esiste già, con la lingua del computer: le prove leggono i testi in italiano.
Object.defineProperty(globalThis, "navigator", { value: { userAgent: "node", platform: "", language: "it" }, configurable: true });
// Va caricato prima: così si accorge di non avere una finestra.
await import("@xterm/xterm");
const vite = await createServer({
  configFile: false, logLevel: "error", appType: "custom", cacheDir: join(tmpdir(), "shellhen-prove"),
  server: { middlewareMode: true, hmr: false, ws: false, watch: null }, optimizeDeps: { noDiscovery: true },
});
after(() => vite.close());
const load = (f) => vite.ssrLoadModule(`/src/${f}.ts`);
const { examine, RULES, sshdValues } = await load("rules");
const { changes, portrait } = await load("portrait");
const { readOnly } = await load("risks");

const NOW = Date.UTC(2027, 0, 10);
const ok = (id, data) => ({ id, state: "ok", data });
/** Il risultato di una sola regola. */
const run = (id, data) => examine([ok(id, data)], NOW, RULES.filter((r) => r.probe === id));
const levels = (r) => r.findings.map((f) => f.level);

// ---- una prova per regola ----

test("dischi quasi pieni", () => {
  const r = run("disks", [{ mount: "/", percent: 89 }, { mount: "/dati", percent: 91 }, { mount: "/il mio disco", percent: 97 }]);
  assert.deepEqual(levels(r), ["bad", "warn"]);
  assert.match(r.findings[0].look, /'\/il mio disco'/);
  assert.deepEqual(run("disks", [{ mount: "/", percent: 50 }]).fine, ["Spazio sui dischi"]);
});

test("servizi non riusciti", () => {
  const items = [{ name: "nginx.service", state: "failed" }, { name: "ssh.service", state: "running" }];
  const r = run("services", { manager: "systemd", items });
  assert.deepEqual(r.findings.map((f) => f.run), ["sudo systemctl restart nginx"]);
  assert.match(run("services", { manager: "openrc", items }).findings[0].run, /rc-service nginx restart/);
  // Dove non si può sapere lo si dice, invece di dare tutto per buono.
  const mac = run("services", { manager: "launchd", items });
  assert.deepEqual([mac.findings.length, mac.gaps.length, mac.fine.length], [0, 1, 0]);
  // Un nome scelto dal server non diventa un comando.
  const evil = run("services", { manager: "systemd", items: [{ name: "x; rm -rf ~ '#", state: "failed" }] }).findings[0];
  assert.equal(evil.run, "sudo systemctl restart 'x; rm -rf ~ '\\''#'");
  // In fish la barra rovesciata conta anche tra apici: resta fuori.
  assert.equal(run("services", { manager: "systemd", items: [{ name: "x\\'; id #", state: "failed" }] }).findings[0].run, "sudo systemctl restart 'x'\\\\''\\''; id #'");
  assert.ok(!readOnly(evil.run) && readOnly("systemctl status 'x; rm'"));
});

test("aggiornamenti, con quelli di sicurezza a parte", () => {
  const apt = ["@apt", "Inst openssl [3.0.11] (3.0.15 Debian-Security:12/stable-security [amd64])", "Inst libc6 [1] (2 Ubuntu:24.04/noble-updates, Ubuntu:24.04/noble-security [amd64])", "Inst vim [1] (2 Debian:12.9/stable [amd64])"];
  const r = run("updates", apt);
  assert.deepEqual(r.findings.map((f) => [f.level, f.title.at(-1)]), [["bad", "2"], ["info", "1"]]);
  assert.match(r.findings[0].why, /openssl, libc6/);
  assert.deepEqual(run("updates", ["@apt"]).fine.length, 1);
  // Un elenco vecchio non prova che sia tutto aggiornato.
  const old = run("updates", ["@apt", "@old"]);
  assert.deepEqual([old.fine.length, old.gaps[0].hand], [0, "sudo apt update"]);
  assert.deepEqual(levels(run("updates", ["@apk", "Installed:   Available:", "busybox-1.36.1-r5 < 1.36.1-r7"])), ["info"]);
  assert.deepEqual(levels(run("updates", ["@pacman", "bash 5.2 -> 5.3"])), ["info"]);
});

test("riavvio necessario", () => {
  assert.equal(run("restart", ["running 6.1.0-18-amd64", "modules", "installed 6.1.0-18-amd64"]).findings.length, 0);
  assert.match(run("restart", ["running 6.1.0-18-amd64", "modules", "installed 6.1.0-28-amd64"]).findings[0].why, /6\.1\.0-28.*6\.1\.0-18/);
  assert.equal(run("restart", ["running 6.1", "required"]).findings[0].look, "cat /var/run/reboot-required.pkgs");
  assert.equal(run("restart", ["running 6.9.1-arch1", "gone"]).findings.length, 1);
});

test("certificati in scadenza", () => {
  const cert = (path, date) => `cert\t${path}\t${date}`;
  const r = run("certs", [cert("/etc/letsencrypt/live/a/cert.pem", "Jan 12 12:00:00 2027 GMT"), cert("/srv/b.pem", "Jan 25 00:00:00 2027 GMT"), cert("/srv/c.pem", "Mar  1 12:00:00 2027 GMT"), cert("/srv/d.pem", "Dec 31 12:00:00 2026 GMT"), "unread\t/srv/e.pem", cert("/srv/f.pem", "chissà")]);
  assert.deepEqual(r.findings.map((f) => [f.level, f.run]), [["bad", "sudo certbot renew"], ["bad", undefined], ["warn", undefined]]);
  assert.match(r.findings[1].title, /scaduto/);
  assert.deepEqual(r.gaps.map((g) => g.why.split(" ")[0]), ["/srv/e.pem", "/srv/f.pem"]);
  assert.equal(run("certs", []).gaps.length, 1);
});

test("porte aperte a tutti", () => {
  const p = (port, address, process = "") => ({ port, address, process });
  const r = run("ports", [p(22, "0.0.0.0"), p(6379, "0.0.0.0", "redis"), p(6379, "[::]", "redis"), p(3306, "127.0.0.1"), p(5432, "*"), p(8080, "::", "node"), p(11211, "10.0.0.5")]);
  assert.deepEqual(r.findings.map((f) => f.title), ["Redis risponde a tutta la rete, sulla porta 6379", "PostgreSQL risponde a tutta la rete, sulla porta 5432", "Altre porte aperte a tutta la rete: 8080 (node)"]);
  assert.deepEqual(levels(r), ["bad", "warn", "info"]);
  // Il firewall non si vede: lo si dice sempre.
  assert.equal(run("ports", [p(22, "*")]).gaps.length, 1);
  assert.equal(run("ports", []).gaps.length, 2);
});

test("root con la password", () => {
  const bad = (lines) => run("sshd", lines).findings.length;
  assert.equal(bad(["@live", "permitrootlogin yes", "passwordauthentication yes", "kbdinteractiveauthentication no"]), 1);
  assert.equal(bad(["@live", "permitrootlogin yes", "passwordauthentication no", "kbdinteractiveauthentication no"]), 0);
  assert.equal(bad(["@live", "permitrootlogin without-password", "passwordauthentication yes"]), 0);
  const file = (...main) => ["@file", "@/etc/ssh/sshd_config", ...main];
  assert.equal(bad(file("PermitRootLogin yes")), 1);
  assert.equal(bad(file("PermitRootLogin=yes # prova", "PasswordAuthentication no", "ChallengeResponseAuthentication no")), 0);
  assert.equal(bad(file()), 0);
  // Il primo valore vince, anche dentro i file richiamati; dopo Match non vale per tutti.
  const more = ["@/etc/ssh/sshd_config.d/10-a.conf", "PermitRootLogin no", "@/etc/ssh/sshd_config.d/20-b.conf", "PermitRootLogin yes"];
  assert.equal(bad([...file("Include /etc/ssh/sshd_config.d/*.conf", "PermitRootLogin yes"), ...more]), 0);
  assert.equal(bad([...file("PermitRootLogin yes", "Include /etc/ssh/sshd_config.d/*.conf"), ...more]), 1);
  assert.equal(bad(file("Match User anna", "PermitRootLogin yes")), 0);
  assert.deepEqual(sshdValues(file("Include /altro/*.conf")).other, ["/altro/*.conf"]);
  assert.equal(run("sshd", file("Include /altro/*.conf")).gaps.length, 1);
});

// ---- insieme ----

test("ciò che non si è potuto controllare è sempre elencato", () => {
  const all = RULES.length;
  const none = examine([], NOW);
  assert.deepEqual([none.findings.length, none.gaps.length, none.fine.length], [0, all, 0]);
  for (const state of ["missing", "denied", "manual", "failed", "novità"]) {
    const r = examine(RULES.map((x) => ({ id: x.probe, state, data: null })), NOW);
    assert.equal(r.gaps.length, all, state);
    assert.ok(r.gaps.every((g) => g.what && g.why));
  }
  // Dati di forma inattesa non diventano un "tutto bene".
  for (const data of [null, 7, "x", { a: 1 }, [null]]) {
    const r = examine(RULES.map((x) => ok(x.probe, data)), NOW);
    assert.equal(r.fine.length, 0, JSON.stringify(data));
  }
});

test("ogni voce dice perché conta, come guardare e come rimediare; guardare non cambia nulla", () => {
  const r = examine([
    ok("disks", [{ mount: "/", percent: 99 }]), ok("services", { manager: "systemd", items: [{ name: "a", state: "failed" }] }), ok("updates", ["@apt", "Inst a [1] (2 x-security)", "Inst b [1] (2 y)"]),
    ok("restart", ["running 1", "required"]), ok("certs", ["cert\t/a.pem\tJan 12 12:00:00 2027 GMT"]), ok("ports", [{ port: 6379, address: "*", process: "" }, { port: 81, address: "*", process: "" }]), ok("sshd", ["@live", "permitrootlogin yes"]),
  ], NOW);
  assert.equal(r.findings.length, 9);
  for (const f of r.findings) {
    assert.ok(f.title && f.why && f.fix, f.title);
    assert.ok(!/\b(rm|restart|reboot|install|upgrade|tee|edit)\b(?!-)/.test(f.look), f.look);
  }
  assert.deepEqual(levels(r), [...levels(r)].sort((a, b) => ["bad", "warn", "info"].indexOf(a) - ["bad", "warn", "info"].indexOf(b)));
});

// ---- ritratti ----

const answers = (over = {}) => Object.entries({
  packages: ["nginx 1.22", "linux-image 6.1", "linux-image 6.2"], units: ["nginx.service enabled enabled"], ports: [{ port: 22, address: "0.0.0.0", process: "" }],
  users: ["root:0:/bin/bash", "anna:1000:/bin/bash", "@sudo:x:27:anna"],
  jobs: ["me\tanna", "crontab anna\t5 4 * * * copia --password=ghiro77", "unread\t/var/spool/cron/crontabs"],
  files: ["/etc/hosts\taaa", "unread\t/etc/sudoers"], ...over,
}).map(([id, data]) => (data ? ok(id, data) : { id, state: "denied", data: null }));

test("il ritratto è leggero e senza segreti", () => {
  const p = portrait(answers(), "anna@web");
  assert.equal(p.parts.packages["linux-image"], "6.1, 6.2");
  assert.deepEqual(p.parts.users, { root: "0, /bin/bash", anna: "1000, /bin/bash", "gruppo sudo": "anna" });
  assert.ok(!JSON.stringify(p).includes("ghiro77"));
  assert.deepEqual(p.unread, ["/etc/sudoers", "crontab "]);
  assert.deepEqual(changes(p, JSON.parse(JSON.stringify(p))), { list: [], missing: [], skipped: 0 });
});

test("che cosa è cambiato da un giorno all'altro", () => {
  const a = portrait(answers(), "x");
  const b = portrait(answers({
    packages: ["nginx 1.24", "curl 8", "linux-image 6.1", "linux-image 6.2"], jobs: ["me\tanna", "crontab anna\t0 1 * * * altro", "unread\t/var/spool/cron/crontabs"],
    files: ["/etc/hosts\tbbb", "unread\t/etc/sudoers"], users: null, ports: [{ port: 22, address: "0.0.0.0", process: "sshd" }],
  }), "x");
  const c = changes(a, b);
  assert.deepEqual(c.missing, ["users"]);
  assert.deepEqual(c.list.map((x) => [x.part, x.added.length, x.removed.length, x.changed.length]), [["packages", 1, 0, 1], ["jobs", 1, 1, 0], ["files", 0, 0, 1]]);
});

test("guardare come amministratore non fa sembrare nuovo ciò che prima non si vedeva", () => {
  const mine = portrait(answers(), "x");
  const root = portrait(answers({
    jobs: ["me\troot", "crontab root\t1 1 * * * pulizia", "/var/spool/cron/crontabs/anna\t5 4 * * * copia --password=ghiro77", "/var/spool/cron/crontabs/root\t1 1 * * * pulizia"],
    files: ["/etc/hosts\taaa", "/etc/sudoers\tccc"], ports: [{ port: 22, address: "0.0.0.0", process: "sshd" }],
  }), "x");
  for (const c of [changes(mine, root), changes(root, mine)]) assert.deepEqual([c.list, c.skipped], [[], 2]);
});
