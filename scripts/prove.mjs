// Compila l'app con il driver delle prove ed esegue quelle dell'interfaccia (cartella prove/).
import { spawnSync } from "node:child_process";
import { rmSync } from "node:fs";

const run = (cmd, args, options = {}) => {
  const { status, error } = spawnSync(cmd, args, { stdio: "inherit", ...options });
  if (error) console.error(`${cmd}: ${error.message}`);
  if (status !== 0) process.exit(status ?? 1);
};
rmSync("prove/schermate", { recursive: true, force: true });
run("cargo", ["build", "--locked", "--features", "webdriver"], {
  cwd: "src-tauri",
  // Identità e porta diverse dall'app vera; il motore AI non serve.
  env: { ...process.env, TAURI_CONFIG: JSON.stringify({ identifier: "app.shellhen.prove", build: { devUrl: "http://127.0.0.1:1421" }, bundle: { resources: null } }) },
});
run(process.execPath, ["--test", "--test-reporter=spec", "prove/interfaccia.test.mjs"]);
