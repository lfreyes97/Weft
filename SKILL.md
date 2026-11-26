---
name: weft
description: "Navigate, understand, and review Typst (.typ) codebases with Weft, a parser-based code-search CLI (SQLite/FTS5 index, not regex). Use whenever the user asks where a Typst function/variable/label/heading is defined, who calls or imports it, what a file's structure is, what depends on a file, what a git diff affects, whether a Typst project is structurally healthy, or wants a review plan — even if they never say 'weft'. Prefer it over grep/ripgrep for .typ symbols. Not for Typst language documentation (use typst-reference) or non-Typst code search (use code-search/prowl)."
---

<!-- argument-hint: [command or question about a Typst codebase] -->

# Weft — Code Navigation for Typst Projects

Weft is a code-search CLI for `.typ` projects. It walks the tree with the official
`typst-syntax` parser instead of regex, and persists an index in
`.weft/index.db` (SQLite + FTS5) with a readable `.weft/index.json` export.

Reach for it when the question is about **code structure** — definitions, usages,
imports, headings, labels, impact of a change. Reach for grep when the question is
about literal text inside document content; Weft does not index prose (yet).

## Setup

Build once from this repo, then point a variable at the binary:

```bash
cd /home/luis/Projects/Weft
cargo build --release
WEFT=/home/luis/Projects/Weft/target/release/weft
```

Run the query commands **from the target project** (root or any subdirectory —
Weft searches the current directory and its ancestors for `.weft/index.db`):

```bash
cd /path/to/typst-project
$WEFT index .          # create/refresh the index
$WEFT search portada
```

`weft index [RUTA]` is incremental: it compares each `.typ` mtime with the `files`
table and reparses only changed files. Use `weft index --full` for a complete
reparse — especially if Weft reports an old JSON-only index without a database.

## Choose the right command

| Question | Command |
|---|---|
| Where is `f` defined / what is its signature? | `weft def f` or `weft search --kind function f` |
| Which symbols match a name or partial text? | `weft search <texto>` |
| Who calls or uses `f`? | `weft refs f`, `weft callers f` |
| What is in `file.typ`? | `weft outline file.typ` |
| Which files are indexed? | `weft files`, `weft stats` |
| Who imports a file, and what else does it affect? | `weft impact file.typ`, `weft graph` |
| What did a git change touch? | `weft changed [BASE]` |
| Is the project structurally sound? | `weft doctor`, `weft graph` |
| What is uncommitted / left to do? | `weft wip` |
| Why was something decided? | `weft knowledge list` / `show` |
| Why did the parser extract something oddly? | `weft tree file.typ` |

## Command reference

### Discovery

```bash
weft search <texto> [--kind K]   # FTS5 over symbols, LIKE fallback for partial matches
weft def <NOMBRE>                # definitions; falls back to case-insensitive substring
weft refs <NOMBRE>               # calls, uses, label-refs, imports/includes
weft outline [ARCHIVO]           # symbols in one file (substring filter) or all files
weft files                       # indexed files with symbol/reference counts
weft stats                       # counts by symbol kind and reference kind
```

Valid `--kind` values: `function`, `variable`, `parameter`, `label`, `import`,
`heading`. `search` lowercases the query and prints at most 50 hits (it reports
how many more exist). Output format is `kind  name  file:line:column  signature`;
line and column are 1-based and file paths are relative to the index root.

### Structure and dependencies

```bash
weft tree <ARCHIVO>                          # dump the syntax tree (debug, no index needed)
weft graph [--format text|dot|json]          # import/include graph
weft impact <ARCHIVO>                        # direct dependents + transitive closure
weft callers <ARCHIVO|SÍMBOLO>               # who imports/uses a target
weft doctor                                  # structural health score
weft changed [BASE]                          # git diff crossed with the index
weft wip                                     # git status + TODO/FIXME/HACK/XXX + impact
```

`graph` resolves relative imports from the importing file's directory, marks
`@preview/...` packages as external nodes, detects cycles (strongly connected
components), and reports imports of missing files. `dot`/`json` carry the full
graph; render with `dot -Tsvg grafo.dot -o grafo.svg`.

`impact` inverts the graph: direct dependents, transitive closure with depth, and
a breakdown by top-level directory. `doctor` scores cycles, unresolved imports,
parse errors, orphans, fan-in, and duplicate names. `changed` lists touched public
symbols and the files that need review. `wip` combines uncommitted changes with
markers in `.typ` files and the impact of each touched file; both need a git repo.

### Knowledge notes

Markdown notes with minimal frontmatter, anchored to `file:line`:

```bash
weft knowledge init
weft knowledge propose --file nota.md --target decisions/por-que-lib.md
weft knowledge list
weft knowledge show <id>
weft knowledge accept <id>
weft knowledge lint
```

`propose` stores the current snippet of each anchor and shows a diff if the note
already existed. `accept` writes the note to `.weft/knowledge/<target>`. `lint`
finds stale anchors by comparing the saved snippet with the current line. Notes
survive reindexing.

### Incremental review

```bash
weft review plan [--base R --head R | --commit R]   # JSON: id, digest, units, next commands
weft review unit <review-id>/<unit-id>              # bounded diff + symbols + dependents
weft review audit <review-id>/<audit-id>            # four audit domains
weft review check --review <id> --report <archivo|-> # coverage gate
```

`plan` derives units from changed `.typ` files and their real `@@` hunks; a unit
over 300 changed lines is marked `structured`. Audit ids:

- `removed_behavior` — deleted lines/rules/imports and deleted files.
- `contract_migration` — changed `let f(...)` signatures or removed functions
  (compares `git show <base>:archivo` with the current file using the parser).
- `test_matrix` — touched public symbols and whether `tests/`/`examples/` use them.
- `integration_gap` — changes with no consumers, affected entrypoints outside the
  plan, and non-`.typ` files outside the index.

`check` validates identity, digest, **one exact receipt per unit and per audit**
(disjoint domains), and unique finding ids. Without full coverage it refuses to
approve. Run all audits and units listed by `plan` before calling `check`.

## Workflows

**Before editing a `.typ` file**

1. Refresh the index: `$WEFT index .` (or `--full` if it looks stale).
2. Locate the target: `def`/`search --kind` for symbols, `outline` for structure.
3. Find consumers: `refs`, `callers`, `impact`, `graph` if the change is broad.
4. After editing, run `$WEFT changed` and `$WEFT doctor`.

**Reviewing a diff**

1. `$WEFT review plan` — read the id, digest, units and required audits.
2. `$WEFT review unit <id>/u1` for each unit.
3. `$WEFT review audit <id>/<domain>` for all four domains.
4. `$WEFT review check --review <id> --report reporte.json`; only then approve.

**Onboarding an unfamiliar Typst project**

`$WEFT stats` → `$WEFT files` → `$WEFT doctor` → `$WEFT graph` → `$WEFT outline`
for the central files. Use `typst-reference` for questions about the language
itself, not about this project's code.

**Recording a decision**

Write the note, `$WEFT knowledge propose --file ... --target ...`, review the
diff, `$WEFT knowledge accept <id>`. Later, `$WEFT knowledge lint` catches anchors
that drifted with the code.

## Gotchas

- Query commands require an index; if none exists, run `index` first. An old
  JSON-only index without `.weft/index.db` requires `index --full`.
- `search` and `outline` filters are case-insensitive substrings; `def` does an
  exact-ish match first and falls back to substring, so check all candidates.
- `search` truncates at 50 results — narrow with `--kind` rather than assuming
  there were only 50.
- `tree` reads the file directly and needs no index; every other query does.
- Symbol kinds are fixed; there is no class/struct/type indexing in `.typ`.
- Literal text inside document content is not indexed (see the README's
  pending items); use grep for that.
- Refs and impact depend on parsed imports; unresolved `@preview/...` packages
  are external nodes and cannot be followed.
- `wip` counts untracked files from `git status` as touched, while `changed` and
  `review plan` read `git diff`. In a repo where nothing is committed yet,
  `wip` can report every `.typ` file while `changed` reports zero — that is
  expected, not a stale index.
- `review plan` still emits a review id and the four required audits when there
  are no changes; `units` will be empty and the note says so. Check `changes`
  before planning actual work.
