import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, readFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { createTools, register, sanitizeAgentId } from "../src/microscope.js";

const bin = process.env.MICROSCOPE_BIN;
const homeDir = mkdtempSync(join(tmpdir(), "oc-microscope-"));
const tools = Object.fromEntries(createTools({ binaryPath: bin, homeDir }).map(t => [t.name, t]));
const call = async (name, params) => (await tools[name].execute("1", params)).content[0].text;

test("registration claims memory capability + tools", () => {
  const got = { tools: [], cap: null };
  register({ pluginConfig: {}, registerTool: t => got.tools.push(t.name), registerMemoryCapability: c => got.cap = c });
  assert.deepEqual(got.tools, ["memory_search","memory_get","microscope_remember","microscope_correct","microscope_dream","microscope_status"]);
  assert.equal(got.cap.deterministicRecallToolName, "memory_search");
  assert.ok(got.cap.promptBuilder({ availableTools: ["memory_search"] }).join(" ").includes("memory_search"));
});
test("agentId sanitized (isolation, no traversal)", () => {
  assert.equal(sanitizeAgentId("../etc/passwd"), "-etc-passwd");
});
test("empty home: remember, search, correct, dream separate", { skip: !bin && "MICROSCOPE_BIN not set" }, async () => {
  await call("microscope_remember", { text: "Workshop build ships Friday", reason: "demo Saturday", agentId: "test-agent" });
  const hit = await call("memory_search", { query: "workshop build ships", agentId: "test-agent" });
  assert.match(hit, /Friday/);
  await call("microscope_correct", { topic: "release", text: "Workshop build ships Monday", reason: "demo moved", agentId: "test-agent" });
  const after = await call("memory_search", { query: "workshop build ships Monday correction", agentId: "test-agent" });
  assert.match(after, /Monday/);
  await call("microscope_dream", { text: "Dreamed the workshop flew to the moon", agentId: "test-agent" });
  const fact = await call("memory_search", { query: "workshop flew moon dream", agentId: "test-agent" });
  assert.doesNotMatch(fact, /flew to the moon/);
  const cfg = readFileSync(join(homeDir, "test-agent", "config.toml"), "utf8");
  assert.match(cfg, /provider = "candle"/);
  const status = await call("microscope_status", { agentId: "test-agent" });
  assert.ok(status.length > 0);
});
