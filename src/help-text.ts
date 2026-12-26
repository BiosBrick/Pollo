// Il poco Markdown delle pagine d'aiuto (docs/guide), letto senza una pagina: lo usano l'app e i controlli.

/** Un pezzo di riga: testo, comando o nome sullo schermo, collegamento. */
export type Inline = { kind: "text" | "strong" | "code"; text: string } | { kind: "link"; text: string; to: string };
export type Block =
  | { kind: "title"; level: number; line: Inline[] }
  | { kind: "text" | "note"; line: Inline[] }
  | { kind: "list"; ordered: boolean; items: Inline[][] }
  | { kind: "code"; text: string }
  | { kind: "image"; alt: string; src: string };

export function inline(text: string): Inline[] {
  const out: Inline[] = [];
  let at = 0;
  for (const m of text.matchAll(/\*\*(.+?)\*\*|`([^`]+)`|\[([^\]]+)\]\(([^)\s]+)\)/g)) {
    if (m.index > at) out.push({ kind: "text", text: text.slice(at, m.index) });
    at = m.index + m[0].length;
    out.push(m[1] ? { kind: "strong", text: m[1] } : m[2] ? { kind: "code", text: m[2] } : { kind: "link", text: m[3], to: m[4] });
  }
  if (at < text.length) out.push({ kind: "text", text: text.slice(at) });
  return out;
}

const ITEM = /^(-|\d+\.) +(.*)$/;

export function parse(source: string): Block[] {
  const out: Block[] = [];
  const lines = source.replace(/\r\n/g, "\n").split("\n");
  for (let i = 0; i < lines.length;) {
    const line = lines[i];
    const image = /^!\[([^\]]*)\]\(([^)\s]+)\)$/.exec(line);
    const title = /^(#{1,3}) +(.+)$/.exec(line);
    if (!line.trim()) i++;
    else if (line.startsWith("```")) {
      const end = lines.indexOf("```", i + 1);
      out.push({ kind: "code", text: lines.slice(i + 1, end < 0 ? undefined : end).join("\n") });
      i = end < 0 ? lines.length : end + 1;
    } else if (image) { out.push({ kind: "image", alt: image[1], src: image[2] }); i++; }
    else if (title) { out.push({ kind: "title", level: title[1].length, line: inline(title[2]) }); i++; }
    else if (ITEM.test(line)) {
      const ordered = line[0] !== "-";
      const items: Inline[][] = [];
      for (let m; i < lines.length && (m = ITEM.exec(lines[i])) && (m[1] !== "-") === ordered; i++) items.push(inline(m[2]));
      out.push({ kind: "list", ordered, items });
    } else {
      const note = line.startsWith("> ");
      out.push({ kind: note ? "note" : "text", line: inline(note ? line.slice(2) : line) });
      i++;
    }
  }
  return out;
}

export const plain = (line: Inline[]) => line.map((x) => x.text).join("");
