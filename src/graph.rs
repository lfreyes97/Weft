//! Grafo de dependencias entre archivos `.typ`, derivado de `import`/`include`.

use crate::model::{Graph, GraphEdge, GraphNode, Index, NodeKind, RefKind};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Construye el grafo a partir del índice. Las rutas se resuelven
/// léxicamente desde el directorio del archivo que importa (no hace falta
/// que el destino exista para poder reportarlo como faltante).
pub fn build(idx: &Index) -> Graph {
    let known: HashSet<String> = idx.files.iter().map(|f| f.path.clone()).collect();
    let mut nodes: BTreeMap<String, NodeKind> = BTreeMap::new();
    for f in &idx.files {
        nodes.insert(f.path.clone(), NodeKind::File);
    }

    let mut edges = Vec::new();
    let mut unresolved = Vec::new();
    for r in &idx.references {
        if !matches!(r.kind, RefKind::Import | RefKind::Include) {
            continue;
        }
        let to = resolve(&r.file, &r.name);
        let kind = if to.starts_with('@') {
            NodeKind::Package
        } else {
            NodeKind::File
        };
        let ok = kind == NodeKind::Package || known.contains(&to);
        if ok {
            nodes.entry(to.clone()).or_insert(kind);
        }
        let edge = GraphEdge {
            from: r.file.clone(),
            to,
            kind: r.kind,
            line: r.line,
            resolved: ok,
        };
        if !ok {
            unresolved.push(edge.clone());
        }
        edges.push(edge);
    }

    let mut imports: HashMap<String, usize> = HashMap::new();
    let mut imported_by: HashMap<String, usize> = HashMap::new();
    for e in &edges {
        *imports.entry(e.from.clone()).or_default() += 1;
        *imported_by.entry(e.to.clone()).or_default() += 1;
    }

    let nodes_out = nodes
        .into_iter()
        .map(|(id, kind)| {
            let imports_count = imports.get(&id).copied().unwrap_or(0);
            let imported_by_count = imported_by.get(&id).copied().unwrap_or(0);
            GraphNode {
                id,
                kind,
                imports: imports_count,
                imported_by: imported_by_count,
            }
        })
        .collect();

    let cycles = find_cycles(&edges);
    Graph {
        nodes: nodes_out,
        edges,
        unresolved,
        cycles,
    }
}

fn resolve(from: &str, to: &str) -> String {
    if to.starts_with('@') {
        return to.to_string();
    }
    // Typst resuelve "/…" desde la raíz del proyecto (--root), que es la raíz del
    // índice; no desde la carpeta del archivo que importa.
    if to.starts_with('/') {
        return normalize(to);
    }
    let dir = from.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
    normalize(&format!("{dir}/{to}"))
}

fn normalize(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    parts.join("/")
}

fn find_cycles(edges: &[GraphEdge]) -> Vec<Vec<String>> {
    let mut adj: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for e in edges {
        if e.resolved && !e.to.starts_with('@') {
            adj.entry(&e.from).or_default().push(&e.to);
        }
    }

    struct Tarjan<'a> {
        adj: &'a BTreeMap<&'a str, Vec<&'a str>>,
        counter: usize,
        index: HashMap<&'a str, usize>,
        low: HashMap<&'a str, usize>,
        stack: Vec<&'a str>,
        on_stack: HashSet<&'a str>,
        out: Vec<Vec<String>>,
    }

    impl<'a> Tarjan<'a> {
        fn visit(&mut self, v: &'a str) {
            self.index.insert(v, self.counter);
            self.low.insert(v, self.counter);
            self.counter += 1;
            self.stack.push(v);
            self.on_stack.insert(v);

            if let Some(children) = self.adj.get(v) {
                for &w in children {
                    if !self.index.contains_key(w) {
                        self.visit(w);
                        let lw = self.low[w];
                        let lv = self.low[v];
                        self.low.insert(v, lv.min(lw));
                    } else if self.on_stack.contains(w) {
                        let iw = self.index[w];
                        let lv = self.low[v];
                        self.low.insert(v, lv.min(iw));
                    }
                }
            }

            if self.low[v] == self.index[v] {
                let mut component = Vec::new();
                while let Some(w) = self.stack.pop() {
                    self.on_stack.remove(w);
                    component.push(w.to_string());
                    if w == v {
                        break;
                    }
                }
                let self_loop = self
                    .adj
                    .get(v)
                    .is_some_and(|xs| xs.iter().any(|&x| x == v));
                if component.len() > 1 || self_loop {
                    component.sort();
                    self.out.push(component);
                }
            }
        }
    }

    let mut t = Tarjan {
        adj: &adj,
        counter: 0,
        index: HashMap::new(),
        low: HashMap::new(),
        stack: Vec::new(),
        on_stack: HashSet::new(),
        out: Vec::new(),
    };
    let roots: Vec<&str> = adj.keys().copied().collect();
    for v in roots {
        if !t.index.contains_key(v) {
            t.visit(v);
        }
    }
    t.out
}

// ---------------------------------------------------------------------------
// Representaciones
// ---------------------------------------------------------------------------

fn dot_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Lleva la raíz que escribió el usuario (`./src/a.typ`, una ruta absoluta o una
/// relativa a la carpeta actual) al id que usa el índice: relativa a `base` (la
/// carpeta del índice) y con `/`. Si no cae dentro de `base`, se normaliza tal cual.
pub fn root_id(raw: &str, base: &std::path::Path, cwd: &std::path::Path) -> String {
    let p = std::path::Path::new(raw);
    let abs = if p.is_absolute() { p.to_path_buf() } else { cwd.join(p) };
    let abs = abs.canonicalize().unwrap_or(abs);
    let base = base.canonicalize().unwrap_or_else(|_| base.to_path_buf());
    match abs.strip_prefix(&base) {
        Ok(rel) => normalize(&rel.to_string_lossy().replace('\\', "/")),
        Err(_) => normalize(raw),
    }
}

/// Subgrafo de importaciones alcanzables desde `root` (incluido él).
/// Recalcula contadores, ciclos y los imports sin resolver para que el resultado
/// sea un `Graph` válido.
pub fn subgraph(g: &Graph, root: &str) -> Result<Graph, String> {
    if !g.nodes.iter().any(|n| n.id == root) {
        return Err(format!("grafo: la raíz `{root}` no está en el índice"));
    }
    let mut visitados = HashSet::new();
    let mut cola = vec![root.to_string()];
    while let Some(n) = cola.pop() {
        if !visitados.insert(n.clone()) {
            continue;
        }
        for e in g.edges.iter().filter(|e| e.from == n) {
            cola.push(e.to.clone());
        }
    }
    let nodes: Vec<GraphNode> = g
        .nodes
        .iter()
        .filter(|n| visitados.contains(&n.id))
        .cloned()
        .collect();
    let edges: Vec<GraphEdge> = g
        .edges
        .iter()
        .filter(|e| visitados.contains(&e.from) && visitados.contains(&e.to))
        .cloned()
        .collect();
    let mut imports: HashMap<String, usize> = HashMap::new();
    let mut imported_by: HashMap<String, usize> = HashMap::new();
    for e in &edges {
        *imports.entry(e.from.clone()).or_default() += 1;
        *imported_by.entry(e.to.clone()).or_default() += 1;
    }
    Ok(Graph {
        nodes: nodes
            .into_iter()
            .map(|mut n| {
                n.imports = imports.get(&n.id).copied().unwrap_or(0);
                n.imported_by = imported_by.get(&n.id).copied().unwrap_or(0);
                n
            })
            .collect(),
        cycles: find_cycles(&edges),
        unresolved: edges.iter().filter(|e| !e.resolved).cloned().collect(),
        edges,
    })
}

/// Renderiza DOT a SVG con Graphviz (`dot -Tsvg`).
pub fn render_svg(dot: &str) -> Result<Vec<u8>, String> {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let mut hijo = Command::new("dot")
        .arg("-Tsvg")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("no se pudo ejecutar `dot` (Graphviz): {e}"))?;
    if let Some(mut stdin) = hijo.stdin.take() {
        stdin
            .write_all(dot.as_bytes())
            .map_err(|e| format!("dot: {e}"))?;
    }
    let salida = hijo.wait_with_output().map_err(|e| format!("dot: {e}"))?;
    if !salida.status.success() {
        return Err(format!(
            "dot falló: {}",
            String::from_utf8_lossy(&salida.stderr).trim()
        ));
    }
    Ok(salida.stdout)
}

#[allow(dead_code)]
pub fn to_dot(g: &Graph) -> String {
    to_dot_with(g, "LR")
}

pub fn to_dot_with(g: &Graph, rankdir: &str) -> String {
    let mut out = format!("digraph weft {{\n  rankdir={rankdir};\n  node [fontname=\"monospace\", fontsize=10];\n\n");
    for n in &g.nodes {
        let shape = match n.kind {
            NodeKind::File => "box",
            NodeKind::Package => "ellipse, style=dashed",
        };
        out.push_str(&format!(
            "  \"{}\" [shape={}];\n",
            dot_escape(&n.id),
            shape
        ));
    }
    out.push('\n');
    for e in &g.edges {
        let style = if e.resolved { "" } else { ", color=red, style=dashed" };
        let label = match e.kind {
            RefKind::Include => "include",
            RefKind::Import => "import",
            _ => "",
        };
        out.push_str(&format!(
            "  \"{}\" -> \"{}\" [label=\"{}\"{}];\n",
            dot_escape(&e.from),
            dot_escape(&e.to),
            label,
            style
        ));
    }
    out.push_str("}\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{FileEntry, Index, Reference};

    fn idx() -> Index {
        Index {
            version: 1,
            root: "/p".into(),
            files: vec![
                FileEntry { path: "a.typ".into(), symbols: 0, references: 2, mtime: 1 },
                FileEntry { path: "sub/b.typ".into(), symbols: 0, references: 2, mtime: 1 },
                FileEntry { path: "sub/c.typ".into(), symbols: 0, references: 0, mtime: 1 },
            ],
            symbols: vec![],
            references: vec![
                Reference { name: "sub/b.typ".into(), kind: RefKind::Import, file: "a.typ".into(), line: 1, column: 1 },
                Reference { name: "../a.typ".into(), kind: RefKind::Import, file: "sub/b.typ".into(), line: 1, column: 1 },
                Reference { name: "c.typ".into(), kind: RefKind::Include, file: "sub/b.typ".into(), line: 2, column: 1 },
                Reference { name: "@preview/x:1.0.0".into(), kind: RefKind::Import, file: "a.typ".into(), line: 2, column: 1 },
            ],
        }
    }

    #[test]
    fn resuelve_rutas_y_detecta_ciclo() {
        let g = build(&idx());
        let edge = |from: &str, to: &str| {
            g.edges
                .iter()
                .find(|e| e.from == from && e.to == to)
                .unwrap_or_else(|| panic!("arista {from} -> {to}"))
        };
        assert!(edge("a.typ", "sub/b.typ").resolved);
        assert!(edge("sub/b.typ", "a.typ").resolved);
        assert!(edge("sub/b.typ", "sub/c.typ").resolved);
        assert_eq!(edge("a.typ", "@preview/x:1.0.0").to, "@preview/x:1.0.0");
        assert!(g.unresolved.is_empty());
        assert_eq!(g.cycles, vec![vec!["a.typ".to_string(), "sub/b.typ".to_string()]]);
    }

    #[test]
    fn subgrafo_recorta_la_clausura_y_recalcula_ciclos() {
        let g = build(&idx());
        let todo = subgraph(&g, "a.typ").unwrap();
        assert_eq!(todo.nodes.len(), 4);
        assert_eq!(todo.edges.len(), 4);
        assert_eq!(
            todo.cycles,
            vec![vec!["a.typ".to_string(), "sub/b.typ".to_string()]]
        );
        let hoja = subgraph(&g, "sub/c.typ").unwrap();
        assert_eq!(hoja.nodes.len(), 1);
        assert!(hoja.edges.is_empty());
        assert!(subgraph(&g, "no-existe.typ").is_err());
    }

    #[test]
    fn ruta_absoluta_parte_de_la_raiz() {
        let mut i = idx();
        i.references.push(Reference {
            name: "/sub/c.typ".into(),
            kind: RefKind::Import,
            file: "sub/b.typ".into(),
            line: 3,
            column: 1,
        });
        let g = build(&i);
        let e = g
            .edges
            .iter()
            .find(|e| e.from == "sub/b.typ" && e.line == 3)
            .expect("arista del import absoluto");
        assert_eq!(e.to, "sub/c.typ");
        assert!(e.resolved);
        assert!(g.unresolved.is_empty());
    }

    #[test]
    fn el_subgrafo_conserva_sus_imports_sin_resolver() {
        let mut i = idx();
        i.references.push(Reference {
            name: "falta.typ".into(),
            kind: RefKind::Import,
            file: "sub/b.typ".into(),
            line: 4,
            column: 1,
        });
        let g = build(&i);
        let desde_a = subgraph(&g, "a.typ").unwrap();
        assert_eq!(desde_a.unresolved.len(), 1);
        assert_eq!(desde_a.unresolved[0].to, "sub/falta.typ");
        let desde_c = subgraph(&g, "sub/c.typ").unwrap();
        assert!(desde_c.unresolved.is_empty(), "c no alcanza el import roto");
    }

    #[test]
    fn la_raiz_se_lleva_al_id_del_indice() {
        let base = std::env::temp_dir().join(format!("weft-test-raiz-{}", std::process::id()));
        std::fs::create_dir_all(base.join("src")).unwrap();
        std::fs::write(base.join("src/a.typ"), "").unwrap();
        for raw in ["src/a.typ", "./src/a.typ", "src/../src/a.typ"] {
            assert_eq!(root_id(raw, &base, &base), "src/a.typ", "{raw}");
        }
        let abs = base.join("src/a.typ");
        assert_eq!(root_id(abs.to_str().unwrap(), &base, &base), "src/a.typ");
        // desde una subcarpeta, relativa a la carpeta actual
        assert_eq!(root_id("a.typ", &base, &base.join("src")), "src/a.typ");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn reporta_import_faltante() {
        let mut i = idx();
        i.references.push(Reference {
            name: "no-existe.typ".into(),
            kind: RefKind::Import,
            file: "a.typ".into(),
            line: 9,
            column: 1,
        });
        let g = build(&i);
        assert_eq!(g.unresolved.len(), 1);
        assert_eq!(g.unresolved[0].to, "no-existe.typ");
    }
}

pub fn to_text(g: &Graph) -> String {
    let mut out = String::new();
    let files = g.nodes.iter().filter(|n| n.kind == NodeKind::File).count();
    let packages = g.nodes.len() - files;
    let external = g.edges.iter().filter(|e| e.to.starts_with('@')).count();
    out.push_str(&format!(
        "Grafo: {files} archivos, {packages} paquetes, {} aristas ({} internas, {} externas)\n",
        g.edges.len(),
        g.edges.len() - external,
        external
    ));
    out.push_str(&format!(
        "Sin resolver: {}   Ciclos: {}\n\n",
        g.unresolved.len(),
        g.cycles.len()
    ));

    let mut fan_in: Vec<&GraphNode> = g.nodes.iter().filter(|n| n.imported_by > 0).collect();
    fan_in.sort_by(|a, b| b.imported_by.cmp(&a.imported_by).then(a.id.cmp(&b.id)));
    out.push_str("Más importados (fan-in):\n");
    for n in fan_in.iter().take(15) {
        out.push_str(&format!("  {:>4}  {}\n", n.imported_by, n.id));
    }

    let mut fan_out: Vec<&GraphNode> = g.nodes.iter().filter(|n| n.imports > 0).collect();
    fan_out.sort_by(|a, b| b.imports.cmp(&a.imports).then(a.id.cmp(&b.id)));
    out.push_str("\nMás importadores (fan-out):\n");
    for n in fan_out.iter().take(15) {
        out.push_str(&format!("  {:>4}  {}\n", n.imports, n.id));
    }

    if !g.unresolved.is_empty() {
        out.push_str("\nSin resolver:\n");
        for e in &g.unresolved {
            out.push_str(&format!("  {}:{}  {} -> {}\n", e.from, e.line, e.kind.as_str(), e.to));
        }
    }
    if !g.cycles.is_empty() {
        out.push_str("\nCiclos (componentes fuertemente conexas):\n");
        for c in &g.cycles {
            out.push_str(&format!("  {}\n", c.join(" <-> ")));
        }
    }

    out.push_str("\nAristas:\n");
    let mut sorted: Vec<&GraphEdge> = g.edges.iter().collect();
    sorted.sort_by(|a, b| a.from.cmp(&b.from).then(a.line.cmp(&b.line)));
    for e in sorted {
        let mark = if e.resolved { "" } else { " [FALTA]" };
        out.push_str(&format!(
            "  {}:{}  {} -> {}  ({}){}\n",
            e.from,
            e.line,
            e.kind.as_str(),
            e.to,
            if e.resolved { "ok" } else { "missing" },
            mark
        ));
    }
    out
}
