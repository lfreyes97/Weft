//! Capacidades de "change safety": impacto, llamadores, cambios, salud y WIP.

use crate::graph;
use crate::model::{Graph, Index, Symbol, SymbolKind};
use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn git(args: &[&str], cwd: &Path) -> Result<String, String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .map_err(|e| format!("no puedo ejecutar git: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(format!("git {}: {}", args.join(" "), err));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn resolve_file<'a>(idx: &'a Index, target: &str) -> Result<String, String> {
    let t = target.replace('\\', "/");
    if idx.files.iter().any(|f| f.path == t) {
        return Ok(t);
    }
    let mut hits: BTreeSet<String> = idx
        .files
        .iter()
        .filter(|f| f.path.ends_with(&format!("/{t}")) || f.path == t)
        .map(|f| f.path.clone())
        .collect();
    if hits.is_empty() {
        hits = idx
            .files
            .iter()
            .filter(|f| f.path.contains(&t))
            .map(|f| f.path.clone())
            .collect();
    }
    match hits.len() {
        0 => Err(format!("“{target}” no es un archivo del índice")),
        1 => Ok(hits.into_iter().next().unwrap()),
        _ => Err(format!(
            "“{target}” es ambiguo: {}",
            hits.iter().take(8).cloned().collect::<Vec<_>>().join(", ")
        )),
    }
}

fn reverse_edges(g: &Graph) -> HashMap<&str, Vec<&str>> {
    let mut rev: HashMap<&str, Vec<&str>> = HashMap::new();
    for e in &g.edges {
        if e.resolved && !e.to.starts_with('@') {
            rev.entry(&e.to).or_default().push(&e.from);
        }
    }
    rev
}

/// Dependientes directos y transitivos, con su profundidad.
fn dependents<'a>(rev: &HashMap<&'a str, Vec<&'a str>>, target: &str) -> HashMap<String, usize> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut queue: VecDeque<(String, usize)> = VecDeque::new();
    for &d in rev.get(target).into_iter().flatten() {
        if seen.insert(d.to_string(), 1).is_none() {
            queue.push_back((d.to_string(), 1));
        }
    }
    while let Some((cur, depth)) = queue.pop_front() {
        if let Some(next) = rev.get(cur.as_str()) {
            for &d in next {
                if !seen.contains_key(d) {
                    seen.insert(d.to_string(), depth + 1);
                    queue.push_back((d.to_string(), depth + 1));
                }
            }
        }
    }
    seen
}

fn public_symbols<'a>(idx: &'a Index, file: &str) -> Vec<&'a Symbol> {
    idx.symbols
        .iter()
        .filter(|s| {
            s.file == file
                && matches!(s.kind, SymbolKind::Function | SymbolKind::Variable | SymbolKind::Label)
        })
        .collect()
}

pub fn impact(idx: &Index, target: &str) -> Result<String, String> {
    let file = resolve_file(idx, target)?;
    let g = graph::build(idx);
    let rev = reverse_edges(&g);
    let direct: BTreeSet<&str> = rev.get(file.as_str()).into_iter().flatten().copied().collect();
    let all = dependents(&rev, &file);

    let mut subsystems: BTreeMap<String, usize> = BTreeMap::new();
    for d in all.keys() {
        let key = d.split('/').next().unwrap_or(".").to_string();
        *subsystems.entry(key).or_default() += 1;
    }

    let mut out = String::new();
    out.push_str(&format!("Impacto de {file}\n"));
    out.push_str(&format!(
        "  dependientes directos: {}\n  dependientes totales:  {}\n",
        direct.len(),
        all.len()
    ));
    if !subsystems.is_empty() {
        out.push_str("\nPor subsistema (directorio raíz):\n");
        let mut rows: Vec<_> = subsystems.iter().collect();
        rows.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
        for (k, v) in rows {
            out.push_str(&format!("  {:>4}  {}\n", v, k));
        }
    }
    if !direct.is_empty() {
        out.push_str("\nDirectos:\n");
        for d in &direct {
            out.push_str(&format!("  {d}\n"));
        }
    }
    if !all.is_empty() {
        out.push_str("\nTransitivos (profundidad):\n");
        let mut rows: Vec<_> = all.iter().collect();
        rows.sort_by(|a, b| a.1.cmp(b.1).then(a.0.cmp(b.0)));
        for (d, depth) in rows {
            if !direct.contains(d.as_str()) {
                out.push_str(&format!("  [{depth}] {d}\n"));
            }
        }
    }
    let syms = public_symbols(idx, &file);
    if !syms.is_empty() {
        out.push_str(&format!("\nSímbolos públicos definidos aquí ({}):\n", syms.len()));
        for s in syms.iter().take(25) {
            out.push_str(&format!("  {:<10} {}  ({}:{})\n", s.kind.as_str(), s.name, s.file, s.line));
        }
        if syms.len() > 25 {
            out.push_str(&format!("  … {} más\n", syms.len() - 25));
        }
    }
    Ok(out)
}

pub fn callers(idx: &Index, target: &str) -> Result<String, String> {
    let g = graph::build(idx);
    let mut out = String::new();
    let mut found = false;

    if let Ok(file) = resolve_file(idx, target) {
        let incoming: Vec<_> = g
            .edges
            .iter()
            .filter(|e| e.to == file)
            .collect();
        if !incoming.is_empty() {
            found = true;
            out.push_str(&format!("Quién importa/incluye {file} ({}):\n", incoming.len()));
            let mut rows = incoming;
            rows.sort_by(|a, b| a.from.cmp(&b.from).then(a.line.cmp(&b.line)));
            for e in rows {
                out.push_str(&format!(
                    "  {}:{}  {}\n",
                    e.from,
                    e.line,
                    e.kind.as_str()
                ));
            }
        }
    }

    let q = target.to_lowercase();
    let refs: Vec<_> = idx
        .references
        .iter()
        .filter(|r| r.name.eq_ignore_ascii_case(target) || r.name.to_lowercase() == q)
        .collect();
    if !refs.is_empty() {
        found = true;
        out.push_str(&format!("\nReferencias a “{target}” ({}):\n", refs.len()));
        let mut rows = refs;
        rows.sort_by(|a, b| a.file.cmp(&b.file).then(a.line.cmp(&b.line)));
        for r in rows {
            out.push_str(&format!(
                "  {:<10} {}:{}:{}  {}\n",
                r.kind.as_str(),
                r.file,
                r.line,
                r.column,
                r.name
            ));
        }
    }

    if !found {
        return Err(format!("sin llamadores para “{target}”"));
    }
    Ok(out)
}

pub fn changed(idx: &Index, base: Option<&str>) -> Result<String, String> {
    let cwd = Path::new(&idx.root);
    let top = git(&["rev-parse", "--show-toplevel"], cwd)?.trim().to_string();
    let repo = PathBuf::from(&top);

    let mut args: Vec<&str> = vec!["diff", "--name-only"];
    if let Some(b) = base {
        args.push(b);
    }
    let output = git(&args, cwd)?;
    let changed: Vec<PathBuf> = output
        .lines()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| repo.join(s.replace('\\', "/")))
        .collect();

    let mut touched: BTreeSet<String> = BTreeSet::new();
    let mut other: BTreeSet<String> = BTreeSet::new();
    for p in &changed {
        match p.strip_prefix(&idx.root) {
            Ok(rel) if p.extension().and_then(|e| e.to_str()) == Some("typ") => {
                touched.insert(rel.to_string_lossy().replace('\\', "/"));
            }
            _ => {
                other.insert(p.to_string_lossy().into_owned());
            }
        }
    }

    let g = graph::build(idx);
    let rev = reverse_edges(&g);
    let mut affected: BTreeMap<String, usize> = BTreeMap::new();
    let mut exported: BTreeSet<String> = BTreeSet::new();
    for f in &touched {
        for (d, depth) in dependents(&rev, f) {
            affected.insert(d, depth);
        }
        for s in public_symbols(idx, f) {
            exported.insert(s.name.clone());
        }
    }

    let mut out = String::new();
    out.push_str(&format!(
        "Cambios ({}): {} archivos .typ tocados\n",
        base.unwrap_or("working tree"),
        touched.len()
    ));
    for f in &touched {
        out.push_str(&format!("  {f}\n"));
    }
    if !other.is_empty() {
        out.push_str(&format!("\nOtros archivos cambiados ({}):\n", other.len()));
        for f in other.iter().take(15) {
            out.push_str(&format!("  {f}\n"));
        }
        if other.len() > 15 {
            out.push_str(&format!("  … {} más\n", other.len() - 15));
        }
    }
    if !exported.is_empty() {
        out.push_str(&format!("\nSímbolos públicos potencialmente afectados ({}):\n", exported.len()));
        for s in exported.iter().take(30) {
            out.push_str(&format!("  {s}\n"));
        }
        if exported.len() > 30 {
            out.push_str(&format!("  … {} más\n", exported.len() - 30));
        }
    }
    out.push_str(&format!("\nArchivos a revisar por el grafo ({}):\n", affected.len()));
    let mut rows: Vec<_> = affected.iter().collect();
    rows.sort_by(|a, b| a.1.cmp(b.1).then(a.0.cmp(b.0)));
    for (d, depth) in rows.iter().take(40) {
        out.push_str(&format!("  [{depth}] {d}\n"));
    }
    if rows.len() > 40 {
        out.push_str(&format!("  … {} más\n", rows.len() - 40));
    }
    if touched.is_empty() {
        out.push_str("  (ninguno)\n");
    }
    Ok(out)
}

fn parse_errors(idx: &Index) -> Result<(usize, Vec<String>), String> {
    let root = Path::new(&idx.root);
    let mut total = 0;
    let mut examples = Vec::new();
    for f in &idx.files {
        let path = root.join(&f.path);
        let text = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let tree = typst_syntax::parse(&text);
        let (errors, _) = tree.errors_and_warnings();
        if !errors.is_empty() {
            total += errors.len();
            if examples.len() < 10 {
                examples.push(format!("{}: {} error(es)", f.path, errors.len()));
            }
        }
    }
    Ok((total, examples))
}

pub fn doctor(idx: &Index) -> Result<String, String> {
    let g = graph::build(idx);
    let (errors, error_examples) = parse_errors(idx)?;

    let orphans: Vec<&str> = g
        .nodes
        .iter()
        .filter(|n| n.kind == crate::model::NodeKind::File && n.imports == 0 && n.imported_by == 0)
        .map(|n| n.id.as_str())
        .collect();

    let mut names: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for s in &idx.symbols {
        if matches!(s.kind, SymbolKind::Function | SymbolKind::Label) {
            names.entry(&s.name).or_default().insert(&s.file);
        }
    }
    let duplicates: Vec<(&str, usize)> = names
        .iter()
        .filter(|(_, files)| files.len() > 1)
        .map(|(name, files)| (*name, files.len()))
        .collect();

    let mut fan_in: Vec<&crate::model::GraphNode> = g
        .nodes
        .iter()
        .filter(|n| n.kind == crate::model::NodeKind::File && n.imported_by > 0)
        .collect();
    fan_in.sort_by(|a, b| b.imported_by.cmp(&a.imported_by));
    let threshold = (idx.files.len() / 5).max(3);
    let hot: Vec<_> = fan_in.iter().filter(|n| n.imported_by > threshold).collect();

    let mut score = 100usize;
    score = score.saturating_sub((g.cycles.len() * 10).min(30));
    score = score.saturating_sub((g.unresolved.len() * 5).min(20));
    score = score.saturating_sub((errors * 2).min(20));
    score = score.saturating_sub((orphans.len() / 5).min(10));
    score = score.saturating_sub(hot.len() * 5);
    score = score.saturating_sub((duplicates.len() / 4).min(10));

    let mut out = String::new();
    out.push_str(&format!("Salud estructural: {score}/100\n\n"));
    out.push_str(&format!("  archivos:      {}\n", idx.files.len()));
    out.push_str(&format!("  símbolos:      {}\n", idx.symbols.len()));
    out.push_str(&format!("  aristas:       {}\n", g.edges.len()));
    out.push_str(&format!("  ciclos:        {} (-{})\n", g.cycles.len(), (g.cycles.len() * 10).min(30)));
    out.push_str(&format!("  sin resolver:  {} (-{})\n", g.unresolved.len(), (g.unresolved.len() * 5).min(20)));
    out.push_str(&format!("  errores parse: {} (-{})\n", errors, (errors * 2).min(20)));
    out.push_str(&format!("  huérfanos:     {} (-{})\n", orphans.len(), (orphans.len() / 5).min(10)));
    out.push_str(&format!("  fan-in alto:   {} (-{})\n", hot.len(), hot.len() * 5));
    out.push_str(&format!("  nombres dup.:  {} (-{})\n", duplicates.len(), (duplicates.len() / 4).min(10)));

    if !g.cycles.is_empty() {
        out.push_str("\nCiclos:\n");
        for c in &g.cycles {
            out.push_str(&format!("  {}\n", c.join(" <-> ")));
        }
    }
    if !g.unresolved.is_empty() {
        out.push_str("\nImports sin resolver:\n");
        for e in &g.unresolved {
            out.push_str(&format!("  {}:{} -> {}\n", e.from, e.line, e.to));
        }
    }
    if !error_examples.is_empty() {
        out.push_str("\nErrores de parseo:\n");
        for e in error_examples {
            out.push_str(&format!("  {e}\n"));
        }
    }
    if !hot.is_empty() {
        out.push_str("\nFan-in alto (posibles cuellos de botella):\n");
        for n in hot.iter().take(10) {
            out.push_str(&format!("  {:>4}  {}\n", n.imported_by, n.id));
        }
    }
    if !duplicates.is_empty() {
        out.push_str("\nNombres repetidos en varios archivos:\n");
        for (name, n) in duplicates.iter().take(15) {
            out.push_str(&format!("  {n}x {name}\n"));
        }
    }
    if !orphans.is_empty() {
        out.push_str(&format!("\nArchivos sin entradas ni salidas ({}):\n", orphans.len()));
        for o in orphans.iter().take(15) {
            out.push_str(&format!("  {o}\n"));
        }
    }
    Ok(out)
}

const MARKERS: [&str; 4] = ["TODO", "FIXME", "HACK", "XXX"];

/// Coincidencia exacta, en mayúsculas y con límites de palabra, para no
/// confundir `TODO` con la palabra española "todo".
fn has_marker(line: &str, marker: &str) -> bool {
    let bytes = line.as_bytes();
    let m = marker.as_bytes();
    if m.len() > bytes.len() {
        return false;
    }
    (0..=bytes.len() - m.len()).any(|i| {
        &bytes[i..i + m.len()] == m
            && (i == 0 || !bytes[i - 1].is_ascii_alphanumeric())
            && (i + m.len() == bytes.len() || !bytes[i + m.len()].is_ascii_alphanumeric())
    })
}

pub fn wip(idx: &Index) -> Result<String, String> {
    let cwd = Path::new(&idx.root);
    let status = git(&["status", "--porcelain", "--untracked-files=all"], cwd)?;
    let g = graph::build(idx);
    let rev = reverse_edges(&g);

    let mut files: BTreeSet<String> = BTreeSet::new();
    for line in status.lines() {
        if line.len() < 4 {
            continue;
        }
        let raw = line[3..].trim();
        let path = raw.trim_matches('"').replace("\\\"", "\"").replace("\\\\", "/");
        if !path.ends_with(".typ") {
            continue;
        }
        let abs = Path::new(&idx.root).join(&path);
        if let Ok(rel) = abs.strip_prefix(&idx.root) {
            files.insert(rel.to_string_lossy().replace('\\', "/"));
        }
    }

    let mut out = String::new();
    out.push_str(&format!("Trabajo sin terminar: {} archivos .typ tocados\n", files.len()));
    for f in &files {
        let path = Path::new(&idx.root).join(f);
        let mut markers = Vec::new();
        if let Ok(text) = std::fs::read_to_string(&path) {
            for (i, line) in text.lines().enumerate() {
                if MARKERS.iter().any(|m| has_marker(line, m)) {
                    let snippet: String = line.trim().chars().take(90).collect();
                    markers.push(format!("{}:  {snippet}", i + 1));
                }
            }
        }
        let direct = rev.get(f.as_str()).map(|v| v.len()).unwrap_or(0);
        let total = dependents(&rev, f).len();
        out.push_str(&format!("\n  {f}  (impacto: {direct} directos, {total} totales)\n"));
        for m in markers.iter().take(8) {
            out.push_str(&format!("    {m}\n"));
        }
        if markers.len() > 8 {
            out.push_str(&format!("    … {} marcadores más\n", markers.len() - 8));
        }
    }
    if files.is_empty() {
        out.push_str("  (árbol limpio para .typ)\n");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{FileEntry, Index, RefKind, Reference};

    fn sample() -> Index {
        Index {
            version: 1,
            root: "/p".into(),
            files: vec![
                FileEntry { path: "a.typ".into(), symbols: 0, references: 2, mtime: 1 },
                FileEntry { path: "b.typ".into(), symbols: 0, references: 1, mtime: 1 },
                FileEntry { path: "c.typ".into(), symbols: 0, references: 0, mtime: 1 },
            ],
            symbols: vec![],
            references: vec![
                Reference { name: "b.typ".into(), kind: RefKind::Import, file: "a.typ".into(), line: 1, column: 1 },
                Reference { name: "c.typ".into(), kind: RefKind::Import, file: "b.typ".into(), line: 1, column: 1 },
            ],
        }
    }

    #[test]
    fn impacto_es_transitivo() {
        let g = graph::build(&sample());
        let rev = reverse_edges(&g);
        let d = dependents(&rev, "c.typ");
        assert_eq!(d.get("b.typ"), Some(&1));
        assert_eq!(d.get("a.typ"), Some(&2));
    }

    #[test]
    fn marcadores_no_confunden_todo_castellano() {
        assert!(has_marker("// TODO: arreglar esto", "TODO"));
        assert!(has_marker("// FIXME(q)", "FIXME"));
        assert!(!has_marker("// Todo lo demás", "TODO"));
        assert!(!has_marker("convierte todo lo exportado", "TODO"));
    }

    #[test]
    fn impacto_y_llamadores_por_archivo() {
        let idx = sample();
        let text = impact(&idx, "c.typ").unwrap();
        assert!(text.contains("dependientes totales:  2"));
        let text = callers(&idx, "b.typ").unwrap();
        assert!(text.contains("a.typ:1"));
    }
}
