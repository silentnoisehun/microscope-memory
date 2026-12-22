"""MCP stdio client for a local microscope-mem binary. Empty home only."""
from __future__ import annotations
import json, os, shutil, subprocess, threading
from pathlib import Path

CONFIG_TEMPLATE = """[paths]
layers_dir = "{home}/layers"
output_dir = "{home}/output"
temp_dir = "{home}/tmp"
[embedding]
provider = "candle"
model = "sentence-transformers/all-MiniLM-L6-v2"
dim = 384
max_depth = 5
[hooks]
enabled = true
read_only = false
write_enabled = true
min_importance = 5
"""

class MicroscopeClient:
    def __init__(self, binary=None, home=None, timeout=30):
        self.binary = binary or os.environ.get("MICROSCOPE_BIN") or shutil.which("microscope-mem")
        self.home = Path(home or os.environ.get("MICROSCOPE_HOME") or Path.home()/".microscope-hermes").expanduser()
        self.timeout = timeout
        self._proc = None
        self._id = 0
        self._lock = threading.Lock()

    def available(self):
        return bool(self.binary and Path(self.binary).exists())

    def ensure_home(self):
        for d in ("layers","output","tmp"):
            (self.home/d).mkdir(parents=True, exist_ok=True)
        cfg = self.home/"config.toml"
        if not cfg.exists():
            cfg.write_text(CONFIG_TEMPLATE.format(home=self.home), encoding="utf-8")
        return cfg

    def _start(self):
        if self._proc and self._proc.poll() is None:
            return
        if not self.available():
            raise RuntimeError("microscope-mem binary not found; set MICROSCOPE_BIN")
        cfg = self.ensure_home()
        env = dict(os.environ, MICROSCOPE_CONFIG=str(cfg))
        if not (self.home/"output"/"meta.bin").exists():
            subprocess.run([self.binary,"build"], env=env,
                           capture_output=True, text=True, timeout=120)
        self._proc = subprocess.Popen([self.binary,"mcp"], stdin=subprocess.PIPE,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env)
        self._rpc("initialize", {"protocolVersion":"2024-11-05","capabilities":{},
            "clientInfo":{"name":"hermes-microscope","version":"0.1.0"}})

    def _rpc(self, method, params):
        self._id += 1
        req = {"jsonrpc":"2.0","id":self._id,"method":method,"params":params}
        self._proc.stdin.write(json.dumps(req)+"\n"); self._proc.stdin.flush()
        line = self._proc.stdout.readline()
        if not line:
            err = self._proc.stderr.read() if self._proc.stderr else ""
            raise RuntimeError(f"microscope-mem MCP closed: {err[:500]}")
        resp = json.loads(line)
        if "error" in resp:
            raise RuntimeError(str(resp["error"]))
        return resp.get("result", {})

    def call(self, tool, arguments):
        with self._lock:
            self._start()
            result = self._rpc("tools/call", {"name":tool,"arguments":arguments})
            parts = [c.get("text","") for c in result.get("content",[]) if c.get("type")=="text"]
            return "\n".join(p for p in parts if p)

    def remember(self, text, layer="long_term", importance=5, kind="observation",
                 subject=None, supersedes=None, is_reverie=False):
        args = {"text":text,"layer":layer,"importance":int(importance),"kind":kind,
                "source":"hermes","is_reverie":bool(is_reverie)}
        if subject: args["subject"]=subject
        if supersedes: args["supersedes"]=supersedes
        return self.call("memory_store", args)

    def recall(self, query, k=8):
        return self.call("memory_recall", {"query":query,"k":int(k)})

    def correct(self, text, subject=None, supersedes=None):
        # Correction stays beside original: new atom, kind=correction,
        # supersedes only when caller knows exact atom id. Never overwrite.
        return self.remember(text, importance=6, kind="correction",
                             subject=subject, supersedes=supersedes)

    def dream(self, text):
        return self.remember(text, layer="long_term", importance=5, is_reverie=True)

    def status(self):
        return self.call("memory_status", {})

    def close(self):
        if self._proc and self._proc.poll() is None:
            self._proc.terminate()
            try: self._proc.wait(timeout=5)
            except subprocess.TimeoutExpired: self._proc.kill()
        self._proc = None
