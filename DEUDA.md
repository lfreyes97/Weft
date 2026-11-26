# Deuda técnica de Weft

Estado al 26 de noviembre de 2026 (`cargo test`: 21 de 21). Lo que se resuelve se
borra de aquí. Cada punto dice cómo comprobarlo.

## Pendiente

### Extracción de símbolos (`src/extract.rs`)

- **La desestructuración no se indexa.** En `#let (ancho, alto) = (1, 2)`,
  `let_binding` solo busca un `Ident` hijo directo del `LetBinding`; el patrón
  llega como `Destructuring` y no sale ningún símbolo. `weft def ancho` no lo
  encuentra.
- **Las funciones flecha cuentan como variables.** `#let flecha = (x) => x` se
  registra como `variable` (solo `#let f(x) = …` da `function`), así que
  `weft search --kind function` no la encuentra. Sus parámetros sí se indexan.
- **`line_col` es cuadrático por archivo.** Para cada símbolo y referencia recorre
  el texto desde el principio. Medido con `tw4.typ` (22 KB) repetido: hasta unos
  100 KB crece casi lineal (domina el arranque); de ahí en adelante, duplicar el
  tamaño cuadruplica el tiempo (175 KB 0,33 s; 350 KB 1,30 s; 700 KB 4,74 s). Sin
  efecto en InstatypstV2, donde el `.typ` más grande tiene 22 KB. Arreglo: calcular
  una vez los inicios de línea y buscar el offset con búsqueda binaria.

### Grafo y raíz del proyecto

- **La raíz del índice es la carpeta donde se corre `weft index`**, y desde ahí se
  resuelven los imports `/…` (`graph::resolve`). Typst los resuelve desde su
  `--root`; si no coinciden, los imports absolutos salen mal. Una opción `--root`
  en `weft index`, o leer `typst.toml`, lo haría explícito.
- **`ignore::WalkBuilder` respeta `.gitignore`.** Un `.typ` dentro de una carpeta
  ignorada no se indexa, y los imports hacia él aparecen sin resolver.

### Búsqueda

- **`refs` y `callers` buscan por nombre, sin ámbito.** `weft refs main` encuentra
  cualquier identificador `main`, sea una función o un parámetro. Es lo esperable de
  un índice sintáctico, pero la documentación no lo dice.

### Mantenimiento

- **`USAGE` está desactualizado** (`src/main.rs`): dice que `weft index`
  «construye/actualiza `.weft/index.json`»; el índice es `.weft/index.db` y el JSON
  es solo una exportación.
- **`fnv()` está dos veces**, en `src/review.rs` y `src/knowledge.rs`.
- **Sin tests:** `src/main.rs` (el parseo de argumentos) no tiene ninguno.

### Operación

- **El repositorio no tiene ni un commit.** Todo lo de abajo está sin versionar.

## Hecho el 26 de noviembre de 2026

Cada arreglo tiene su test, y cada test se probó contra el código anterior (falla
sin el arreglo).

- **Imports absolutos.** `graph::resolve` unía la carpeta del archivo con `"/…"`
  (`/src/core/parts.typ` desde `src/elements.typ` daba `src/src/core/parts.typ`).
  Ahora `/…` parte de la raíz del índice. Test: `ruta_absoluta_parte_de_la_raiz`.
- **Las notas de `knowledge` se perdían al cambiar la versión del índice.**
  `index::save` las leía con `db::open`, que exige la versión, y tomaba el fallo por
  «no hay notas». Ahora `db::knowledge_rescue` las lee sin exigirla; si no puede
  leerlas, `weft index` se detiene sin tocar nada. La base nueva se escribe en
  `index.db.tmp` y reemplaza a la vieja con un `rename` atómico. Tests:
  `las_notas_sobreviven_a_un_cambio_de_version`,
  `si_no_puede_leer_las_notas_no_toca_el_indice`.
- **`#import m: x` creaba una arista a un archivo inexistente `m`.** Ahora solo una
  cadena es una ruta; `m` cuenta como uso del módulo. Test:
  `importar_de_un_modulo_no_es_importar_un_archivo`.
- **`weft graph --root` exigía el id exacto del índice** (`./src/a.typ` fallaba).
  `graph::root_id` acepta `./…`, rutas absolutas y rutas relativas a la carpeta
  actual. Test: `la_raiz_se_lleva_al_id_del_indice`.
- **El grafo filtrado (`--root`) vaciaba `unresolved`.** Ahora conserva los imports
  rotos que caen dentro del recorte. Test:
  `el_subgrafo_conserva_sus_imports_sin_resolver`.
