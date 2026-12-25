// Conti sulle misure: niente browser né app, così si provano da soli.

const sorted = (list) => [...list].sort((a, b) => a - b);
/** Il valore di mezzo: una misura disturbata non lo sposta. */
export const middle = (list) => sorted(list)[Math.floor(list.length / 2)];
/** Il peggiore, senza contare il 5% più sfortunato. */
export const worst = (list) => sorted(list)[Math.ceil(list.length * 0.95) - 1];

/** Memoria di un programma e di tutti i suoi figli, più i processi in `also`. */
export function family(processes, root, also = []) {
  const mine = new Set([root, ...also]);
  for (let before = 0; before !== mine.size;) {
    before = mine.size;
    for (const p of processes) if (mine.has(p.parent)) mine.add(p.pid);
  }
  return processes.filter((p) => mine.has(p.pid));
}

/** Tabella per la pull request e per le note di versione, e le misure oltre il limite. */
export function report(values, limits, where) {
  const show = (n, unit) => `${n >= 100 ? Math.round(n) : n.toFixed(n < 10 ? 2 : 1)} ${unit}`;
  const rows = [], over = [];
  for (const [key, { name, unit, max }] of Object.entries(limits)) {
    // Senza l'app compilata mancano le sue righe: meglio assenti che inventate.
    if (!(key in values)) continue;
    const value = values[key];
    if (!Number.isFinite(value)) throw new Error(`Misura non valida: ${key}`);
    const bad = value > max;
    if (bad) over.push(`${name}: ${show(value, unit)}, limit ${max} ${unit}`);
    rows.push(`| ${name} | ${bad ? `**${show(value, unit)}**` : show(value, unit)} | ${max} ${unit} |`);
  }
  const text = ["<!-- velocita -->", "## Speed", "", `Measured on ${where}.`, "", "| Measure | Result | Limit |", "| --- | ---: | ---: |", ...rows,
    ...(over.length ? ["", "Results in bold are over the limit."] : []), "<!-- /velocita -->", ""].join("\n");
  return { text, over };
}
