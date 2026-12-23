"""MCP stdio client for a local microscope-mem binary. Empty home only."""
from __future__ import annotations
import collections, json, os, queue, shutil, subprocess, threading
from pathlib import Path

# Pinned Hugging Face revision of the default candle embedding model.
# The binary downloads these files on first use (see README); a moving
# `main` would silently change the embedding space under a living home.
MODEL_ID = "sentence-transformers/all-MiniLM-L6-v2"
MODEL_REVISION = "1110a243fdf4706b3f48f1d95db1a4f5529b4d41"

CONFIG_TEMPLATE = """[paths]
layers_dir = "{home}/layers"
output_dir = "{home}/output"
temp_dir = "{home}/tmp"
[embedding]
provider = "candle"
model = "sentence-transformers/all-MiniLM-L6-v2"
model_revision = "1110a243fdf4706b3f48f1d95db1a4f5529b4d41"
dim = 384
max_depth = 5
[hooks]
enabled = true
read_only = false
write_enabled = true
min_importance = 5
"""

# The one default home, shared by provider, setup wizard and daemon.
DEFAULT_HOME = Path.home() / ".microscope-hermes"

_ENV_ALLOW = ("PATH", "HOME", "USERPROFILE", "LANG", "LANGUAGE",
              "HF_HOME", "HF_HUB_CACHE", "HUGGINGFACE_HUB_CACHE",
              "TRANSFORMERS_CACHE", "XDG_CACHE_HOME")

def child_env(config_path):
    """Small environment for the microscope-mem subprocess.

    Hermes' own keys must not leak into the memory binary: only PATH,
    HOME, locale and the Hugging Face cache settings pass through,
    plus MICROSCOPE_CONFIG pointing at this home's config.
    """
    env = {k: os.environ[k] for k in _ENV_ALLOW if k in os.environ}
    env.update({k: v for k, v in os.environ.items() if k.startswith("LC_")})
    env["MICROSCOPE_CONFIG"] = str(config_path)
    return env

def saved_choices(hermes_home=None):
    """Choices saved by `hermes memory setup` in microscope.json.

    Read back by provider, CLI and daemon alike, so all three use the
    same binary and the same one memory home. Missing/broken file: {}.
    """
    candidates = []
    if hermes_home:
        candidates.append(Path(hermes_home) / "microscope.json")
    candidates.append(Path.home() / ".hermes" / "microscope.json")
    for p in candidates:
        try:
            if p.is_file():
                data = json.loads(p.read_text(encoding="utf-8"))
                if isinstance(data, dict):
                    return data
        except Exception:
            return {}
    return {}

def resolve_home(explicit=None, saved=None):
    """One home: explicit > MICROSCOPE_HOME > saved choice > default."""
    saved = saved or {}
    return Path(explicit or os.environ.get("MICROSCOPE_HOME")
                or saved.get("home")
                or Path.home() / ".microscope-hermes").expanduser()

class MicroscopeClient:
    def __init__(self, binary=None, home=None, timeout=30):
        self._binary_explicit = bool(binary or os.environ.get("MICROSCOPE_BIN"))
        self._home_explicit = bool(home or os.environ.get("MICROSCOPE_HOME"))
        self.binary = binary or os.environ.get("MICROSCOPE_BIN") or shutil.which("microscope-mem")
        self.home = resolve_home(home)
        self.timeout = timeout
        self._proc = None
        self._id = 0
        self._lock = threading.Lock()
        self._responses = queue.Queue()
        self._stderr_lines = collections.deque(maxlen=50)
        self._restarting = False

    def available(self):
        return bool(self.binary and Path(self.binary).exists())

    def ensure_home(self):
        for d in ("layers","output","tmp","backups","exports"):
            (self.home/d).mkdir(parents=True, exist_ok=True)
        cfg = self.home/"config.toml"
        if not cfg.exists():
            cfg.write_text(CONFIG_TEMPLATE.format(home=self.home), encoding="utf-8")
        return cfg

    # -- subprocess plumbing: stderr drained as it arrives, replies timed --
    def _drain_stderr(self, proc):
        try:
            for line in proc.stderr:
                self._stderr_lines.append(line.rstrip())
        except Exception:
            pass

    def _drain_stdout(self, proc, responses):
        try:
            for line in proc.stdout:
                responses.put(line)
        except Exception:
            pass
        responses.put(None)  # EOF marker

    def _start(self):
        if self._proc and self._proc.poll() is None:
            return
        if not self.available():
            raise RuntimeError("microscope-mem binary not found; set MICROSCOPE_BIN")
        cfg = self.ensure_home()
        env = child_env(cfg)
        if not (self.home/"output"/"meta.bin").exists():
            subprocess.run([self.binary,"build"], env=env,
                           capture_output=True, text=True, timeout=120)
        proc = subprocess.Popen([self.binary,"mcp"], stdin=subprocess.PIPE,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env)
        self._proc = proc
        self._responses = queue.Queue()
        threading.Thread(target=self._drain_stderr, args=(proc,), daemon=True).start()
        threading.Thread(target=self._drain_stdout,
                         args=(proc, self._responses), daemon=True).start()
        self._rpc("initialize", {"protocolVersion":"2024-11-05","capabilities":{},
            "clientInfo":{"name":"hermes-microscope","version":"0.2.0"}})

    def _kill(self):
        proc, self._proc = self._proc, None
        if proc and proc.poll() is None:
            proc.terminate()
            try: proc.wait(timeout=5)
            except subprocess.TimeoutExpired: proc.kill()

    def _restart(self):
        """Replace a stalled/dead process so the next call starts clean."""
        if self._restarting:
            self._kill(); return
        self._restarting = True
        try:
            self._kill()
            self._start()
        except Exception:
            self._kill()
        finally:
            self._restarting = False

    def _rpc(self, method, params):
        self._id += 1
        req = {"jsonrpc":"2.0","id":self._id,"method":method,"params":params}
        try:
            self._proc.stdin.write(json.dumps(req)+"\n"); self._proc.stdin.flush()
        except (BrokenPipeError, OSError) as e:
            self._restart()
            raise RuntimeError(f"microscope-mem MCP closed: {e}")
        try:
            line = self._responses.get(timeout=self.timeout)
        except queue.Empty:
            # Never hang a chat on a stalled binary: restart it, then fail
            # this call loudly instead of retrying a possibly-applied write.
            self._restart()
            raise TimeoutError(
                f"microscope-mem did not reply within {self.timeout}s "
                f"(restarted); stderr tail: {' | '.join(list(self._stderr_lines)[-3:])[:300]}")
        if line is None:
            err = " | ".join(list(self._stderr_lines)[-5:])
            self._restart()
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
        self._kill()
