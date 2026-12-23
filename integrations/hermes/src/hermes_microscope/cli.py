"""Config wizard + daemon CLI: hermes-microscope <command>

  setup       interactive wizard (or --yes with flags): empty home, candle
              embeddings, schedule, service template for this OS
  daemon      run the living-memory daemon (--dry-run prints the plan)
  health      health/status JSON
  step NAME   run one living step now (heartbeat|consolidation|reflection|dream|backup|doctor)
  backup      backup archive now
  restore A   restore archive into a new/empty home (--force to overwrite)
  export      native .mscope export
  install-service  print/write the autostart template for this OS
"""
from __future__ import annotations
import argparse, json, platform, shutil, sys
from pathlib import Path
from .living import LivingMemory, LivingConfig, DEFAULT_SCHEDULE
from .client import resolve_home, saved_choices

TEMPLATES = Path(__file__).resolve().parents[2] / "templates"

def _living(args):
    cfg_path = getattr(args, "config", None)
    if cfg_path:
        cfg = LivingConfig.load(cfg_path)
    else:
        # Same saved choices the provider reads (microscope.json), so the
        # daemon backs up the home the agent actually writes to. The
        # setup wizard's living-config.json in that home layers on top.
        saved = saved_choices()
        cfg = LivingConfig(binary=saved.get("binary", ""),
                           home=saved.get("home", ""))
        for key in DEFAULT_SCHEDULE:
            if key in saved:
                cfg.schedule[key] = saved[key]
        home = resolve_home(getattr(args, "home", None) or cfg.home or None,
                            saved=saved)
        living_cfg = home / "living-config.json"
        if living_cfg.is_file():
            cfg = LivingConfig.load(living_cfg)
            if saved.get("binary") and not cfg.binary:
                cfg.binary = saved["binary"]
            if not cfg.home:
                cfg.home = str(home)
    return LivingMemory(binary=getattr(args, "binary", None),
                        home=getattr(args, "home", None), config=cfg)

def _ask(prompt, default):
    try:
        v = input(f"{prompt} [{default}]: ").strip()
    except EOFError:
        v = ""
    return v or default

def cmd_setup(args):
    binary = args.binary or shutil.which("microscope-mem") or ""
    home = args.home or str(resolve_home(saved=saved_choices()))
    if not args.yes:
        binary = _ask("microscope-mem binary path", binary or "microscope-mem")
        home = _ask("Empty Microscope home (created, yours alone)", home)
        print("Candle embeddings stay ON (local, no API key). This is not optional.")
        for key, label in (("heartbeat_seconds", "Heartbeat seconds"),
                           ("consolidation_seconds", "Consolidation seconds"),
                           ("reflection_seconds", "Reflection seconds"),
                           ("dream_seconds", "Dream consolidation seconds"),
                           ("backup_seconds", "Backup seconds")):
            DEFAULT_SCHEDULE[key] = int(_ask(label, str(DEFAULT_SCHEDULE[key])))
    cfg = LivingConfig(binary=binary, home=home, schedule=dict(DEFAULT_SCHEDULE))
    cfg_path = Path(home).expanduser() / "living-config.json"
    living = LivingMemory(binary=binary, home=home, config=cfg)
    living.ensure_home()
    cfg.save(cfg_path)
    print(json.dumps({"home": str(living.home), "config": str(cfg_path),
                      "candle_embedding": True, "schedule": cfg.schedule,
                      "next": "hermes-microscope install-service"}, indent=2))
    return 0

def cmd_install_service(args):
    living = _living(args)
    system = platform.system()
    if system == "Linux":
        src, dest = TEMPLATES / "systemd", Path.home() / ".config/systemd/user"
        files = ["microscope-living.service", "microscope-living.timer"]
        hint = "systemctl --user daemon-reload && systemctl --user enable --now microscope-living.service"
    elif system == "Darwin":
        src, dest = TEMPLATES / "launchd", Path.home() / "Library/LaunchAgents"
        files = ["ai.microscope.living.plist"]
        hint = "launchctl load ~/Library/LaunchAgents/ai.microscope.living.plist"
    elif system == "Windows":
        src, dest = TEMPLATES / "windows", Path.home() / "microscope-living"
        files = ["install-task.ps1", "microscope-living.xml"]
        hint = "powershell -ExecutionPolicy Bypass -File install-task.ps1"
    else:
        print(f"unsupported OS {system}; run: hermes-microscope daemon"); return 1
    dest.mkdir(parents=True, exist_ok=True)
    written = []
    for name in files:
        text = (src / name).read_text(encoding="utf-8") \
            .replace("__HOME__", str(living.home)) \
            .replace("__BINARY__", living.binary or "microscope-mem") \
            .replace("__USER_HOME__", str(Path.home()))
        (dest / name).write_text(text, encoding="utf-8")
        written.append(str(dest / name))
    print(json.dumps({"written": written, "enable": hint}, indent=2))
    return 0

def main(argv=None):
    p = argparse.ArgumentParser(prog="hermes-microscope")
    p.add_argument("--binary"); p.add_argument("--home"); p.add_argument("--config")
    sub = p.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("setup"); s.add_argument("--yes", action="store_true")
    d = sub.add_parser("daemon")
    d.add_argument("--dry-run", action="store_true")
    d.add_argument("--duration", type=float)
    d.add_argument("--tick", type=float, default=30)
    sub.add_parser("health")
    st = sub.add_parser("step"); st.add_argument("name")
    b = sub.add_parser("backup"); b.add_argument("--dest")
    r = sub.add_parser("restore"); r.add_argument("archive")
    r.add_argument("--force", action="store_true")
    e = sub.add_parser("export"); e.add_argument("--dest")
    sub.add_parser("install-service")
    args = p.parse_args(argv)
    living = _living(args)
    if args.cmd == "setup": return cmd_setup(args)
    if args.cmd == "install-service": return cmd_install_service(args)
    if args.cmd == "daemon":
        print(json.dumps(living.run_daemon(duration=args.duration,
                                           tick_seconds=args.tick,
                                           dry_run=args.dry_run), indent=2))
    elif args.cmd == "health":
        print(json.dumps(living.health(), indent=2))
    elif args.cmd == "step":
        print(json.dumps(living.step(args.name), indent=2))
    elif args.cmd == "backup":
        print(living.backup(getattr(args, "dest", None)))
    elif args.cmd == "restore":
        print(living.restore(args.archive, force=args.force))
    elif args.cmd == "export":
        print(living.export_archive(getattr(args, "dest", None)))
    return 0

if __name__ == "__main__":
    sys.exit(main())
