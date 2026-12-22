#!/usr/bin/env python3
"""Microscope Decisions — OpenClaw skill backend.

Talks MCP (stdio) to a local `microscope-mem mcp` server. The memory home is
a folder you own (MICROSCOPE_HOME, default ./microscope-home); a config.toml
inside it enables writes and pins candle embeddings on. Nothing leaves the
machine.

Commands:
  decide   --topic T --decision D --reason R
  recall   --topic T
  correct  --topic T --decision D --reason R
  dream    --text X
  dreams
  status
"""
import argparse
import json
import os
import subprocess
import sys

CONFIG = """\
[paths]
layers_dir = "{home}/layers"
output_dir = "{home}/output"
temp_dir = "{home}/tmp"

[hooks]
enabled = true
read_only = false
write_enabled = true
min_importance = 3

[embedding]
provider = "candle"
"""


class Mcp:
    def __init__(self):
        self.home = os.path.abspath(os.environ.get("MICROSCOPE_HOME", "./microscope-home"))
        for d in ("", "layers", "output", "tmp"):
            os.makedirs(os.path.join(self.home, d), exist_ok=True)
        cfg = os.path.join(self.home, "config.toml")
        if not os.path.exists(cfg):
            with open(cfg, "w") as f:
                f.write(CONFIG.format(home=self.home))
        binary = os.environ.get("MICROSCOPE_BIN", "microscope-mem")
        env = dict(os.environ, MICROSCOPE_CONFIG=cfg)
        self.proc = subprocess.Popen(
            [binary, "mcp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL, env=env, text=True)
        self._id = 0
        self.call("initialize", {
            "protocolVersion": "2024-11-05", "capabilities": {},
            "clientInfo": {"name": "microscope-decisions", "version": "0.1.0"}})
        self.notify("notifications/initialized")

    def _send(self, obj):
        self.proc.stdin.write(json.dumps(obj) + "\n")
        self.proc.stdin.flush()

    def notify(self, method):
        self._send({"jsonrpc": "2.0", "method": method})

    def call(self, method, params=None):
        self._id += 1
        rid = self._id
        self._send({"jsonrpc": "2.0", "id": rid, "method": method,
                    "params": params or {}})
        while True:
            line = self.proc.stdout.readline()
            if not line:
                raise RuntimeError("microscope-mem mcp closed the connection")
            try:
                msg = json.loads(line)
            except json.JSONDecodeError:
                continue  # server may print human lines on stdout
            if msg.get("id") == rid:
                if "error" in msg:
                    raise RuntimeError(str(msg["error"]))
                return msg.get("result", {})

    def tool(self, name, arguments):
        res = self.call("tools/call", {"name": name, "arguments": arguments})
        parts = [c.get("text", "") for c in res.get("content", [])
                 if c.get("type") == "text"]
        return "\n".join(parts).strip()

    def close(self):
        try:
            self.proc.stdin.close()
            self.proc.wait(timeout=5)
        except Exception:
            self.proc.kill()


def decide(mcp, topic, decision, reason, correction=False):
    kind = "CORRECTION" if correction else "DECISION"
    text = (f"[{kind}] topic={topic} | decision: {decision} | reason: {reason}")
    if correction:
        text += " | supersedes the earlier decision on this topic; this is the valid one"
    out = mcp.tool("memory_store", {
        "text": text, "layer": "long_term",
        "kind": "correction" if correction else "decision",
        "subject": f"decision:{topic}",
        "source": "openclaw-skill",
        "importance": 8 if correction else 7})
    print(out)
    print(f"Stored {kind.lower()} on '{topic}': {decision} (reason: {reason})")


def recall(mcp, topic):
    out = mcp.tool("memory_recall", {"query": f"decision topic={topic}", "k": 8})
    print(out if out else "(no memory found for this topic)")


def main():
    p = argparse.ArgumentParser(description=__doc__)
    sub = p.add_subparsers(dest="cmd", required=True)
    for name in ("decide", "correct"):
        s = sub.add_parser(name)
        s.add_argument("--topic", required=True)
        s.add_argument("--decision", required=True)
        s.add_argument("--reason", required=True)
    s = sub.add_parser("recall"); s.add_argument("--topic", required=True)
    s = sub.add_parser("dream"); s.add_argument("--text", required=True)
    sub.add_parser("dreams")
    sub.add_parser("status")
    a = p.parse_args()

    mcp = Mcp()
    try:
        if a.cmd == "decide":
            decide(mcp, a.topic, a.decision, a.reason)
        elif a.cmd == "correct":
            decide(mcp, a.topic, a.decision, a.reason, correction=True)
        elif a.cmd == "recall":
            recall(mcp, a.topic)
        elif a.cmd == "dream":
            print(mcp.tool("memory_store", {
                "text": a.text, "is_reverie": True, "importance": 4}))
            print("Stored as dream (reverie layer) — never returned as fact.")
        elif a.cmd == "dreams":
            print(mcp.tool("memory_dream_log", {}) or "(no dreams)")
        elif a.cmd == "status":
            print(mcp.tool("memory_status", {}))
    finally:
        mcp.close()


if __name__ == "__main__":
    main()
