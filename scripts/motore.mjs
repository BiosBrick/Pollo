// Prepara il motore AI da includere nell'app: llama.cpp compilato dai sorgenti
// ufficiali, fissati a un commit, lo stesso per ogni sistema.
//   npm run motore
import { execFileSync } from "node:child_process";
import { copyFileSync, existsSync, mkdirSync, readdirSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { cpus } from "node:os";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

const COMMIT = "307b5013a193e311a028ddb043454fdd5a7e6590"; // b13703
const COMMON = [
  "CMAKE_BUILD_TYPE=Release", "BUILD_SHARED_LIBS=OFF", "GGML_NATIVE=OFF", "GGML_OPENMP=OFF", "GGML_RPC=OFF",
  // Niente interfaccia web, niente HTTPS: il motore non può andare in rete da solo.
  "LLAMA_BUILD_UI=OFF", "LLAMA_USE_PREBUILT_UI=OFF", "LLAMA_OPENSSL=OFF", "LLAMA_SUBPROCESS=OFF",
  "LLAMA_BUILD_APP=OFF", "LLAMA_BUILD_TESTS=OFF", "LLAMA_BUILD_EXAMPLES=OFF",
];
// Le stesse istruzioni che l'app controlla prima di proporre il modello (able in ai.rs).
const X64 = ["GGML_SSE42=ON", "GGML_AVX=ON", "GGML_AVX2=ON", "GGML_BMI2=ON", "GGML_FMA=ON", "GGML_F16C=ON"];

/** Opzioni di CMake per un sistema, oppure null se lì il motore non c'è. Cambiandole si ricompila. */
export function options(platform, arch) {
  if (!["x64", "arm64"].includes(arch)) return null;
  const cpu = arch === "x64" ? X64 : [];
  if (platform === "darwin") {
    return [...COMMON, ...cpu, "CMAKE_OSX_DEPLOYMENT_TARGET=13.3", `CMAKE_OSX_ARCHITECTURES=${arch === "x64" ? "x86_64" : "arm64"}`,
      // Sulle schede grafiche dei Mac con Intel il risultato non è affidabile: lì lavora il processore.
      ...(arch === "arm64" ? ["GGML_METAL=ON", "GGML_METAL_EMBED_LIBRARY=ON"] : ["GGML_METAL=OFF"])];
  }
  if (platform === "linux") return [...COMMON, ...cpu];
  // La libreria di Microsoft sta dentro il programma, come nell'app: niente da installare a parte.
  if (platform === "win32") return [...COMMON, ...cpu, "CMAKE_POLICY_DEFAULT_CMP0091=NEW", "CMAKE_MSVC_RUNTIME_LIBRARY=MultiThreaded"];
  return null;
}

/** Su Windows ARM i sorgenti chiedono Clang, che Visual Studio offre come variante. */
export const generator = (platform, arch) => (platform !== "win32" ? [] : arch === "arm64" ? ["-A", "ARM64", "-T", "ClangCL"] : ["-A", "x64"]);

function main() {
  const { platform, arch } = process;
  const OPTIONS = options(platform, arch);
  const out = resolve("src-tauri/engine");
  const cache = resolve("src-tauri/target/motore");
  const bin = join(out, platform === "win32" ? "shellhen-ai.exe" : "shellhen-ai");
  const stamp = `${COMMIT}\n${[...(OPTIONS ?? []), ...generator(platform, arch)].join("\n")}\n`;
  const stampFile = join(cache, "fatto.txt");
  mkdirSync(out, { recursive: true });

  /** L'app si compila lo stesso, e dice che il motore non c'è. La cartella fa parte del pacchetto. */
  const without = (why) => {
    rmSync(bin, { force: true });
    writeFileSync(join(out, "LICENZE-MOTORE.txt"), "Motore AI non incluso in questa versione.\n");
    console.log(`Motore AI: non incluso. ${why}`);
  };
  if (!OPTIONS) return without("Questo computer non è tra quelli previsti.");
  const same = (a, b) => a.split("\n").sort().join() === b.split("\n").sort().join();
  if (existsSync(bin) && existsSync(stampFile) && same(readFileSync(stampFile, "utf8"), stamp)) return console.log("Motore AI: già pronto.");
  // Nei pacchetti ufficiali e su Mac non deve mancare. Chi sviluppa su Linux o Windows può non volerlo,
  // e su Windows ARM la compilazione non è ancora stata provata: meglio l'app senza motore che niente app.
  const must = platform === "darwin" || (!!process.env.CI && !(platform === "win32" && arch === "arm64"));
  if (!must) {
    try {
      execFileSync("cmake", ["--version"], { stdio: "ignore" });
    } catch {
      return without("Per averlo installa CMake e un compilatore C++.");
    }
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
  try {
    run("cmake", ["-S", src, "-B", build, "-Wno-dev", ...generator(platform, arch), ...OPTIONS.map((o) => `-D${o}`)]);
    run("cmake", ["--build", build, "--config", "Release", "--target", "llama-server", "-j", String(Math.max(2, cpus().length - 2))]);
  } catch (e) {
    if (must) throw e;
    return without("La compilazione non è riuscita.");
  }

  // Visual Studio mette ogni configurazione in una cartella sua.
  copyFileSync(join(build, platform === "win32" ? "bin/Release/llama-server.exe" : "bin/llama-server"), bin);
  if (platform !== "win32") execFileSync("strip", [platform === "darwin" ? "-x" : "-s", bin], { stdio: "ignore" });
  if (platform === "darwin") execFileSync("codesign", ["-f", "-s", "-", bin], { stdio: "ignore" });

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
    "MOTORE AI", "", `Shellhen include llama.cpp (https://github.com/ggml-org/llama.cpp), commit ${COMMIT},`,
    "compilato dai sorgenti senza modifiche. Licenze sue e del codice che contiene:",
    ...found.map((p) => [p, readFileSync(join(src, p), "utf8").trim()]).concat(inside).map(([p, t]) => `\n${"=".repeat(78)}\n${p}\n${"=".repeat(78)}\n${t}`), "",
  ].join("\n"));
  writeFileSync(stampFile, stamp);
  rmSync(build, { recursive: true, force: true });
  console.log(`Motore AI pronto, ${(statSync(bin).size / 1e6).toFixed(1)} MB.`);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) main();
