//! Code graph — static Rust call/import graph over a source tree.
//!
//! The flat `code_memory` store knows entries, not relations. This module
//! builds the actual graph: which symbol calls which, which module imports
//! which, and where the dependency cycles are.
//!
//! - Extractor: a hand-written lexer + token scanner (no `syn` dependency,
//!   zero cost, zero new crates). It strips comments/strings, then reads
//!   `mod` / `use` / `fn` / `struct` / `enum` / `trait` / `impl` items and
//!   call sites (`name(`, `path::name(`, `recv.method(`). It is an
//!   approximation, not a compiler: macros are skipped, method calls cannot
//!   be resolved to a definition without types, and same-named symbols in
//!   different modules resolve same-module first, then same-file, then
//!   globally unique.
//! - Graph store: nodes (File / Module / Symbol) + weighted edges
//!   (Defines / Imports / Calls / DependsOn), persisted next to
//!   `code_memory.bin` as `code_graph.bin` (magic `CGPH`, bincode payload),
//!   modelled on `thought_graph.rs`.
//! - Queries: callers of X, callees of X, module A→B dependencies,
//!   circular-dependency detection (DFS over the module DependsOn graph).
//! - Incremental indexing: per-file BLAKE3 content hashes are stored with
//!   the graph; a re-index only re-parses files whose hash changed (or
//!   which are new), and drops the nodes/edges of deleted files.

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Graph file next to `code_memory.bin`.
pub const CODE_GRAPH_FILE: &str = "code_graph.bin";
const MAGIC: &[u8; 4] = b"CGPH";
/// Bumped when the extractor semantics change (v2: `crate::` prefix
/// stripping, glob-import module, Some/Ok/Err/None exclusion), so a graph
/// built by the old extractor is discarded instead of silently reused.
const FORMAT_VERSION: u32 = 2;
/// Unresolved call target (no node yet).
pub const UNRESOLVED: u32 = u32::MAX;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CodeNodeKind {
    File,
    Module,
    Symbol,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CodeSymbolKind {
    Function,
    Method,
    Type,
    Trait,
    Const,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum CodeEdgeKind {
    /// File defines a module, module defines a symbol.
    Defines,
    /// Module imports another module (`use`).
    Imports,
    /// A symbol calls another symbol.
    Calls,
    /// Module depends on another module (derived from Imports + cross-module Calls).
    DependsOn,
}

/// One graph node.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CodeNode {
    pub id: u32,
    pub kind: CodeNodeKind,
    pub symbol_kind: Option<CodeSymbolKind>,
    /// Symbol / module name (last segment, e.g. `rank_candidates`).
    pub name: String,
    /// Source file, relative to the indexed root (e.g. `src/reader.rs`).
    pub file: String,
    /// Dotted module path (e.g. `reader`, `commands::cognitive`).
    pub module: String,
    pub line: u32,
    /// True for symbols/modules referenced but not defined in the tree
    /// (std, external crates, unresolved method names).
    pub external: bool,
}

/// One weighted directed edge.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct CodeEdge {
    pub from: u32,
    pub to: u32,
    pub kind: CodeEdgeKind,
    /// Number of contributing occurrences (call sites / imports).
    pub weight: u32,
    /// Callee textual name, for Calls edges (re-resolution after reindex).
    pub to_name: String,
}

/// Serializable graph payload.
///
/// The graph itself (nodes/edges) is rebuilt from the per-file extracts on
/// every load and every reindex, so it is always a deterministic function of
/// the current extracts. Only the extracts + content hashes are persisted:
/// that is what makes reindexing incremental (only changed files are
/// re-parsed) without ever losing a cross-file edge when one file changes.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct CodeGraphData {
    version: u32,
    /// File path (relative to the indexed root) -> content hash + extract.
    files: HashMap<String, FileState>,
    next_id: u32,
}

/// One indexed file's durable state: content hash + extraction.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct FileState {
    hash: [u8; 32],
    extract: FileExtract,
}

/// The code graph: nodes + edges rebuilt from the persisted extracts,
/// plus incremental file state.
#[derive(Clone, Debug, Default)]
pub struct CodeGraph {
    data: CodeGraphData,
    nodes: Vec<CodeNode>,
    edges: Vec<CodeEdge>,
    /// Index for name resolution: (module, name) -> node id (defined only).
    by_module_name: HashMap<(String, String), u32>,
    /// Name -> node ids (defined only), for global-unique fallback.
    by_name: HashMap<String, Vec<u32>>,
}

impl CodeGraph {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn load_or_init(output_dir: &Path) -> Self {
        let path = output_dir.join(CODE_GRAPH_FILE);
        let Ok(bytes) = std::fs::read(&path) else {
            return Self::new();
        };
        if bytes.len() < 8 || &bytes[0..4] != MAGIC {
            return Self::new();
        }
        let version = u32::from_le_bytes(bytes[4..8].try_into().unwrap_or([0; 4]));
        if version != FORMAT_VERSION {
            return Self::new();
        }
        match bincode::deserialize::<CodeGraphData>(&bytes[8..]) {
            Ok(data) => {
                let mut graph = Self {
                    data,
                    nodes: Vec::new(),
                    edges: Vec::new(),
                    by_module_name: HashMap::new(),
                    by_name: HashMap::new(),
                };
                graph.rebuild_from_extracts();
                graph
            }
            Err(_) => Self::new(),
        }
    }

    pub fn save(&self, output_dir: &Path) -> Result<(), String> {
        let path = output_dir.join(CODE_GRAPH_FILE);
        let mut data = self.data.clone();
        data.version = FORMAT_VERSION;
        let encoded =
            bincode::serialize(&data).map_err(|e| format!("serialize code graph: {e}"))?;
        let mut buf = Vec::with_capacity(8 + encoded.len());
        buf.extend_from_slice(MAGIC);
        buf.extend_from_slice(&FORMAT_VERSION.to_le_bytes());
        buf.extend_from_slice(&encoded);
        let tmp = path.with_extension("bin.tmp");
        std::fs::write(&tmp, &buf).map_err(|e| format!("write code_graph.bin: {e}"))?;
        std::fs::rename(&tmp, &path).map_err(|e| format!("rename code_graph.bin: {e}"))?;
        Ok(())
    }

    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    pub fn edge_count(&self) -> usize {
        self.edges.len()
    }

    pub fn file_count(&self) -> usize {
        self.data.files.len()
    }

    pub fn nodes(&self) -> &[CodeNode] {
        &self.nodes
    }

    pub fn edges(&self) -> &[CodeEdge] {
        &self.edges
    }

    fn rebuild_indexes(&mut self) {
        self.by_module_name.clear();
        self.by_name.clear();
        for node in &self.nodes {
            if node.external || node.kind != CodeNodeKind::Symbol {
                continue;
            }
            self.by_module_name
                .insert((node.module.clone(), node.name.clone()), node.id);
            self.by_name
                .entry(node.name.clone())
                .or_default()
                .push(node.id);
        }
    }

    fn alloc_id(&mut self) -> u32 {
        let id = self.data.next_id;
        self.data.next_id += 1;
        id
    }

    fn node_by_id(&self, id: u32) -> Option<&CodeNode> {
        self.nodes.iter().find(|n| n.id == id)
    }

    fn find_or_create_module(&mut self, module: &str, file: &str, external: bool) -> u32 {
        if let Some(node) = self.nodes.iter().find(|n| {
            n.kind == CodeNodeKind::Module && n.module == module && n.external == external
        }) {
            return node.id;
        }
        let id = self.alloc_id();
        let name = module.rsplit("::").next().unwrap_or(module).to_string();
        self.nodes.push(CodeNode {
            id,
            kind: CodeNodeKind::Module,
            symbol_kind: None,
            name,
            file: file.to_string(),
            module: module.to_string(),
            line: 0,
            external,
        });
        id
    }

    fn find_or_create_file(&mut self, file: &str) -> u32 {
        if let Some(node) = self
            .nodes
            .iter()
            .find(|n| n.kind == CodeNodeKind::File && n.file == file)
        {
            return node.id;
        }
        let id = self.alloc_id();
        self.nodes.push(CodeNode {
            id,
            kind: CodeNodeKind::File,
            symbol_kind: None,
            name: file.to_string(),
            file: file.to_string(),
            module: String::new(),
            line: 0,
            external: false,
        });
        id
    }

    fn add_edge(&mut self, from: u32, to: u32, kind: CodeEdgeKind, to_name: &str) {
        if let Some(edge) = self
            .edges
            .iter_mut()
            .find(|e| e.from == from && e.to == to && e.kind == kind)
        {
            edge.weight += 1;
            return;
        }
        self.edges.push(CodeEdge {
            from,
            to,
            kind,
            weight: 1,
            to_name: to_name.to_string(),
        });
    }

    /// Rebuild nodes + edges from scratch from the persisted extracts.
    /// Deterministic (files in sorted order), so a reindex can never leave
    /// a stale cross-file edge behind when one file changes.
    fn rebuild_from_extracts(&mut self) {
        self.nodes.clear();
        self.edges.clear();
        self.data.next_id = 0;
        let mut files: Vec<(String, FileExtract)> = self
            .data
            .files
            .iter()
            .map(|(f, state)| (f.clone(), state.extract.clone()))
            .collect();
        files.sort_by(|a, b| a.0.cmp(&b.0));
        for (file, extract) in files {
            self.merge_file(&file, extract);
        }
        self.finalize();
    }

    /// Merge one file's extraction into the graph.
    fn merge_file(&mut self, file: &str, extract: FileExtract) {
        let file_id = self.find_or_create_file(file);
        // Module nodes for every module the file declares.
        let mut module_ids: HashMap<String, u32> = HashMap::new();
        for module in &extract.modules {
            let id = self.find_or_create_module(module, file, false);
            module_ids.insert(module.clone(), id);
            self.add_edge(file_id, id, CodeEdgeKind::Defines, module);
        }
        // Symbol nodes.
        let mut symbol_ids: HashMap<String, u32> = HashMap::new();
        for def in &extract.definitions {
            let id = self.alloc_id();
            self.nodes.push(CodeNode {
                id,
                kind: CodeNodeKind::Symbol,
                symbol_kind: Some(def.kind),
                name: def.name.clone(),
                file: file.to_string(),
                module: def.module.clone(),
                line: def.line,
                external: false,
            });
            symbol_ids.insert(def.name.clone(), id);
            if let Some(module_id) = module_ids.get(&def.module) {
                self.add_edge(*module_id, id, CodeEdgeKind::Defines, &def.name);
            }
        }
        self.rebuild_indexes();
        // Import edges (module -> module).
        for import in &extract.imports {
            let from_module = import.from_module.clone();
            let from_id = module_ids
                .get(&from_module)
                .copied()
                .unwrap_or_else(|| self.find_or_create_module(&from_module, file, false));
            let target_is_defined = self.nodes.iter().any(|n| {
                n.kind == CodeNodeKind::Module && n.module == import.target && !n.external
            });
            let to_id = if target_is_defined {
                self.find_or_create_module(&import.target, file, false)
            } else {
                self.find_or_create_module(&import.target, file, true)
            };
            self.add_edge(from_id, to_id, CodeEdgeKind::Imports, &import.target);
        }
        // Call edges (resolved later in finalize; keep raw callee text).
        for call in &extract.calls {
            if let Some(&from_id) = symbol_ids.get(&call.from_fn) {
                self.edges.push(CodeEdge {
                    from: from_id,
                    to: UNRESOLVED,
                    kind: CodeEdgeKind::Calls,
                    weight: 1,
                    to_name: call.callee.clone(),
                });
            }
        }
    }

    /// Resolve every Calls edge to a defined symbol when possible, else to
    /// a deduplicated external symbol node. Then prune orphan external
    /// nodes and re-derive DependsOn edges from Imports + cross-module Calls.
    fn finalize(&mut self) {
        // Resolve calls.
        let mut external_ids: HashMap<String, u32> = HashMap::new();
        for node in &self.nodes {
            if node.external && node.kind == CodeNodeKind::Symbol {
                external_ids.insert(node.name.clone(), node.id);
            }
        }
        let mut to_create: Vec<String> = Vec::new();
        for idx in 0..self.edges.len() {
            if self.edges[idx].kind != CodeEdgeKind::Calls {
                continue;
            }
            let (from_id, callee) = (self.edges[idx].from, self.edges[idx].to_name.clone());
            let from = match self.node_by_id(from_id) {
                Some(n) => n.clone(),
                None => continue,
            };
            let resolved = self.resolve_callee(&from, &callee);
            match resolved {
                Some(id) => self.edges[idx].to = id,
                None => {
                    if let Some(&id) = external_ids.get(&callee) {
                        self.edges[idx].to = id;
                    } else {
                        to_create.push(callee);
                    }
                }
            }
        }
        for name in to_create {
            if external_ids.contains_key(&name) {
                continue;
            }
            let id = self.alloc_id();
            self.nodes.push(CodeNode {
                id,
                kind: CodeNodeKind::Symbol,
                symbol_kind: None,
                name: name.clone(),
                file: String::new(),
                module: String::new(),
                line: 0,
                external: true,
            });
            external_ids.insert(name, id);
        }
        // Second pass: point the still-unresolved edges at the new externals.
        for idx in 0..self.edges.len() {
            if self.edges[idx].kind == CodeEdgeKind::Calls && self.edges[idx].to == UNRESOLVED {
                if let Some(&id) = external_ids.get(&self.edges[idx].to_name.clone()) {
                    self.edges[idx].to = id;
                }
            }
        }
        // Drop calls that still point nowhere (caller vanished mid-reindex).
        let node_ids: HashSet<u32> = self.nodes.iter().map(|n| n.id).collect();
        self.edges.retain(|e| {
            !(e.kind == CodeEdgeKind::Calls
                && (e.to == UNRESOLVED || !node_ids.contains(&e.from) || !node_ids.contains(&e.to)))
        });
        // Re-derive DependsOn from scratch.
        self.edges.retain(|e| e.kind != CodeEdgeKind::DependsOn);
        let mut deps: HashMap<(u32, u32), u32> = HashMap::new();
        for edge in self.edges.clone() {
            match edge.kind {
                CodeEdgeKind::Imports => {
                    *deps.entry((edge.from, edge.to)).or_default() += edge.weight;
                }
                CodeEdgeKind::Calls => {
                    let from = self.node_by_id(edge.from).cloned();
                    let to = self.node_by_id(edge.to).cloned();
                    let (Some(from), Some(to)) = (from, to) else {
                        continue;
                    };
                    if from.module.is_empty() || to.module.is_empty() || from.module == to.module {
                        continue;
                    }
                    let from_mod = self.find_or_create_module(&from.module, &from.file, false);
                    let to_mod = if to.external {
                        self.find_or_create_module(&to.module, "", true)
                    } else {
                        self.find_or_create_module(&to.module, &to.file, false)
                    };
                    *deps.entry((from_mod, to_mod)).or_default() += edge.weight;
                }
                _ => {}
            }
        }
        for ((from, to), weight) in deps {
            self.edges.push(CodeEdge {
                from,
                to,
                kind: CodeEdgeKind::DependsOn,
                weight,
                to_name: String::new(),
            });
        }
        // Prune external nodes with no incoming edge of any kind.
        let referenced: HashSet<u32> = self.edges.iter().map(|e| e.to).collect();
        self.nodes
            .retain(|n| !n.external || referenced.contains(&n.id));
        self.rebuild_indexes();
    }

    /// Resolve a callee name from a caller's context: same module first,
    /// then same file, then globally unique name. Qualified `a::b::name`
    /// paths match module + name. Method calls (`recv.method`) never resolve
    /// to a definition — without types, a method name is ambiguous.
    fn resolve_callee(&self, from: &CodeNode, callee: &str) -> Option<u32> {
        if callee.contains('.') {
            // Method call: do not guess a definition.
            return None;
        }
        // `crate::reader::find` and `reader::find` name the same symbol:
        // the `crate::` prefix is only a spelling of the crate root.
        let callee = callee.strip_prefix("crate::").unwrap_or(callee);
        if let Some((module, name)) = callee.rsplit_once("::") {
            if let Some(&id) = self
                .by_module_name
                .get(&(module.to_string(), name.to_string()))
            {
                return Some(id);
            }
            // Suffix match either way: `reader::find` may be written as
            // `crate::reader::find`, and `x::find` may abbreviate a longer
            // module path.
            let candidates = self.by_name.get(name).cloned().unwrap_or_default();
            for id in candidates {
                if let Some(node) = self.node_by_id(id) {
                    if node.module.ends_with(module) || module.ends_with(&node.module) {
                        return Some(id);
                    }
                }
            }
            return None;
        }
        if let Some(&id) = self
            .by_module_name
            .get(&(from.module.clone(), callee.to_string()))
        {
            return Some(id);
        }
        let same_file: Vec<u32> = self
            .nodes
            .iter()
            .filter(|n| {
                !n.external
                    && n.kind == CodeNodeKind::Symbol
                    && n.name == callee
                    && n.file == from.file
            })
            .map(|n| n.id)
            .collect();
        if same_file.len() == 1 {
            return Some(same_file[0]);
        }
        let global = self.by_name.get(callee).cloned().unwrap_or_default();
        if global.len() == 1 {
            return Some(global[0]);
        }
        None
    }

    /// Index a Rust source tree (directory or single `.rs` file), incrementally.
    /// Returns (files parsed, files skipped as unchanged, files dropped).
    pub fn index_path(&mut self, root: &Path) -> Result<(usize, usize, usize), String> {
        let mut files = Vec::new();
        collect_rs_files(root, &mut files)?;
        files.sort();
        let root_str = root.to_string_lossy().to_string();
        let mut parsed = 0usize;
        let mut skipped = 0usize;
        let mut seen: HashSet<String> = HashSet::new();
        for path in &files {
            let rel = path
                .to_string_lossy()
                .strip_prefix(&root_str)
                .unwrap_or(&path.to_string_lossy())
                .trim_start_matches(['/', '\\'])
                .to_string();
            let rel = if rel.is_empty() {
                path.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .to_string()
            } else {
                rel
            };
            seen.insert(rel.clone());
            let source = std::fs::read_to_string(path)
                .map_err(|e| format!("read {}: {}", path.display(), e))?;
            let hash = blake3::hash(source.as_bytes());
            if self.data.files.get(&rel).map(|st| st.hash) == Some(*hash.as_bytes()) {
                skipped += 1;
                continue;
            }
            let extract = extract_file(&rel, &source);
            self.data.files.insert(
                rel,
                FileState {
                    hash: *hash.as_bytes(),
                    extract,
                },
            );
            parsed += 1;
        }
        // Drop files that vanished from the tree.
        let known: Vec<String> = self.data.files.keys().cloned().collect();
        let mut dropped = 0usize;
        for file in known {
            if !seen.contains(&file) {
                self.data.files.remove(&file);
                dropped += 1;
            }
        }
        self.rebuild_from_extracts();
        Ok((parsed, skipped, dropped))
    }

    // ─── Queries ────────────────────────────────────────

    fn symbol_nodes_named(&self, name: &str) -> Vec<&CodeNode> {
        self.nodes
            .iter()
            .filter(|n| n.kind == CodeNodeKind::Symbol && n.name == name)
            .collect()
    }

    /// Who calls X: (caller symbol, weight) pairs.
    pub fn callers_of(&self, name: &str) -> Vec<(CodeNode, u32)> {
        let targets: HashSet<u32> = self.symbol_nodes_named(name).iter().map(|n| n.id).collect();
        let mut out: HashMap<u32, u32> = HashMap::new();
        for edge in &self.edges {
            if edge.kind == CodeEdgeKind::Calls && targets.contains(&edge.to) {
                *out.entry(edge.from).or_default() += edge.weight;
            }
        }
        let mut result: Vec<(CodeNode, u32)> = out
            .into_iter()
            .filter_map(|(id, w)| self.node_by_id(id).map(|n| (n.clone(), w)))
            .collect();
        result.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.name.cmp(&b.0.name)));
        result
    }

    /// What X calls: (callee symbol, weight) pairs.
    pub fn callees_of(&self, name: &str) -> Vec<(CodeNode, u32)> {
        let sources: HashSet<u32> = self.symbol_nodes_named(name).iter().map(|n| n.id).collect();
        let mut out: HashMap<u32, u32> = HashMap::new();
        for edge in &self.edges {
            if edge.kind == CodeEdgeKind::Calls && sources.contains(&edge.from) {
                *out.entry(edge.to).or_default() += edge.weight;
            }
        }
        let mut result: Vec<(CodeNode, u32)> = out
            .into_iter()
            .filter_map(|(id, w)| self.node_by_id(id).map(|n| (n.clone(), w)))
            .collect();
        result.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.name.cmp(&b.0.name)));
        result
    }

    /// Module dependencies of `module`: (dependency module, weight) pairs.
    pub fn module_dependencies(&self, module: &str) -> Vec<(CodeNode, u32)> {
        let from_ids: HashSet<u32> = self
            .nodes
            .iter()
            .filter(|n| n.kind == CodeNodeKind::Module && (n.module == module || n.name == module))
            .map(|n| n.id)
            .collect();
        let mut out: HashMap<u32, u32> = HashMap::new();
        for edge in &self.edges {
            if edge.kind == CodeEdgeKind::DependsOn && from_ids.contains(&edge.from) {
                *out.entry(edge.to).or_default() += edge.weight;
            }
        }
        let mut result: Vec<(CodeNode, u32)> = out
            .into_iter()
            .filter_map(|(id, w)| self.node_by_id(id).map(|n| (n.clone(), w)))
            .collect();
        result.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.module.cmp(&b.0.module)));
        result
    }

    /// Circular module dependencies: each cycle is a list of module names
    /// in dependency order (A→B→…→A).
    pub fn find_cycles(&self) -> Vec<Vec<String>> {
        let mut graph: HashMap<u32, Vec<u32>> = HashMap::new();
        for edge in &self.edges {
            if edge.kind == CodeEdgeKind::DependsOn {
                graph.entry(edge.from).or_default().push(edge.to);
            }
        }
        let mut color: HashMap<u32, u8> = HashMap::new(); // 0=white 1=gray 2=black
        let mut stack: Vec<u32> = Vec::new();
        let mut cycles: Vec<Vec<String>> = Vec::new();
        let mut seen_cycle: HashSet<Vec<u32>> = HashSet::new();
        // Iterative DFS from every module node.
        let module_ids: Vec<u32> = self
            .nodes
            .iter()
            .filter(|n| n.kind == CodeNodeKind::Module)
            .map(|n| n.id)
            .collect();
        for start in module_ids {
            if color.get(&start).copied().unwrap_or(0) != 0 {
                continue;
            }
            // Explicit stack of (node, next-neighbor-index).
            let mut dfs: Vec<(u32, usize)> = vec![(start, 0)];
            color.insert(start, 1);
            stack.push(start);
            while let Some((node, idx)) = dfs.pop() {
                let neighbors = graph.get(&node).cloned().unwrap_or_default();
                if idx < neighbors.len() {
                    dfs.push((node, idx + 1));
                    let next = neighbors[idx];
                    match color.get(&next).copied().unwrap_or(0) {
                        0 => {
                            color.insert(next, 1);
                            stack.push(next);
                            dfs.push((next, 0));
                        }
                        1 => {
                            // Back edge: a cycle from `next` around the stack.
                            if let Some(pos) = stack.iter().position(|&n| n == next) {
                                let mut cycle: Vec<u32> = stack[pos..].to_vec();
                                cycle.push(next);
                                let key = cycle.clone();
                                if seen_cycle.insert(key) {
                                    let names: Vec<String> = cycle
                                        .iter()
                                        .filter_map(|id| self.node_by_id(*id))
                                        .map(|n| {
                                            if n.module.is_empty() {
                                                n.name.clone()
                                            } else {
                                                n.module.clone()
                                            }
                                        })
                                        .collect();
                                    cycles.push(names);
                                }
                            }
                        }
                        _ => {}
                    }
                } else {
                    color.insert(node, 2);
                    stack.pop();
                }
            }
        }
        cycles.sort();
        cycles
    }

    pub fn stats(&self) -> (usize, usize, usize, usize) {
        let symbols = self
            .nodes
            .iter()
            .filter(|n| n.kind == CodeNodeKind::Symbol)
            .count();
        let modules = self
            .nodes
            .iter()
            .filter(|n| n.kind == CodeNodeKind::Module)
            .count();
        (self.nodes.len(), self.edges.len(), symbols, modules)
    }
}

fn collect_rs_files(root: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    if root.is_file() {
        if root.extension().is_some_and(|e| e == "rs") {
            out.push(root.to_path_buf());
        }
        return Ok(());
    }
    if !root.is_dir() {
        return Err(format!("not a file or directory: {}", root.display()));
    }
    let mut entries: Vec<PathBuf> = std::fs::read_dir(root)
        .map_err(|e| format!("read dir {}: {}", root.display(), e))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    entries.sort();
    for path in entries {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_string();
        if name == "target" || name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            collect_rs_files(&path, out)?;
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
    Ok(())
}

// ─── Extractor ──────────────────────────────────────────

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Definition {
    name: String,
    module: String,
    kind: CodeSymbolKind,
    line: u32,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Import {
    from_module: String,
    target: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Call {
    from_fn: String,
    callee: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct FileExtract {
    modules: Vec<String>,
    definitions: Vec<Definition>,
    imports: Vec<Import>,
    calls: Vec<Call>,
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    Ident(String),
    Punct(char),
}

/// Strip comments, string/char literals and attributes, keeping newlines
/// and byte positions so line numbers stay correct. Everything else is
/// passed through as tokens.
fn tokenize(source: &str) -> Vec<(Token, u32)> {
    let bytes = source.as_bytes();
    let mut tokens: Vec<(Token, u32)> = Vec::new();
    let mut i = 0usize;
    // Strip state is handled inline; `clean` holds the de-littered text.
    let mut clean: Vec<u8> = Vec::with_capacity(bytes.len());
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\n' {
            clean.push(b'\n');
            i += 1;
            continue;
        }
        // Line comment.
        if b == b'/' && bytes.get(i + 1) == Some(&b'/') {
            while i < bytes.len() && bytes[i] != b'\n' {
                clean.push(b' ');
                i += 1;
            }
            continue;
        }
        // Block comment (nested).
        if b == b'/' && bytes.get(i + 1) == Some(&b'*') {
            let mut depth = 1usize;
            clean.push(b' ');
            clean.push(b' ');
            i += 2;
            while i < bytes.len() && depth > 0 {
                if bytes[i] == b'\n' {
                    clean.push(b'\n');
                    i += 1;
                } else if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'*') {
                    depth += 1;
                    clean.push(b' ');
                    clean.push(b' ');
                    i += 2;
                } else if bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/') {
                    depth -= 1;
                    clean.push(b' ');
                    clean.push(b' ');
                    i += 2;
                } else {
                    clean.push(b' ');
                    i += 1;
                }
            }
            continue;
        }
        // Raw string r"..." / r#"..."# / r##"..."##.
        if b == b'r' && matches!(bytes.get(i + 1), Some(b'"') | Some(b'#')) {
            let mut j = i + 1;
            let mut hashes = 0usize;
            while bytes.get(j) == Some(&b'#') {
                hashes += 1;
                j += 1;
            }
            if bytes.get(j) == Some(&b'"') {
                clean.push(b' ');
                i += 1;
                while i < j + 1 {
                    clean.push(b' ');
                    i += 1;
                }
                while i < bytes.len() {
                    if bytes[i] == b'\n' {
                        clean.push(b'\n');
                        i += 1;
                        continue;
                    }
                    if bytes[i] == b'"' {
                        let mut k = i + 1;
                        let mut ok = true;
                        for _ in 0..hashes {
                            if bytes.get(k) != Some(&b'#') {
                                ok = false;
                                break;
                            }
                            k += 1;
                        }
                        if ok {
                            while i < k {
                                clean.push(b' ');
                                i += 1;
                            }
                            break;
                        }
                    }
                    clean.push(b' ');
                    i += 1;
                }
                continue;
            }
        }
        // Ordinary / byte string "..." / b"...".
        if b == b'"' || (b == b'b' && bytes.get(i + 1) == Some(&b'"')) {
            let start = if b == b'b' { i + 1 } else { i };
            clean.push(b' ');
            if b == b'b' {
                clean.push(b' ');
            }
            i = start + 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' {
                    clean.push(b' ');
                    i += 1;
                    if i < bytes.len() {
                        if bytes[i] == b'\n' {
                            clean.push(b'\n');
                        } else {
                            clean.push(b' ');
                        }
                        i += 1;
                    }
                    continue;
                }
                if bytes[i] == b'"' {
                    clean.push(b' ');
                    i += 1;
                    break;
                }
                if bytes[i] == b'\n' {
                    clean.push(b'\n');
                    i += 1;
                    continue;
                }
                clean.push(b' ');
                i += 1;
            }
            continue;
        }
        // Char literal 'x' / '\n' / lifetime 'a (not a literal).
        if b == b'\'' {
            let next = bytes.get(i + 1).copied();
            let after = bytes.get(i + 2).copied();
            let is_char = matches!(next, Some(b'\\'))
                || matches!((next, after), (Some(c), Some(b'\'')) if c != b'\'');
            if is_char {
                clean.push(b' ');
                i += 1;
                while i < bytes.len() && bytes[i] != b'\'' {
                    if bytes[i] == b'\\' {
                        clean.push(b' ');
                        i += 1;
                    }
                    if i < bytes.len() {
                        if bytes[i] == b'\n' {
                            clean.push(b'\n');
                        } else {
                            clean.push(b' ');
                        }
                        i += 1;
                    }
                }
                if i < bytes.len() {
                    clean.push(b' ');
                    i += 1;
                }
                continue;
            }
        }
        clean.push(b);
        i += 1;
    }
    // Tokenize the cleaned text.
    let text = String::from_utf8_lossy(&clean);
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0usize;
    let mut line = 1u32;
    while i < chars.len() {
        let c = chars[i];
        if c == '\n' {
            line += 1;
            i += 1;
            continue;
        }
        if c.is_whitespace() {
            i += 1;
            continue;
        }
        if c.is_ascii_alphabetic() || c == '_' {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let word: String = chars[start..i].iter().collect();
            tokens.push((Token::Ident(word), line));
            continue;
        }
        // Attribute #[...]: skip the whole bracket group.
        if c == '#' && chars.get(i + 1) == Some(&'[') {
            let mut depth = 0i32;
            while i < chars.len() {
                match chars[i] {
                    '[' => depth += 1,
                    ']' => {
                        depth -= 1;
                        if depth == 0 {
                            i += 1;
                            break;
                        }
                    }
                    '\n' => line += 1,
                    _ => {}
                }
                i += 1;
            }
            continue;
        }
        tokens.push((Token::Punct(c), line));
        i += 1;
    }
    tokens
}

const KEYWORDS: &[&str] = &[
    "if",
    "else",
    "for",
    "while",
    "loop",
    "match",
    "return",
    "break",
    "continue",
    "in",
    "where",
    "let",
    "mut",
    "ref",
    "move",
    "const",
    "static",
    "pub",
    "use",
    "mod",
    "fn",
    "struct",
    "enum",
    "trait",
    "impl",
    "type",
    "as",
    "crate",
    "self",
    "super",
    "Self",
    "true",
    "false",
    "unsafe",
    "async",
    "await",
    "dyn",
    "extern",
    "box",
    "yield",
    "try",
    "macro_rules",
];

/// Extract modules, definitions, imports and calls from one file.
/// `rel_path` is the file path relative to the indexed root.
fn extract_file(rel_path: &str, source: &str) -> FileExtract {
    let tokens = tokenize(source);
    let mut out = FileExtract::default();
    // Base module from the file path: src/reader.rs -> reader,
    // src/commands/cognitive.rs -> commands::cognitive.
    let base_module = {
        let mut p = rel_path.replace('\\', "/");
        for prefix in ["src/", "crates/"] {
            if let Some(rest) = p.strip_prefix(prefix) {
                p = rest.to_string();
                break;
            }
        }
        if let Some(stripped) = p.strip_suffix(".rs") {
            p = stripped.to_string();
        }
        if p == "lib" || p == "main" || p == "mod" {
            String::new()
        } else {
            p.replace('/', "::")
        }
    };
    let mut current_module = base_module.clone();
    if !current_module.is_empty() {
        out.modules.push(current_module.clone());
    }
    // Scope stack: each `{` pushes (depth before the brace, module active
    // before it), so the matching `}` restores the enclosing module.
    // A `mod name {` sets `pending_module`; the `{` handler applies it
    // AFTER pushing the enclosing module, otherwise the new module would
    // be pushed as its own enclosing scope.
    let mut scope_stack: Vec<(usize, String)> = Vec::new();
    let mut pending_module: Option<String> = None;
    // Function body tracking: (brace depth at entry, fn name).
    let mut fn_stack: Vec<(usize, String)> = Vec::new();
    let mut brace_depth: usize = 0;
    // Pending `impl` target: the type name after `impl`.
    let mut impl_target: Option<String> = None;
    let mut impl_brace_depth: Option<usize> = None;
    let mut i = 0usize;
    let n = tokens.len();
    let tok = |i: usize| -> Option<&Token> { tokens.get(i).map(|(t, _)| t) };
    let line_of = |i: usize| -> u32 { tokens.get(i).map(|(_, l)| *l).unwrap_or(0) };

    while i < n {
        let Some(Token::Ident(word)) = tok(i).cloned() else {
            match tok(i) {
                Some(Token::Punct('{')) => {
                    scope_stack.push((brace_depth, current_module.clone()));
                    if let Some(next) = pending_module.take() {
                        current_module = next;
                    }
                    brace_depth += 1;
                }
                Some(Token::Punct('}')) => {
                    brace_depth = brace_depth.saturating_sub(1);
                    while let Some((depth, _)) = scope_stack.last() {
                        if *depth > brace_depth {
                            scope_stack.pop();
                        } else {
                            break;
                        }
                    }
                    if let Some((depth, prev)) = scope_stack.pop() {
                        debug_assert_eq!(depth, brace_depth);
                        current_module = prev;
                    }
                    while let Some((depth, _)) = fn_stack.last() {
                        if brace_depth < *depth {
                            fn_stack.pop();
                        } else {
                            break;
                        }
                    }
                    if let Some(d) = impl_brace_depth {
                        if brace_depth < d {
                            impl_brace_depth = None;
                            impl_target = None;
                        }
                    }
                }
                _ => {}
            }
            i += 1;
            continue;
        };
        match word.as_str() {
            "mod" => {
                // mod name;  |  mod name {
                if let Some(Token::Ident(name)) = tok(i + 1) {
                    let name = name.clone();
                    if tok(i + 2) == Some(&Token::Punct('{')) {
                        let full = if current_module.is_empty() {
                            name.clone()
                        } else {
                            format!("{}::{}", current_module, name)
                        };
                        pending_module = Some(full.clone());
                        out.modules.push(full);
                    }
                    // `mod name;` declares a submodule in another file; it
                    // is not a node here — the file itself will be indexed.
                }
                i += 1;
            }
            "use" => {
                // Collect the path up to `;`, expanding `{a, b}` groups.
                let mut j = i + 1;
                let mut segments: Vec<String> = Vec::new();
                let mut group: Vec<String> = Vec::new();
                let mut in_group = false;
                let mut glob = false;
                while j < n {
                    match tok(j) {
                        Some(Token::Ident(s)) => {
                            if in_group {
                                group.push(s.clone());
                            } else {
                                segments.push(s.clone());
                            }
                            j += 1;
                        }
                        Some(Token::Punct(':')) => {
                            j += 1; // skip `:` of `::`
                            if tok(j) == Some(&Token::Punct(':')) {
                                j += 1;
                            }
                        }
                        Some(Token::Punct('{')) => {
                            in_group = true;
                            j += 1;
                        }
                        Some(Token::Punct('}')) => {
                            in_group = false;
                            j += 1;
                        }
                        Some(Token::Punct(',')) => {
                            j += 1;
                        }
                        Some(Token::Punct('*')) => {
                            glob = true;
                            j += 1;
                        }
                        Some(Token::Punct(';')) => break,
                        _ => {
                            j += 1;
                        }
                    }
                }
                // `use a::b::{c, d}` -> a::b::c, a::b::d; `use a::b` -> a::b.
                let mut targets: Vec<String> = Vec::new();
                if group.is_empty() {
                    if !segments.is_empty() {
                        targets.push(segments.join("::"));
                    }
                } else {
                    for g in &group {
                        let mut full = segments.clone();
                        full.push(g.clone());
                        targets.push(full.join("::"));
                    }
                }
                for target in targets {
                    // Normalise the leading segment: `crate::` is the crate
                    // root, `self::` is this module, `super::` is the
                    // parent module.
                    let target = match target.strip_prefix("crate::") {
                        Some(rest) => rest.to_string(),
                        None => target,
                    };
                    let target = match target.strip_prefix("self::") {
                        Some(rest) => {
                            if current_module.is_empty() {
                                rest.to_string()
                            } else {
                                format!("{}::{}", current_module, rest)
                            }
                        }
                        None => target,
                    };
                    let target = match target.strip_prefix("super::") {
                        Some(rest) => match current_module.rsplit_once("::") {
                            Some((parent, _)) => format!("{}::{}", parent, rest),
                            None => rest.to_string(),
                        },
                        None => target,
                    };
                    // Import target module: for a glob (`use a::b::*`) the
                    // whole path IS the module; otherwise all but the last
                    // segment (the last segment is the imported item).
                    let module_target = if glob {
                        target.clone()
                    } else {
                        match target.rsplit_once("::") {
                            Some((m, _)) => m.to_string(),
                            None => target.clone(),
                        }
                    };
                    if !module_target.is_empty() && module_target != current_module {
                        out.imports.push(Import {
                            from_module: current_module.clone(),
                            target: module_target,
                        });
                    }
                }
                i = j;
            }
            "struct" | "enum" | "trait" | "type" => {
                if let Some(Token::Ident(name)) = tok(i + 1) {
                    let kind = if word == "trait" {
                        CodeSymbolKind::Trait
                    } else {
                        CodeSymbolKind::Type
                    };
                    out.definitions.push(Definition {
                        name: name.clone(),
                        module: current_module.clone(),
                        kind,
                        line: line_of(i + 1),
                    });
                }
                i += 1;
            }
            "impl" => {
                // impl [Trait for] Type { — the type is the last ident
                // before `{` (skipping generics is approximate).
                let mut j = i + 1;
                let mut last_ident: Option<String> = None;
                let mut depth_angle = 0i32;
                while j < n {
                    match tok(j) {
                        Some(Token::Ident(s)) => {
                            if depth_angle == 0 {
                                last_ident = Some(s.clone());
                            }
                            j += 1;
                        }
                        Some(Token::Punct('<')) => {
                            depth_angle += 1;
                            j += 1;
                        }
                        Some(Token::Punct('>')) => {
                            depth_angle -= 1;
                            j += 1;
                        }
                        Some(Token::Punct('{')) => break,
                        Some(Token::Punct(';')) => break,
                        _ => j += 1,
                    }
                }
                if let Some(target) = last_ident {
                    if target != "for" {
                        impl_target = Some(target);
                        impl_brace_depth = Some(brace_depth + 1);
                    }
                }
                i += 1;
            }
            "fn" => {
                if let Some(Token::Ident(name)) = tok(i + 1) {
                    let name = name.clone();
                    let kind = if impl_target.is_some() {
                        CodeSymbolKind::Method
                    } else {
                        CodeSymbolKind::Function
                    };
                    out.definitions.push(Definition {
                        name: name.clone(),
                        module: current_module.clone(),
                        kind,
                        line: line_of(i + 1),
                    });
                    // The body `{` opens at the next brace; record the
                    // depth we expect to return to.
                    fn_stack.push((brace_depth + 1, name));
                }
                i += 1;
            }
            _ => {
                // Call site: Ident followed by `(` while inside a fn body.
                if let Some((_, current_fn)) = fn_stack.last() {
                    if tok(i + 1) == Some(&Token::Punct('(')) && !KEYWORDS.contains(&word.as_str())
                    {
                        let prev = tok(i.saturating_sub(1));
                        let prev2 = tok(i.saturating_sub(2));
                        // Macro call `name!(...)` is skipped above via `!`;
                        // `::name(` is a qualified call, `.name(` a method.
                        let callee = if prev == Some(&Token::Punct('.')) {
                            format!(".{}", word)
                        } else if prev == Some(&Token::Punct(':'))
                            && prev2 == Some(&Token::Punct(':'))
                        {
                            // Walk back the full `a::b::name` path.
                            let mut segs = vec![word.clone()];
                            let mut k = i.saturating_sub(3);
                            loop {
                                if let Some(Token::Ident(s)) = tok(k) {
                                    if tok(k + 1) == Some(&Token::Punct(':'))
                                        && tok(k + 2) == Some(&Token::Punct(':'))
                                    {
                                        segs.push(s.clone());
                                        if k >= 3 {
                                            k -= 3;
                                            continue;
                                        }
                                    }
                                }
                                break;
                            }
                            segs.reverse();
                            segs.join("::")
                        } else if matches!(prev, Some(Token::Ident(s)) if s == "fn") {
                            // Definition site, not a call.
                            String::new()
                        } else {
                            word.clone()
                        };
                        // Enum constructors (Some/Ok/Err/None) are not
                        // user symbols: recording them would drown the
                        // graph in one external node per constructor.
                        if !callee.is_empty()
                            && !matches!(callee.as_str(), "Some" | "Ok" | "Err" | "None")
                        {
                            out.calls.push(Call {
                                from_fn: current_fn.clone(),
                                callee,
                            });
                        }
                    }
                }
                i += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
use std::collections::HashMap;
use crate::reader::{MicroscopeReader, read_append_log};

mod inner {
    pub fn helper() -> u32 {
        42
    }
}

pub struct Store {
    map: HashMap<String, u32>,
}

impl Store {
    pub fn new() -> Self {
        let m = HashMap::new();
        Store { map: m }
    }

    pub fn put(&mut self, key: String, value: u32) {
        self.map.insert(key, value);
        inner::helper();
    }
}

pub fn top_level() {
    let mut s = Store::new();
    s.put("a".to_string(), 1);
    helper_fn();
}

fn helper_fn() {}
"#;

    #[test]
    fn extractor_finds_modules_defs_imports_calls() {
        let extract = extract_file("src/store.rs", SAMPLE);
        assert!(extract.modules.contains(&"store".to_string()));
        assert!(extract.modules.contains(&"store::inner".to_string()));
        let names: Vec<&str> = extract
            .definitions
            .iter()
            .map(|d| d.name.as_str())
            .collect();
        assert!(names.contains(&"helper"));
        assert!(names.contains(&"Store"));
        assert!(names.contains(&"new"));
        assert!(names.contains(&"put"));
        assert!(names.contains(&"top_level"));
        assert!(names.contains(&"helper_fn"));
        // Imports: std::collections and reader (`crate::` is stripped:
        // it only spells the crate root).
        let targets: Vec<&str> = extract
            .imports
            .iter()
            .map(|imp| imp.target.as_str())
            .collect();
        assert!(targets.contains(&"std::collections"));
        assert!(targets.contains(&"reader"));
        // Calls: put -> insert (method), put -> inner::helper,
        // top_level -> Store::new, top_level -> put (method),
        // top_level -> helper_fn.
        let callees: Vec<&str> = extract.calls.iter().map(|c| c.callee.as_str()).collect();
        assert!(callees.contains(&".insert"), "{callees:?}");
        assert!(callees.contains(&"inner::helper"), "{callees:?}");
        assert!(callees.contains(&"Store::new"), "{callees:?}");
        assert!(callees.contains(&"helper_fn"), "{callees:?}");
    }

    #[test]
    fn graph_queries_and_cycles() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            src.join("a.rs"),
            "use crate::b::work;\npub fn run() { work(); }\n",
        )
        .unwrap();
        std::fs::write(
            src.join("b.rs"),
            "use crate::a::run;\npub fn work() { run(); }\n",
        )
        .unwrap();
        let mut graph = CodeGraph::new();
        let (parsed, skipped, dropped) = graph.index_path(&src).unwrap();
        assert_eq!((parsed, skipped, dropped), (2, 0, 0));
        // Second index: nothing changed.
        let (parsed, skipped, _) = graph.index_path(&src).unwrap();
        assert_eq!((parsed, skipped), (0, 2));
        // Callers / callees resolve across modules.
        let callers = graph.callers_of("work");
        assert_eq!(callers.len(), 1);
        assert_eq!(callers[0].0.name, "run");
        let callees = graph.callees_of("run");
        assert_eq!(callees.len(), 1);
        assert_eq!(callees[0].0.name, "work");
        // Module cycle a <-> b.
        let cycles = graph.find_cycles();
        assert_eq!(cycles.len(), 1, "{cycles:?}");
        assert!(cycles[0].contains(&"a".to_string()));
        assert!(cycles[0].contains(&"b".to_string()));
        // Incremental: change only b.rs.
        std::fs::write(src.join("b.rs"), "pub fn work() {}\n").unwrap();
        let (parsed, skipped, _) = graph.index_path(&src).unwrap();
        assert_eq!((parsed, skipped), (1, 1));
        assert!(graph.find_cycles().is_empty());
        // a.rs still calls work(), but work() no longer calls run().
        assert_eq!(graph.callers_of("work").len(), 1);
        assert!(graph.callers_of("run").is_empty());
        assert!(graph.callees_of("work").is_empty());
        // Persistence roundtrip.
        graph.save(dir.path()).unwrap();
        let loaded = CodeGraph::load_or_init(dir.path());
        assert_eq!(loaded.node_count(), graph.node_count());
        assert_eq!(loaded.edge_count(), graph.edge_count());
        assert!(loaded.callers_of("run").is_empty());
    }

    #[test]
    fn extractor_glob_import_names_the_module() {
        let src = "use crate::parallel::*;
use std::collections::HashMap;
fn f() {}
";
        let extract = extract_file("src/x.rs", src);
        let targets: Vec<&str> = extract
            .imports
            .iter()
            .map(|imp| imp.target.as_str())
            .collect();
        // Glob: the whole path is the module, not its parent.
        assert!(targets.contains(&"parallel"), "{targets:?}");
        // Plain import: the item is stripped, the module kept.
        assert!(targets.contains(&"std::collections"), "{targets:?}");
        assert!(!targets.contains(&"crate"), "{targets:?}");
    }

    #[test]
    fn qualified_crate_calls_resolve_to_the_definition() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::write(
            src.join("a.rs"),
            "pub fn run() { crate::b::work(); }
",
        )
        .unwrap();
        std::fs::write(
            src.join("b.rs"),
            "pub fn work() {}
",
        )
        .unwrap();
        let mut graph = CodeGraph::new();
        graph.index_path(&src).unwrap();
        let callers = graph.callers_of("work");
        assert_eq!(callers.len(), 1, "{callers:?}");
        assert_eq!(callers[0].0.name, "run");
        assert_eq!(graph.callees_of("run").len(), 1);
    }

    #[test]
    fn extractor_skips_strings_comments_and_macros() {
        let src = r#"
fn real() {
    // fake_call() in a comment
    let s = "not_a_call()";
    println!("also_not_a_call()");
    real();
}
"#;
        let extract = extract_file("src/x.rs", src);
        let callees: Vec<&str> = extract.calls.iter().map(|c| c.callee.as_str()).collect();
        assert_eq!(callees, vec!["real"]);
    }
}
