// La versione per Windows che non si installa: gli stessi file del programma d'installazione, in uno zip.
//   node scripts/portabile.mjs   dopo `npx tauri build`, su Windows
import { execFileSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { pathToFileURL } from "node:url";

export const README = `Shellhen, portable version

Extract the whole folder, then open shellhen.exe. There is nothing to install.

- It needs Microsoft Edge WebView2, already part of Windows 11 and of most
  Windows 10 computers.
- Connections and settings are in %APPDATA%\\Shellhen, passwords in Windows
  Credential Manager, or next to them if you chose the encrypted vault: they
  stay on this computer, not in this folder.
- To remove it, delete this folder. Your connections stay where they are.


Shellhen, versione portatile

Estrai tutta la cartella, poi apri shellhen.exe. Non c'è niente da installare.

- Serve Microsoft Edge WebView2, che fa già parte di Windows 11 e di quasi
  tutti i computer con Windows 10.
- Connessioni e impostazioni sono in %APPDATA%\\Shellhen, le password in
  Gestione credenziali di Windows, o lì accanto se hai scelto la cassaforte
  cifrata: restano su questo computer, non in questa cartella.
- Per toglierla elimina questa cartella. Le connessioni restano dove sono.
`;

/** Mette insieme la cartella e ne fa uno zip in `out`; torna il suo percorso. `tar` dev'essere quello di Windows o di macOS. */
export function pack({ program, engine, out, version, arch, tar }) {
  if (!existsSync(program)) throw new Error(`Manca ${program}: prima va compilata l'app`);
  const name = `Shellhen_${version}_${arch}-portable`;
  const dir = join(out, name);
  rmSync(dir, { recursive: true, force: true });
  mkdirSync(dir, { recursive: true });
  cpSync(program, join(dir, "shellhen.exe"));
  for (const f of ["LICENSE", "NOTICE", "LICENZE-TERZE-PARTI.txt"]) cpSync(f, join(dir, f));
  // Accanto al programma, dove lo cerca anche quello installato.
  cpSync(engine, join(dir, "engine"), { recursive: true });
  writeFileSync(join(dir, "README.txt"), README.replace(/\n/g, "\r\n"));
  const zip = join(out, `${name}.zip`);
  rmSync(zip, { force: true });
  execFileSync(tar, ["-a", "-c", "-f", `${name}.zip`, name], { cwd: out });
  rmSync(dir, { recursive: true });
  return zip;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  if (process.platform !== "win32") {
    console.error("La versione portatile si prepara su Windows.");
    process.exit(2);
  }
  const { version } = JSON.parse(readFileSync("package.json", "utf8"));
  // Quello di Git non sa scrivere uno zip.
  const tar = join(process.env.SystemRoot ?? "C:\\Windows", "System32", "tar.exe");
  console.log(pack({ program: resolve("src-tauri/target/release/shellhen.exe"), engine: resolve("src-tauri/engine"), out: resolve("src-tauri/target/release/bundle/portable"), version, arch: process.arch === "arm64" ? "arm64" : "x64", tar }));
}
