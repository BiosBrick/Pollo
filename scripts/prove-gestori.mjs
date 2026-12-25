// I file per winget, Homebrew e AUR, e la versione portatile, con pacchetti finti.
//   npm run prove:unita
import assert from "node:assert/strict";
import { execFileSync, spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { manifests, names, sums } from "./gestori.mjs";
import { pack } from "./portabile.mjs";

const read = (path) => readFileSync(path, "utf8").replace(/\r\n/g, "\n");
const within = (work) => {
  const dir = mkdtempSync(join(tmpdir(), "shellhen-gestori-"));
  try { return work(dir); } finally { rmSync(dir, { recursive: true, force: true }); }
};
const sha = (t) => createHash("sha256").update(t).digest("hex");
const V = "1.2.3";

test("ogni file ha indirizzi e impronte del pacchetto giusto", () => within((dir) => {
  // Le cartelle di GitHub: una per tipo di pacchetto.
  for (const [k, n] of Object.entries(names(V))) {
    mkdirSync(join(dir, k), { recursive: true });
    writeFileSync(join(dir, k, n), n);
  }
  const sum = sums(dir, V);
  const all = manifests(V, sum);
  assert.equal(Object.keys(all).length, 6);
  const text = Object.values(all).join("\n");
  for (const [k, n] of Object.entries(names(V))) {
    assert.equal(sum[k], sha(n));
    assert.ok(text.toLowerCase().includes(sum[k]), n);
  }
  const win = all[`winget/manifests/b/BiosBrick/Shellhen/${V}/BiosBrick.Shellhen.installer.yaml`];
  for (const [arch, k] of [["x64", "winX64"], ["arm64", "winArm"]]) {
    assert.ok(win.includes(`- Architecture: ${arch}\n  InstallerUrl: https://github.com/BiosBrick/Shellhen/releases/download/v${V}/${names(V)[k]}\n  InstallerSha256: ${sum[k].toUpperCase()}\n`));
  }
  // Homebrew e AUR compongono l'indirizzo da soli: con la versione al suo posto dev'essere quello vero.
  const url = /url "(.+)"/.exec(all["homebrew/Casks/shellhen.rb"])[1].replaceAll("#{version}", V);
  for (const [arch, k] of [["aarch64", "macArm"], ["x64", "macX64"]]) assert.ok(url.replace("#{arch}", arch).endsWith(`/v${V}/${names(V)[k]}`));
  for (const [arch, k] of [["x86_64", "debX64"], ["aarch64", "debArm"]]) {
    const src = new RegExp(`source_${arch}=\\("(.+)"\\)`).exec(all["aur/PKGBUILD"])[1].replaceAll("${pkgver}", V);
    assert.ok(src.endsWith(`/v${V}/${names(V)[k]}`));
    assert.ok(all["aur/.SRCINFO"].includes(`\tsource_${arch} = ${src}\n\tsha256sums_${arch} = ${sum[k]}`));
  }
  // Un pacchetto che manca ferma tutto: mai un'impronta vuota.
  rmSync(join(dir, "macX64"), { recursive: true });
  assert.throws(() => sums(dir, V), /_x64\.dmg: trovato 0 volte/);
  assert.throws(() => manifests(V, { ...sum, winArm: "" }), /Manca l'impronta/);
  assert.throws(() => manifests("1.2.3-beta", sum), /Versione non valida/);
}));

test("i file si leggono con i programmi che li useranno", (t) => {
  const sum = Object.fromEntries(Object.keys(names(V)).map((k) => [k, sha(k)]));
  const all = manifests(V, sum);
  const has = (cmd) => !spawnSync(cmd, ["--version"], { stdio: "ignore" }).error;
  if (has("bash")) execFileSync("bash", ["-n"], { input: all["aur/PKGBUILD"] });
  if (!has("ruby")) return t.skip("manca ruby");
  execFileSync("ruby", ["-c"], { input: all["homebrew/Casks/shellhen.rb"], stdio: ["pipe", "ignore", "inherit"] });
  for (const [path, text] of Object.entries(all).filter(([p]) => p.endsWith(".yaml"))) {
    const y = JSON.parse(execFileSync("ruby", ["-ryaml", "-rjson", "-e", "puts YAML.load(STDIN.read).to_json"], { input: text, encoding: "utf8" }));
    assert.deepEqual([y.PackageIdentifier, y.PackageVersion, y.ManifestVersion], ["BiosBrick.Shellhen", V, "1.6.0"], path);
  }
});

test("togliere il programma lascia le connessioni dove sono", () => {
  const { bundle, identifier } = JSON.parse(read("src-tauri/tauri.conf.json"));
  // Nessuno script nostro quando si toglie il pacchetto, su nessun sistema.
  const keys = [];
  JSON.stringify(bundle, (k, v) => (keys.push(k), v));
  assert.deepEqual(keys.filter((k) => /remove|hooks|template|fragment/i.test(k)), []);
  // Il programma d'installazione per Windows può eliminare solo la cartella con l'identificativo: i dati stanno in un'altra.
  assert.match(read("src-tauri/src/store.rs"), /config_dir\(\)[\s\S]{0,120}join\("Shellhen"\)/);
  assert.notEqual(identifier, "Shellhen");
  const sum = Object.fromEntries(Object.keys(names(V)).map((k) => [k, sha(k)]));
  const { "homebrew/Casks/shellhen.rb": brew, "aur/PKGBUILD": arch } = manifests(V, sum);
  assert.doesNotMatch(brew, /^\s*(zap|uninstall)\b/m);
  assert.doesNotMatch(arch, /^install=/m);
});

test("versione portatile: tutto accanto al programma", (t) => {
  // Lo zip lo sa scrivere il tar di Windows e di macOS, non quello di Linux.
  const tar = process.platform === "win32" ? join(process.env.SystemRoot, "System32", "tar.exe") : "/usr/bin/tar";
  if (process.platform === "linux") return t.skip("si prepara su Windows");
  within((dir) => {
    writeFileSync(join(dir, "app.exe"), "programma");
    mkdirSync(join(dir, "motore"));
    writeFileSync(join(dir, "motore", "shellhen-ai.exe"), "motore");
    const make = { program: join(dir, "app.exe"), engine: join(dir, "motore"), out: join(dir, "out"), version: V, arch: "x64", tar };
    const zip = pack(make);
    const name = `Shellhen_${V}_x64-portable`;
    assert.equal(zip, join(dir, "out", `${name}.zip`));
    assert.equal(readFileSync(zip).subarray(0, 2).toString(), "PK");
    const list = execFileSync(tar, ["-tf", zip], { encoding: "utf8" }).trim().split(/\r?\n/).filter((x) => !x.endsWith("/")).sort();
    assert.deepEqual(list, ["LICENSE", "LICENZE-TERZE-PARTI.txt", "NOTICE", "README.txt", "engine/shellhen-ai.exe", "shellhen.exe"].map((x) => `${name}/${x}`));
    assert.ok(!existsSync(join(dir, "out", name)));
    assert.throws(() => pack({ ...make, program: join(dir, "manca") }), /prima va compilata/);
  });
});
