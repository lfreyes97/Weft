//! Construcción y persistencia del índice.

use crate::db;
use crate::extract::extract_file;
use crate::model::{FileEntry, Index, Reference, Symbol, INDEX_VERSION};
use rusqlite::Connection;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Construye el índice recorriendo `root`. Si se pasa un índice anterior,
/// reutiliza los símbolos/referencias de los archivos cuyo mtime no cambió.
/// Devuelve el índice y cuántos archivos se parsearon de nuevo.
pub fn build(root: &Path, previous: Option<&Index>) -> Result<(Index, usize), String> {
    let root = root
        .canonicalize()
        .map_err(|e| format!("no puedo abrir {}: {e}", root.display()))?;

    let mut paths = Vec::new();
    for entry in ignore::WalkBuilder::new(&root).build() {
        let entry = entry.map_err(|e| e.to_string())?;
        if !entry.file_type().is_some_and(|t| t.is_file()) {
            continue;
        }
        if entry.path().extension().and_then(|s| s.to_str()) != Some("typ") {
            continue;
        }
        paths.push(entry.into_path());
    }
    paths.sort();

    let mut prev_symbols: HashMap<&str, Vec<&Symbol>> = HashMap::new();
    let mut prev_refs: HashMap<&str, Vec<&Reference>> = HashMap::new();
    let mut prev_mtimes: HashMap<&str, u64> = HashMap::new();
    if let Some(idx) = previous {
        for s in &idx.symbols {
            prev_symbols.entry(&s.file).or_default().push(s);
        }
        for r in &idx.references {
            prev_refs.entry(&r.file).or_default().push(r);
        }
        for f in &idx.files {
            prev_mtimes.insert(&f.path, f.mtime);
        }
    }

    let mut index = Index {
        version: INDEX_VERSION,
        root: root.to_string_lossy().into_owned(),
        files: Vec::new(),
        symbols: Vec::new(),
        references: Vec::new(),
    };
    let mut reparsed = 0;

    for path in paths {
        let rel = path
            .strip_prefix(&root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        let mtime = std::fs::metadata(&path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);

        let reusable = prev_mtimes
            .get(rel.as_str())
            .is_some_and(|old| *old != 0 && *old == mtime);

        let (symbols, references): (Vec<Symbol>, Vec<Reference>) = if reusable {
            (
                prev_symbols
                    .get(rel.as_str())
                    .map(|v| v.iter().map(|s| (*s).clone()).collect())
                    .unwrap_or_default(),
                prev_refs
                    .get(rel.as_str())
                    .map(|v| v.iter().map(|r| (*r).clone()).collect())
                    .unwrap_or_default(),
            )
        } else {
            let text = std::fs::read_to_string(&path)
                .map_err(|e| format!("no puedo leer {}: {e}", path.display()))?;
            reparsed += 1;
            extract_file(&rel, &text)
        };

        index.files.push(FileEntry {
            path: rel,
            symbols: symbols.len(),
            references: references.len(),
            mtime,
        });
        index.symbols.extend(symbols);
        index.references.extend(references);
    }

    Ok((index, reparsed))
}

pub fn file(root: &Path) -> PathBuf {
    root.join(".weft").join("index.db")
}

pub fn json_file(root: &Path) -> PathBuf {
    root.join(".weft").join("index.json")
}

pub fn save(index: &Index, root: &Path) -> Result<(), String> {
    let path = file(root);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    // Las notas de knowledge sobreviven a reindexados y cambios de esquema: se
    // leen sin exigir la versión del índice, y si no se pueden leer no se toca
    // nada (antes un fallo aquí se tomaba por «no hay notas» y se borraban).
    let saved_knowledge = if path.exists() {
        db::knowledge_rescue(&path).map_err(|e| {
            format!("no pude leer las notas de knowledge de {} (el índice no se tocó): {e}", path.display())
        })?
    } else {
        Vec::new()
    };

    // El esquema puede haber cambiado entre versiones: se construye una base
    // nueva aparte y reemplaza a la vieja con un rename atómico, así un fallo a
    // mitad de camino deja el índice anterior intacto.
    let sidecars = |p: &Path| -> Vec<PathBuf> {
        ["-wal", "-shm"]
            .iter()
            .map(|s| PathBuf::from(format!("{}{}", p.display(), s)))
            .collect()
    };
    let tmp = PathBuf::from(format!("{}.tmp", path.display()));
    for p in std::iter::once(tmp.clone()).chain(sidecars(&tmp)) {
        if p.exists() {
            std::fs::remove_file(&p).map_err(|e| e.to_string())?;
        }
    }
    let mut conn = db::create(&tmp)?;
    db::write(&mut conn, index)?;
    for row in &saved_knowledge {
        db::knowledge_upsert(&conn, row)?;
    }
    drop(conn); // al cerrar, SQLite vuelca el WAL y borra sus archivos

    // Los -wal/-shm de la base vieja no deben aplicarse a la nueva.
    for p in sidecars(&path) {
        if p.exists() {
            std::fs::remove_file(&p).map_err(|e| e.to_string())?;
        }
    }
    std::fs::rename(&tmp, &path)
        .map_err(|e| format!("no puedo reemplazar {}: {e}", path.display()))?;
    // Export legible, útil para inspeccionar el índice sin sqlite3.
    db::export_json(index, &json_file(root))
}

/// Busca `.weft/index.db` (o, si no existe, el JSON antiguo) en `root` y ancestros.
fn locate(root: &Path) -> Result<(PathBuf, PathBuf), String> {
    let start = root
        .canonicalize()
        .map_err(|e| format!("no puedo abrir {}: {e}", root.display()))?;
    let mut dir = start.as_path();
    loop {
        let db_path = file(dir);
        if db_path.exists() {
            return Ok((db_path, dir.to_path_buf()));
        }
        let json_path = json_file(dir);
        if json_path.exists() {
            return Ok((json_path, dir.to_path_buf()));
        }
        match dir.parent() {
            Some(parent) => dir = parent,
            None => break,
        }
    }
    Err("no hay índice. Ejecuta `weft index` primero".into())
}

/// Abre una conexión de solo lectura al índice encontrado.
pub fn open(root: &Path) -> Result<(Connection, PathBuf), String> {
    let (path, base) = locate(root)?;
    if path.extension().and_then(|e| e.to_str()) == Some("db") {
        Ok((db::open(&path)?, base))
    } else {
        Err("encontrado índice JSON antiguo; ejecuta `weft index` para migrarlo a SQLite".into())
    }
}

/// Abre una conexión de lectura/escritura al índice encontrado.
pub fn open_rw(root: &Path) -> Result<(Connection, PathBuf), String> {
    let (path, base) = locate(root)?;
    if path.extension().and_then(|e| e.to_str()) == Some("db") {
        let conn = Connection::open(&path)
            .map_err(|e| format!("no puedo abrir {}: {e}", path.display()))?;
        db::check_version(&conn)?;
        Ok((conn, base))
    } else {
        Err("encontrado índice JSON antiguo; ejecuta `weft index` para migrarlo".into())
    }
}

/// Carga el índice completo en memoria.
pub fn load(root: &Path) -> Result<(Index, PathBuf), String> {
    let (conn, base) = open(root)?;
    Ok((db::load_all(&conn)?, base))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::KnowledgeRow;

    fn carpeta(nombre: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("weft-test-{nombre}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn notas(root: &Path) -> usize {
        let conn = Connection::open(file(root)).unwrap();
        conn.query_row("SELECT count(*) FROM knowledge", [], |r| r.get::<_, i64>(0)).unwrap() as usize
    }

    #[test]
    fn las_notas_sobreviven_a_un_cambio_de_version() {
        let root = carpeta("version");
        std::fs::write(root.join("a.typ"), "#let x = 1\n").unwrap();
        let (idx, _) = build(&root, None).unwrap();
        save(&idx, &root).unwrap();
        {
            let conn = Connection::open(file(&root)).unwrap();
            db::knowledge_upsert(&conn, &KnowledgeRow {
                id: "k1".into(),
                target: "a.typ".into(),
                kind: "decision".into(),
                title: "nota".into(),
                status: "accepted".into(),
                body: "cuerpo".into(),
                anchors: "[]".into(),
            })
            .unwrap();
            // un índice de una versión anterior
            conn.execute("UPDATE meta SET value='1' WHERE key='version'", []).unwrap();
        }
        save(&idx, &root).unwrap();
        assert_eq!(notas(&root), 1, "la nota debe sobrevivir al reindexado");
        db::open(&file(&root)).expect("el índice nuevo tiene la versión actual");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn si_no_puede_leer_las_notas_no_toca_el_indice() {
        let root = carpeta("ilegible");
        std::fs::write(root.join("a.typ"), "#let x = 1\n").unwrap();
        let (idx, _) = build(&root, None).unwrap();
        save(&idx, &root).unwrap();
        {
            // una tabla knowledge que no se puede leer con el esquema actual
            let conn = Connection::open(file(&root)).unwrap();
            conn.execute_batch("DROP TABLE knowledge; CREATE TABLE knowledge (id TEXT PRIMARY KEY);")
                .unwrap();
            conn.execute("INSERT INTO knowledge(id) VALUES ('k1')", []).unwrap();
        }
        let err = save(&idx, &root).expect_err("debe negarse a reindexar");
        assert!(err.contains("el índice no se tocó"), "{err}");
        assert_eq!(notas(&root), 1, "la base vieja sigue ahí, con su nota");
        let _ = std::fs::remove_dir_all(&root);
    }
}
