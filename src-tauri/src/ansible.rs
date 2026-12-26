//! Gli inventari Ansible: il file INI e il JSON di `ansible-inventory --list`.
//! Si leggono solo i nomi dei server e come raggiungerli; nulla viene eseguito o calcolato.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::import::{blank, decode, port, Found, Problem, Reader};
use crate::store::Session;

type Vars = HashMap<String, String>;

/// Oltre non è un elenco di server: un intervallo può scriverne miliardi in una riga.
const MOST: usize = 10_000;

#[derive(Default)]
struct Group {
    name: String,
    hosts: Vec<String>,
    children: Vec<String>,
    vars: Vars,
}

#[derive(Default)]
struct Inventory {
    /// Nell'ordine del file.
    groups: Vec<Group>,
    hosts: Vec<(String, Vars)>,
    problems: Vec<(usize, String, String)>,
}

/// `None` se non è un inventario Ansible.
pub fn read(file: &str, data: &[u8]) -> Option<Found> {
    let text = decode(data);
    let start = text.trim_start();
    let (stem, ext) = file.to_lowercase().rsplit_once('.').map_or((file.to_lowercase(), String::new()), |(a, b)| (a.into(), b.into()));
    let lines = || text.lines().map(str::trim);
    let inv = if start.starts_with('{') {
        json(&serde_json::from_str(&text).ok()?)?
    } else {
        let other = ["csv", "tsv", "reg", "xml", "remmina"].contains(&ext.as_str()) || start.starts_with('<') || lines().any(|l| l == "[remmina]" || l.starts_with("[Sessions\\") || l.to_lowercase().starts_with("host "));
        if other {
            return None;
        }
        if matches!(ext.as_str(), "yml" | "yaml") || lines().any(|l| l == "---" || l == "hosts:" || l == "all:") {
            let mut out = Found::default();
            out.problems.push(Problem { file: file.into(), line: 0, name: String::new(), reason: "Un inventario YAML non si legge da qui: usa come sorgente il comando ansible-inventory --list".into() });
            return Some(out);
        }
        let known = matches!(stem.as_str(), "hosts" | "inventory") || lines().any(|l| l.contains("ansible_") || section(l).is_some());
        if !known {
            return None;
        }
        ini(&text)
    };
    let mut out = Found::default();
    collect(&mut Reader { file, out: &mut out }, inv);
    Some(out)
}

/// `[nome]`, `[nome:vars]` oppure `[nome:children]`; `[::1]:22` è un server.
fn section(line: &str) -> Option<(&str, &str)> {
    let t = line.split(" #").next()?.trim().strip_prefix('[')?.strip_suffix(']')?;
    let (name, kind) = t.rsplit_once(':').filter(|(_, k)| ["vars", "children", "hosts"].contains(k)).unwrap_or((t, "hosts"));
    (!name.is_empty() && !name.contains([':', ' ', '[', ']', '\\', '='])).then_some((name, kind))
}

/// Parole separate da spazi, con le virgolette come nella shell; `#` comincia un commento.
fn words(line: &str) -> Vec<String> {
    let (mut out, mut word, mut quote) = (vec![], None::<String>, None);
    for c in line.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (None, '"' | '\'') => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            (None, '#') if word.is_none() => break,
            (None, c) if c.is_whitespace() => out.extend(word.take()),
            (_, c) => word.get_or_insert_default().push(c),
        }
    }
    out.extend(word);
    out
}

fn unquote(t: &str) -> String {
    let t = t.trim();
    ['"', '\''].iter().find_map(|q| t.strip_prefix(*q)?.strip_suffix(*q)).unwrap_or(t).into()
}

/// `web[01:03]`, `db-[a:c]`, `n[0:10:2]`, anche più di uno.
fn expand(name: &str, out: &mut Vec<String>) -> Option<()> {
    if out.len() > MOST {
        return None;
    }
    let Some((head, rest)) = name.split_once('[') else {
        out.push(name.into());
        return Some(());
    };
    let (range, tail) = rest.split_once(']')?;
    let mut parts = range.split(':');
    let (from, to) = (parts.next()?, parts.next()?);
    let step: usize = parts.next().map_or(Some(1), |s| s.parse().ok()).filter(|s| *s > 0)?;
    let one = |t: &str| Some(t.chars().next()?).filter(|c| t.len() == 1 && c.is_ascii_alphabetic());
    if let (Some(a), Some(b)) = (one(from), one(to)) {
        return (a..=b).step_by(step).try_for_each(|c| expand(&format!("{head}{c}{tail}"), out));
    }
    let (a, b): (u64, u64) = (from.parse().ok()?, to.parse().ok()?);
    let width = if from.starts_with('0') { from.len() } else { 0 };
    if width > 20 {
        return None;
    }
    (a..=b).step_by(step).try_for_each(|n| expand(&format!("{head}{n:0width$}{tail}"), out))
}

fn ini(text: &str) -> Inventory {
    let mut out = Inventory { groups: vec![Group { name: "ungrouped".into(), ..Default::default() }], ..Default::default() };
    let mut at: HashMap<String, usize> = HashMap::new();
    let (mut now, mut kind) = (0, "hosts");
    for (n, line) in text.lines().enumerate().map(|(n, l)| (n + 1, l.trim())) {
        if line.is_empty() || line.starts_with(['#', ';']) {
            continue;
        }
        if let Some((name, k)) = section(line) {
            kind = k;
            now = out.groups.iter().position(|g| g.name == name).unwrap_or_else(|| {
                out.groups.push(Group { name: name.into(), ..Default::default() });
                out.groups.len() - 1
            });
            continue;
        }
        match kind {
            "vars" => match line.split_once('=') {
                Some((k, v)) => drop(out.groups[now].vars.insert(k.trim().into(), unquote(v))),
                None => out.problems.push((n, String::new(), "Riga che non si capisce".into())),
            },
            "children" => out.groups[now].children.extend(words(line).into_iter().next()),
            _ => {
                let mut all = words(line).into_iter();
                let first = all.next().unwrap_or_default();
                let (name, num) = match first.rsplit_once(':') {
                    // Con altri due punti è un indirizzo IPv6 o un intervallo.
                    Some((h, p)) if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) && (!h.contains(':') || h.ends_with(']')) => (h, p),
                    _ => (first.as_str(), ""),
                };
                let mut vars = Vars::new();
                if !num.is_empty() {
                    vars.insert("ansible_port".into(), num.into());
                }
                let mut good = true;
                for w in all {
                    match w.split_once('=') {
                        Some((k, v)) => drop(vars.insert(k.into(), v.into())),
                        None => good = false,
                    }
                }
                let mut names = vec![];
                let v6 = name.strip_prefix('[').and_then(|t| t.strip_suffix(']')).filter(|t| t.contains("::") || t.matches(':').count() > 2);
                let read = if let Some(t) = v6 { names.push(t.into()); Some(()) } else { expand(name, &mut names) };
                if !good || read.is_none() || out.hosts.len() + names.len() > MOST {
                    out.problems.push((n, first.chars().take(80).collect(), "Riga che non si capisce".into()));
                    continue;
                }
                for name in names {
                    let i = *at.entry(name.clone()).or_insert_with(|| {
                        out.hosts.push((name.clone(), Vars::new()));
                        out.hosts.len() - 1
                    });
                    out.hosts[i].1.extend(vars.clone());
                    out.groups[now].hosts.push(name);
                }
            }
        }
    }
    out
}

fn plain(v: &Value) -> String {
    v.as_str().map_or_else(|| if v.is_null() { String::new() } else { v.to_string() }, String::from)
}

fn json(v: &Value) -> Option<Inventory> {
    // Le variabili sono già calcolate per ogni server.
    let vars = v["_meta"]["hostvars"].as_object()?;
    let names = |v: &Value| v.as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect::<Vec<_>>();
    let mut out = Inventory::default();
    for (name, g) in v.as_object()?.iter().filter(|(k, _)| *k != "_meta") {
        out.groups.push(Group { name: name.clone(), hosts: names(&g["hosts"]), children: names(&g["children"]), vars: Vars::new() });
    }
    let mut seen = HashSet::new();
    let listed = out.groups.iter().flat_map(|g| &g.hosts).chain(vars.keys());
    let hosts: Vec<String> = listed.filter(|h| seen.insert(h.as_str())).take(MOST).cloned().collect();
    out.hosts = hosts.into_iter().map(|h| {
        let own = vars.get(&h).and_then(Value::as_object).into_iter().flatten().map(|(k, v)| (k.clone(), plain(v))).collect();
        (h, own)
    }).collect();
    Some(out)
}

fn collect(r: &mut Reader, inv: Inventory) {
    for (line, name, reason) in &inv.problems {
        r.problem(*line, name, reason);
    }
    let index: HashMap<&str, usize> = inv.groups.iter().enumerate().map(|(i, g)| (g.name.as_str(), i)).collect();
    let mut parents: Vec<Vec<usize>> = vec![vec![]; inv.groups.len()];
    for (i, g) in inv.groups.iter().enumerate() {
        g.children.iter().filter_map(|c| index.get(c.as_str())).for_each(|c| parents[*c].push(i));
    }
    let mut direct: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, g) in inv.groups.iter().enumerate() {
        g.hosts.iter().for_each(|h| direct.entry(h).or_default().push(i));
    }
    for (name, own) in &inv.hosts {
        // Dal gruppo più vicino al più lontano; un giro di gruppi non ripassa due volte.
        let mut groups: Vec<usize> = direct.get(name.as_str()).cloned().unwrap_or_default();
        let mut n = 0;
        while n < groups.len() {
            for p in &parents[groups[n]] {
                if !groups.contains(p) {
                    groups.push(*p);
                }
            }
            n += 1;
        }
        let all = index.get("all").copied();
        let near = || groups.iter().copied().filter(|g| Some(*g) != all);
        let get = |keys: &[&str]| -> String {
            let find = |v: &Vars| keys.iter().find_map(|k| v.get(*k)).cloned();
            find(own).or_else(|| near().chain(all).find_map(|g| find(&inv.groups[g].vars))).unwrap_or_default()
        };
        let kind = get(&["ansible_connection"]);
        if kind == "local" {
            continue;
        }
        if !matches!(kind.as_str(), "" | "ssh" | "smart" | "paramiko" | "paramiko_ssh" | "ansible.builtin.ssh") {
            r.problem(0, name, format!("Collegamento non gestito: {}", kind.chars().take(40).collect::<String>()));
            continue;
        }
        r.out.passwords += usize::from(!get(&["ansible_password", "ansible_ssh_pass", "ansible_ssh_password", "ansible_become_password", "ansible_become_pass"]).is_empty());
        let mut host = get(&["ansible_host", "ansible_ssh_host"]);
        if host.is_empty() {
            host = name.clone();
        }
        let (mut user, num) = (get(&["ansible_user", "ansible_ssh_user"]), get(&["ansible_port", "ansible_ssh_port"]));
        // I valori calcolati da Ansible non si possono sapere da qui.
        if host.contains("{{") || num.contains("{{") {
            r.problem(0, name, "L'indirizzo è calcolato da Ansible: usa come sorgente il comando ansible-inventory --list");
            continue;
        }
        if user.contains("{{") {
            user.clear();
        }
        let port = match port(&num, 22) {
            Ok(p) => p,
            Err(e) => {
                r.problem(0, name, e);
                continue;
            }
        };
        let args = get(&["ansible_ssh_common_args", "ansible_ssh_extra_args"]);
        let note = if args.contains("ProxyJump") || args.contains("ProxyCommand") || args.contains("-J") { "Passa da un altro server: indicalo tu in Modifica, Avanzate" } else { "" };
        let named = |g: &usize| !matches!(inv.groups[*g].name.as_str(), "all" | "ungrouped");
        let title = |g: usize| inv.groups[g].name.clone();
        let tags: Vec<String> = near().filter(named).map(title).collect();
        r.add(0, Session { name: name.clone(), host, user, port, folder: tags.first().cloned().unwrap_or_default(), tags, ..blank("ssh") }, note.into());
    }
    if r.out.items.is_empty() && r.out.problems.is_empty() {
        r.problem(0, "", "Il file non contiene connessioni");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(f: &Found) -> Vec<String> {
        f.items.iter().map(|i| &i.session).map(|s| format!("{} {}@{}:{} {} [{}]", s.name, s.user, s.host, s.port, s.folder, s.tags.join(","))).collect()
    }

    #[test]
    fn ini_con_gruppi_intervalli_e_variabili() {
        let text = r#"
# commento
solo.example.com
[web]
web[01:03].example.com ansible_user=www   # tre
[db]
alfa ansible_host=10.0.0.5 ansible_port=2222 ansible_ssh_pass='mia "x"'
beta:2200 ansible_host="10.0.0.6"
[prod:children]
web
db
[prod:vars]
ansible_user = deploy
[all:vars]
ansible_port=22022
[win]
w1 ansible_connection=winrm
[qui]
localhost ansible_connection=local
"#;
        let f = read("hosts", text.as_bytes()).unwrap();
        assert_eq!(list(&f), [
            "solo.example.com @solo.example.com:22022  []",
            "web01.example.com www@web01.example.com:22022 web [web,prod]",
            "web02.example.com www@web02.example.com:22022 web [web,prod]",
            "web03.example.com www@web03.example.com:22022 web [web,prod]",
            "alfa deploy@10.0.0.5:2222 db [db,prod]",
            "beta deploy@10.0.0.6:2200 db [db,prod]",
        ]);
        assert_eq!((f.passwords, f.problems.len(), f.problems[0].name.as_str()), (1, 1, "w1"));
        assert!(!serde_json::to_string(&f).unwrap().contains("mia"));
    }

    #[test]
    fn json_di_ansible_inventory() {
        let v = serde_json::json!({
            "_meta": { "hostvars": { "a": { "ansible_host": "10.0.0.1", "ansible_port": 2222, "ansible_user": "io" }, "b": { "ansible_host": "{{ x }}" } } },
            "all": { "children": ["ungrouped", "web"] }, "web": { "hosts": ["a", "b", "c"] }
        });
        let f = read("", v.to_string().as_bytes()).unwrap();
        assert_eq!(list(&f), ["a io@10.0.0.1:2222 web [web]", "c @c:22 web [web]"]);
        assert_eq!(f.problems[0].name, "b");
    }

    #[test]
    fn non_e_un_inventario() {
        for (name, text) in [("a.csv", "nome,indirizzo\na,b"), ("config", "Host web\n User ansible_x"), ("a.json", r#"[{"host":"h"}]"#), ("a.ini", "[Sessions\\x]\nHostName=h"), ("x", "[remmina]\nname=a")] {
            assert!(read(name, text.as_bytes()).is_none(), "{name}");
        }
        for (name, text) in [("a.yml", "web:\n  hosts:"), ("x", "all:\n  hosts:\n    a:")] {
            assert!(read(name, text.as_bytes()).unwrap().problems[0].reason.contains("YAML"));
        }
    }

    #[test]
    fn giri_di_gruppi_e_intervalli_enormi() {
        let f = read("hosts", b"[a:children]\nb\n[b:children]\na\n[a]\nx\n[c]\nn[1:99999999999]\nn[9:1]\nn[1:2][a:b]\n[::1]:2022\n2001:db8::1\n").unwrap();
        let names: Vec<_> = f.items.iter().map(|i| i.session.host.as_str()).collect();
        assert_eq!(names, ["x", "n1a", "n1b", "n2a", "n2b", "::1", "2001:db8::1"]);
        assert_eq!(f.problems.len(), 1);
    }
}
