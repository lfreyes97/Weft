//! Weft — búsqueda de código para proyectos Typst.

mod db;
mod extract;
mod graph;
mod index;
mod knowledge;
mod model;
mod review;
mod safety;

use model::{Symbol, SymbolKind};
use std::path::PathBuf;

const USAGE: &str = "\
weft — búsqueda de código en archivos .typ

Uso:
  weft index [RUTA]                 construye/actualiza .weft/index.json
  weft search <TEXTO> [--kind K]    busca símbolos por nombre o firma
  weft def <NOMBRE>                 muestra las definiciones de un símbolo
  weft refs <NOMBRE>                muestra dónde se usa un símbolo
  weft outline [ARCHIVO]            lista símbolos de un archivo (o de todos)
  weft files                        lista archivos indexados
  weft stats                        resumen del índice
  weft tree <ARCHIVO>               volca el árbol sintáctico (debug)
  weft graph [--format text|dot|json|svg] [--root ARCHIVO] [--rankdir LR|TB] [-o ARCHIVO]
                                   grafo de imports; --root recorta la clausura,
                                   svg usa Graphviz (`dot`)
  weft impact <ARCHIVO>             radio de impacto (dependientes)
  weft callers <ARCHIVO|SÍMBOLO>     quién importa o usa un objetivo
  weft changed [BASE]               cambios git y archivos a revisar
  weft doctor                       salud estructural con score
  weft wip                          cambios sin commitear + marcadores
  weft knowledge <acción>           notas ancladas: init/propose/accept/list/show/lint
  weft review plan [--base R --head R | --commit R]
  weft review unit <review-id>/<unit-id>
  weft review audit <review-id>/<audit-id>
  weft review check --review ID --report ARCHIVO|-


Tipos (--kind): function, variable, parameter, label, import, heading
";

fn main() {
    if let Err(e) = run() {
        eprintln!("weft: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        print!("{USAGE}");
        return Ok(());
    }
    let cmd = args.remove(0);
    match cmd.as_str() {
        "index" => {
            let full = args.iter().any(|a| a == "--full");
            let root = args
                .iter()
                .find(|a| *a != "--full")
                .cloned()
                .unwrap_or_else(|| ".".into());
            let root = PathBuf::from(&root);
            let previous = if full {
                None
            } else {
                index::load(&root).ok().map(|(idx, _)| idx)
            };
            let (built, reparsed) = index::build(&root, previous.as_ref())?;
            index::save(&built, &root)?;
            println!(
                "indexados {} archivos ({} reparseados), {} símbolos, {} referencias → {} (+ export JSON)",
                built.files.len(),
                reparsed,
                built.symbols.len(),
                built.references.len(),
                index::file(&root).display()
            );
        }
        "search" => {
            let mut kind = None;
            let mut query = Vec::new();
            let mut i = 0;
            while i < args.len() {
                if args[i] == "--kind" {
                    i += 1;
                    let k = args.get(i).ok_or("--kind necesita un valor")?;
                    kind = Some(
                        SymbolKind::parse(k)
                            .ok_or_else(|| format!("tipo desconocido: {k}"))?,
                    );
                } else {
                    query.push(args[i].clone());
                }
                i += 1;
            }
            let query = query.join(" ").to_lowercase();
            if query.is_empty() {
                return Err("search necesita un texto".into());
            }
            let (conn, _) = index::open(&PathBuf::from("."))?;
            let hits = db::search(&conn, &query, kind)?;
            if hits.is_empty() {
                println!("sin resultados para “{query}”");
            }
            for s in hits.iter().take(50) {
                print_symbol(s);
            }
            if hits.len() > 50 {
                println!("… {} resultados más", hits.len() - 50);
            }
        }
        "def" => {
            let name = args.first().ok_or("def necesita un nombre")?.clone();
            let (idx, _) = index::load(&PathBuf::from("."))?;
            let mut found: Vec<&Symbol> = idx
                .symbols
                .iter()
                .filter(|s| s.name.eq_ignore_ascii_case(&name))
                .collect();
            if found.is_empty() {
                let q = name.to_lowercase();
                found = idx
                    .symbols
                    .iter()
                    .filter(|s| s.name.to_lowercase().contains(&q))
                    .collect();
            }
            if found.is_empty() {
                println!("sin definiciones para “{name}”");
            }
            found.sort_by(|a, b| a.file.cmp(&b.file).then(a.line.cmp(&b.line)));
            for s in found {
                print_symbol(s);
            }
        }
        "refs" => {
            let name = args.first().ok_or("refs necesita un nombre")?.clone();
            let (conn, _) = index::open(&PathBuf::from("."))?;
            let found = db::refs(&conn, &name)?;
            if found.is_empty() {
                println!("sin referencias a “{name}”");
            }
            for r in found {
                println!(
                    "{:<10} {}:{}:{}  {}",
                    r.kind.as_str(),
                    r.file,
                    r.line,
                    r.column,
                    r.name
                );
            }
        }
        "outline" => {
            let (idx, _) = index::load(&PathBuf::from("."))?;
            let filter = args.first().cloned().unwrap_or_default().to_lowercase();
            let mut found: Vec<&Symbol> = idx
                .symbols
                .iter()
                .filter(|s| filter.is_empty() || s.file.to_lowercase().contains(&filter))
                .collect();
            found.sort_by(|a, b| a.file.cmp(&b.file).then(a.line.cmp(&b.line)));
            for s in found {
                println!("{}:{}:{}  {:<10} {}", s.file, s.line, s.column, s.kind.as_str(), s.name);
            }
        }
        "files" => {
            let (idx, _) = index::load(&PathBuf::from("."))?;
            for f in &idx.files {
                println!("{:<40} {:>4} símbolos  {:>4} refs", f.path, f.symbols, f.references);
            }
        }
        "stats" => {
            let (conn, root) = index::open(&PathBuf::from("."))?;
            println!("raíz:        {}", root.display());
            println!("archivos:    {}", db::count(&conn, "files")?);
            println!("símbolos:    {}", db::count(&conn, "symbols")?);
            println!("referencias: {}", db::count(&conn, "refs")?);
            for (kind, n) in db::count_by(&conn, "symbols", "kind")? {
                println!("  {:<10} {}", kind, n);
            }
            for (kind, n) in db::count_by(&conn, "refs", "kind")? {
                println!("  ref {:<7} {}", kind, n);
            }
        }
        "graph" => {
            let mut format = "text".to_string();
            let mut root: Option<String> = None;
            let mut rankdir = "LR".to_string();
            let mut salida: Option<String> = None;
            let mut i = 0;
            while i < args.len() {
                match args[i].as_str() {
                    "--format" => {
                        i += 1;
                        format = args
                            .get(i)
                            .ok_or("--format necesita un valor")?
                            .clone();
                    }
                    "--root" => {
                        i += 1;
                        root = Some(
                            args.get(i)
                                .ok_or("--root necesita un archivo")?
                                .clone(),
                        );
                    }
                    "--rankdir" => {
                        i += 1;
                        rankdir = args
                            .get(i)
                            .ok_or("--rankdir necesita LR o TB")?
                            .clone();
                        if rankdir != "LR" && rankdir != "TB" {
                            return Err(format!("rankdir desconocido: {rankdir} (usa LR o TB)"));
                        }
                    }
                    "--output" | "-o" => {
                        i += 1;
                        salida = Some(
                            args.get(i)
                                .ok_or("--output necesita un archivo")?
                                .clone(),
                        );
                    }
                    x if matches!(x, "text" | "dot" | "json" | "svg") => {
                        format = x.to_string();
                    }
                    x => return Err(format!("argumento desconocido: {}", x)),
                }
                i += 1;
            }
            let (idx, base) = index::load(&PathBuf::from("."))?;
            let g = graph::build(&idx);
            let g = if let Some(r) = root {
                let cwd = std::env::current_dir().map_err(|e| e.to_string())?;
                graph::subgraph(&g, &graph::root_id(&r, &base, &cwd))?
            } else {
                g
            };
            let contenido = match format.as_str() {
                "dot" => graph::to_dot_with(&g, &rankdir),
                "json" => serde_json::to_string_pretty(&g).map_err(|e| e.to_string())?,
                "text" => graph::to_text(&g),
                "svg" => {
                    let dot = graph::to_dot_with(&g, &rankdir);
                    String::from_utf8(graph::render_svg(&dot)?).map_err(|e| e.to_string())?
                }
                other => return Err(format!("formato desconocido: {other}")),
            };
            if let Some(path) = salida {
                std::fs::write(&path, contenido).map_err(|e| e.to_string())?;
            } else {
                print!("{contenido}");
            }
        }
        "impact" => {
            let target = args.first().ok_or("impact necesita un archivo")?.clone();
            let (idx, _) = index::load(&PathBuf::from("."))?;
            print!("{}", safety::impact(&idx, &target)?);
        }
        "callers" => {
            let target = args.first().ok_or("callers necesita un objetivo")?.clone();
            let (idx, _) = index::load(&PathBuf::from("."))?;
            print!("{}", safety::callers(&idx, &target)?);
        }
        "changed" => {
            let base = args.first().cloned();
            let (idx, _) = index::load(&PathBuf::from("."))?;
            print!("{}", safety::changed(&idx, base.as_deref())?);
        }
        "doctor" => {
            let (idx, _) = index::load(&PathBuf::from("."))?;
            print!("{}", safety::doctor(&idx)?);
        }
        "wip" => {
            let (idx, _) = index::load(&PathBuf::from("."))?;
            print!("{}", safety::wip(&idx)?);
        }
        "knowledge" => {
            if args.is_empty() {
                return Err("knowledge necesita una acción".into());
            }
            let sub = args.remove(0);
            let (conn, root) = index::open_rw(&PathBuf::from("."))?;
            match sub.as_str() {
                "init" => print!("{}", knowledge::init(&root)?),
                "propose" => {
                    let mut file = None;
                    let mut target = None;
                    let mut i = 0;
                    while i < args.len() {
                        match args[i].as_str() {
                            "--file" | "-f" => {
                                i += 1;
                                file = args.get(i).cloned();
                            }
                            "--target" | "-t" => {
                                i += 1;
                                target = args.get(i).cloned();
                            }
                            other => return Err(format!("argumento desconocido: {other}")),
                        }
                        i += 1;
                    }
                    let file = file.ok_or("propose necesita --file")?;
                    let target = target.ok_or("propose necesita --target")?;
                    let (idx, _) = index::load(&PathBuf::from("."))?;
                    print!("{}", knowledge::propose(&idx, &conn, &file, &target)?);
                }
                "accept" => {
                    let key = args.first().ok_or("accept necesita un id")?;
                    print!("{}", knowledge::accept(&conn, &root, key)?);
                }
                "list" => print!("{}", knowledge::list(&conn)?),
                "show" => {
                    let key = args.first().ok_or("show necesita un id")?;
                    print!("{}", knowledge::show(&conn, key)?);
                }
                "lint" => {
                    let (idx, _) = index::load(&PathBuf::from("."))?;
                    print!("{}", knowledge::lint(&idx, &conn)?);
                }
                other => return Err(format!("acción desconocida: {other}")),
            }
        }
        "review" => {
            if args.is_empty() {
                return Err("review necesita plan/unit/check".into());
            }
            let sub = args.remove(0);
            let (idx, _) = index::load(&PathBuf::from("."))?;
            match sub.as_str() {
                "plan" => {
                    let (base, head, commit) = parse_scope_args(&mut args)?;
                    let scope = review::compute(&idx, base, head, commit)?;
                    println!("{}", review::plan(&scope));
                }
                "unit" => {
                    let key = args.first().ok_or("unit necesita <review-id>/<unit-id>")?.clone();
                    let (base, head, commit) = parse_scope_args(&mut args)?;
                    let scope = review::compute(&idx, base, head, commit)?;
                    println!("{}", review::unit(&idx, &scope, &key)?);
                }
                "audit" => {
                    let key = args.first().ok_or("audit necesita <review-id>/<audit-id>")?.clone();
                    let (base, head, commit) = parse_scope_args(&mut args)?;
                    let scope = review::compute(&idx, base, head, commit)?;
                    println!("{}", review::audit(&idx, &scope, &key)?);
                }
                "check" => {
                    let mut report = None;
                    let mut i = 0;
                    while i < args.len() {
                        match args[i].as_str() {
                            "--review" => {
                                i += 1;
                                args.get(i).ok_or("--review necesita un valor")?;
                            }
                            "--report" => {
                                i += 1;
                                report = args.get(i).cloned();
                            }
                            _ => {}
                        }
                        i += 1;
                    }
                    let report = report.ok_or("check necesita --report")?;
                    let (base, head, commit) = parse_scope_args(&mut args)?;
                    let scope = review::compute(&idx, base, head, commit)?;
                    println!("{}", review::check(&idx, &scope, &report)?);
                }
                other => return Err(format!("acción desconocida: {other}")),
            }
        }
        "tree" => {
            let path = args.first().ok_or("tree necesita un archivo .typ")?;
            let text = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
            let root = typst_syntax::parse(&text);
            fn dump(n: &typst_syntax::SyntaxNode, depth: usize, text: &str) {
                let name = n.kind().name();
                let snippet: String = n.full_text().to_string().chars().take(40).collect();
                let snippet = snippet.replace('\n', "\\n");
                println!("{:indent$}{} len={} “{}”", "", name, n.len(), snippet, indent = depth * 2);
                if depth < 8 {
                    for c in n.children() {
                        if c.kind().is_trivia() { continue; }
                        dump(c, depth + 1, text);
                    }
                }
            }
            dump(&root, 0, &text);
        }
        "help" | "--help" | "-h" => print!("{USAGE}"),
        other => return Err(format!("comando desconocido: {other}\n{USAGE}")),
    }
    Ok(())
}

fn parse_scope_args(
    args: &mut Vec<String>,
) -> Result<(Option<String>, Option<String>, Option<String>), String> {
    let mut base = None;
    let mut head = None;
    let mut commit = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--base" => {
                i += 1;
                base = args.get(i).cloned();
            }
            "--head" => {
                i += 1;
                head = args.get(i).cloned();
            }
            "--commit" => {
                i += 1;
                commit = args.get(i).cloned();
            }
            _ => {}
        }
        i += 1;
    }
    Ok((base, head, commit))
}

fn print_symbol(s: &Symbol) {
    println!(
        "{:<10} {:<24} {}:{}:{}  {}",
        s.kind.as_str(),
        s.name,
        s.file,
        s.line,
        s.column,
        s.signature
    );
}
