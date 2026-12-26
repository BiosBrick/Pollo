// Il motore AI: stesse garanzie su ogni sistema, qualunque cosa cambi nelle opzioni.
//   npm run prove:unita
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { generator, options } from "./motore.mjs";

const read = (path) => readFileSync(path, "utf8");
const systems = ["darwin", "linux", "win32"].flatMap((p) => ["x64", "arm64"].map((a) => [p, a]));

test("il motore non può andare in rete da solo, su nessun sistema", () => {
  for (const [p, a] of systems) {
    const all = options(p, a);
    for (const off of ["LLAMA_OPENSSL=OFF", "LLAMA_SUBPROCESS=OFF", "GGML_RPC=OFF", "LLAMA_BUILD_UI=OFF", "BUILD_SHARED_LIBS=OFF", "GGML_NATIVE=OFF"]) assert.ok(all.includes(off), `${p} ${a}: ${off}`);
    assert.equal(new Set(all.map((o) => o.split("=")[0])).size, all.length, `${p} ${a}: un'opzione ripetuta`);
  }
  assert.equal(options("freebsd", "x64"), null);
  assert.equal(options("linux", "riscv64"), null);
});

test("le istruzioni del processore sono quelle che l'app controlla", () => {
  const able = read("src-tauri/src/ai.rs").split("fn able()")[1].split("\n}\n")[0];
  const checked = [...able.matchAll(/detected!\("(\w+)"\)/g)].map((m) => m[1]).sort();
  // SSE 4.2 e AVX ci sono sempre, dove c'è AVX2.
  const built = options("linux", "x64").flatMap((o) => /^GGML_(\w+)=ON$/.exec(o)?.[1].toLowerCase() ?? []).filter((x) => !["sse42", "avx"].includes(x)).sort();
  assert.deepEqual(checked, built);
  assert.ok(!options("linux", "arm64").some((o) => /AVX|SSE/.test(o)));
});

test("la scheda grafica solo dove è stata provata", () => {
  const metal = systems.filter(([p, a]) => options(p, a).includes("GGML_METAL=ON"));
  assert.deepEqual(metal, [["darwin", "arm64"]]);
  assert.deepEqual(generator("linux", "x64"), []);
});

test("il motore è in ogni pacchetto e la CI lo compila ovunque", () => {
  const { build, bundle } = JSON.parse(read("src-tauri/tauri.conf.json"));
  assert.equal(bundle.resources["engine/"], "engine/");
  assert.match(build.beforeBuildCommand, /npm run motore/);
  const step = read(".github/workflows/build.yml").replace(/\r\n/g, "\n").split("- name: Motore AI\n")[1].split("- ")[0];
  assert.doesNotMatch(step, /if:/);
});
