import { spawn } from "node:child_process";
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, resolve } from "node:path";
import { homedir } from "node:os";

export function sanitizeAgentId(id) {
  const s = String(id || "main").replace(/[^A-Za-z0-9._-]/g, "-").replace(/^\.+/, "");
  return s || "main";
}

export function ensureHome(baseHome, agentId) {
  const home = resolve(baseHome || join(homedir(), ".openclaw", "microscope-memory"), sanitizeAgentId(agentId));
  for (const d of ["", "layers", "output", "tmp"]) mkdirSync(join(home, d), { recursive: true });
  const cfg = join(home, "config.toml");
  if (!existsSync(cfg)) {
    writeFileSync(cfg, `[paths]\nlayers_dir = "${home}/layers"\noutput_dir = "${home}/output"\ntemp_dir = "${home}/tmp"\n\n[hooks]\nenabled = true\nread_only = false\nwrite_enabled = true\nmin_importance = 3\n\n[embedding]\nprovider = "candle"\n`);
  } else if (!/provider\s*=\s*"candle"/.test(readFileSync(cfg, "utf8"))) {
    throw new Error(`Microscope home ${home} does not pin candle embeddings; refusing to run (embeddings must never be off or silently substituted).`);
  }
  return { home, cfg };
}

export class McpClient {
  constructor({ binary = "microscope-mem", baseHome, agentId = "main", token } = {}) {
    const { home, cfg } = ensureHome(baseHome, agentId);
    this.home = home;
    const env = { ...process.env, MICROSCOPE_CONFIG: cfg, MICROSCOPE_HOME: home };
    if (token) env.MICROSCOPE_TOKEN = token;
    this.proc = spawn(binary, ["mcp"], { env, stdio: ["pipe", "pipe", "pipe"] });
    this.buf = ""; this.id = 0; this.pending = new Map();
    this.proc.stdout.setEncoding("utf8");
    this.proc.stdout.on("data", (chunk) => {
      this.buf += chunk;
      let i;
      while ((i = this.buf.indexOf("\n")) >= 0) {
        const line = this.buf.slice(0, i); this.buf = this.buf.slice(i + 1);
        let msg; try { msg = JSON.parse(line); } catch { continue; }
        const p = this.pending.get(msg.id);
        if (p) { this.pending.delete(msg.id); msg.error ? p.reject(new Error(JSON.stringify(msg.error))) : p.resolve(msg.result ?? {}); }
      }
    });
    this.proc.on("error", (e) => { for (const p of this.pending.values()) p.reject(e); this.pending.clear(); });
  }
  call(method, params = {}) {
    const id = ++this.id;
    return new Promise((resolveP, rejectP) => {
      this.pending.set(id, { resolve: resolveP, reject: rejectP });
      this.proc.stdin.write(JSON.stringify({ jsonrpc: "2.0", id, method, params }) + "\n");
    });
  }
  async init() {
    await this.call("initialize", { protocolVersion: "2024-11-05", capabilities: {}, clientInfo: { name: "openclaw-microscope-memory", version: "0.1.0" } });
    this.proc.stdin.write(JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized" }) + "\n");
  }
  async tool(name, args = {}) {
    const res = await this.call("tools/call", { name, arguments: args });
    return (res.content || []).filter((c) => c.type === "text").map((c) => c.text).join("\n").trim();
  }
  close() { try { this.proc.stdin.end(); this.proc.kill(); } catch {} }
}

export async function withClient(config, agentId, fn) {
  const client = new McpClient({ binary: config.binaryPath || "microscope-mem", baseHome: config.homeDir, agentId, token: config.token });
  try { await client.init(); return await fn(client); } finally { client.close(); }
}

const text = (t) => ({ content: [{ type: "text", text: t || "(no result)" }] });
const obj = (properties, required = []) => ({ type: "object", properties, required, additionalProperties: false });
const str = { type: "string" };

export function createTools(config = {}) {
  const run = (agentId, fn) => withClient(config, agentId, fn).then(text);
  return [
    { name: "memory_search", description: "Search Microscope long-term memory (facts only; dreams never returned as fact). Show which memory you used.",
      parameters: obj({ query: str, maxResults: { type: "number" }, agentId: str }, ["query"]),
      execute: (_id, p) => run(p.agentId, (c) => c.tool("memory_recall", { query: p.query, k: p.maxResults || 8 })) },
    { name: "memory_get", description: "Fetch a Microscope memory by id or topic/query (OpenClaw memory_get compatible).",
      parameters: obj({ path: str, id: str, query: str, agentId: str }),
      execute: (_id, p) => run(p.agentId, (c) => c.tool("memory_recall", { query: p.id || p.query || p.path || "", k: 1 })) },
    { name: "microscope_remember", description: "Store a durable fact/decision with its reason in Microscope.",
      parameters: obj({ text: str, reason: str, importance: { type: "number" }, agentId: str }, ["text"]),
      execute: (_id, p) => run(p.agentId, (c) => c.tool("memory_store", { text: p.reason ? `${p.text} | reason: ${p.reason}` : p.text, layer: "long_term", source: "openclaw-plugin", importance: p.importance || 7 })) },
    { name: "microscope_correct", description: "Correct a memory: correction stands beside the original at higher importance, never overwrites it.",
      parameters: obj({ topic: str, text: str, reason: str, agentId: str }, ["topic", "text"]),
      execute: (_id, p) => run(p.agentId, (c) => c.tool("memory_store", { text: `[CORRECTION] topic=${p.topic} | ${p.text}${p.reason ? ` | reason: ${p.reason}` : ""} | supersedes the earlier memory on this topic; this is the valid one`, layer: "long_term", kind: "correction", subject: `decision:${p.topic}`, source: "openclaw-plugin", importance: 8 })) },
    { name: "microscope_dream", description: "Store a dream/guess in the reverie layer. A dream is not a fact and is never returned by fact recall.",
      parameters: obj({ text: str, agentId: str }, ["text"]),
      execute: (_id, p) => run(p.agentId, (c) => c.tool("memory_store", { text: p.text, is_reverie: true, importance: 4 })) },
    { name: "microscope_status", description: "Microscope memory home status.",
      parameters: obj({ agentId: str }),
      execute: (_id, p) => run(p.agentId, (c) => c.tool("memory_status", {})) },
  ];
}

export function register(api) {
  const config = api.pluginConfig || {};
  for (const tool of createTools(config)) api.registerTool(tool);
  if (typeof api.registerMemoryCapability === "function") {
    api.registerMemoryCapability({
      deterministicRecallToolName: "memory_search",
      promptBuilder: ({ availableTools } = {}) => {
        const lines = ["Long-term memory provider: Microscope Memory (local home, candle embeddings, nothing leaves the machine).",
          "Corrections stand beside originals and are the valid ones; dreams/guesses are reverie, never fact."];
        if (!availableTools || availableTools.includes("memory_search"))
          lines.push("Before answering about past decisions or facts, call memory_search first and show the memory you used.");
        return lines;
      },
    });
  }
}
