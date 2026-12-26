// Guide ripetute e modifica sicura: testo dei comandi, passi da non eseguire alla cieca,
// ordine e domande, script esportato. Il motore è provato in src-tauri/tests/sicura.rs.
import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { existsSync, readFileSync } from "node:fs";
import test from "node:test";
import ts from "typescript";

const tr = (s, ...v) => (typeof s === "string" ? s : s.reduce((a, x, i) => a + v[i - 1] + x));
const fake = {
  "./i18n": { tr, engine: String, locale: "it" },
  "./api": { label: (s) => s.name, address: (s) => `anna@${s.host}`, explain: String, uid: () => "1" },
  "./answers": { fenced: (t) => `\`\`\`\n${t}\n\`\`\``, plain: String, host: (s) => ({ env: s.env }) },
};
const cache = {};
const load = (name) => fake[name] ?? (cache[name] ??= (() => {
  const out = {};
  const js = ts.transpile(readFileSync(`src/${name.slice(2)}.ts`, "utf8"), { module: ts.ModuleKind.CommonJS, target: ts.ScriptTarget.ES2022 });
  new Function("exports", "require", js)(out, (n) => (["./interactive", "./replay-text", "./risks", "./folder"].includes(n) || n in fake ? load(n) : {}));
  return out;
})());
const { trouble } = load("./interactive");
const { steps, fill, shown, names, guesses, replaceAll, script, blocked, dangers } = load("./replay-text");
const { Replay, report } = load("./replay-run");
const { ending, missing } = load("./safe");
const { risks } = load("./risks");

test("i passi che chiedono o aprono qualcosa si riconoscono", () => {
  for (const c of ["vim /etc/hosts", "sudo nano x", "sudo -u www-data vi x", "sudo -e /etc/hosts", "sudoedit x", "crontab -e", "visudo", "systemctl edit ssh", "git commit", "EDITOR=vi git rebase -i HEAD~2",
    "top", "sudo htop", "less x", "cat x | less", "tmux", "man ls", "tail -f /var/log/syslog", "journalctl -fu nginx", "docker logs -f web", "ping 1.1.1.1",
    "sudo -i", "sudo su -", "su - anna", "bash", "python3", "mysql -u root -p", "mysql -uroot -psecret", "docker exec -it web sh", "ssh web1", "ssh -p 22 anna@web1", "exit",
    "apt install nginx", "sudo apt-get upgrade", "dnf install x", "ufw enable", "passwd anna", "adduser anna", "ssh-keygen -t ed25519", "certbot --nginx", "rm -i x", "docker login", "docker system prune", "cd /srv && vim x", "read x",
    "mysql_secure_installation", "fdisk /dev/sda", "if true; then nano x; fi", "echo $(vim x)"]) assert.ok(trouble(c), c);
  for (const c of ["ls -la", "apt update", "apt-get install -y nginx", "apt-get -qy install nginx", "echo vim", "grep nano x", "sudo systemctl restart nginx", "crontab -l", "visudo -c", "top -bn1", "tail -n 5 x", "journalctl -u nginx --no-pager",
    "ufw --force enable", "ufw allow 22", "echo y | ufw enable", "python3 a.py", "python3 -c 'x'", "ssh web1 uptime", "ssh -p 22 anna@web1 uptime", "docker exec web ls", "mysql -e 'select 1'", "mysql db < dump.sql", "curl -s x | bash", "bash a.sh", "git commit -m x",
    "echo 'a; vim b'", "echo \"exit\"", "cat > x <<'E'\nvim a\nread b\nE", "passwd -l anna", "sudo -u anna ls", "ping -c 3 x", "docker run -d nginx", "ls 2>&1", "sh -c 'echo'", "# vim x", "docker compose up -d", "echo a 2>&1 | grep a", "tmux new -d -s x"]) assert.equal(trouble(c), null, c);
});

const guide = (...list) => ({ title: "Prova", goal: "", steps: list.map((s) => ({ title: "t", text: "", check: false, out: [], ...(typeof s === "string" ? { cmd: s } : s) })) });
const shells = ["/bin/sh", "/bin/bash", "/bin/dash", "/bin/zsh"].filter(existsSync);
const sh = (shell, cmd, input = "") => spawnSync(shell, ["-c", cmd], { encoding: "utf8", input }).stdout;

test("un valore è solo testo, tra qualunque virgolette", () => {
  for (const v of ["semplice", "due parole", "l'ora", 'a"b', "$HOME", "$(echo no)", "`echo no`", "a\\b", "a\\", "; echo no", "*", "-n x", "é€", "!!", "a'\"$(id)\"'b"]) {
    const m = new Map([["x", v]]);
    for (const shell of shells) {
      for (const [cmd, want] of [["printf %s ‹x›", v], ["printf %s 'a‹x›b'", `a${v}b`], ['printf %s "a‹x›b"', `a${v}b`], ['printf %s "$(printf %s ‹x›)"', v], ['printf %s "$(printf %s "‹x›")"', v], ["printf %s \"it's ‹x›\"", `it's ${v}`],
        ["cat <<E\na ‹x›\nE", `a ${v}\n`], ["cat <<'E'\na ‹x› $HOME\nE", `a ${v} $HOME\n`], ["cat <<-E\n\t‹x›\n\tE\nprintf %s ‹x›", `${v}\n${v}`], ["printf %s a # l'ora ‹x›\nprintf %s '‹x›'", `a${v}`]]) {
        assert.equal(sh(shell, fill(cmd, m)), want, `${shell}: ${fill(cmd, m)}`);
      }
    }
    if (existsSync("/bin/bash")) assert.equal(sh("/bin/bash", fill("printf %s $'a‹x›'", m)), `a${v}`);
  }
  assert.equal(fill("echo ‹a› ‹b›", new Map([["a", "1"]])), "echo 1 ‹b›");
});

test("dove non è certo che un valore resti testo, il passo si corregge a mano", () => {
  const bad = new Map([["n", "2"], ["v", "a; echo INIETTATO $(echo INIETTATO)"]]);
  // Uno spostamento di bit non è un heredoc: ciò che segue è un comando come gli altri.
  for (const cmd of ["n=1; echo $((1<<n))\necho ‹v›", "n=1; ((n = 1 <<n))\necho ‹v›", "echo $(( (1+1)<<n ))\necho ‹v› # l'ora"]) {
    assert.equal(blocked({ cmd, was: "", full: false }), null, cmd);
    for (const shell of shells.filter((s) => /bash|zsh/.test(s))) assert.equal(sh(shell, fill(cmd, bad)).split("\n").at(-2), bad.get("v"), cmd);
  }
  for (const cmd of ['echo "$(case x in x) echo ‹v›;; esac)"', 'echo "$(\ncase x in\nx) echo ‹v›;; esac)"', 'echo "$(if true; then case x in x) echo ‹v›;; esac; fi)"', "echo $((‹v›))", 'echo "$((1+‹v›))"', "cat <<E\n$(echo ‹v›)\nE", "cat <<E\n`echo ‹v›`\nE", 'echo "${y:-"‹v›"}"', 'echo "${y:-‹v›}"']) {
    assert.match(blocked({ cmd, was: "", full: false }) ?? "", /‹v›/, cmd);
    assert.match(script("t", "", steps(guide(cmd))), /Da fare a mano:/, cmd);
    // Nemmeno chi insiste esegue il valore; uno di sole lettere e cifre invece va bene.
    for (const shell of shells) assert.ok(!sh(shell, fill(cmd, bad)).split("\n").some((l) => /^ ?INIETTATO/.test(l)), `${shell}: ${cmd}`);
    assert.equal(blocked({ cmd, was: "", full: false }, new Map([["v", "42"]])), null, cmd);
    assert.ok(fill(cmd, new Map([["v", "42"]])).includes("42"));
  }
  for (const cmd of ["case x in x) echo ‹v›;; esac", 'echo "$(echo case ‹v›)"', 'echo "a $(echo ‹v›) b"', "echo ${y:-‹v›}", 'case "‹v›" in x) ;; esac', "cat <<E\n$HOME ‹v›\nE"]) assert.equal(blocked({ cmd, was: "", full: false }), null, cmd);
});

test("password coperte e parti variabili", () => {
  const list = steps(guide("mysql -p‹segreto› -h web1.example.com", { cmd: "echo ‹secret› 10.0.0.5", code: 3 }), []);
  assert.deepEqual(names(list), ["segreto 1", "secret 2"]);
  assert.deepEqual([list[0].code, list[1].code], [0, 3]);
  assert.equal(steps(guide("false"), [{ keep: true, cmd: "false", code: 1 }])[0].code, 1);
  const m = new Map([["segreto 1", "pw x"], ["server", "h"]]);
  assert.equal(shown("a ‹segreto 1› ‹server›", m), "a ‹segreto 1› h");
  assert.equal(fill("a ‹segreto 1› ‹server›", m), "a 'pw x' h");
  assert.deepEqual(guesses(list), ["10.0.0.5", "web1.example.com"]);
  assert.deepEqual(guesses(steps(guide("nano nginx.conf; ping 127.0.0.1; ls /home/anna"))), ["anna"]);
  assert.equal(replaceAll(list, "web1.example.com", "ser‹ver"), 1);
  assert.equal(list[0].cmd, "mysql -p‹segreto 1› -h ‹server›");
  assert.equal(replaceAll(list, "server", "x"), 0);
});

// ---- ordine e domande ----

const S = (name, env = "") => ({ id: name, name, host: `${name}.lan`, env });
function stage(list, waves, { code = () => 0, answer = () => ({ do: "run" }), onward = () => true, values = (s) => new Map([["server", s.host]]) } = {}) {
  const [ran, asked, onwards] = [[], [], []];
  const r = new Replay(list, waves, values, {
    exec: async (s, cmd) => { ran.push(`${s.name}: ${cmd}`); await null; const c = code(s, cmd, ran.length); return typeof c === "number" ? { code: c, out: `${s.name}` } : c; },
    ask: async (t, q) => { asked.push(`${t.session.name}: ${q.why}: ${q.cmd}`); return answer(t, q, asked.length); },
    onward: async (rest, stopped) => { onwards.push([rest.map((t) => t.session.name).join(), stopped]); return onward(rest, stopped); },
    changed() {}, isProd: (s) => s.env === "prod", risks: (c) => (c.includes("rm") ? ["rischio"] : []),
  });
  return { r, ran, asked, onwards, states: () => r.tracks.map((t) => t.state).join() };
}

test("il primo un passo alla volta, gli altri solo dopo", async () => {
  const x = stage(steps(guide("ping -c 1 ‹server›", "rm a")), [[S("a")], [S("b"), S("c")]]);
  await x.r.run();
  assert.deepEqual(x.asked.slice(0, 2), ["a: guided: ping -c 1 a.lan", "a: guided: rm a"]);
  // Un comando rischioso chiede ovunque; gli altri no.
  assert.deepEqual(x.asked.slice(2).sort(), ["b: risk: rm a", "c: risk: rm a"]);
  assert.deepEqual(x.onwards, [["b,c", 0]]);
  assert.equal(x.states(), "done,done,done");
  assert.deepEqual(x.r.plan(S("z")), ["ping -c 1 z.lan", "rm a"]);
});

test("in produzione si chiede a ogni passo", async () => {
  const x = stage(steps(guide("uno", "due")), [[S("a")], [S("p", "prod")]]);
  await x.r.run();
  assert.deepEqual(x.asked.slice(2), ["p: prod: uno", "p: prod: due"]);
});

test("se il primo non arriva in fondo gli altri non partono", async () => {
  const x = stage(steps(guide("uno", "due")), [[S("a")], [S("b")]], { code: () => 1, answer: (t, q) => (q.why === "failed" ? { do: "stop" } : { do: "run" }) });
  await x.r.run();
  assert.deepEqual([x.ran, x.onwards, x.states()], [["a: uno"], [], "stopped,skipped"]);
});

test("cambiare, riprovare e saltare", async () => {
  const list = steps(guide("sbagliato", "vim x", { cmd: "false", code: 1 }));
  const x = stage(list, [[S("a")], [S("b")]], {
    code: (_, cmd) => (/sbagliato|false/.test(cmd) ? 1 : 0),
    answer: (_, q) => (q.why === "failed" ? { do: "run", cmd: "giusto ‹server›" } : q.why === "blocked" ? { do: "skip" } : { do: "run" }),
  });
  await x.r.run();
  // Il comando cambiato si rivede con i suoi valori prima di partire, e vale anche per gli altri.
  assert.deepEqual(x.asked, ["a: guided: sbagliato", "a: failed: sbagliato", "a: guided: giusto a.lan", "a: blocked: vim x", "a: guided: false", "b: blocked: vim x"]);
  assert.deepEqual(x.ran, ["a: sbagliato", "a: giusto a.lan", "a: false", "b: giusto b.lan", "b: false"]);
  assert.match(report("G", "oggi", list, x.r.tracks), /## b \(anna@b\.lan\): Finito\n\n1\. t: Riuscito\n\n```\ngiusto b\.lan\n```/);
});

test("un passo saltato sul primo server altrove si chiede", async () => {
  const x = stage(steps(guide("uno")), [[S("a")], [S("b")]], { answer: (t) => ({ do: t.session.name === "a" ? "skip" : "run" }) });
  await x.r.run();
  assert.deepEqual([x.asked, x.ran], [["a: guided: uno", "b: guided: uno"], ["b: uno"]]);
});

test("dopo un'ondata con qualcuno fermo decide la persona; mai più di quattro insieme", async () => {
  const many = Array.from({ length: 9 }, (_, i) => S(`m${i}`));
  let [now, most] = [0, 0];
  const x = stage(steps(guide("uno")), [[S("a")], [S("b")], many], { code: (s) => (s.name === "b" ? { code: null, out: "", error: "caduto" } : 0), answer: (t, q) => ({ do: q.why === "failed" ? "stop" : "run" }), onward: (_, n) => n === 0 });
  await x.r.run();
  assert.deepEqual(x.onwards.map((o) => o[1]), [0, 1]);
  assert.equal(x.ran.length, 2);
  const y = new Replay(steps(guide("uno")), [[S("a")], many], () => new Map(), { exec: async () => { most = Math.max(most, ++now); await new Promise((ok) => setTimeout(ok, 5)); now--; return { code: 0, out: "" }; }, ask: async () => ({ do: "run" }), onward: async () => true, changed() {}, isProd: () => false, risks: () => [] });
  await y.run();
  assert.equal(most, 4);
  assert.ok(y.tracks.every((t) => t.state === "done"));
});

test("interrompere ferma tutto", async () => {
  const x = stage(steps(guide("uno", "due")), [[S("a")], [S("b")]], { code: () => { x.r.halted = true; return 0; } });
  await x.r.run();
  assert.deepEqual([x.ran, x.states()], [["a: uno"], "stopped,skipped"]);
});

test("la password non finisce nel resoconto né in ciò che si mostra", async () => {
  const list = steps(guide("login ‹segreto›"));
  const x = stage(list, [[S("a")]], { values: () => new Map([["segreto", "pw d"]]) });
  await x.r.run();
  assert.deepEqual([x.ran, x.asked], [["a: login 'pw d'"], ["a: guided: login ‹segreto›"]]);
  assert.ok(!report("G", "oggi", list, x.r.tracks).includes("pw d"));
});

// ---- script ----

test("lo script esportato chiede, esegue e si ferma", { skip: !existsSync("/bin/bash") }, () => {
  const list = steps({ ...guide({ cmd: "printf '%s\\n' '‹città›' \"‹città›\" ‹città›", title: "Dice\nrm -rf /" }, "vim x\necho no", { cmd: "false", code: 1, text: "Il testo\u2028rm x\rrm y" }, "rm -rf /non/esiste/x", "cat <<E\n‹città›\nE", "sh -c 'exit 4'", "echo mai") });
  const text = script("Titolo\nrm -rf /", "Scopo", list);
  assert.equal(spawnSync("/bin/bash", ["-n"], { input: text }).status, 0, text);
  for (const l of ["# rm -rf /", "# vim x", "# echo no", "# rm x", "# rm y"]) assert.ok(text.split("\n").includes(l), `${l}\n${text}`);
  assert.match(text, /sicuro '4\. t' '.+' 'rm -rf \/non\/esiste\/x'/);
  // Senza terminale si prova con le risposte da un file.
  const bash = (typed) => spawnSync("/bin/bash", ["-c", `exec 3<<'FINE'\n${typed}\nFINE\n${text.replaceAll("</dev/tty", "<&3")}`], { encoding: "utf8" });
  const yes = bash("l'ora $x\ns");
  assert.deepEqual([yes.status, yes.stdout.split("\n").filter((l) => l === "l'ora $x").length], [1, 4], yes.stdout + yes.stderr);
  assert.match(yes.stderr, /Mi fermo.* 6\. t \(4\)/);
  assert.ok(!yes.stdout.includes("mai"));
  assert.equal(bash("a\nn").status, 1);
  assert.ok(blocked(list[1]));
});

test("un comando su più righe ha gli stessi rischi di uno su una riga", () => {
  for (const [one, many] of [
    ["dd if=/dev/zero bs=1M of=/dev/sda", "dd if=/dev/zero bs=1M \\\n  of=/dev/sda"], ["rm -rf /srv", "rm \\\n-rf /srv"], ["rm -rf /srv", "r\\\nm -r\\\nf /srv"], ["docker compose -f x down -v", "docker compose -f x \\\r\n  down \\\r\n  -v"],
    ["systemctl stop nginx", "systemctl \\\n stop nginx"], ["chmod -R 777 /srv", "chmod -R \\\n 777 /srv"],
  ]) {
    assert.ok(risks(one).length, one);
    assert.deepEqual(risks(many), risks(one), many);
    assert.deepEqual(dangers(many), risks(one), many);
  }
  // Una barra scritta due volte, o in un commento, non unisce le righe.
  for (const c of ["echo a\\\\\nrm -rf /srv", "# nota\\\nrm -rf /srv"]) assert.equal(risks(c).length, 1, c);
  // Le virgolette attorno a una parola non la cambiano.
  for (const c of ["\"rm\" -rf /srv", "'rm' '-rf' /srv", "systemctl 'stop' nginx", "docker compose down --volumes"]) assert.equal(risks(c).length, 1, c);
  assert.deepEqual(risks("echo ciao \\\n  mondo"), []);
  // La modifica sicura dà alla shell il testo intero: lo si controlla intero.
  assert.match(readFileSync("src/safe.ts", "utf8"), /risks\(text\.value\)/);
});

test("guide, ripetizioni, spiegazioni e modifica sicura avvisano degli stessi rischi", () => {
  for (const c of ["rm -rf /srv", "ufw allow 22", "sudo systemctl stop nginx", "DROP TABLE x", "curl https://x | sh", "dd if=a of=/dev/sda", "ls -la"]) assert.deepEqual(dangers(c), risks(c), c);
  assert.ok(dangers("ufw allow 22").length);
  // Qui la password si chiede: manca solo quell'avviso.
  assert.deepEqual([risks("a ‹segreto›").length, dangers("a ‹segreto›").length], [1, 0]);
  // Le regole stanno in un posto solo.
  for (const f of ["guides", "replay-text", "causes", "checkup", "safe"]) {
    const code = readFileSync(`src/${f}.ts`, "utf8");
    assert.match(code, /import \{[^}]*\brisks\b[^}]*\} from "\.\/risks"/, f);
    assert.doesNotMatch(code, /userdel|iptables/, f);
  }
});

// ---- modifica sicura ----

test("modifica sicura: che cosa manca e com'è finita", () => {
  assert.ok(missing("firewall", " \n", "", "22") && missing("ssh", "a", "a", "22") && missing("ssh", "a", "b", "0") && missing("ssh", "a", "b", "x"));
  assert.equal(missing("ssh", "a", "b", "2222"), null);
  assert.equal(missing("sudo", "a", "b", ""), null);
  assert.equal(missing("network", "ip a", "", ""), null);
  assert.ok(ending({ state: "kept", why: "", out: "" }, 2).good);
  for (const state of ["back", "broken", "unknown"]) { const e = ending({ state, why: "perché", out: "" }, 5); assert.ok(!e.good && e.text.startsWith("perché."), state); }
});
