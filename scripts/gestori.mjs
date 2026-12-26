// Prepara i file per installare Shellhen con un comando: winget, Homebrew e AUR. Non pubblica niente:
// come farlo è scritto in docs/pubblicare.md.
//   node scripts/gestori.mjs CARTELLA-DEI-PACCHETTI CARTELLA-DI-USCITA
import { createHash } from "node:crypto";
import { mkdirSync, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { basename, dirname, join } from "node:path";
import { pathToFileURL } from "node:url";

const HOME = "https://github.com/BiosBrick/Shellhen";
const ABOUT = "SSH and SFTP client with terminal, files and server dashboard";

/** I pacchetti che servono, con i nomi che dà Tauri. */
export const names = (v) => ({
  winX64: `Shellhen_${v}_x64-setup.exe`, winArm: `Shellhen_${v}_arm64-setup.exe`,
  macArm: `Shellhen_${v}_aarch64.dmg`, macX64: `Shellhen_${v}_x64.dmg`,
  debX64: `Shellhen_${v}_amd64.deb`, debArm: `Shellhen_${v}_arm64.deb`,
});

const winget = (v, sum, url) => {
  const head = (type) => `# yaml-language-server: $schema=https://aka.ms/winget-manifest.${type}.1.6.0.schema.json\n\nPackageIdentifier: BiosBrick.Shellhen\nPackageVersion: ${v}\n`;
  const tail = (type) => `ManifestType: ${type}\nManifestVersion: 1.6.0\n`;
  const at = `winget/manifests/b/BiosBrick/Shellhen/${v}/BiosBrick.Shellhen`;
  const one = (arch, k) => `- Architecture: ${arch}\n  InstallerUrl: ${url(k)}\n  InstallerSha256: ${sum[k].toUpperCase()}\n`;
  return {
    [`${at}.yaml`]: `${head("version")}DefaultLocale: en-US\n${tail("version")}`,
    [`${at}.installer.yaml`]: `${head("installer")}InstallerType: nullsoft\nScope: user\nInstallModes:\n- interactive\n- silent\n- silentWithProgress\nUpgradeBehavior: install\nInstallers:\n${one("x64", "winX64")}${one("arm64", "winArm")}${tail("installer")}`,
    [`${at}.locale.en-US.yaml`]: `${head("defaultLocale")}PackageLocale: en-US\nPublisher: The Shellhen Authors\nPublisherUrl: https://github.com/BiosBrick\nPackageName: Shellhen\nPackageUrl: ${HOME}\nLicense: Apache-2.0\nLicenseUrl: ${HOME}/blob/v${v}/LICENSE\nShortDescription: ${ABOUT}\nReleaseNotesUrl: ${HOME}/releases/tag/v${v}\nTags:\n- sftp\n- ssh\n- terminal\n${tail("defaultLocale")}`,
  };
};

const cask = (v, sum) => ({
  "homebrew/Casks/shellhen.rb": `cask "shellhen" do
  arch arm: "aarch64", intel: "x64"

  version "${v}"
  sha256 arm:   "${sum.macArm}",
         intel: "${sum.macX64}"

  url "${HOME}/releases/download/v#{version}/Shellhen_#{version}_#{arch}.dmg"
  name "Shellhen"
  desc "${ABOUT}"
  homepage "${HOME}"

  app "Shellhen.app"
  binary "#{appdir}/Shellhen.app/Contents/MacOS/shellhen"

  # No zap stanza on purpose: removing the app leaves connections and settings in place.

  caveats <<~EOS
    Shellhen is not signed with an Apple certificate yet. macOS may stop it the
    first time: allow it in System Settings > Privacy & Security.
  EOS
end
`,
});

const aur = (v, sum) => {
  const deps = ["dbus", "gtk3", "webkit2gtk-4.1"];
  const source = (ver, arch) => `${HOME}/releases/download/v${ver}/Shellhen_${ver}_${arch}.deb`;
  return {
    "aur/PKGBUILD": `# Maintainer: add your name here before publishing
pkgname=shellhen-bin
pkgver=${v}
pkgrel=1
pkgdesc="${ABOUT}"
arch=('x86_64' 'aarch64')
url="${HOME}"
license=('Apache-2.0')
depends=(${deps.map((d) => `'${d}'`).join(" ")})
provides=('shellhen')
conflicts=('shellhen')
options=('!strip' '!debug')
source_x86_64=("${source("${pkgver}", "amd64")}")
source_aarch64=("${source("${pkgver}", "arm64")}")
sha256sums_x86_64=('${sum.debX64}')
sha256sums_aarch64=('${sum.debArm}')

package() {
  # makepkg has already opened the .deb: the files are in data.tar.
  bsdtar -xf "$srcdir"/data.tar.* -C "$pkgdir"
  install -Dm644 "$pkgdir/usr/lib/Shellhen/LICENSE" "$pkgdir/usr/share/licenses/$pkgname/LICENSE"
}
`,
    "aur/.SRCINFO": `pkgbase = shellhen-bin
${[["pkgdesc", ABOUT], ["pkgver", v], ["pkgrel", 1], ["url", HOME], ["arch", "x86_64"], ["arch", "aarch64"], ["license", "Apache-2.0"],
      ...deps.map((d) => ["depends", d]), ["provides", "shellhen"], ["conflicts", "shellhen"], ["options", "!strip"], ["options", "!debug"],
      ["source_x86_64", source(v, "amd64")], ["sha256sums_x86_64", sum.debX64], ["source_aarch64", source(v, "arm64")], ["sha256sums_aarch64", sum.debArm]]
      .map(([k, x]) => `\t${k} = ${x}`).join("\n")}

pkgname = shellhen-bin
`,
  };
};

/** Tutti i file, da percorso a testo. `sum`: impronta SHA-256 di ogni pacchetto. */
export function manifests(version, sum) {
  if (!/^\d+\.\d+\.\d+$/.test(version)) throw new Error(`Versione non valida: ${version}`);
  const file = names(version);
  for (const k of Object.keys(file)) if (!/^[\da-f]{64}$/.test(sum[k] ?? "")) throw new Error(`Manca l'impronta di ${file[k]}`);
  return { ...winget(version, sum, (k) => `${HOME}/releases/download/v${version}/${file[k]}`), ...cask(version, sum), ...aur(version, sum) };
}

/** Le impronte dei pacchetti trovati: devono esserci tutti, una volta sola. */
export function sums(dir, version) {
  const all = readdirSync(dir, { recursive: true, withFileTypes: true }).filter((e) => e.isFile()).map((e) => join(e.parentPath, e.name));
  return Object.fromEntries(Object.entries(names(version)).map(([k, name]) => {
    const found = all.filter((p) => basename(p) === name);
    if (found.length !== 1) throw new Error(`${name}: trovato ${found.length} volte in ${dir}`);
    return [k, createHash("sha256").update(readFileSync(found[0])).digest("hex")];
  }));
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [dir, out] = process.argv.slice(2);
  if (!dir || !out) {
    console.error("Uso: node scripts/gestori.mjs CARTELLA-DEI-PACCHETTI CARTELLA-DI-USCITA");
    process.exit(2);
  }
  const { version } = JSON.parse(readFileSync("package.json", "utf8"));
  for (const [path, text] of Object.entries(manifests(version, sums(dir, version)))) {
    mkdirSync(join(out, dirname(path)), { recursive: true });
    writeFileSync(join(out, path), text);
    console.log(join(out, path));
  }
}
