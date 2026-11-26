# Weft

Búsqueda de código para proyectos **Typst**. Prowl entiende Rust/JS/etc., pero
no `.typ`: Weft ocupa ese hueco usando el parser oficial de Typst en lugar de
regex.

## Uso

```bash
cargo build --release
./target/release/weft index /ruta/al/proyecto    # crea .weft/index.db (+ index.json)
./target/release/weft search portada             # símbolos por nombre/firma
./target/release/weft search --kind function cita
./target/release/weft def portada                # definiciones
./target/release/weft refs portada               # llamadas y usos
./target/release/weft outline src/carteles.typ   # estructura de un archivo
./target/release/weft files                      # archivos indexados
./target/release/weft stats                      # resumen
./target/release/weft tree archivo.typ           # debug del árbol sintáctico
./target/release/weft graph                      # grafo import/include (texto)
./target/release/weft graph --format dot > grafo.dot
./target/release/weft graph --format json > grafo.json
./target/release/weft impact src/lib.typ         # radio de impacto
./target/release/weft callers src/theme.typ      # quién importa / usa
./target/release/weft changed [BASE]             # git diff → qué revisar
./target/release/weft doctor                     # salud estructural (score)
./target/release/weft wip                        # cambios sin commitear + marcadores
```

`impact` invierte el grafo: dependientes directos, closure transitiva con
profundidad y desglose por directorio raíz. `callers` acepta un archivo o un
nombre de símbolo. `changed` cruza `git diff` con el índice y lista los símbolos
públicos tocados y los archivos que hay que revisar. `doctor` pontúa la salud
(ciclos, imports sin resolver, errores de parseo, huérfanos, fan-in y nombres
duplicados). `wip` combina `git status` con marcadores `TODO`/`FIXME`/`HACK`/`XXX`
en `.typ` y el impacto de cada archivo tocado.

`graph` resuelve las rutas relativas desde el directorio del archivo que
importa, marca los paquetes `@preview/...` como nodos externos, detecta ciclos
(componentes fuertemente conexas) y reporta imports a archivos inexistentes.
Los formatos `dot` y `json` contienen el grafo completo; `text` incluye un
resumen de fan-in/fan-out y el listado de todas las aristas. Se puede renderizar
con `dot -Tsvg grafo.dot -o grafo.svg`.


Los comandos de consulta cargan `.weft/index.db` del directorio actual o de
cualquier ancestro, así que se pueden ejecutar desde subcarpetas. El JSON se
mantiene como export legible junto a la base de datos.

## Base de datos

El índice vive en `.weft/index.db` (SQLite), con `rusqlite` compilado con
`bundled-full`. Esquema: `meta` (versión y raíz), `files`, `symbols`, `refs`,
índices por nombre/archivo y una tabla virtual **FTS5** (`fts_symbols`) para
búsqueda de texto con tokenización unicode. `search` usa FTS5 y cae a `LIKE`
para coincidencias parciales; `refs` y `stats` consultan la BD directamente.
`weft index` compara el mtime de cada `.typ` contra la tabla `files` y solo
reparsea los cambiados (`weft index --full` fuerza el repaseo completo); la BD
se reescribe en una transacción y las notas de knowledge se conservan. Si
aparece un índice JSON antiguo sin BD, Weft pide reindexar.

## Qué indexa

| Símbolo | Origen |
|---|---|
| `function` | `let f(a, b: 1) = ...` (incluye la firma con parámetros) |
| `variable` | `let x = ...` |
| `parameter` | parámetros de closures, incluidos los con valor por defecto |
| `label` | `<etiqueta>` |
| `import` | nombres importados (`import "x.typ": a, b as c`) |
| `heading` | encabezados `= ...` (estructura del documento) |

| Referencia | Origen |
|---|---|
| `call` | `#f(...)` |
| `use` | identificadores usados como valores |
| `label-ref` | `@etiqueta` |
| `import` / `include` | rutas de módulo |

Cada entrada lleva archivo relativo, línea y columna (1-based). El índice está
versionado en `meta`; si cambia el formato hay que reindexar.

## Implementación

- `src/extract.rs` recorre el árbol sin tipar de `typst_syntax::parse`. Los
  offsets byte se obtienen acumulando `node.len()` mientras se baja por los
  hijos: las hojas cubren todo el texto, así que no se usan spans internos.
- `src/index.rs` descubre `.typ` con `ignore` (respeta `.gitignore`).
- `src/db.rs` persiste en SQLite y consulta con FTS5; `src/index.rs` además
  exporta `.weft/index.json` para inspección sin `sqlite3`.
- `src/main.rs` es el CLI; no usa `clap` para mantener pocas dependencias.

Dependencias: `typst-syntax`, `ignore`, `serde`, `serde_json`, `rusqlite`.

## Knowledge

Notas Markdown con frontmatter mínimo, ancladas a `archivo:línea`:

```bash
weft knowledge init
weft knowledge propose --file nota.md --target decisions/por-que-lib.md
weft knowledge list
weft knowledge accept <id>
weft knowledge show <id>
weft knowledge lint
```

`propose` guarda el snippet actual de cada ancla y muestra el diff si la nota
ya existía; `accept` escribe la nota en `.weft/knowledge/<target>`; `lint`
detecta anclas obsoletas comparando el snippet guardado con la línea actual.
Las notas sobreviven a reindexados.

## Review

Revisión incremental del diff (versión pragmática, no el protocolo completo
de Prowl):

```bash
weft review plan                                   # JSON con id, digest, unidades y próximos comandos
weft review plan --commit abc123
weft review unit <review-id>/u1                    # diff acotado + símbolos + dependientes
weft review audit <review-id>/removed_behavior     # también contract_migration, test_matrix, integration_gap
weft review check --review <id> --report reporte.json
```

`plan` deriva las unidades de los `.typ` cambiados y sus hunks reales (`@@`),
marca `structured` si pasa de 300 líneas cambiadas y exige cuatro auditorías.
Cada `audit` devuelve targets con ids reales:

- `removed_behavior`: líneas/reglas/imports eliminados y archivos borrados.
- `contract_migration`: firmas de `let f(...)` cambiadas o funciones eliminadas
  (compara `git show <base>:archivo` con el archivo actual usando el parser).
- `test_matrix`: símbolos públicos tocados y si tienen refs en `tests/`/`examples/`.
- `integration_gap`: cambios sin consumidores, entrypoints afectados fuera del
  plan y archivos no `.typ` fuera del índice.

`check` valida identidad, digest, **un recibo exacto por unidad y por auditoría**
(dominios disjuntos) e ids de hallazgos únicos; sin cobertura completa no
permite `approve`.

## Pendiente

- Búsqueda por texto literal dentro de contenido (no solo símbolos).
- Búsqueda vectorial (fuera de alcance por diseño).
