// Prepara il motore AI da includere nell'app: llama.cpp compilato dai sorgenti
// ufficiali, fissati a un commit. Per ora solo Mac con Apple Silicon.
//   npm run motore
import { execFileSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { cpus } from "node:os";
import { join, resolve } from "node:path";

const COMMIT = "307b5013a193e311a028ddb043454fdd5a7e6590"; // b13703
// Cambiando le opzioni si ricompila.
const OPTIONS = [
  "CMAKE_BUILD_TYPE=Release", "CMAKE_OSX_DEPLOYMENT_TARGET=13.3", "CMAKE_OSX_ARCHITECTURES=arm64",
  "BUILD_SHARED_LIBS=OFF", "GGML_NATIVE=OFF", "GGML_METAL=ON", "GGML_METAL_EMBED_LIBRARY=ON", "GGML_OPENMP=OFF", "GGML_RPC=OFF",
  // Niente interfaccia web, niente HTTPS: il motore non può andare in rete da solo.
  "LLAMA_BUILD_UI=OFF", "LLAMA_USE_PREBUILT_UI=OFF", "LLAMA_OPENSSL=OFF", "LLAMA_SUBPROCESS=OFF",
  "LLAMA_BUILD_APP=OFF", "LLAMA_BUILD_TESTS=OFF", "LLAMA_BUILD_EXAMPLES=OFF",
];

const out = resolve("src-tauri/engine");
const cache = resolve("src-tauri/target/motore");
const stamp = `${COMMIT}\n${OPTIONS.join("\n")}\n`;
const stampFile = join(cache, "fatto.txt");
mkdirSync(out, { recursive: true });

if (process.platform !== "darwin" || process.arch !== "arm64") {
  // La cartella deve esistere comunque: fa parte del pacchetto per Mac.
  writeFileSync(join(out, "LICENZE-MOTORE.txt"), "Motore AI non incluso in questa versione.\n");
  console.log("Motore AI: non disponibile per questo computer.");
  process.exit(0);
}
if (existsSync(join(out, "shellhen-ai")) && existsSync(stampFile) && readFileSync(stampFile, "utf8") === stamp) {
  console.log("Motore AI: già pronto.");
  process.exit(0);
}

const src = join(cache, "src");
const build = join(cache, "build");
const run = (cmd, args, cwd = src) => execFileSync(cmd, args, { cwd, stdio: ["ignore", "ignore", "inherit"] });
rmSync(build, { recursive: true, force: true });
mkdirSync(src, { recursive: true });
if (!existsSync(join(src, ".git"))) run("git", ["init", "-q"]);
console.log("Motore AI: scarico i sorgenti…");
run("git", ["fetch", "-q", "--depth", "1", "https://github.com/ggml-org/llama.cpp.git", COMMIT]);
run("git", ["checkout", "-q", "-f", COMMIT]);
console.log("Motore AI: compilo, ci vuole qualche minuto…");
run("cmake", ["-S", src, "-B", build, "-Wno-dev", ...OPTIONS.map((o) => `-D${o}`)]);
run("cmake", ["--build", build, "--target", "llama-server", "-j", String(Math.max(2, cpus().length - 2))]);

const bin = join(out, "shellhen-ai");
copyFileSync(join(build, "bin/llama-server"), bin);
execFileSync("strip", ["-x", bin], { stdio: "ignore" });
execFileSync("codesign", ["-f", "-s", "-", bin], { stdio: "ignore" });

// Licenze del motore e del codice di terzi che contiene.
const found = [];
const scan = (dir) => {
  for (const n of readdirSync(join(src, dir)).sort()) {
    const p = join(dir, n);
    if (statSync(join(src, p)).isDirectory()) scan(p);
    else if (/^licen[sc]e/i.test(n)) found.push(p);
  }
};
found.push("LICENSE");
scan("licenses");
scan("vendor");
// Questi due portano la licenza in fondo o in cima al sorgente.
const inside = [["vendor/miniaudio/miniaudio.h", -60], ["vendor/sheredom/subprocess.h", 34]].map(([p, n]) => {
  const lines = readFileSync(join(src, p), "utf8").trimEnd().split("\n");
  return [p, (n < 0 ? lines.slice(n) : lines.slice(0, n)).join("\n")];
});
writeFileSync(join(out, "LICENZE-MOTORE.txt"), [
  "MOTORE AI", "", `Shellhen per Mac include llama.cpp (https://github.com/ggml-org/llama.cpp), commit ${COMMIT},`,
  "compilato dai sorgenti senza modifiche. Licenze sue e del codice che contiene:",
  ...found.map((p) => [p, readFileSync(join(src, p), "utf8").trim()]).concat(inside).map(([p, t]) => `\n${"=".repeat(78)}\n${p}\n${"=".repeat(78)}\n${t}`), "",
].join("\n"));
writeFileSync(stampFile, stamp);
console.log(`Motore AI pronto, ${(statSync(bin).size / 1e6).toFixed(1)} MB.`);
