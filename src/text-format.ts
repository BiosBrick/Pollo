// Ciò che si capisce di un file di testo senza aprirlo: fine riga, rientri e linguaggio.

export interface Endings {
  /** Fine riga del file, da rimettere al salvataggio. */
  eol: "\n" | "\r\n" | "\r";
  /** Ne usa più di uno: i caratteri restano nel testo così come sono. */
  mixed: boolean;
}

export function endings(text: string): Endings {
  const crlf = text.split("\r\n").length - 1;
  const lf = text.split("\n").length - 1 - crlf;
  const cr = text.split("\r").length - 1 - crlf;
  if ([crlf, lf, cr].filter(Boolean).length > 1) return { eol: "\n", mixed: true };
  return { eol: crlf ? "\r\n" : cr ? "\r" : "\n", mixed: false };
}

/** Il rientro già usato nel file. In YAML le tabulazioni non sono ammesse. */
export function indentOf(text: string, language: Language | null): string {
  const starts = text.slice(0, 100_000).match(/^(\t| {2,8})(?=[^\s*])/gm) ?? [];
  const spaces = starts.filter((s) => s !== "\t").map((s) => s.length);
  if (spaces.length > starts.length / 2) return " ".repeat(Math.min(...spaces));
  return !starts.length && (language === "yaml" || language === "json") ? "  " : "\t";
}

export type Language =
  | "c" | "cmake" | "cpp" | "csharp" | "css" | "diff" | "dockerfile" | "go" | "html" | "java" | "javascript" | "json" | "lua" | "nginx" | "perl"
  | "powershell" | "properties" | "python" | "ruby" | "rust" | "shell" | "sql" | "toml" | "typescript" | "xml" | "yaml";

const EXTENSIONS: Record<string, Language> = Object.fromEntries((Object.entries({
  c: "c h", cmake: "cmake", cpp: "cc cpp cxx hpp hh", csharp: "cs", css: "css scss less", diff: "diff patch", dockerfile: "dockerfile", go: "go",
  html: "html htm xhtml", java: "java", javascript: "js mjs cjs jsx", json: "json jsonc json5 webmanifest", lua: "lua", perl: "pl pm", powershell: "ps1 psm1",
  properties: "ini conf cfg cnf env properties service socket timer mount target path network netdev desktop repo rules", python: "py pyw", ruby: "rb rake gemspec",
  rust: "rs", shell: "sh bash zsh ksh", sql: "sql", toml: "toml", typescript: "ts tsx mts cts", xml: "xml svg plist xsd xsl rss", yaml: "yml yaml",
}) as [Language, string][]).flatMap(([l, all]) => all.split(" ").map((e) => [e, l])));

const NAMES: [RegExp, Language][] = [
  [/^(docker|container)file(\..+)?$/i, "dockerfile"], [/^cmakelists\.txt$/i, "cmake"], [/^(gemfile|rakefile|vagrantfile)$/i, "ruby"],
  [/^\.?(bash|zsh|ksh|k?sh)(rc|_profile|_login|_logout|_aliases|env)$|^\.?profile$|^pkgbuild$/i, "shell"],
  [/^\.env(\..+)?$|^\.(gitconfig|editorconfig|npmrc|curlrc|wgetrc)$|^(sshd?_config|sysctl\.conf|fstab|hosts)$/i, "properties"],
];

/** Il linguaggio secondo il percorso, o la prima riga degli script senza estensione. */
export function languageOf(path: string, text: string): Language | null {
  const name = path.split("/").pop() ?? "";
  if (/(^|\/)nginx(\/|\.conf$)/.test(path) && !/\.(ya?ml|json|sh|log|html?)$/i.test(name)) return "nginx";
  // Le copie si leggono come l'originale: nginx.conf.bak, config.yml.old.
  const plain = name.replace(/(\.(bak|old|orig|save|dist|example|sample|default)|~)+$/i, "") || name;
  const known = NAMES.find(([r]) => r.test(plain))?.[1] ?? (/.\./.test(plain) ? EXTENSIONS[plain.split(".").pop()!.toLowerCase()] : undefined);
  if (known) return known;
  const program = /^#!\s*\S*\/(?:env\s+(?:-S\s+)?)?([a-z]+)/.exec(text.slice(0, 200))?.[1];
  const scripts: Record<string, Language> = { sh: "shell", bash: "shell", dash: "shell", zsh: "shell", ksh: "shell", python: "python", perl: "perl", ruby: "ruby", node: "javascript", lua: "lua" };
  return (program && scripts[program]) || (/^<\?xml/.test(text) ? "xml" : null);
}
