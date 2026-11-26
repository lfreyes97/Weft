//! Modelo de datos del índice de Weft.

use serde::{Deserialize, Serialize};

/// Versión del formato. Cambiarla obliga a reindexar.
pub const INDEX_VERSION: u32 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SymbolKind {
    Function,
    Variable,
    Parameter,
    Label,
    Import,
    Heading,
}

impl SymbolKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Function => "function",
            Self::Variable => "variable",
            Self::Parameter => "parameter",
            Self::Label => "label",
            Self::Import => "import",
            Self::Heading => "heading",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "function" | "func" | "fn" => Some(Self::Function),
            "variable" | "var" | "let" => Some(Self::Variable),
            "parameter" | "param" => Some(Self::Parameter),
            "label" | "lbl" => Some(Self::Label),
            "import" | "imp" => Some(Self::Import),
            "heading" | "head" => Some(Self::Heading),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Symbol {
    pub name: String,
    pub kind: SymbolKind,
    pub file: String,
    pub line: usize,
    pub column: usize,
    pub signature: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RefKind {
    Call,
    Use,
    LabelRef,
    Import,
    Include,
}

impl RefKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Call => "call",
            Self::Use => "use",
            Self::LabelRef => "label-ref",
            Self::Import => "import",
            Self::Include => "include",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Reference {
    pub name: String,
    pub kind: RefKind,
    pub file: String,
    pub line: usize,
    pub column: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEntry {
    pub path: String,
    pub symbols: usize,
    pub references: usize,
    /// UNIX millis del último cambio; permite reparsear solo lo tocado.
    pub mtime: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Index {
    pub version: u32,
    pub root: String,
    pub files: Vec<FileEntry>,
    pub symbols: Vec<Symbol>,
    pub references: Vec<Reference>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NodeKind {
    File,
    Package,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphNode {
    pub id: String,
    pub kind: NodeKind,
    pub imports: usize,
    pub imported_by: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GraphEdge {
    pub from: String,
    pub to: String,
    pub kind: RefKind,
    pub line: usize,
    pub resolved: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Graph {
    pub nodes: Vec<GraphNode>,
    pub edges: Vec<GraphEdge>,
    pub unresolved: Vec<GraphEdge>,
    pub cycles: Vec<Vec<String>>,
}
