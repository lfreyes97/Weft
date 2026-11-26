//! Extracción de símbolos y referencias desde el árbol sintáctico de Typst.
//!
//! Usamos el árbol sin tipar de `typst-syntax`. Los offsets byte se calculan
//! acumulando `node.len()` durante el recorrido: las hojas cubren todo el texto
//! fuente, así que no dependemos de los spans internos del parser.

use crate::model::{RefKind, Reference, Symbol, SymbolKind};
use typst_syntax::{SyntaxKind, SyntaxNode};

struct Ctx<'a> {
    file: &'a str,
    text: &'a str,
    symbols: Vec<Symbol>,
    references: Vec<Reference>,
}

impl<'a> Ctx<'a> {
    fn symbol(&mut self, name: String, kind: SymbolKind, offset: usize, signature: String) {
        if name.is_empty() {
            return;
        }
        let (line, column) = line_col(self.text, offset);
        self.symbols.push(Symbol {
            name,
            kind,
            file: self.file.to_string(),
            line,
            column,
            signature,
        });
    }

    fn reference(&mut self, name: String, kind: RefKind, offset: usize) {
        if name.is_empty() {
            return;
        }
        let (line, column) = line_col(self.text, offset);
        self.references.push(Reference {
            name,
            kind,
            file: self.file.to_string(),
            line,
            column,
        });
    }
}

/// Extrae símbolos y referencias de un archivo `.typ`.
pub fn extract_file(file: &str, text: &str) -> (Vec<Symbol>, Vec<Reference>) {
    let root = typst_syntax::parse(text);
    let mut ctx = Ctx {
        file,
        text,
        symbols: Vec::new(),
        references: Vec::new(),
    };
    walk(&root, 0, None, &mut ctx);
    (ctx.symbols, ctx.references)
}

fn walk(node: &SyntaxNode, offset: usize, parent: Option<SyntaxKind>, ctx: &mut Ctx) {
    let kind = node.kind();
    match kind {
        SyntaxKind::LetBinding => let_binding(node, offset, ctx),
        SyntaxKind::Closure => params(node, offset, ctx),
        SyntaxKind::Label => label(node, offset, ctx),
        SyntaxKind::Ref => label_ref(node, offset, ctx),
        SyntaxKind::FuncCall => func_call(node, offset, ctx),
        SyntaxKind::Heading => heading(node, offset, ctx),
        SyntaxKind::ModuleImport => module_import(node, offset, ctx),
        SyntaxKind::ModuleInclude => module_include(node, offset, ctx),
        SyntaxKind::Ident => ident(node, offset, parent, ctx),
        _ => {}
    }

    let mut child_offset = offset;
    for child in node.children() {
        walk(child, child_offset, Some(kind), ctx);
        child_offset += child.len();
    }
}

// ---------------------------------------------------------------------------
// Símbolos
// ---------------------------------------------------------------------------

fn let_binding(node: &SyntaxNode, offset: usize, ctx: &mut Ctx) {
    let children: Vec<&SyntaxNode> = node.children().collect();

    // `let x = ...`: el identificador es hijo directo del LetBinding.
    if let Some(binding) = children.iter().find(|n| n.kind() == SyntaxKind::Ident) {
        let name = binding.full_text().to_string();
        let at = offset + child_offset(node, binding);
        ctx.symbol(name, SymbolKind::Variable, at, first_line(&node.full_text().to_string()));
        return;
    }

    // `let f(a) = ...`: el parser produce un Closure hijo que contiene el
    // nombre, los parámetros y el cuerpo.
    if let Some(closure) = children.iter().find(|n| n.kind() == SyntaxKind::Closure) {
        let clo_children: Vec<&SyntaxNode> = closure.children().collect();
        let Some(binding) = clo_children.iter().find(|n| n.kind() == SyntaxKind::Ident) else {
            return;
        };
        let name = binding.full_text().to_string();
        let params = clo_children
            .iter()
            .find(|n| n.kind() == SyntaxKind::Params)
            .map(|p| p.full_text().to_string())
            .unwrap_or_else(|| "()".into());
        let at = offset + child_offset(node, closure) + child_offset(closure, binding);
        ctx.symbol(
            name.clone(),
            SymbolKind::Function,
            at,
            one_line(&format!("{name}{params}")),
        );
    }
}

fn params(node: &SyntaxNode, offset: usize, ctx: &mut Ctx) {
    let Some(ps) = node.children().find(|n| n.kind() == SyntaxKind::Params) else {
        return;
    };
    let base = offset + child_offset(node, ps);
    let mut p_off = base;
    for child in ps.children() {
        match child.kind() {
            SyntaxKind::Ident => ctx.symbol(
                child.full_text().to_string(),
                SymbolKind::Parameter,
                p_off,
                "parámetro".into(),
            ),
            // Parámetro con valor por defecto: `formal: false`.
            SyntaxKind::Named => {
                if let Some(key) = child.children().find(|n| n.kind() == SyntaxKind::Ident) {
                    ctx.symbol(
                        key.full_text().to_string(),
                        SymbolKind::Parameter,
                        p_off + child_offset(child, key),
                        "parámetro con valor por defecto".into(),
                    );
                }
            }
            _ => {}
        }
        p_off += child.len();
    }
}

fn label(node: &SyntaxNode, offset: usize, ctx: &mut Ctx) {
    let raw = node.full_text().to_string();
    let name = raw.trim().trim_start_matches('<').trim_end_matches('>');
    ctx.symbol(name.to_string(), SymbolKind::Label, offset, raw.trim().to_string());
}

fn heading(node: &SyntaxNode, offset: usize, ctx: &mut Ctx) {
    let children: Vec<&SyntaxNode> = node.children().collect();
    let level = children
        .iter()
        .find(|n| n.kind() == SyntaxKind::HeadingMarker)
        .map(|n| n.full_text().to_string().chars().count())
        .unwrap_or(1);
    let text = children
        .iter()
        .filter(|n| n.kind() != SyntaxKind::HeadingMarker && !n.kind().is_trivia())
        .map(|n| n.full_text().to_string())
        .collect::<Vec<_>>()
        .join("")
        .trim()
        .to_string();
    if text.is_empty() {
        return;
    }
    let signature = format!("{} {}", "=".repeat(level), text);
    ctx.symbol(text, SymbolKind::Heading, offset, first_line(&signature));
}

fn module_import(node: &SyntaxNode, offset: usize, ctx: &mut Ctx) {
    let children: Vec<&SyntaxNode> = node.children().collect();
    // La fuente del import es lo primero después de la palabra `import`. Solo
    // una cadena es una ruta (archivo o paquete): `#import m: x`, con `m` un
    // módulo ya importado, no apunta a ningún archivo; es un uso de `m`.
    let source = children
        .iter()
        .find(|n| !n.kind().is_trivia() && n.kind() != SyntaxKind::Import);
    match source {
        Some(n) if n.kind() == SyntaxKind::Str => {
            ctx.reference(unquote(&n.full_text().to_string()), RefKind::Import, offset);
        }
        Some(n) if n.kind() == SyntaxKind::Ident => {
            let at = offset + child_offset(node, n);
            ctx.reference(n.full_text().to_string(), RefKind::Use, at);
        }
        _ => {}
    }

    if let Some(items) = find_first(node, SyntaxKind::ImportItems) {
        let mut names = Vec::new();
        collect_import_names(items, &mut names);
        let base = find_offset(node, items).unwrap_or(0);
        for (name, rel) in names {
            if name != "*" {
                ctx.symbol(name, SymbolKind::Import, offset + base + rel, "import".into());
            }
        }
    }
}

fn module_include(node: &SyntaxNode, offset: usize, ctx: &mut Ctx) {
    let path = node
        .children()
        .find(|n| n.kind() == SyntaxKind::Str)
        .map(|n| unquote(&n.full_text().to_string()));
    if let Some(path) = path {
        ctx.reference(path, RefKind::Include, offset);
    }
}

// ---------------------------------------------------------------------------
// Referencias
// ---------------------------------------------------------------------------

fn func_call(node: &SyntaxNode, offset: usize, ctx: &mut Ctx) {
    let callee = node
        .children()
        .find(|n| matches!(n.kind(), SyntaxKind::Ident | SyntaxKind::FieldAccess));
    if let Some(callee) = callee {
        let name = callee.full_text().to_string();
        let rel = child_offset(node, callee);
        ctx.reference(name, RefKind::Call, offset + rel);
    }
}

fn label_ref(node: &SyntaxNode, offset: usize, ctx: &mut Ctx) {
    let raw = node.full_text().to_string();
    let name = raw.trim().trim_start_matches('@');
    ctx.reference(name.to_string(), RefKind::LabelRef, offset);
}

fn ident(node: &SyntaxNode, offset: usize, parent: Option<SyntaxKind>, ctx: &mut Ctx) {
    if matches!(
        parent,
        Some(
            SyntaxKind::FuncCall
                | SyntaxKind::LetBinding
                | SyntaxKind::Closure
                | SyntaxKind::Params
                | SyntaxKind::Named
                | SyntaxKind::Label
                | SyntaxKind::ImportItems
                | SyntaxKind::ImportItemPath
                | SyntaxKind::RenamedImportItem
                | SyntaxKind::ModuleImport
                | SyntaxKind::ModuleInclude
        )
    ) {
        return;
    }
    ctx.reference(node.full_text().to_string(), RefKind::Use, offset);
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

fn collect_import_names(node: &SyntaxNode, out: &mut Vec<(String, usize)>) {
    let mut off = 0;
    for child in node.children() {
        match child.kind() {
            SyntaxKind::Ident => out.push((child.full_text().to_string(), off)),
            SyntaxKind::RenamedImportItem | SyntaxKind::ImportItemPath => {
                if let Some(last) = child.children().filter(|n| n.kind() == SyntaxKind::Ident).last() {
                    let rel = off + child_offset(child, last);
                    out.push((last.full_text().to_string(), rel));
                }
            }
            SyntaxKind::Star => {}
            _ => collect_import_names_rel(child, off, out),
        }
        off += child.len();
    }
}

fn collect_import_names_rel(node: &SyntaxNode, base: usize, out: &mut Vec<(String, usize)>) {
    let start = out.len();
    collect_import_names(node, out);
    for (_, rel) in out.iter_mut().skip(start) {
        *rel += base;
    }
}

fn find_first<'a>(node: &'a SyntaxNode, kind: SyntaxKind) -> Option<&'a SyntaxNode> {
    if node.kind() == kind {
        return Some(node);
    }
    node.children().find_map(|c| find_first(c, kind))
}

/// Offset relativo de `child` dentro de `node`, recorriendo los hijos directos.
fn child_offset(node: &SyntaxNode, child: &SyntaxNode) -> usize {
    let mut off = 0;
    for c in node.children() {
        if c.span() == child.span() && c.kind() == child.kind() {
            return off;
        }
        off += c.len();
    }
    0
}

fn find_offset(node: &SyntaxNode, target: &SyntaxNode) -> Option<usize> {
    let mut off = 0;
    for c in node.children() {
        if c.span() == target.span() && c.kind() == target.kind() {
            return Some(off);
        }
        off += c.len();
    }
    None
}

fn line_col(text: &str, offset: usize) -> (usize, usize) {
    let offset = offset.min(text.len());
    let before = &text[..offset];
    let line = before.bytes().filter(|&b| b == b'\n').count() + 1;
    let col = match before.rfind('\n') {
        Some(p) => before[p + 1..].chars().count() + 1,
        None => before.chars().count() + 1,
    };
    (line, col)
}

fn unquote(s: &str) -> String {
    s.trim().trim_matches(|c| c == '"' || c == '\'').to_string()
}

fn one_line(s: &str) -> String {
    let compact = s.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: String = compact.chars().take(120).collect();
    if compact.chars().count() > 120 {
        out.push('…');
    }
    out
}

fn first_line(s: &str) -> String {
    let line = s.lines().next().unwrap_or("").trim();
    let mut out: String = line.chars().take(120).collect();
    if line.chars().count() > 120 {
        out.push('…');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detecta_funciones_variables_y_parametros() {
        let src = "#let f(x, y: 1) = x + y\n#let v = 3\n";
        let (symbols, _) = extract_file("t.typ", src);
        assert!(symbols.iter().any(|s| s.name == "f" && s.kind == SymbolKind::Function));
        assert!(symbols.iter().any(|s| s.name == "x" && s.kind == SymbolKind::Parameter));
        assert!(symbols.iter().any(|s| s.name == "y" && s.kind == SymbolKind::Parameter));
        assert!(symbols.iter().any(|s| s.name == "v" && s.kind == SymbolKind::Variable));
    }

    #[test]
    fn detecta_imports_renombrados_etiquetas_y_referencias() {
        let src = "#import \"u.typ\": a, b as c\nVer <x> y @x\n";
        let (symbols, refs) = extract_file("t.typ", src);
        assert!(symbols.iter().any(|s| s.name == "a" && s.kind == SymbolKind::Import));
        assert!(symbols.iter().any(|s| s.name == "c" && s.kind == SymbolKind::Import));
        assert!(symbols.iter().any(|s| s.name == "x" && s.kind == SymbolKind::Label));
        assert!(refs.iter().any(|r| r.name == "u.typ" && r.kind == RefKind::Import));
        assert!(refs.iter().any(|r| r.name == "x" && r.kind == RefKind::LabelRef));
    }

    #[test]
    fn calcula_lineas_y_columnas() {
        let (symbols, _) = extract_file("t.typ", "Texto\n#let x = 1\n");
        let s = symbols.iter().find(|s| s.name == "x").expect("símbolo x");
        assert_eq!((s.line, s.column), (2, 6));
    }

    #[test]
    fn importar_de_un_modulo_no_es_importar_un_archivo() {
        let src = "#import \"u.typ\" as m\n#import m: x\n";
        let (symbols, refs) = extract_file("t.typ", src);
        let imports: Vec<&str> = refs
            .iter()
            .filter(|r| r.kind == RefKind::Import)
            .map(|r| r.name.as_str())
            .collect();
        assert_eq!(imports, vec!["u.typ"], "solo la cadena es una ruta");
        let uso = refs
            .iter()
            .find(|r| r.name == "m" && r.kind == RefKind::Use)
            .expect("`m` cuenta como uso del módulo");
        assert_eq!((uso.line, uso.column), (2, 9));
        assert!(symbols.iter().any(|s| s.name == "x" && s.kind == SymbolKind::Import));
    }
}
