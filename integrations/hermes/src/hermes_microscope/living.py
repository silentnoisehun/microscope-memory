"""Living-memory supervisor: heartbeat, consolidation, dream, reflection.

Runs the microscope-mem binary's own commands on a schedule so the home
actually lives between conversations, not only when the agent talks.
Candle embeddings are mandatory: a config without them is refused, never
silently downgraded.
"""
from __future__ import annotations
import json, os, shutil, subprocess, tarfile, time
from dataclasses import dataclass, field, asdict
from datetime import datetime, timezone
from pathlib import Path
from .client import (child_env, resolve_home, saved_choices, MODEL_REVISION,
                     profile_home, render_config, resolve_binary)

DEFAULT_SCHEDULE = {
    "heartbeat_seconds": 900,        # 15 min: health + status pulse
    "consolidation_seconds": 7200,   # 2 h: rebuild (append log -> index)
    "reflection_seconds": 21600,     # 6 h: introspect
    "dream_seconds": 86400,          # 24 h: dream consolidation (reverie, never fact)
    "backup_seconds": 86400,         # 24 h: backup archive, keep last N
    "backup_keep": 7,
}

def numeric_interval(value, default):
    """Intervals stay numeric even if a setup UI saved them as strings."""
    try:
        if isinstance(value, bool):
            raise ValueError
        return int(value)
    except Exception:
        return int(default)

def normalize_schedule(schedule):
    out = dict(DEFAULT_SCHEDULE)
    for key, default in DEFAULT_SCHEDULE.items():
        if key in (schedule or {}):
            out[key] = numeric_interval(schedule[key], default)
    return out

def utcnow():
    return datetime.now(timezone.utc).isoformat()

@dataclass
class LivingConfig:
    binary: str = ""
    home: str = ""
    schedule: dict = field(default_factory=lambda: dict(DEFAULT_SCHEDULE))
    enabled: dict = field(default_factory=lambda: {
        "heartbeat": True, "consolidation": True, "reflection": True,
        "dream": True, "backup": True})

    @classmethod
    def load(cls, path):
        p = Path(path).expanduser()
        if p.exists():
            data = json.loads(p.read_text(encoding="utf-8"))
            cfg = cls(binary=data.get("binary", ""), home=data.get("home", ""))
            merged = dict(data.get("schedule", {}) or {})
            # microscope.json (hermes memory setup) is flat: schedule keys
            # sit beside binary/home instead of under "schedule".
            for key in DEFAULT_SCHEDULE:
                if key in data:
                    merged[key] = data[key]
            cfg.schedule = normalize_schedule(merged)
            cfg.enabled.update(data.get("enabled", {}))
            return cfg
        return cls()

    def save(self, path):
        self.schedule = normalize_schedule(self.schedule)
        p = Path(path).expanduser(); p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(json.dumps(asdict(self), indent=2), encoding="utf-8")
        return p

class LivingMemory:
    """One empty home, one agent. Never touches another agent's home."""
    def __init__(self, binary=None, home=None, config=None, runner=None,
                 hermes_home=None):
        self.config = config or LivingConfig()
        self.config.schedule = normalize_schedule(self.config.schedule)
        self.hermes_home = profile_home(hermes_home)
        saved = saved_choices(self.hermes_home)
        self.binary = resolve_binary(binary or self.config.binary or None,
                                     saved=saved)
        self.home = resolve_home(home or self.config.home or None,
                                 saved=saved, hermes_home=self.hermes_home)
        self._runner = runner  # injectable for tests: fn(argv, env) -> (rc, out)
        self.state_path = self.home / "living-state.json"

    # -- home / candle guard -------------------------------------------------
    def ensure_home(self):
        for d in ("layers", "output", "tmp", "backups", "exports"):
            (self.home / d).mkdir(parents=True, exist_ok=True)
        cfg = self.home / "config.toml"
        if not cfg.exists():
            cfg.write_text(render_config(self.home), encoding="utf-8")
        self.assert_candle(cfg)
        return cfg

    @staticmethod
    def assert_candle(cfg_path):
        text = Path(cfg_path).read_text(encoding="utf-8")
        if 'provider = "candle"' not in text:
            raise RuntimeError(
                "Microscope embeddings must stay candle — refusing to run "
                "with embeddings off/mock/silent fallback. Fix config.toml.")

    def env(self):
        # Same small environment as the MCP client: Hermes keys stay out.
        return child_env(self.home / "config.toml")

    def run_cmd(self, *args, timeout=300):
        if self._runner:
            return self._runner([self.binary, *args], self.env())
        self.binary = resolve_binary(self.binary)
        if not self.binary or not Path(self.binary).exists():
            raise RuntimeError("microscope-mem binary not found on PATH; set MICROSCOPE_BIN")
        r = subprocess.run([self.binary, *args], env=self.env(),
                           capture_output=True, text=True, timeout=timeout)
        return r.returncode, (r.stdout + r.stderr).strip()

    # -- state / health ------------------------------------------------------
    def _state(self):
        if self.state_path.exists():
            try: return json.loads(self.state_path.read_text(encoding="utf-8"))
            except Exception: pass
        return {"started_at": utcnow(), "last": {}, "errors": []}

    def _save_state(self, state):
        self.home.mkdir(parents=True, exist_ok=True)
        self.state_path.write_text(json.dumps(state, indent=2), encoding="utf-8")

    def health(self):
        cfg = self.ensure_home()
        checks = {
            "home": str(self.home), "config": str(cfg),
            "candle_embedding": True,
            "binary": self.binary or None,
            "binary_exists": bool(resolve_binary(self.binary) and Path(resolve_binary(self.binary)).exists()),
            "index_built": (self.home / "output" / "meta.bin").exists(),
            "state": self._state(), "checked_at": utcnow(),
        }
        checks["ok"] = checks["binary_exists"]
        if checks["binary_exists"] and not self._runner:
            try:
                rc, out = self.run_cmd("stats", timeout=60)
                checks["stats_rc"] = rc; checks["stats"] = out[:2000]
            except Exception as e:
                checks["ok"] = False; checks["stats_error"] = str(e)
        return checks

    # -- scheduled living steps ---------------------------------------------
    def step(self, name):
        """Run one living step now; record it; never raise into the daemon."""
        self.ensure_home()
        state = self._state()
        try:
            if name == "heartbeat":
                rc, out = self.run_cmd("stats", timeout=60)
            elif name == "consolidation":
                rc, out = self.run_cmd("rebuild")
            elif name == "reflection":
                rc, out = self.run_cmd("introspect")
            elif name == "dream":
                rc, out = self.run_cmd("dream")  # reverie only, never fact
            elif name == "backup":
                out = str(self.backup()); rc = 0
            elif name == "doctor":
                rc, out = self.run_cmd("doctor")
            else:
                raise ValueError(f"unknown living step {name}")
            state["last"][name] = {"at": utcnow(), "rc": rc, "out": out[:1000]}
            result = {"step": name, "rc": rc, "out": out[:1000]}
        except Exception as e:
            state["errors"] = (state.get("errors", []) + [
                {"step": name, "at": utcnow(), "error": str(e)}])[-20:]
            result = {"step": name, "rc": -1, "error": str(e)}
        self._save_state(state)
        return result

    def due_steps(self, now=None):
        now = now or time.time()
        state = self._state(); due = []
        for name, key in (("heartbeat", "heartbeat_seconds"),
                          ("consolidation", "consolidation_seconds"),
                          ("reflection", "reflection_seconds"),
                          ("dream", "dream_seconds"),
                          ("backup", "backup_seconds")):
            if not self.config.enabled.get(name, True):
                continue
            last = state.get("last", {}).get(name, {}).get("at")
            if not last:
                due.append(name); continue
            try:
                last_ts = datetime.fromisoformat(last).timestamp()
            except Exception:
                due.append(name); continue
            if now - last_ts >= numeric_interval(self.config.schedule.get(key), DEFAULT_SCHEDULE[key]):
                due.append(name)
        return due

    def run_daemon(self, duration=None, tick_seconds=30, dry_run=False):
        """Pre-configured daemon loop. dry_run prints the plan, runs nothing."""
        plan = {"home": str(self.home), "binary": self.binary,
                "schedule": self.config.schedule, "enabled": self.config.enabled,
                "due_now": self.due_steps()}
        if dry_run:
            return {"dry_run": True, "plan": plan}
        self.ensure_home()
        deadline = time.time() + duration if duration else None
        ran = []
        while True:
            for name in self.due_steps():
                ran.append(self.step(name))
            if deadline and time.time() >= deadline:
                break
            if deadline is None:
                time.sleep(tick_seconds)
            else:
                time.sleep(min(tick_seconds, max(0.1, deadline - time.time())))
                if time.time() >= deadline:
                    break
        return {"ran": ran, "plan": plan}

    # -- backup / restore / export ------------------------------------------
    @staticmethod
    def _unique(path):
        """Never overwrite an existing archive: add -2, -3, ... instead."""
        if not path.exists():
            return path
        stem = path.name
        for suffix in (".tar.gz", ".mscope"):
            if stem.endswith(suffix):
                stem, ext = stem[:-len(suffix)], suffix
                break
        else:
            stem, ext = path.stem, path.suffix
        n = 2
        while True:
            candidate = path.parent / f"{stem}-{n}{ext}"
            if not candidate.exists():
                return candidate
            n += 1

    def backup(self, dest=None):
        self.ensure_home()
        stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
        dest = Path(dest).expanduser() if dest else self._unique(
            self.home / "backups" / f"microscope-home-{stamp}.tar.gz")
        dest.parent.mkdir(parents=True, exist_ok=True)
        with tarfile.open(dest, "w:gz") as tar:
            for name in ("config.toml", "layers", "output", "living-state.json"):
                p = self.home / name
                if p.exists():
                    tar.add(p, arcname=name)
        keep = int(self.config.schedule.get("backup_keep", 7))
        backups = sorted((self.home / "backups").glob("microscope-home-*.tar.gz"))
        for old in backups[:-keep] if keep > 0 else []:
            old.unlink()
        return dest

    def restore(self, archive, target_home=None, force=False):
        """Restore into an empty/new home only, unless force. Never clobbers
        a living home silently."""
        target = Path(target_home).expanduser() if target_home else self.home
        if (target / "output" / "meta.bin").exists() and not force:
            raise RuntimeError(
                f"{target} already holds a living home; restore to a new "
                "home or pass force=True explicitly.")
        target.mkdir(parents=True, exist_ok=True)
        with tarfile.open(Path(archive).expanduser(), "r:gz") as tar:
            for member in tar.getmembers():
                if member.name.startswith("/") or ".." in Path(member.name).parts:
                    raise RuntimeError(f"unsafe path in archive: {member.name}")
            tar.extractall(target)
        self.assert_candle(target / "config.toml")
        return target

    def export_archive(self, dest=None):
        """Native .mscope export via the binary."""
        self.ensure_home()
        stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
        dest = Path(dest).expanduser() if dest else self._unique(
            self.home / "exports" / f"microscope-{stamp}.mscope")
        dest.parent.mkdir(parents=True, exist_ok=True)
        rc, out = self.run_cmd("export", str(dest))
        if rc != 0:
            raise RuntimeError(f"export failed rc={rc}: {out[:500]}")
        return dest
