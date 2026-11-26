//! Notas duraderas ancladas a código, inspiradas en el knowledge de Prowl.
//!
//! Formato portable: Markdown con frontmatter mínimo. Las notas aceptadas
//! también se escriben en `.weft/knowledge/<target>`; la BD guarda además el
//! snippet de cada ancla para poder detectar cuándo el código cambió.

use crate::db::{self, KnowledgeRow};
use crate::model::Index;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Anchor {
    pub path: String,
    pub line: usize,
    pub snippet: String,
}

#[derive(Debug, Clone)]
pub struct Note {
    pub kind: String,
    pub title: String,
    pub anchors: Vec<String>,
    pub body: String,
}

pub fn parse(md: &str) -> Result<Note, String> {
    let text = md.trim_start_matches('\u{feff}');
    if !text.starts_with("---\n") && !text.starts_with("---\r\n") {
        return Err("la nota debe empezar con `---`".into());
    }
    let mut lines = text.lines();
    lines.next(); // --- inicial
    let mut kind = "decision".to_string();
    let mut title = String::new();
    let mut anchors = Vec::new();
    let mut in_anchors = false;
    let mut header_done = false;
    let mut body = Vec::new();

    for line in lines.by_ref() {
        let l = line.trim_end();
        if l.trim() == "---" {
            header_done = true;
            break;
        }
        if let Some(v) = l.strip_prefix("kind:") {
            kind = v.trim().to_string();
            in_anchors = false;
        } else if let Some(v) = l.strip_prefix("title:") {
            title = v.trim().to_string();
            in_anchors = false;
        } else if l.trim() == "anchors:" {
            in_anchors = true;
        } else if in_anchors && l.trim_start().starts_with("- ") {
            anchors.push(l.trim_start()[2..].trim().to_string());
        }
    }
    if !header_done {
        return Err("frontmatter sin cierre `---`".into());
    }
    if title.is_empty() {
        return Err("la nota necesita `title:`".into());
    }
    body.extend(lines);
    Ok(Note {
        kind,
        title,
        anchors,
        body: body.join("\n").trim().to_string(),
    })
}

pub fn render(note: &Note, anchors: &[Anchor]) -> String {
    let mut out = String::from("---\n");
    out.push_str(&format!("kind: {}\n", note.kind));
    out.push_str(&format!("title: {}\n", note.title));
    if !anchors.is_empty() {
        out.push_str("anchors:\n");
        for a in anchors {
            out.push_str(&format!("  - {}:{}\n", a.path, a.line));
        }
    }
    out.push_str("---\n\n");
    out.push_str(&note.body);
    out.push('\n');
    out
}

fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn collect_anchors(idx: &Index, note: &Note) -> Vec<Anchor> {
    let root = Path::new(&idx.root);
    note.anchors
        .iter()
        .filter_map(|a| {
            let (path, line) = a.rsplit_once(':')?;
            let line: usize = line.parse().ok()?;
            let snippet = std::fs::read_to_string(root.join(path))
                .ok()
                .and_then(|t| t.lines().nth(line.saturating_sub(1)).map(|s| s.trim().to_string()))
                .unwrap_or_default();
            Some(Anchor {
                path: path.to_string(),
                line,
                snippet,
            })
        })
        .collect()
}

fn find(conn: &Connection, key: &str) -> Result<Option<KnowledgeRow>, String> {
    let mut stmt = conn
        .prepare("SELECT id, target, kind, title, status, body, anchors FROM knowledge WHERE id=?1 OR target=?1")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(rusqlite::params![key], |r| {
            Ok(KnowledgeRow {
                id: r.get(0)?,
                target: r.get(1)?,
                kind: r.get(2)?,
                title: r.get(3)?,
                status: r.get(4)?,
                body: r.get(5)?,
                anchors: r.get(6)?,
            })
        })
        .map_err(|e| e.to_string())?;
    for r in rows {
        return Ok(Some(r.map_err(|e| e.to_string())?));
    }
    Ok(None)
}

fn anchors_of(row: &KnowledgeRow) -> Vec<Anchor> {
    serde_json::from_str(&row.anchors).unwrap_or_default()
}

pub fn init(root: &Path) -> Result<String, String> {
    let dir = root.join(".weft").join("knowledge");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    Ok(format!("directorio de notas: {}\n", dir.display()))
}

pub fn propose(
    idx: &Index,
    conn: &Connection,
    note_path: &str,
    target: &str,
) -> Result<String, String> {
    let md = std::fs::read_to_string(note_path).map_err(|e| e.to_string())?;
    let note = parse(&md)?;
    let anchors = collect_anchors(idx, &note);
    let id = format!("k{:016x}", fnv(&format!("{target}\n{}", note.body)));
    let anchors_json = serde_json::to_string(&anchors).map_err(|e| e.to_string())?;

    let prior = find(conn, &id)?;
    let row = KnowledgeRow {
        id: id.clone(),
        target: target.to_string(),
        kind: note.kind.clone(),
        title: note.title.clone(),
        status: "proposed".to_string(),
        body: note.body.clone(),
        anchors: anchors_json,
    };
    db::knowledge_upsert(conn, &row)?;

    let mut out = String::new();
    match prior {
        None => out.push_str("Nueva propuesta:\n"),
        Some(old) => {
            out.push_str("Propuesta actualizada (diff):\n");
            if old.title != note.title {
                out.push_str(&format!("  - title: {}\n  + title: {}\n", old.title, note.title));
            }
            if old.body != note.body {
                out.push_str(&format!("  ~ body: {} → {} chars\n", old.body.len(), note.body.len()));
            }
            if old.status == "accepted" {
                out.push_str("  ! vuelve a estar propuesta; reacepta para publicar\n");
            }
        }
    }
    out.push_str(&format!("  id:     {id}\n  target: {target}\n  anclas: {}\n", anchors.len()));
    Ok(out)
}

pub fn accept(conn: &Connection, root: &Path, key: &str) -> Result<String, String> {
    let mut row = find(conn, key)?.ok_or_else(|| format!("nota no encontrada: {key}"))?;
    let anchors = anchors_of(&row);
    let note = Note {
        kind: row.kind.clone(),
        title: row.title.clone(),
        anchors: Vec::new(),
        body: row.body.clone(),
    };
    let path = root.join(".weft").join("knowledge").join(&row.target);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(&path, render(&note, &anchors)).map_err(|e| e.to_string())?;
    row.status = "accepted".to_string();
    db::knowledge_upsert(conn, &row)?;
    Ok(format!("nota aceptada: {}\n", path.display()))
}

pub fn list(conn: &Connection) -> Result<String, String> {
    let rows = db::knowledge_all(conn)?;
    let mut out = format!("Notas ({}):\n", rows.len());
    for r in &rows {
        let n = anchors_of(&r).len();
        out.push_str(&format!(
            "  {:<20} {:<9} {:<24} {}  ({} anclas)\n",
            r.id, r.status, r.kind, r.title, n
        ));
    }
    if rows.is_empty() {
        out.push_str("  (ninguna)\n");
    }
    Ok(out)
}

pub fn show(conn: &Connection, key: &str) -> Result<String, String> {
    let row = find(conn, key)?.ok_or_else(|| format!("nota no encontrada: {key}"))?;
    let anchors = anchors_of(&row);
    Ok(render(
        &Note {
            kind: row.kind,
            title: row.title,
            anchors: Vec::new(),
            body: row.body,
        },
        &anchors,
    ))
}

pub fn lint(idx: &Index, conn: &Connection) -> Result<String, String> {
    let rows = db::knowledge_all(conn)?;
    let root = Path::new(&idx.root);
    let mut stale = 0;
    let mut out = format!("Revisando {} notas\n", rows.len());
    for r in &rows {
        for a in anchors_of(r) {
            let current = std::fs::read_to_string(root.join(&a.path))
                .ok()
                .and_then(|t| t.lines().nth(a.line.saturating_sub(1)).map(|s| s.trim().to_string()));
            let ok = current.as_deref() == Some(a.snippet.as_str()) && !a.snippet.is_empty();
            if !ok {
                stale += 1;
                out.push_str(&format!(
                    "  STALE {} → {}:{} (guardado: “{}”, actual: “{}”)\n",
                    r.id,
                    a.path,
                    a.line,
                    a.snippet.chars().take(60).collect::<String>(),
                    current.unwrap_or_default().chars().take(60).collect::<String>()
                ));
            }
        }
    }
    out.push_str(&format!("\nAnclas obsoletas: {stale}\n"));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOTE: &str = "---\nkind: decision\ntitle: Usar lib.typ\nanchors:\n  - src/lib.typ:12\n---\nTexto.\n";

    #[test]
    fn parsea_y_renderiza() {
        let n = parse(NOTE).unwrap();
        assert_eq!(n.kind, "decision");
        assert_eq!(n.title, "Usar lib.typ");
        assert_eq!(n.anchors, vec!["src/lib.typ:12"]);
        assert_eq!(n.body, "Texto.");
        let rendered = render(&n, &[Anchor { path: "src/lib.typ".into(), line: 12, snippet: "x".into() }]);
        assert!(rendered.contains("  - src/lib.typ:12"));
    }

    #[test]
    fn rechaza_nota_sin_titulo() {
        assert!(parse("---\nkind: decision\n---\ncuerpo\n").is_err());
    }
}
