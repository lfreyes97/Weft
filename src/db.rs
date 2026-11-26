//! Persistencia del índice en SQLite, con FTS5 para búsqueda de texto.

use crate::model::{
    FileEntry, Index, RefKind, Reference, Symbol, SymbolKind, INDEX_VERSION,
};
use rusqlite::{params, Connection, OptionalExtension};

const SCHEMA: &str = "
PRAGMA journal_mode=WAL;
PRAGMA synchronous=NORMAL;

CREATE TABLE IF NOT EXISTS meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS files (
    path    TEXT PRIMARY KEY,
    symbols INTEGER NOT NULL,
    refs    INTEGER NOT NULL,
    mtime   INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS symbols (
    id        INTEGER PRIMARY KEY,
    name      TEXT NOT NULL,
    kind      TEXT NOT NULL,
    file      TEXT NOT NULL,
    line      INTEGER NOT NULL,
    col       INTEGER NOT NULL,
    signature TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS symbols_name ON symbols(name);
CREATE INDEX IF NOT EXISTS symbols_file ON symbols(file);
CREATE TABLE IF NOT EXISTS refs (
    id   INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    kind TEXT NOT NULL,
    file TEXT NOT NULL,
    line INTEGER NOT NULL,
    col  INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS refs_name ON refs(name);
CREATE INDEX IF NOT EXISTS refs_file ON refs(file);
CREATE VIRTUAL TABLE IF NOT EXISTS fts_symbols USING fts5(
    name, signature, tokenize='unicode61 remove_diacritics 2'
);
CREATE TABLE IF NOT EXISTS knowledge (
    id     TEXT PRIMARY KEY,
    target TEXT NOT NULL,
    kind   TEXT NOT NULL,
    title  TEXT NOT NULL,
    status TEXT NOT NULL,
    body   TEXT NOT NULL,
    anchors TEXT NOT NULL
);
";

pub fn create(path: &std::path::Path) -> Result<Connection, String> {
    let conn = Connection::open(path).map_err(|e| format!("no puedo abrir {}: {e}", path.display()))?;
    conn.execute_batch(SCHEMA)
        .map_err(|e| format!("no puedo crear el esquema: {e}"))?;
    Ok(conn)
}

pub fn open(path: &std::path::Path) -> Result<Connection, String> {
    let conn = Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_URI,
    )
    .map_err(|e| format!("no puedo abrir {}: {e}", path.display()))?;
    check_version(&conn)?;
    Ok(conn)
}

pub fn check_version(conn: &Connection) -> Result<(), String> {
    let version: Option<String> = conn
        .query_row("SELECT value FROM meta WHERE key='version'", [], |r| r.get(0))
        .optional()
        .map_err(|e| e.to_string())?;
    match version {
        Some(v) if v == INDEX_VERSION.to_string() => Ok(()),
        Some(v) => Err(format!("índice versión {v}; se esperaba {INDEX_VERSION}. Ejecuta `weft index`")),
        None => Err("base de datos sin versión; ejecuta `weft index`".into()),
    }
}

/// Reemplaza todo el contenido de la base con el índice dado.
pub fn write(conn: &mut Connection, index: &Index) -> Result<(), String> {
    let tx = conn.transaction().map_err(|e| e.to_string())?;
    tx.execute_batch(
        "DELETE FROM meta; DELETE FROM files; DELETE FROM symbols; DELETE FROM refs; DELETE FROM fts_symbols;",
    )
    .map_err(|e| e.to_string())?;

    tx.execute(
        "INSERT INTO meta(key, value) VALUES ('version', ?1)",
        params![INDEX_VERSION.to_string()],
    )
    .map_err(|e| e.to_string())?;
    tx.execute(
        "INSERT INTO meta(key, value) VALUES ('root', ?1)",
        params![index.root],
    )
    .map_err(|e| e.to_string())?;

    {
        let mut stmt = tx
            .prepare("INSERT INTO files(path, symbols, refs, mtime) VALUES (?1, ?2, ?3, ?4)")
            .map_err(|e| e.to_string())?;
        for f in &index.files {
            stmt.execute(params![f.path, f.symbols as i64, f.references as i64, f.mtime as i64])
                .map_err(|e| e.to_string())?;
        }
    }

    {
        let mut stmt = tx
            .prepare("INSERT INTO symbols(id, name, kind, file, line, col, signature) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)")
            .map_err(|e| e.to_string())?;
        let mut fts = tx
            .prepare("INSERT INTO fts_symbols(rowid, name, signature) VALUES (?1, ?2, ?3)")
            .map_err(|e| e.to_string())?;
        for (i, s) in index.symbols.iter().enumerate() {
            let id = i as i64 + 1;
            stmt.execute(params![
                id,
                s.name,
                s.kind.as_str(),
                s.file,
                s.line as i64,
                s.column as i64,
                s.signature
            ])
            .map_err(|e| e.to_string())?;
            fts.execute(params![id, s.name, s.signature])
                .map_err(|e| e.to_string())?;
        }
    }

    {
        let mut stmt = tx
            .prepare("INSERT INTO refs(id, name, kind, file, line, col) VALUES (?1, ?2, ?3, ?4, ?5, ?6)")
            .map_err(|e| e.to_string())?;
        for (i, r) in index.references.iter().enumerate() {
            stmt.execute(params![
                i as i64 + 1,
                r.name,
                r.kind.as_str(),
                r.file,
                r.line as i64,
                r.column as i64
            ])
            .map_err(|e| e.to_string())?;
        }
    }

    tx.commit().map_err(|e| e.to_string())
}

fn symbol_from(row: &rusqlite::Row<'_>) -> rusqlite::Result<Symbol> {
    let kind: String = row.get(1)?;
    Ok(Symbol {
        name: row.get(0)?,
        kind: SymbolKind::parse(&kind).unwrap_or(SymbolKind::Variable),
        file: row.get(2)?,
        line: row.get::<_, i64>(3)? as usize,
        column: row.get::<_, i64>(4)? as usize,
        signature: row.get(5)?,
    })
}

fn reference_from(row: &rusqlite::Row<'_>) -> rusqlite::Result<Reference> {
    let kind: String = row.get(1)?;
    let kind = match kind.as_str() {
        "call" => RefKind::Call,
        "use" => RefKind::Use,
        "label-ref" => RefKind::LabelRef,
        "import" => RefKind::Import,
        "include" => RefKind::Include,
        _ => RefKind::Use,
    };
    Ok(Reference {
        name: row.get(0)?,
        kind,
        file: row.get(2)?,
        line: row.get::<_, i64>(3)? as usize,
        column: row.get::<_, i64>(4)? as usize,
    })
}

const SYMBOL_COLS: &str = "name, kind, file, line, col, signature";
const SYMBOL_COLS_Q: &str = "s.name, s.kind, s.file, s.line, s.col, s.signature";
const REF_COLS: &str = "name, kind, file, line, col";

/// Carga el índice completo en memoria (para `stats`, `graph`, `outline`…).
pub fn load_all(conn: &Connection) -> Result<Index, String> {
    let root: String = conn
        .query_row("SELECT value FROM meta WHERE key='root'", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;

    let mut files = Vec::new();
    {
        let mut stmt = conn
            .prepare("SELECT path, symbols, refs, mtime FROM files ORDER BY path")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok(FileEntry {
                    path: r.get(0)?,
                    symbols: r.get::<_, i64>(1)? as usize,
                    references: r.get::<_, i64>(2)? as usize,
                    mtime: r.get::<_, i64>(3)? as u64,
                })
            })
            .map_err(|e| e.to_string())?;
        for r in rows {
            files.push(r.map_err(|e| e.to_string())?);
        }
    }

    let mut symbols = Vec::new();
    {
        let mut stmt = conn
            .prepare(&format!("SELECT {SYMBOL_COLS} FROM symbols ORDER BY id"))
            .map_err(|e| e.to_string())?;
        let rows = stmt.query_map([], symbol_from).map_err(|e| e.to_string())?;
        for r in rows {
            symbols.push(r.map_err(|e| e.to_string())?);
        }
    }

    let mut references = Vec::new();
    {
        let mut stmt = conn
            .prepare(&format!("SELECT {REF_COLS} FROM refs ORDER BY id"))
            .map_err(|e| e.to_string())?;
        let rows = stmt.query_map([], reference_from).map_err(|e| e.to_string())?;
        for r in rows {
            references.push(r.map_err(|e| e.to_string())?);
        }
    }

    Ok(Index {
        version: INDEX_VERSION,
        root,
        files,
        symbols,
        references,
    })
}

/// Búsqueda FTS5 con degradación a LIKE para coincidencias parciales.
pub fn search(conn: &Connection, query: &str, kind: Option<SymbolKind>) -> Result<Vec<Symbol>, String> {
    let fts_query = format!("\"{}\"", query.replace('"', "\"\""));
    let sql = match kind {
        Some(_) => format!(
            "SELECT {SYMBOL_COLS_Q} FROM symbols s JOIN fts_symbols f ON f.rowid = s.id \
             WHERE fts_symbols MATCH ?1 AND s.kind = ?2 ORDER BY bm25(fts_symbols), s.name"
        ),
        None => format!(
            "SELECT {SYMBOL_COLS_Q} FROM symbols s JOIN fts_symbols f ON f.rowid = s.id \
             WHERE fts_symbols MATCH ?1 ORDER BY bm25(fts_symbols), s.name"
        ),
    };

    let mut out = Vec::new();
    {
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = match kind {
            Some(k) => stmt
                .query_map(params![fts_query, k.as_str()], symbol_from)
                .map_err(|e| e.to_string())?,
            None => stmt
                .query_map(params![fts_query], symbol_from)
                .map_err(|e| e.to_string())?,
        };
        for r in rows {
            out.push(r.map_err(|e| e.to_string())?);
        }
    }
    if !out.is_empty() {
        return Ok(out);
    }

    // FTS tokeniza los guiones: "social" no encuentra "asocial". El LIKE
    // conserva el comportamiento de búsqueda por substring del índice JSON.
    let pattern = format!("%{}%", query.to_lowercase());
    let sql = match kind {
        Some(_) => format!(
            "SELECT {SYMBOL_COLS} FROM symbols WHERE (lower(name) LIKE ?1 OR lower(signature) LIKE ?1) \
             AND kind = ?2 ORDER BY name"
        ),
        None => format!(
            "SELECT {SYMBOL_COLS} FROM symbols WHERE lower(name) LIKE ?1 OR lower(signature) LIKE ?1 \
             ORDER BY name"
        ),
    };
    let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
    let rows = match kind {
        Some(k) => stmt
            .query_map(params![pattern, k.as_str()], symbol_from)
            .map_err(|e| e.to_string())?,
        None => stmt
            .query_map(params![pattern], symbol_from)
            .map_err(|e| e.to_string())?,
    };
    for r in rows {
        out.push(r.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

pub fn refs(conn: &Connection, name: &str) -> Result<Vec<Reference>, String> {
    let mut out = Vec::new();
    {
        let mut stmt = conn
            .prepare(&format!(
                "SELECT {REF_COLS} FROM refs WHERE name = ?1 ORDER BY file, line"
            ))
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![name], reference_from)
            .map_err(|e| e.to_string())?;
        for r in rows {
            out.push(r.map_err(|e| e.to_string())?);
        }
    }
    if !out.is_empty() {
        return Ok(out);
    }
    let pattern = format!("%{}%", name.to_lowercase());
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {REF_COLS} FROM refs WHERE lower(name) LIKE ?1 ORDER BY file, line"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map(params![pattern], reference_from)
        .map_err(|e| e.to_string())?;
    for r in rows {
        out.push(r.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

pub fn count(conn: &Connection, table: &str) -> Result<usize, String> {
    let n: i64 = conn
        .query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    Ok(n as usize)
}

pub fn count_by(conn: &Connection, table: &str, column: &str) -> Result<Vec<(String, usize)>, String> {
    let mut stmt = conn
        .prepare(&format!(
            "SELECT {column}, count(*) FROM {table} GROUP BY {column} ORDER BY {column}"
        ))
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)? as usize)))
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

#[derive(Debug, Clone)]
pub struct KnowledgeRow {
    pub id: String,
    pub target: String,
    pub kind: String,
    pub title: String,
    pub status: String,
    pub body: String,
    pub anchors: String,
}

/// Lee las notas de `knowledge` de una base existente SIN exigir la versión del
/// índice: las notas tienen que sobrevivir a un cambio de esquema. Una base sin
/// tabla `knowledge` (anterior a las notas) da una lista vacía; cualquier otro
/// error se devuelve, para que quien reindexa no borre notas que no pudo leer.
pub fn knowledge_rescue(path: &std::path::Path) -> Result<Vec<KnowledgeRow>, String> {
    let conn = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|e| format!("no puedo abrir {}: {e}", path.display()))?;
    let tiene: i64 = conn
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='knowledge'",
            [],
            |r| r.get(0),
        )
        .map_err(|e| e.to_string())?;
    if tiene == 0 {
        return Ok(Vec::new());
    }
    knowledge_all(&conn)
}

pub fn knowledge_all(conn: &Connection) -> Result<Vec<KnowledgeRow>, String> {
    let mut stmt = conn
        .prepare("SELECT id, target, kind, title, status, body, anchors FROM knowledge ORDER BY id")
        .map_err(|e| e.to_string())?;
    let rows = stmt
        .query_map([], |r| {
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
    let mut out = Vec::new();
    for r in rows {
        out.push(r.map_err(|e| e.to_string())?);
    }
    Ok(out)
}

pub fn knowledge_upsert(conn: &Connection, row: &KnowledgeRow) -> Result<(), String> {
    conn.execute(
        "INSERT INTO knowledge(id, target, kind, title, status, body, anchors) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) \
         ON CONFLICT(id) DO UPDATE SET target=excluded.target, kind=excluded.kind, \
         title=excluded.title, status=excluded.status, body=excluded.body, anchors=excluded.anchors",
        params![row.id, row.target, row.kind, row.title, row.status, row.body, row.anchors],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Guarda el JSON legible junto a la base de datos.
pub fn export_json(index: &Index, path: &std::path::Path) -> Result<(), String> {
    let json = serde_json::to_string_pretty(index).map_err(|e| e.to_string())?;
    std::fs::write(path, json).map_err(|e| format!("no puedo escribir {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::FileEntry;
    use std::path::Path;

    fn sample() -> Index {
        Index {
            version: INDEX_VERSION,
            root: "/p".into(),
            files: vec![FileEntry {
                path: "a.typ".into(),
                symbols: 2,
                references: 1,
                mtime: 1,
            }],
            symbols: vec![
                Symbol {
                    name: "portada".into(),
                    kind: SymbolKind::Function,
                    file: "a.typ".into(),
                    line: 1,
                    column: 6,
                    signature: "portada(titulo)".into(),
                },
                Symbol {
                    name: "color".into(),
                    kind: SymbolKind::Variable,
                    file: "a.typ".into(),
                    line: 2,
                    column: 6,
                    signature: "let color = 1".into(),
                },
            ],
            references: vec![Reference {
                name: "portada".into(),
                kind: RefKind::Call,
                file: "b.typ".into(),
                line: 3,
                column: 2,
            }],
        }
    }

    #[test]
    fn escribe_lee_y_busca() {
        let mut conn = create(Path::new(":memory:")).expect("crear BD");
        write(&mut conn, &sample()).expect("escribir índice");
        let idx = load_all(&conn).expect("leer índice");
        assert_eq!(idx.files.len(), 1);
        assert_eq!(idx.symbols.len(), 2);
        assert_eq!(idx.symbols[0].kind, SymbolKind::Function);
        assert_eq!(idx.symbols[0].file, "a.typ");
        assert_eq!(idx.symbols[0].line, 1);

        let hits = search(&conn, "portada", None).expect("buscar");
        assert!(hits.iter().any(|s| s.name == "portada" && s.kind == SymbolKind::Function));

        let only_fn = search(&conn, "portada", Some(SymbolKind::Function)).expect("buscar por tipo");
        assert_eq!(only_fn.len(), 1);

        let refs = refs(&conn, "portada").expect("referencias");
        assert_eq!(refs.len(), 1);
        assert_eq!(refs[0].kind, RefKind::Call);

        assert_eq!(count(&conn, "symbols").unwrap(), 2);
        assert_eq!(count_by(&conn, "symbols", "kind").unwrap().len(), 2);
    }
}
