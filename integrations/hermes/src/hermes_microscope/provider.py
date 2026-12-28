"""Hermes MemoryProvider implementation.

Interface: agent.memory_provider.MemoryProvider (Hermes Agent).
Falls back to object base outside Hermes so unit tests run standalone.
"""
from __future__ import annotations
import json, logging, os, threading
from pathlib import Path
try:
    from agent.memory_provider import MemoryProvider
except Exception:  # standalone tests / older Hermes
    MemoryProvider = object
from .client import (MicroscopeClient, profile_home, resolve_binary,
                     resolve_home, saved_choices)
from .living import LivingMemory, DEFAULT_SCHEDULE, normalize_schedule

log = logging.getLogger(__name__)

TOOLS = [
 {"name":"microscope_remember","description":"Store a durable memory in Microscope. Use for decisions, preferences, facts worth keeping across sessions.",
  "parameters":{"type":"object","properties":{"text":{"type":"string"},"layer":{"type":"string","default":"long_term"},"importance":{"type":"integer","minimum":1,"maximum":10,"default":5},"kind":{"type":"string","enum":["observation","fact","preference","decision","correction","task","episode"],"default":"observation"},"subject":{"type":"string"}},"required":["text"]}},
 {"name":"microscope_recall","description":"Recall relevant memories from Microscope before answering about the past.",
  "parameters":{"type":"object","properties":{"query":{"type":"string"},"k":{"type":"integer","default":8}},"required":["query"]}},
 {"name":"microscope_correct","description":"Record a correction beside the original memory. Never overwrites; old entry stays, correction wins.",
  "parameters":{"type":"object","properties":{"text":{"type":"string"},"subject":{"type":"string"},"supersedes":{"type":"string","description":"Optional 32-hex atom id"}},"required":["text"]}},
 {"name":"microscope_dream","description":"Store a dream/reverie. Dream is never fact: stored with reverie provenance, excluded from fact recall.",
  "parameters":{"type":"object","properties":{"text":{"type":"string"}},"required":["text"]}},
 {"name":"microscope_status","description":"Microscope home status: blocks, depths, append log. Check before claiming memory is broken or empty.",
  "parameters":{"type":"object","properties":{}}},
 {"name":"microscope_health","description":"Living-memory health: home, candle embedding, binary, daemon state, last heartbeat/consolidation/dream/backup.",
  "parameters":{"type":"object","properties":{}}},
 {"name":"microscope_backup","description":"Backup the whole home to a local tar.gz archive in the home's own backups folder (owner request or schedule only). The destination is fixed by the plugin, never chosen by the model.",
  "parameters":{"type":"object","properties":{}}},
 {"name":"microscope_export","description":"Native .mscope export of the index into the home's own exports folder (owner request only). The destination is fixed by the plugin, never chosen by the model.",
  "parameters":{"type":"object","properties":{}}},
]

RULES_BLOCK = (
 "Microscope Memory is active: a local memory home, not a database.\n"
 "Rules so memory never lies:\n"
 "- Recall before claiming anything about the past. No recall, no claim.\n"
 "- Store only what was actually said or measured, one claim per entry, "
 "with source and uncertainty when they matter.\n"
 "- Corrections go beside the original, never over it. The correction wins, "
 "the old entry stays.\n"
 "- A dream is never fact. Dreams go to microscope_dream and are never "
 "cited as evidence.\n"
 "- Unknown stays unknown. Say so plainly; never invent a memory, a name, "
 "a date, or an identifier.\n"
 "- Conflicting memories: show the conflict, prefer the newer correction. "
 "The living user now outranks memory.\n"
 "- Secrets are never stored. One agent, one home, never shared by default.\n"
 "Full contract: RULES.md in the hermes-microscope-provider package.")

class MicroscopeMemoryProvider(MemoryProvider):
    def __init__(self, client=None, hermes_home=None):
        self.hermes_home = profile_home(hermes_home)
        self._client = client or MicroscopeClient(hermes_home=self.hermes_home)
        self._session_id = ""
        self._sync_thread = None
        self._agent_context = "primary"

    @property
    def name(self): return "microscope"

    def is_available(self):
        # Read this profile's saved setup choices before deciding: a
        # custom binary/home chosen in setup must count here, and a bare
        # "microscope-mem" default resolves through PATH.
        if isinstance(self._client, MicroscopeClient):
            self._client.apply_saved_choices(self.hermes_home)
        return self._client.available()

    def initialize(self, session_id, **kwargs):
        self._session_id = session_id or ""
        self._agent_context = kwargs.get("agent_context") or "primary"
        # One memory folder per profile: hermes_home is the active
        # profile directory; defaults, saved choices, CLI and service
        # all scope to it. An explicit client home still wins.
        self.hermes_home = profile_home(kwargs.get("hermes_home") or self.hermes_home)
        if isinstance(self._client, MicroscopeClient):
            self._client.apply_saved_choices(self.hermes_home)
        else:
            saved = saved_choices(self.hermes_home)
            if saved.get("binary"):
                self._client.binary = resolve_binary(saved["binary"])
            if getattr(self._client, "_home_explicit", False) is not True:
                self._client.home = resolve_home(saved=saved,
                                                 hermes_home=self.hermes_home)
        self._client.ensure_home()

    def system_prompt_block(self):
        return RULES_BLOCK

    def _living(self):
        saved = saved_choices(self.hermes_home)
        cfg_schedule = normalize_schedule(saved)
        from .living import LivingConfig
        return LivingMemory(binary=getattr(self._client, "binary", None),
                            home=getattr(self._client, "home", None),
                            config=LivingConfig(schedule=cfg_schedule),
                            hermes_home=self.hermes_home)

    def prefetch(self, query, *, session_id=""):
        if not query or not self.is_available(): return ""
        try:
            text = self._client.recall(query, k=8)
            return f"[Microscope recall]\n{text}" if text.strip() else ""
        except Exception as e:
            log.warning("microscope prefetch failed: %s", e); return ""

    def queue_prefetch(self, query, *, session_id=""):
        pass

    def sync_turn(self, user_content, assistant_content, *, session_id="", messages=None):
        if self._agent_context != "primary": return
        def _sync():
            try:
                if user_content:
                    self._client.remember(f"User: {user_content}", layer="session", importance=5, kind="episode")
                if assistant_content:
                    self._client.remember(f"Assistant: {assistant_content}", layer="session", importance=5, kind="episode")
            except Exception as e:
                log.warning("microscope sync_turn failed: %s", e)
        if self._sync_thread and self._sync_thread.is_alive():
            self._sync_thread.join(timeout=5.0)
        self._sync_thread = threading.Thread(target=_sync, daemon=True)
        self._sync_thread.start()

    def on_memory_write(self, action, target, content, metadata=None):
        if action in ("add","replace") and content:
            try: self._client.remember(str(content), importance=6, kind="fact", subject=str(target))
            except Exception as e: log.warning("microscope mirror failed: %s", e)

    def on_session_end(self, messages):
        if self._agent_context != "primary" or not messages: return
        try:
            texts = []
            for m in messages[-20:]:
                if isinstance(m, dict) and m.get("content"):
                    texts.append(f"{m.get('role','?')}: {str(m['content'])[:500]}")
            if texts:
                self._client.remember("Session summary:\n" + "\n".join(texts),
                    layer="session", importance=5, kind="episode",
                    subject=f"session:{self._session_id}")
        except Exception as e:
            log.warning("microscope session_end failed: %s", e)

    def on_pre_compress(self, messages):
        # Recall context so compression does not invent continuity.
        try:
            query = ""
            for m in reversed(messages or []):
                if isinstance(m, dict) and m.get("content"):
                    query = str(m["content"])[:300]; break
            return self.prefetch(query) if query else ""
        except Exception:
            return ""
    def shutdown(self): self._client.close()

    def get_tool_schemas(self): return TOOLS

    def handle_tool_call(self, tool_name, args, **kwargs):
        args = args or {}
        try:
            if tool_name == "microscope_remember":
                return self._client.remember(args["text"], layer=args.get("layer","long_term"),
                    importance=args.get("importance",5), kind=args.get("kind","observation"),
                    subject=args.get("subject"))
            if tool_name == "microscope_recall":
                return self._client.recall(args["query"], k=args.get("k",8))
            if tool_name == "microscope_correct":
                return self._client.correct(args["text"], subject=args.get("subject"),
                    supersedes=args.get("supersedes"))
            if tool_name == "microscope_dream":
                return self._client.dream(args["text"])
            if tool_name == "microscope_status":
                return self._client.status()
            if tool_name == "microscope_health":
                return json.dumps(self._living().health(), indent=2)
            if tool_name == "microscope_backup":
                return str(self._living().backup())  # dest is plugin-fixed
            if tool_name == "microscope_export":
                return str(self._living().export_archive())  # dest is plugin-fixed
            return json.dumps({"error": f"unknown tool {tool_name}"})
        except Exception as e:
            return json.dumps({"error": str(e)})

    def get_config_schema(self):
        return [
          {"key":"binary","type":"text","description":"microscope-mem executable name (resolved on PATH) or path; blank uses PATH","default":"microscope-mem"},
          {"key":"home","type":"text","description":"Microscope home for this profile; blank uses <profile>/microscope-home","default":""},
          {"key":"daemon","type":"boolean","description":"Living daemon autostart (heartbeat/consolidation/reflection/dream/backup)","default":True},
          {"key":"heartbeat_seconds","type":"integer","description":"Heartbeat interval in seconds","default":int(DEFAULT_SCHEDULE["heartbeat_seconds"])},
          {"key":"consolidation_seconds","type":"integer","description":"Consolidation interval in seconds","default":int(DEFAULT_SCHEDULE["consolidation_seconds"])},
          {"key":"reflection_seconds","type":"integer","description":"Reflection interval in seconds","default":int(DEFAULT_SCHEDULE["reflection_seconds"])},
          {"key":"dream_seconds","type":"integer","description":"Dream consolidation interval in seconds (reverie, never fact)","default":int(DEFAULT_SCHEDULE["dream_seconds"])},
          {"key":"backup_seconds","type":"integer","description":"Backup interval in seconds","default":int(DEFAULT_SCHEDULE["backup_seconds"])},
        ]

    def save_config(self, values, hermes_home):
        values = dict(values or {})
        # Intervals are saved as numbers, never strings, even if a setup
        # UI handed them back as text.
        for key, default in DEFAULT_SCHEDULE.items():
            if key in values:
                try:
                    values[key] = int(values[key])
                except Exception:
                    values[key] = int(default)
        self.hermes_home = profile_home(hermes_home)
        p = self.hermes_home / "microscope.json"
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(json.dumps(values, indent=2), encoding="utf-8")
        if isinstance(self._client, MicroscopeClient):
            self._client.apply_saved_choices(self.hermes_home)
        else:
            if values.get("binary"):
                self._client.binary = resolve_binary(values["binary"])
            self._client.home = resolve_home(values.get("home") or None,
                                             saved=values,
                                             hermes_home=self.hermes_home)

def register(ctx):
    ctx.register_memory_provider(MicroscopeMemoryProvider())
