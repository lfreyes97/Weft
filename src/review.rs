//! Revisión incremental de cambios en `.typ`: plan acotado, unidades y check.
//!
//! Mantiene la idea central de Prowl: nunca cargar el diff entero de una vez,
//! usar identidades reales y validar cobertura (unidades + cuatro auditorías)
//! antes de recomendar.

use crate::extract::extract_file;
use crate::graph;
use crate::model::{Graph, Index, SymbolKind};
use crate::safety::git;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::Path;

const STRUCTURED_THRESHOLD: usize = 300;

fn fnv(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

#[derive(Debug, Clone)]
pub struct Scope {
    pub base: Option<String>,
    pub head: Option<String>,
    pub commit: Option<String>,
    pub files: Vec<String>,
    pub hunks: BTreeMap<String, Vec<String>>,
    pub changes: usize,
    pub id: String,
    pub digest: String,
}

fn diff_args(scope: &Scope) -> Vec<String> {
    let mut args = vec!["diff".to_string()];
    if let Some(c) = &scope.commit {
        args.push(c.clone());
    } else if let (Some(b), Some(h)) = (&scope.base, &scope.head) {
        args.push(b.clone());
        args.push(h.clone());
    } else if let Some(b) = &scope.base {
        args.push(b.clone());
    }
    args
}

pub fn compute(idx: &Index, base: Option<String>, head: Option<String>, commit: Option<String>) -> Result<Scope, String> {
    let cwd = Path::new(&idx.root);
    let mut names_args = vec!["diff".to_string(), "--name-only".to_string()];
    if let Some(c) = &commit {
        names_args = vec!["diff-tree".into(), "--no-commit-id".into(), "--name-only".into(), "-r".into(), c.clone()];
    } else if let (Some(b), Some(h)) = (&base, &head) {
        names_args.push(b.clone());
        names_args.push(h.clone());
    } else if let Some(b) = &base {
        names_args.push(b.clone());
    }
    let refs: Vec<&str> = names_args.iter().map(String::as_str).collect();
    let names = git(&refs, cwd)?;
    let known: BTreeSet<&str> = idx.files.iter().map(|f| f.path.as_str()).collect();
    let mut files: Vec<String> = names
        .lines()
        .map(|s| s.trim().replace('\\', "/"))
        .filter(|p| p.ends_with(".typ") && known.contains(p.as_str()))
        .collect();
    files.sort();
    files.dedup();

    let mut scope = Scope {
        base,
        head,
        commit,
        files: files.clone(),
        hunks: BTreeMap::new(),
        changes: 0,
        id: String::new(),
        digest: String::new(),
    };

    for f in &files {
        let mut args = diff_args(&scope);
        args.push("-U0".into());
        args.push("--".into());
        args.push(f.clone());
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let diff = git(&refs, cwd)?;
        let n = diff.lines().filter(|l| l.starts_with("@@")).count();
        scope.hunks.insert(
            f.clone(),
            (1..=n).map(|i| format!("h{i}")).collect(),
        );
        let stats_args = {
            let mut a = diff_args(&scope);
            a.push("--numstat".into());
            a.push("--".into());
            a.push(f.clone());
            a
        };
        let refs: Vec<&str> = stats_args.iter().map(String::as_str).collect();
        let stat = git(&refs, cwd)?;
        for line in stat.lines() {
            let mut it = line.split_whitespace();
            let add = it.next().and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);
            let del = it.next().and_then(|s| s.parse::<usize>().ok()).unwrap_or(0);
            scope.changes += add + del;
        }
    }

    let identity = format!(
        "{:?}|{:?}|{:?}|{:?}",
        scope.base, scope.head, scope.commit, scope.files
    );
    scope.id = format!("r{:016x}", fnv(&identity));
    let digest_src = format!("{:?}|{:?}", scope.files, scope.hunks);
    scope.digest = format!("{:016x}", fnv(&digest_src));
    Ok(scope)
}

fn mode(scope: &Scope) -> &'static str {
    if scope.changes > STRUCTURED_THRESHOLD {
        "structured"
    } else {
        "direct"
    }
}

pub fn plan(scope: &Scope) -> String {
    let units: Vec<Value> = scope
        .files
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let unit_id = format!("u{}", i + 1);
            json!({
                "id": unit_id,
                "path": f,
                "hunk_ids": scope.hunks.get(f).cloned().unwrap_or_default(),
                "next_command": format!("weft review unit {}/{}", scope.id, unit_id),
            })
        })
        .collect();
    let mut next: Vec<String> = units
        .iter()
        .filter_map(|u| u["next_command"].as_str().map(str::to_string))
        .collect();
    next.extend(
        AUDITS
            .iter()
            .map(|a| format!("weft review audit {}/{a}", scope.id)),
    );
    let mut out = json!({
        "review_id": scope.id,
        "plan_digest": scope.digest,
        "mode": mode(scope),
        "changes": scope.changes,
        "units": units,
        "audits_required": AUDITS,
        "next": next,
    });
    if scope.files.is_empty() {
        out["note"] = json!("sin cambios en archivos .typ indexados");
    }
    serde_json::to_string_pretty(&out).unwrap_or_default()
}

fn direct_dependents(idx: &Index, file: &str) -> Vec<String> {
    let g: Graph = graph::build(idx);
    let mut out = Vec::new();
    for e in &g.edges {
        if e.resolved && e.to == file {
            out.push(format!("{}:{}", e.from, e.line));
        }
    }
    out.sort();
    out
}

pub fn unit(idx: &Index, scope: &Scope, key: &str) -> Result<String, String> {
    let (review_id, unit_id) = key.split_once('/').ok_or("formato: <review-id>/<unit-id>")?;
    if review_id != scope.id {
        return Err(format!("plan desactualizado: esperado {}, recibido {review_id}", scope.id));
    }
    let n: usize = unit_id.strip_prefix('u').ok_or("unidad debe ser uN")?.parse().map_err(|_| "unidad inválida")?;
    let path = scope.files.get(n.saturating_sub(1)).ok_or("unidad inexistente")?;

    let mut args = diff_args(scope);
    args.push("--".into());
    args.push(path.clone());
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let mut diff = git(&refs, Path::new(&idx.root))?;
    let lines: Vec<&str> = diff.lines().take(600).collect();
    if lines.len() >= 600 {
        diff = format!("{}\n… diff truncado (600 líneas)", lines.join("\n"));
    } else {
        diff = lines.join("\n");
    }

    let symbols: Vec<Value> = idx
        .symbols
        .iter()
        .filter(|s| s.file == *path)
        .map(|s| {
            json!({
                "name": s.name,
                "kind": s.kind.as_str(),
                "line": s.line,
                "signature": s.signature,
            })
        })
        .collect();
    let dependents = direct_dependents(idx, path);

    let packet = json!({
        "review_id": scope.id,
        "plan_digest": scope.digest,
        "unit_id": unit_id,
        "path": path,
        "hunk_ids": scope.hunks.get(path).cloned().unwrap_or_default(),
        "diff": diff,
        "symbols": symbols,
        "direct_dependents": dependents,
        "citations": [{
            "kind": "file",
            "path": path,
            "lines": symbols.iter().filter_map(|s| s["line"].as_u64()).collect::<Vec<_>>(),
        }],
        "questions": [],
    });
    Ok(serde_json::to_string_pretty(&packet).unwrap_or_default())
}

// ---------------------------------------------------------------------------
// Auditorías (dominios disjuntos de los recibos de unidad)
// ---------------------------------------------------------------------------

pub const AUDITS: [&str; 4] = [
    "removed_behavior",
    "contract_migration",
    "test_matrix",
    "integration_gap",
];

fn target(id: &str, kind: &str, path: &str, line: usize, detail: &str) -> Value {
    json!({ "id": id, "kind": kind, "path": path, "line": line, "detail": detail })
}

fn coverage_error(want: &[String], got: &[String]) -> String {
    let want_set: BTreeSet<_> = want.iter().collect();
    let got_set: BTreeSet<_> = got.iter().collect();
    if want_set == got_set {
        return String::new();
    }
    let missing: Vec<_> = want.iter().filter(|x| !got_set.contains(x)).take(5).cloned().collect();
    let extra: Vec<_> = got.iter().filter(|x| !want_set.contains(x)).take(5).cloned().collect();
    format!(
        "faltan {} ({}), sobran {} ({})",
        want_set.difference(&got_set).count(),
        missing.join(","),
        got_set.difference(&want_set).count(),
        extra.join(",")
    )
}

fn old_ref(scope: &Scope) -> &str {
    scope.base.as_deref().unwrap_or("HEAD")
}

fn removed_behavior_targets(idx: &Index, scope: &Scope) -> Result<Vec<Value>, String> {
    let cwd = Path::new(&idx.root);
    let mut out = Vec::new();
    for f in &scope.files {
        let mut args = diff_args(scope);
        args.push("-U0".into());
        args.push("--".into());
        args.push(f.clone());
        let refs: Vec<&str> = args.iter().map(String::as_str).collect();
        let diff = git(&refs, cwd)?;
        let mut old_line = 0usize;
        let mut n = out.len();
        for line in diff.lines() {
            if line.starts_with("@@") {
                let minus = line
                    .split_whitespace()
                    .find(|p| p.starts_with('-'))
                    .unwrap_or("-0");
                old_line = minus[1..]
                    .split(',')
                    .next()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(0);
                continue;
            }
            if line.starts_with("---") || line.starts_with('\\') || line.starts_with('+') {
                continue;
            }
            if line.starts_with('-') {
                let txt = line[1..].trim();
                let kind = if txt.contains("let ") {
                    "definición eliminada"
                } else if txt.contains("set ") || txt.contains("show ") {
                    "regla eliminada"
                } else if txt.contains("import") || txt.contains("include") {
                    "import eliminado"
                } else if txt.contains('<') {
                    "etiqueta eliminada"
                } else if txt.is_empty() {
                    ""
                } else {
                    "código eliminado"
                };
                if !kind.is_empty() {
                    n += 1;
                    out.push(target(&format!("rb{n}"), kind, f, old_line, txt));
                }
                old_line += 1;
            } else {
                old_line += 1;
            }
        }
    }

    let mut args = diff_args(scope);
    args.push("--name-status".into());
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let status = git(&refs, cwd)?;
    for line in status.lines() {
        let mut it = line.split_whitespace();
        let st = it.next().unwrap_or("");
        let p = it.next().unwrap_or("").replace('\\', "/");
        if st.starts_with('D') && p.ends_with(".typ") {
            let n = out.len() + 1;
            out.push(target(
                &format!("rb{n}"),
                "archivo eliminado",
                &p,
                0,
                "archivo borrado del repositorio",
            ));
        }
    }
    Ok(out)
}

fn contract_migration_targets(idx: &Index, scope: &Scope) -> Result<Vec<Value>, String> {
    let cwd = Path::new(&idx.root);
    let reference = old_ref(scope);
    let mut out = Vec::new();
    for f in &scope.files {
        let old_text = match git(&["show", &format!("{reference}:{f}")], cwd) {
            Ok(t) => t,
            Err(_) => continue, // archivo nuevo
        };
        let new_text = std::fs::read_to_string(cwd.join(f)).unwrap_or_default();
        let (old_syms, _) = extract_file(f, &old_text);
        let (new_syms, _) = extract_file(f, &new_text);
        let old_fns: BTreeMap<&str, &crate::model::Symbol> = old_syms
            .iter()
            .filter(|s| s.kind == SymbolKind::Function)
            .map(|s| (s.name.as_str(), s))
            .collect();
        let new_fns: BTreeMap<&str, &crate::model::Symbol> = new_syms
            .iter()
            .filter(|s| s.kind == SymbolKind::Function)
            .map(|s| (s.name.as_str(), s))
            .collect();

        for (name, old) in &old_fns {
            match new_fns.get(name) {
                None => {
                    let n = out.len() + 1;
                    out.push(target(&format!("cm{n}"), "función eliminada", f, old.line, name));
                }
                Some(new) if new.signature != old.signature => {
                    let n = out.len() + 1;
                    out.push(target(
                        &format!("cm{n}"),
                        "firma cambiada",
                        f,
                        new.line,
                        &format!("{name}: {} → {}", old.signature, new.signature),
                    ));
                }
                _ => {}
            }
        }
    }
    Ok(out)
}

fn test_matrix_targets(idx: &Index, scope: &Scope) -> Vec<Value> {
    let mut names = BTreeSet::new();
    for s in &idx.symbols {
        if scope.files.contains(&s.file)
            && matches!(s.kind, SymbolKind::Function | SymbolKind::Variable)
        {
            names.insert(s.name.clone());
        }
    }
    let mut out = Vec::new();
    for name in names {
        let refs: Vec<_> = idx.references.iter().filter(|r| r.name == name).collect();
        let covered = refs.iter().any(|r| {
            let p = &r.file;
            p.starts_with("tests/")
                || p.contains("/tests/")
                || p.starts_with("examples/")
                || p.contains("/examples/")
        });
        let n = out.len() + 1;
        let mut t = target(
            &format!("tm{n}"),
            if covered { "cubierto" } else { "sin cobertura" },
            "-",
            0,
            &format!("{name}: {} referencias", refs.len()),
        );
        let evidence: Vec<Value> = refs
            .iter()
            .take(5)
            .map(|r| json!({ "file": r.file, "line": r.line, "kind": r.kind.as_str() }))
            .collect();
        t["evidence"] = json!(evidence);
        out.push(t);
    }
    out
}

fn integration_gap_targets(idx: &Index, scope: &Scope) -> Result<Vec<Value>, String> {
    let g = graph::build(idx);
    let mut out = Vec::new();
    let entrypoints: BTreeSet<&str> = idx
        .files
        .iter()
        .filter(|f| {
            !f.path.contains('/')
                && matches!(
                    f.path.as_str(),
                    "lib.typ" | "main.typ" | "init.typ"
                )
        })
        .map(|f| f.path.as_str())
        .collect();

    for f in &scope.files {
        let imported = g.edges.iter().any(|e| e.to == *f);
        if !imported && !entrypoints.contains(f.as_str()) {
            let n = out.len() + 1;
            out.push(target(
                &format!("ig{n}"),
                "cambio sin consumidores",
                f,
                0,
                "nadie importa este archivo y no es punto de entrada",
            ));
        }
    }
    for e in &g.edges {
        if scope.files.contains(&e.to)
            && entrypoints.contains(e.from.as_str())
            && !scope.files.contains(&e.from)
        {
            let n = out.len() + 1;
            out.push(target(
                &format!("ig{n}"),
                "punto de entrada afectado fuera del plan",
                &e.from,
                e.line,
                &format!("importa {} que está en el plan", e.to),
            ));
        }
    }

    let mut args = diff_args(scope);
    args.push("--name-only".into());
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let names = git(&refs, Path::new(&idx.root))?;
    for p in names.lines() {
        let p = p.trim().replace('\\', "/");
        if !p.is_empty() && !p.ends_with(".typ") {
            let n = out.len() + 1;
            out.push(target(
                &format!("ig{n}"),
                "cambio fuera del plan",
                &p,
                0,
                "no es un .typ indexado",
            ));
        }
    }
    Ok(out)
}

fn audit_targets(idx: &Index, scope: &Scope, audit_id: &str) -> Result<Vec<Value>, String> {
    match audit_id {
        "removed_behavior" => removed_behavior_targets(idx, scope),
        "contract_migration" => contract_migration_targets(idx, scope),
        "test_matrix" => Ok(test_matrix_targets(idx, scope)),
        "integration_gap" => integration_gap_targets(idx, scope),
        other => Err(format!("auditoría desconocida: {other}")),
    }
}

pub fn audit(idx: &Index, scope: &Scope, key: &str) -> Result<String, String> {
    let (review_id, audit_id) = key.split_once('/').ok_or("formato: <review-id>/<audit-id>")?;
    if review_id != scope.id {
        return Err(format!("plan desactualizado: esperado {}, recibido {review_id}", scope.id));
    }
    if !AUDITS.contains(&audit_id) {
        return Err(format!("auditoría desconocida: {audit_id}"));
    }
    let targets = audit_targets(idx, scope, audit_id)?;
    let packet = json!({
        "review_id": scope.id,
        "plan_digest": scope.digest,
        "audit_id": audit_id,
        "targets": targets,
        "acknowledged_audit_target_ids": [],
    });
    Ok(serde_json::to_string_pretty(&packet).unwrap_or_default())
}

pub fn check(idx: &Index, scope: &Scope, report_path: &str) -> Result<String, String> {
    let raw = if report_path == "-" {
        let mut s = String::new();
        std::io::stdin().read_to_string(&mut s).map_err(|e| e.to_string())?;
        s
    } else {
        std::fs::read_to_string(report_path).map_err(|e| e.to_string())?
    };
    let report: Value = serde_json::from_str(&raw).map_err(|e| format!("report no es JSON: {e}"))?;
    let mut errors = Vec::new();

    match report["review_id"].as_str() {
        Some(id) if id == scope.id => {}
        Some(id) => errors.push(format!("review_id incorrecto: esperado {}, recibido {id}", scope.id)),
        None => errors.push("falta review_id".into()),
    }
    match report["plan_digest"].as_str() {
        Some(d) if d == scope.digest => {}
        Some(d) => errors.push(format!("plan_digest desactualizado: esperado {}, recibido {d}", scope.digest)),
        None => errors.push("falta plan_digest".into()),
    }

    let expected: BTreeMap<String, Vec<String>> = scope
        .files
        .iter()
        .enumerate()
        .map(|(i, f)| (format!("u{}", i + 1), scope.hunks.get(f).cloned().unwrap_or_default()))
        .collect();

    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    if let Some(receipts) = report["units"].as_array() {
        for r in receipts {
            let id = r["unit_id"].as_str().unwrap_or("").to_string();
            *seen.entry(id.clone()).or_default() += 1;
            let Some(want) = expected.get(&id) else {
                errors.push(format!("recibo de unidad desconocida: {id}"));
                continue;
            };
            let got: Vec<String> = r["acknowledged_hunk_ids"]
                .as_array()
                .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
                .unwrap_or_default();
            let want_set: BTreeSet<_> = want.iter().collect();
            let got_set: BTreeSet<_> = got.iter().collect();
            if got_set != want_set {
                errors.push(format!(
                    "cobertura incorrecta en {id}: {}",
                    coverage_error(want, &got)
                ));
            }
        }
    } else {
        errors.push("falta el array `units` con recibos".into());
    }
    for (id, _) in &expected {
        match seen.get(id) {
            None => errors.push(format!("sin recibo para {id}")),
            Some(1) => {}
            Some(n) => errors.push(format!("{n} recibos para {id} (debe ser exactamente 1)")),
        }
    }

    let mut finding_ids = BTreeSet::new();
    if let Some(findings) = report["findings"].as_array() {
        for f in findings {
            let id = f["id"].as_str().unwrap_or("").to_string();
            if id.is_empty() {
                errors.push("hallazgo sin id".into());
            } else if !finding_ids.insert(id.clone()) {
                errors.push(format!("id de hallazgo duplicado: {id}"));
            }
            for field in ["severity", "confidence", "summary"] {
                if f[field].is_null() {
                    errors.push(format!("hallazgo {id} sin `{field}`"));
                }
            }
        }
    }

    // Los recibos de auditoría son disjuntos de los de unidad: cada auditoría
    // debe acknowleder exactamente sus targets, ni uno más ni uno menos.
    let mut audit_seen: BTreeMap<String, usize> = BTreeMap::new();
    if let Some(receipts) = report["audits"].as_array() {
        for r in receipts {
            let aid = r["audit_id"].as_str().unwrap_or("").to_string();
            *audit_seen.entry(aid.clone()).or_default() += 1;
            if !AUDITS.contains(&aid.as_str()) {
                errors.push(format!("recibo de auditoría desconocida: {aid}"));
                continue;
            }
            let want: Vec<String> = audit_targets(idx, scope, &aid)?
                .iter()
                .filter_map(|t| t["id"].as_str().map(str::to_string))
                .collect();
            let got: Vec<String> = r["acknowledged_audit_target_ids"]
                .as_array()
                .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
                .unwrap_or_default();
            let want_set: BTreeSet<_> = want.iter().collect();
            let got_set: BTreeSet<_> = got.iter().collect();
            if got_set != want_set {
                errors.push(format!(
                    "cobertura incorrecta en auditoría {aid}: {}",
                    coverage_error(&want, &got)
                ));
            }
        }
    } else {
        errors.push("falta el array `audits` con recibos".into());
    }
    for aid in AUDITS {
        match audit_seen.get(aid) {
            None => errors.push(format!("sin recibo de auditoría para {aid}")),
            Some(1) => {}
            Some(n) => errors.push(format!("{n} recibos para {aid} (debe ser exactamente 1)")),
        }
    }

    let recommendation = report["recommendation"].as_str().unwrap_or("").to_string();
    let complete = errors.is_empty();
    if !complete && recommendation == "approve" {
        errors.push("no se puede aprobar con el check incompleto".into());
    }

    let out = json!({
        "complete": complete && errors.is_empty(),
        "review_id": scope.id,
        "units_checked": seen.len(),
        "audits_checked": audit_seen.len(),
        "findings": finding_ids.len(),
        "errors": errors,
        "recommendation": if complete { recommendation } else { "incomplete".into() },
    });
    Ok(serde_json::to_string_pretty(&out).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_matrix_detecta_simbolo_sin_cobertura() {
        use crate::model::{FileEntry, Reference, Symbol};
        let idx = Index {
            version: 1,
            root: "/p".into(),
            files: vec![FileEntry { path: "a.typ".into(), symbols: 1, references: 0, mtime: 1 }],
            symbols: vec![Symbol {
                name: "f".into(),
                kind: SymbolKind::Function,
                file: "a.typ".into(),
                line: 1,
                column: 6,
                signature: "f(x)".into(),
            }],
            references: Vec::<Reference>::new(),
        };
        let scope = Scope {
            base: None,
            head: None,
            commit: None,
            files: vec!["a.typ".into()],
            hunks: BTreeMap::new(),
            changes: 1,
            id: "r1".into(),
            digest: "d".into(),
        };
        let targets = test_matrix_targets(&idx, &scope);
        assert_eq!(targets.len(), 1);
        assert_eq!(targets[0]["kind"], "sin cobertura");
        assert_eq!(targets[0]["id"], "tm1");
    }

    #[test]
    fn cobertura_muestra_faltantes_y_sobrantes() {
        let want = vec!["a".into(), "b".into()];
        let got = vec!["a".into(), "c".into()];
        let msg = coverage_error(&want, &got);
        assert!(msg.contains("faltan 1 (b)"));
        assert!(msg.contains("sobran 1 (c)"));
    }

    #[test]
    fn check_rechaza_cobertura_incompleta() {
        let idx = Index {
            version: 1,
            root: std::env::current_dir().unwrap().to_string_lossy().into_owned(),
            files: vec![],
            symbols: vec![],
            references: vec![],
        };
        let scope = Scope {
            base: None,
            head: None,
            commit: None,
            files: vec!["a.typ".into()],
            hunks: BTreeMap::from([("a.typ".into(), vec!["h1".into()])]),
            changes: 1,
            id: "rabc".into(),
            digest: "def".into(),
        };
        let bad = json!({
            "review_id": "rabc",
            "plan_digest": "def",
            "units": [{"unit_id": "u1", "acknowledged_hunk_ids": []}],
            "findings": [],
            "recommendation": "approve",
        })
        .to_string();
        let path = std::env::temp_dir().join("weft-review-bad.json");
        std::fs::write(&path, bad).unwrap();
        let out = check(&idx, &scope, path.to_str().unwrap()).unwrap();
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["complete"], false);
        assert!(v["errors"].as_array().unwrap().iter().any(|e| e.as_str().unwrap().contains("cobertura")));
        std::fs::remove_file(path).ok();
    }
}
