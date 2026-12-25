//! MCP `tools/list` schema definitions extracted from `src/mcp.rs`.

use crate::config::Config;
use serde_json::{json, Value};

pub(crate) fn handle_tools_list(id: &Value, config: &Config) -> Value {
    let mut response = json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": {
            "tools": [
                {
                    "name": "memory_status",
                    "description": "Get microscope memory index status: block count, depths, append log size",
                    "inputSchema": {
                        "type": "object",
                        "properties": {},
                        "required": []
                    }
                },
                {
                    "name": "memory_store",
                    "description": "Store a new memory into the microscope append log. Use status=\"open\" to open an unfinished-work loop that shows up in the open loop list and in the auto-context of the next session; resolve it later with memory_resolve_loop.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "text": { "type": "string", "description": "Memory text to store" },
                            "layer": { "type": "string", "description": "Memory layer (long_term, short_term, session, associative, emotional, relational, reflections, echo_cache)", "default": "long_term" },
                            "importance": { "type": "integer", "description": "Importance level 1-10", "default": 5, "minimum": 1, "maximum": 10 },
                            "status": { "type": "string", "description": "Status flag: open (an unfinished loop to come back to) | resolved | archived | superseded | normal", "default": "normal", "enum": ["normal", "open", "resolved", "archived", "superseded"] },
                            "kind": { "type": "string", "description": "Durable memory atom kind", "default": "observation", "enum": ["observation", "fact", "preference", "decision", "correction", "task", "episode"] },
                            "subject": { "type": "string", "description": "Subject key used to detect contradictory statements and supersessions" },
                            "source": { "type": "string", "description": "Source label recorded in the memory atom", "default": "agent" },
                            "confidence": { "type": "integer", "description": "Evidence confidence 0..100", "default": 50, "minimum": 0, "maximum": 100 },
                            "supersedes": { "type": "string", "description": "32-hex memory atom id explicitly superseded by this memory" },
                            "correction_reason": { "type": "string", "description": "Why the earlier claim changed (min 8 chars). Mandatory, fail-closed, when this store is a correction (kind=correction, supersedes, or same-subject contradiction); stored with actor in COR1" },
                            "actor": { "type": "string", "description": "Declared actor making the correction (or explicit unknown). Mandatory with correction_reason for corrections" },
                            "supports": { "type": "array", "items": { "type": "string" }, "description": "Optional claim-level supporting atom ids (32-hex each) this derived statement is built on; revoking every support inactivates it, revoking one of several does not" },
                            "override_justification": { "type": "string", "description": "Documented justification (min 8 chars) for overriding an active commitment that forbids this store; the daily actor is not an authorized overrider by default, so this only passes if override authority was granted out-of-band" },
                            "is_reverie": { "type": "boolean", "description": "Dream/reverie provenance: when true, the text is stored as a dream with the is_reverie bit (APv4), never as fact -- no layer-file mirror, no timeline row, no memory atom, no embedding. The text may be unmarked (no [ALOM] marker needed).", "default": false },
                            "emotion": { "type": "array", "items": { "type": "number" }, "minItems": 21, "maxItems": 21, "description": "21D emotion vector: [joy, sadness, anger, fear, surprise, disgust, trust, anticipation, love, gratitude, curiosity, awe, confusion, anxiety, serenity, hope, pride, shame, guilt, empathy, excitement]" }
                        },
                        "required": ["text"]
                    }
                },
                {
                    "name": "memory_recall",
                    "description": "Natural language recall with auto-zoom — searches both main index and append log. Optional emotion vector biases results toward emotionally similar memories.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "query": { "type": "string", "description": "Natural language query" },
                            "k": { "type": "integer", "description": "Max results to return", "default": 10 },
                            "override_justification": { "type": "string", "description": "Documented justification (min 8 chars) for overriding an active commitment that forbids recall; the daily actor is not an authorized overrider by default" },
                            "emotion": { "type": "array", "items": { "type": "number" }, "minItems": 21, "maxItems": 21, "description": "21D emotion vector for emotional recall: [joy, sadness, anger, fear, surprise, disgust, trust, anticipation, love, gratitude, curiosity, awe, confusion, anxiety, serenity, hope, pride, shame, guilt, empathy, excitement]" }
                        },
                        "required": ["query"]
                    }
                },
                {
                    "name": "memory_find",
                    "description": "Brute-force text search across all depths",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "query": { "type": "string", "description": "Text to search for" },
                            "k": { "type": "integer", "description": "Max results", "default": 10 }
                        },
                        "required": ["query"]
                    }
                },
                {
                    "name": "memory_mql_query",
                    "description": "Execute an MQL (Microscope Query Language) query with filters: layer, depth, spatial, boolean",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "mql": { "type": "string", "description": "MQL expression, e.g. 'layer:long_term depth:2..5 \"memory\"'" }
                        },
                        "required": ["mql"]
                    }
                },
                {
                    "name": "memory_build",
                    "description": "Rebuild the microscope index from layer source files (merges append log)",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "force": { "type": "boolean", "description": "Force rebuild even if unchanged", "default": false }
                        },
                        "required": []
                    }
                },
                {
                    "name": "memory_session_log",
                    "description": "Read last N interactions from the session memory layer (no index needed, reads layers/session.txt directly)",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "n": { "type": "integer", "description": "Number of recent interactions to return", "default": 50 }
                        },
                        "required": []
                    }
                },
                {
                    "name": "memory_consolidate",
                    "description": "Consolidate recent session entries into long-term memory summaries. Groups entries by session ID and creates short summaries.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {},
                        "required": []
                    }
                },
                {
                    "name": "memory_dream",
                    "description": "Mira's dream consolidation — offline memory replay that strengthens important pathways and prunes weak ones (biological sleep analog).",
                    "inputSchema": {
                        "type": "object",
                        "properties": {},
                        "required": []
                    }
                },
                {
                    "name": "memory_look",
                    "description": "Manual spatial look at specific 3D coordinates and zoom level",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "x": { "type": "number", "description": "X coordinate (0.0-1.0)" },
                            "y": { "type": "number", "description": "Y coordinate (0.0-1.0)" },
                            "z": { "type": "number", "description": "Z coordinate (0.0-1.0)" },
                            "zoom": { "type": "integer", "description": "Depth level (0-8)" },
                            "k": { "type": "integer", "description": "Max results", "default": 10 }
                        },
                        "required": ["x", "y", "z", "zoom"]
                    }
                },
                {
                    "name": "memory_session_context",
                    "description": "Store conversation context automatically — saves the current session for later recall",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "context": { "type": "string", "description": "Conversation context to store" },
                            "summary": { "type": "string", "description": "Optional summary for long-term storage" }
                        },
                        "required": ["context"]
                    }
                },
                {
                    "name": "memory_ping",
                    "description": "Quick auto-context — fast recall without full indexing. Use this before answering to get relevant context automatically.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "query": { "type": "string", "description": "What to get context for" }
                        },
                        "required": ["query"]
                    }
                },
                {
                    "name": "memory_auto_context",
                    "description": "Full system state snapshot: timeline (last session), open loops, block count, depth distribution, append log size",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "compact": { "type": "boolean", "description": "Compact mode (no box-drawing)", "default": false }
                        },
                        "required": []
                    }
                },
                {
                    "name": "memory_timeline",
                    "description": "Show chronological timeline of stored memories by time window",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "window": { "type": "string", "description": "Time window: today, yesterday, last_N_days, since:YYYY-MM-DD, last_session, all", "default": "last_session" },
                            "k": { "type": "integer", "description": "Max entries to return", "default": 20 }
                        },
                        "required": []
                    }
                },
                {
                    "name": "memory_loops",
                    "description": "List currently open loops (unresolved tasks/thoughts)",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "k": { "type": "integer", "description": "Max loops to return", "default": 20 }
                        },
                        "required": []
                    }
                },
                {
                    "name": "memory_resolve_loop",
                    "description": "Mark an open loop as resolved",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "id": { "type": "integer", "description": "Loop ID to resolve" }
                        },
                        "required": ["id"]
                    }
                },
                {
                    "name": "memory_radial",
                    "description": "Radial spatial search — find blocks within a radius at a given depth",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "x": { "type": "number", "description": "X coordinate (0.0-1.0)" },
                            "y": { "type": "number", "description": "Y coordinate (0.0-1.0)" },
                            "z": { "type": "number", "description": "Z coordinate (0.0-1.0)" },
                            "depth": { "type": "integer", "description": "Depth level (0-8)" },
                            "radius": { "type": "number", "description": "Search radius", "default": 0.1 },
                            "k": { "type": "integer", "description": "Max results", "default": 10 }
                        },
                        "required": ["x", "y", "z", "depth"]
                    }
                },
                {
                    "name": "memory_soft",
                    "description": "4D soft zoom search — smooth multi-depth spatial query",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "x": { "type": "number", "description": "X coordinate (0.0-1.0)" },
                            "y": { "type": "number", "description": "Y coordinate (0.0-1.0)" },
                            "z": { "type": "number", "description": "Z coordinate (0.0-1.0)" },
                            "zoom": { "type": "integer", "description": "Zoom level (0-8)" },
                            "k": { "type": "integer", "description": "Max results", "default": 10 }
                        },
                        "required": ["x", "y", "z", "zoom"]
                    }
                },
                {
                    "name": "memory_think",
                    "description": "Sequential thinking chain — brainstorm a topic through multi-step memory traversal",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "query": { "type": "string", "description": "Topic to think about" },
                            "max_steps": { "type": "integer", "description": "Maximum thinking steps", "default": 5 }
                        },
                        "required": ["query"]
                    }
                },
                {
                    "name": "memory_hebbian",
                    "description": "Show Hebbian learning state: activations, co-activations, energy, drifted blocks",
                    "inputSchema": {
                        "type": "object",
                        "properties": {},
                        "required": []
                    }
                },
                {
                    "name": "memory_hottest",
                    "description": "Show hottest (most frequently/recently activated) blocks",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "k": { "type": "integer", "description": "Number of hottest blocks", "default": 10 }
                        },
                        "required": []
                    }
                },
                {
                    "name": "memory_archetypes",
                    "description": "Show emerged archetypes — crystallized activation patterns",
                    "inputSchema": {
                        "type": "object",
                        "properties": {},
                        "required": []
                    }
                },
                {
                    "name": "memory_patterns",
                    "description": "Show thought graph patterns — crystallized recall sequences",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "k": { "type": "integer", "description": "Number of top patterns", "default": 10 }
                        },
                        "required": []
                    }
                },
                {
                    "name": "memory_attention",
                    "description": "Show attention mechanism state: learned layer weights, quality history",
                    "inputSchema": {
                        "type": "object",
                        "properties": {},
                        "required": []
                    }
                },
                {
                    "name": "memory_introspect",
                    "description": "Self-reflection — the system thinks about its own cognitive state",
                    "inputSchema": {
                        "type": "object",
                        "properties": {},
                        "required": []
                    }
                },
                {
                    "name": "memory_self_model",
                    "description": "Show the system's self-model snapshot",
                    "inputSchema": {
                        "type": "object",
                        "properties": {},
                        "required": []
                    }
                },
                {
                    "name": "memory_curiosity",
                    "description": "Show what the system is curious about — generated curiosity queries",
                    "inputSchema": {
                        "type": "object",
                        "properties": {},
                        "required": []
                    }
                },
                {
                    "name": "memory_monologue",
                    "description": "Generate an inner monologue — the system thinking to itself",
                    "inputSchema": {
                        "type": "object",
                        "properties": {},
                        "required": []
                    }
                },
                {
                    "name": "memory_stories",
                    "description": "Show narrative memory episodes — story arcs built from recalls",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "k": { "type": "integer", "description": "Number of recent episodes", "default": 5 }
                        },
                        "required": []
                    }
                },
                {
                    "name": "memory_daydream",
                    "description": "Mira's daydream — associative drift (mind wandering) — start from a seed and drift through related memories",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "seed": { "type": "string", "description": "Seed text to start from (default: last narrative)", "default": "" },
                            "steps": { "type": "integer", "description": "Number of drift steps", "default": 3 }
                        },
                        "required": []
                    }
                },
                {
                    "name": "memory_hyperfocus",
                    "description": "Enter deep concentration mode on a specific topic",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "target": { "type": "string", "description": "Target topic to focus on" },
                            "focus_type": { "type": "string", "description": "Focus type: planning, problem_solving, creative, research", "default": "research" }
                        },
                        "required": ["target"]
                    }
                },
                {
                    "name": "memory_emotional_field",
                    "description": "Show emotional contagion state: local + remote emotional fields, total energy",
                    "inputSchema": {
                        "type": "object",
                        "properties": {},
                        "required": []
                    }
                },
                {
                    "name": "memory_embed",
                    "description": "Semantic search using embeddings — find conceptually similar memories",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "query": { "type": "string", "description": "Semantic query text" },
                            "k": { "type": "integer", "description": "Max results", "default": 10 },
                            "metric": { "type": "string", "description": "Distance metric: cosine, dot, l2", "default": "cosine" }
                        },
                        "required": ["query"]
                    }
                },
                {
                    "name": "memory_similar",
                    "description": "Find structurally similar blocks to a given text using fingerprint analysis",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "text": { "type": "string", "description": "Text to find structural matches for" },
                            "k": { "type": "integer", "description": "Max results", "default": 5 }
                        },
                        "required": ["text"]
                    }
                },
                {
                    "name": "memory_links",
                    "description": "Show structural wormhole links for a specific block index",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "block_index": { "type": "integer", "description": "Block index to inspect" }
                        },
                        "required": ["block_index"]
                    }
                },
                {
                    "name": "memory_fingerprint",
                    "description": "Build structural fingerprints and wormhole links from the current index",
                    "inputSchema": {
                        "type": "object",
                        "properties": {},
                        "required": []
                    }
                },
                {
                    "name": "memory_dream_log",
                    "description": "Show Mira's dream consolidation history — past offline memory replay cycles",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "k": { "type": "integer", "description": "Number of recent cycles of Mira's dream", "default": 10 }
                        },
                        "required": []
                    }
                },
                {
                    "name": "memory_resonance",
                    "description": "Show resonance protocol state: pulses, field energy, pending integrations",
                    "inputSchema": {
                        "type": "object",
                        "properties": {},
                        "required": []
                    }
                },
                {
                    "name": "memory_mirror",
                    "description": "Show mirror neuron state: resonance echoes, boosted blocks, similarity stats",
                    "inputSchema": {
                        "type": "object",
                        "properties": {},
                        "required": []
                    }
                },
                {
                    "name": "memory_predictions",
                    "description": "Show predictive cache stats: hit rate, active predictions, confidence",
                    "inputSchema": {
                        "type": "object",
                        "properties": {},
                        "required": []
                    }
                },
                {
                    "name": "memory_paths",
                    "description": "Show recent thought paths — recall sequences grouped by session",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "sessions": { "type": "integer", "description": "Number of recent sessions", "default": 5 }
                        },
                        "required": []
                    }
                },
                {
                    "name": "memory_temporal_patterns",
                    "description": "Show temporal archetype patterns — time-of-day activation profiles",
                    "inputSchema": {
                        "type": "object",
                        "properties": {},
                        "required": []
                    }
                },
                {
                    "name": "memory_modalities",
                    "description": "Show multimodal index statistics",
                    "inputSchema": {
                        "type": "object",
                        "properties": {},
                        "required": []
                    }
                },
                {
                    "name": "memory_doctor",
                    "description": "Run integrity diagnostics and attempt automatic repair (crash recovery)",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "fix": { "type": "boolean", "description": "Attempt to fix common corruption issues", "default": false }
                        },
                        "required": []
                    }
                },
                {
                    "name": "memory_rebuild",
                    "description": "Rebuild the microscope index from layer source files (merges append log into main index)",
                    "inputSchema": {
                        "type": "object",
                        "properties": {},
                        "required": []
                    }
                },
                {
                    "name": "memory_store_data",
                    "description": "Store structured key-value data pairs",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "pairs": { "type": "object", "description": "Key-value pairs to store", "additionalProperties": { "type": "string" } },
                            "importance": { "type": "integer", "description": "Importance level 1-10", "default": 5 }
                        },
                        "required": ["pairs"]
                    }
                },
                {
                    "name": "memory_resonant",
                    "description": "Show most resonant blocks — strongest mirror neuron signal",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "k": { "type": "integer", "description": "Number of top resonant blocks", "default": 10 }
                        },
                        "required": []
                    }
                },
                {
                    "name": "memory_autonomous",
                    "description": "Run autonomous mode — the system runs itself: daydream, curiosity, monologue, reflect, narrative, dream",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "tts": { "type": "boolean", "description": "Enable TTS", "default": false },
                            "daemon": { "type": "boolean", "description": "Run as continuous loop", "default": false },
                            "interval": { "type": "integer", "description": "Cycle interval in seconds", "default": 30 },
                            "max_cycles": { "type": "integer", "description": "Maximum cycles (default: 1 in single mode, infinite in daemon)" }
                        },
                        "required": []
                    }
                },
                {
                    "name": "memory_consciousness",
                    "description": "Show live consciousness stream state — emotion, surprise, curiosity, predictions, all 13 layers in real-time",
                    "inputSchema": {
                        "type": "object",
                        "properties": {},
                        "required": []
                    }
                },
                {
                    "name": "memory_evidence_show",
                    "description": "Show evidence record: class, confidence, support/refute, distinct sources",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "hash_or_text": { "type": "string", "description": "Hash (16 hex) or text" }
                        },
                        "required": ["hash_or_text"]
                    }
                },
                {
                    "name": "memory_evidence_link",
                    "description": "Link an Observation/Evidence to a claim (increases confidence)",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "claim": { "type": "string" },
                            "support": { "type": "string" },
                            "source": { "type": "integer", "default": 0 },
                            "class": { "type": "string", "default": "observation" }
                        },
                        "required": ["claim", "support"]
                    }
                },
                {
                    "name": "memory_evidence_refute",
                    "description": "Record a refutation against a claim (decreases confidence)",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "claim": { "type": "string" },
                            "source": { "type": "integer", "default": 0 }
                        },
                        "required": ["claim"]
                    }
                },
                {
                    "name": "memory_evidence_audit",
                    "description": "Verify evidence audit chain integrity",
                    "inputSchema": { "type": "object", "properties": {}, "required": [] }
                },
                {
                    "name": "memory_evidence_gates",
                    "description": "Count promotions blocked by the epistemic gate",
                    "inputSchema": { "type": "object", "properties": {}, "required": [] }
                },
                {
                    "name": "memory_as_of",
                    "description": "D9 time: atoms true at at_ms (validity window contains it; unknown bound = open, dates are never invented). With believed=true: atoms the system held then (learned by then, not yet superseded/revoked by then) — a fact learned later about the past was true then but not believed then.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "at_ms": { "type": "integer", "description": "Unix milliseconds to ask about", "minimum": 0 },
                            "believed": { "type": "boolean", "description": "What the system believed then, not what was true then", "default": false }
                        },
                        "required": ["at_ms"]
                    }
                },
                {
                    "name": "memory_entity",
                    "description": "D10 entity: entities a name or declared alias points at, with aliases, relations and linked atoms grouped per entity. Same-name collisions return every match and are reported ambiguous — never guessed. Aliases are declared only, never inferred.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "name": { "type": "string", "description": "Entity name or declared alias" }
                        },
                        "required": ["name"]
                    }
                },
                {
                    "name": "memory_entity_declare",
                    "description": "D10: declare an entity (idempotent for the same name/kind/disambiguator), optionally with a declared alias. An alias already pointing at a different entity is refused. kind=identity entities are protected from merges. Write tool: hidden in read-only mode.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "name": { "type": "string", "description": "Entity name" },
                            "kind": { "type": "string", "description": "Entity kind, e.g. person, org, project, place, identity", "default": "person" },
                            "disambiguator": { "type": "string", "description": "Separates same-name entities, e.g. neighbour vs colleague", "default": "" },
                            "alias": { "type": "string", "description": "Declared alias for this entity" },
                            "source": { "type": "string", "description": "Source label recorded with the declaration", "default": "agent" }
                        },
                        "required": ["name"]
                    }
                },
                {
                    "name": "memory_entity_link",
                    "description": "D10: link an atom (32-hex id) to the named entity it is about. The name/alias must resolve to exactly one entity — zero or several matches is an error, never a guess. Write tool: hidden in read-only mode.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "atom_id": { "type": "string", "description": "32-hex memory atom id" },
                            "entity_name": { "type": "string", "description": "Entity name or declared alias" },
                            "role": { "type": "string", "description": "Mention role, e.g. subject", "default": "subject" },
                            "source": { "type": "string", "description": "Source label recorded with the link", "default": "agent" }
                        },
                        "required": ["atom_id", "entity_name"]
                    }
                },
                {
                    "name": "memory_self_link",
                    "description": "D11 self: declare whose memory an atom is and how that self stands to it (experienced|told|dreamed|feared|hoped|promised). The self must be a declared identity entity (merge-protected); importance is required, declared 0..=10, never inferred; optional declared feeling label links the feeling plane. Dreamed stance never promotes an atom to fact. Write tool: hidden in read-only mode.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "atom_id": { "type": "string", "description": "32-hex memory atom id" },
                            "self_name": { "type": "string", "description": "Identity entity name or declared alias" },
                            "stance": { "type": "string", "description": "experienced|told|dreamed|feared|hoped|promised" },
                            "importance": { "type": "integer", "description": "Declared self-relevance 0..=10", "minimum": 0, "maximum": 10 },
                            "feeling": { "type": "string", "description": "Declared feeling-plane label" },
                            "source": { "type": "string", "description": "Source label recorded with the link", "default": "agent" }
                        },
                        "required": ["atom_id", "self_name", "stance", "importance"]
                    }
                },
                {
                    "name": "memory_self_recall",
                    "description": "D11 self: a self's memories, optionally one stance only (experienced recall never returns told/dreamed), or meaning recall with min_importance (declared importance floor, most important first).",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "name": { "type": "string", "description": "Identity entity name or declared alias" },
                            "stance": { "type": "string", "description": "experienced|told|dreamed|feared|hoped|promised" },
                            "min_importance": { "type": "integer", "description": "Meaning recall floor 0..=10", "minimum": 0, "maximum": 10 }
                        },
                        "required": ["name"]
                    }
                },
                {
                    "name": "memory_dimensions",
                    "description": "The twelve dimensions D0-D11: D0-D8 zoom, D9 time, D10 entity, D11 self (whose memory it is). Last dimension consciousness: place held, presence not claimed.",
                    "inputSchema": { "type": "object", "properties": {}, "required": [] }
                },
                {
                    "name": "memory_code_store",
                    "description": "Store a code entry in the code memory layer (function, type, import, error-solution, config, dependency, convention, structure, note). Write tool: hidden in read-only mode.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "type": { "type": "string", "description": "Entry type: function, type, import, error, config, dependency, convention, structure, note", "default": "note" },
                            "title": { "type": "string", "description": "Short title, e.g. function name or error message" },
                            "code": { "type": "string", "description": "Code snippet or error text", "default": "" },
                            "file": { "type": "string", "description": "Source file path, e.g. src/parser.rs", "default": "" },
                            "language": { "type": "string", "description": "Programming language", "default": "rust" },
                            "project": { "type": "string", "description": "Project name", "default": "default" },
                            "symbols": { "type": "array", "items": { "type": "string" }, "description": "Symbol names defined or used by the entry" },
                            "tags": { "type": "array", "items": { "type": "string" }, "description": "Free-form tags" },
                            "solution": { "type": "string", "description": "Solution text; with type=error stores an error-solution pair" }
                        },
                        "required": ["title"]
                    }
                },
                {
                    "name": "memory_code_recall",
                    "description": "Recall code entries by keyword, optionally filtered by language, entry type, project or file",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "query": { "type": "string", "description": "Keyword query" },
                            "k": { "type": "integer", "description": "Max results to return", "default": 5 },
                            "language": { "type": "string", "description": "Filter by language" },
                            "entry_type": { "type": "string", "description": "Filter by entry type: function, type, import, error, config, dependency, convention, structure, note" },
                            "project": { "type": "string", "description": "Filter by project" },
                            "file": { "type": "string", "description": "Filter by file path" }
                        },
                        "required": ["query"]
                    }
                },
                {
                    "name": "memory_code_symbol",
                    "description": "Find code entries that define or use a symbol by name",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "symbol": { "type": "string", "description": "Symbol name, e.g. function name" }
                        },
                        "required": ["symbol"]
                    }
                },
                {
                    "name": "memory_code_stats",
                    "description": "Code memory stats: total entries, error-solution pairs, entries per project",
                    "inputSchema": { "type": "object", "properties": {}, "required": [] }
                },
                {
                    "name": "memory_code_graph",
                    "description": "Static Rust call/import graph (code_graph.bin): index a source tree incrementally, or query callers/callees of a symbol, module dependencies, and circular module dependencies.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "action": { "type": "string", "description": "index | callers | callees | deps | cycles | stats", "enum": ["index", "callers", "callees", "deps", "cycles", "stats"] },
                            "path": { "type": "string", "description": "Source tree directory or single .rs file to index (action=index)" },
                            "symbol": { "type": "string", "description": "Symbol name (action=callers/callees)" },
                            "module": { "type": "string", "description": "Module name, e.g. reader (action=deps)" }
                        },
                        "required": ["action"]
                    }
                },
                {
                    "name": "feeling_remember",
                    "description": "Érzés-sík: record a feeling trace BESIDE a word/memory anchor — color, mood, intensity, silence, wave (tension/calm/approach), source, uncertainty, 21D emotional space vector; spectrogram PNG is its projection, NOT audio. RULE: a feeling is NEVER fact and never dream; never state it as fact. Recall returns it only with [ÉRZÉS] marker.",
                    "inputSchema": {
                        "type": "object",
                        "properties": {
                            "anchor": { "type": "string", "description": "Word/memory anchor the feeling sits beside" },
                            "feeling": { "type": "string", "description": "Feeling description — not a fact claim" },
                            "color": { "type": "string", "default": "" },
                            "mood": { "type": "string", "default": "" },
                            "intensity": { "type": "number", "default": 0.5 },
                            "silence_secs": { "type": "number", "default": 0 },
                            "tension": { "type": "number", "default": 0.5 },
                            "calm": { "type": "number", "default": 0.5 },
                            "approach": { "type": "number", "default": 0 },
                            "source": { "type": "string", "default": "agent" },
                            "uncertainty": { "type": "number", "default": 0.5 },
                            "date": { "type": "string", "description": "YYYY-MM-DD, default today" },
                            "emotion_21d": { "type": "array", "items": { "type": "number" }, "description": "21D emotional space, 21 values 0..1 in EMOTION_DIMS order; derived from fields if omitted" },
                            "dimensions": { "type": "object", "description": "Named 21D dimensions (Hungarian names), overrides derived values" }
                        },
                        "required": ["anchor", "feeling"]
                    }
                },
                {
                    "name": "feeling_recall",
                    "description": "Recall feeling traces by anchor/query. Always [ÉRZÉS]-marked with date/source/uncertainty. A feeling is never fact — do not present it as fact.",
                    "inputSchema": { "type": "object", "properties": {
                        "query": { "type": "string", "default": "" },
                        "limit": { "type": "integer", "default": 50, "description": "Max correction-chain groups, most recent; 0 = all" } }, "required": [] }
                },
                {
                    "name": "feeling_correct",
                    "description": "Correction BESIDE the original feeling trace; the original remains.",
                    "inputSchema": { "type": "object", "properties": {
                        "id": { "type": "string" }, "feeling": { "type": "string" },
                        "source": { "type": "string", "default": "agent" },
                        "date": { "type": "string" } }, "required": ["id", "feeling"] }
                },
                {
                    "name": "feeling_status",
                    "description": "Feeling plane status and rules: feeling is not fact, not dream.",
                    "inputSchema": { "type": "object", "properties": {}, "required": [] }
                },
                {
                    "name": "feeling_cryo",
                    "description": "Cryo snapshot of the feeling plane incl. 21D-projection spectrogram images: action=freeze|thaw, path for thaw. Corrupt snapshot errors, never guesses.",
                    "inputSchema": { "type": "object", "properties": {
                        "action": { "type": "string", "enum": ["freeze", "thaw"] },
                        "date": { "type": "string" }, "path": { "type": "string" } },
                        "required": ["action"] }
                },
            ]
        }
    });

    // In read-only (public demo) mode, strip write/mutating tools so clients
    // never see them in tools/list.
    if config.hooks.read_only {
        if let Some(tools) = response["result"]["tools"].as_array_mut() {
            tools.retain(|t| {
                let name = t.get("name").and_then(|n| n.as_str()).unwrap_or("");
                !crate::mcp::is_write_tool(name)
            });
        }
    }

    response
}
