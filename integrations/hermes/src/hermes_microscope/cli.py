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
import argparse, json, platform, re, shutil, sys
from pathlib import Path
from .living import LivingMemory, LivingConfig, DEFAULT_SCHEDULE, normalize_schedule
from .client import profile_home, resolve_binary, resolve_home, saved_choices

TEMPLATES = Path(__file__).resolve().parents[2] / "templates"

def _hermes_home(args):
    """Active profile: --hermes-home > --profile > HERMES_HOME > default."""
    hh = getattr(args, "hermes_home", None)
    if isinstance(hh, (str, Path)) and hh:
        return profile_home(hh)
    profile = getattr(args, "profile", None)
    if not isinstance(profile, str):
        profile = None
    if profile:
        if profile == "default":
            return Path.home() / ".hermes"
        return Path.home() / ".hermes" / "profiles" / profile
    return profile_home()

def _profile_slug(hermes_home):
    hermes_home = Path(hermes_home)
    if hermes_home == Path.home() / ".hermes":
        return "default"
    if hermes_home.parent.name == "profiles":
        raw = hermes_home.name
    else:
        raw = hermes_home.name or "profile"
    slug = re.sub(r"[^A-Za-z0-9_.-]+", "-", raw).strip("-.") or "profile"
    return slug

def _living(args):
    hermes_home = _hermes_home(args)
    cfg_path = getattr(args, "config", None)
    if cfg_path:
        cfg = LivingConfig.load(cfg_path)
    else:
        # This profile's saved choices only (<profile>/microscope.json),
        # read before binary/home resolution, so CLI and daemon serve
        # the same profile the provider writes to.
        saved = saved_choices(hermes_home)
        cfg = LivingConfig(binary=saved.get("binary", ""),
                           home=saved.get("home", ""),
                           schedule=normalize_schedule(saved))
        home = resolve_home(getattr(args, "home", None) or cfg.home or None,
                            saved=saved, hermes_home=hermes_home)
        living_cfg = home / "living-config.json"
        if living_cfg.is_file():
            cfg = LivingConfig.load(living_cfg)
            if saved.get("binary") and not cfg.binary:
                cfg.binary = saved["binary"]
            if not cfg.home:
                cfg.home = str(home)
            # Profile setup intervals win and stay numeric.
            cfg.schedule = normalize_schedule({**cfg.schedule, **saved})
    return LivingMemory(binary=getattr(args, "binary", None),
                        home=getattr(args, "home", None), config=cfg,
                        hermes_home=hermes_home)

def _ask(prompt, default):
    try:
        v = input(f"{prompt} [{default}]: ").strip()
    except EOFError:
        v = ""
    return v or default

def cmd_setup(args):
    hermes_home = _hermes_home(args)
    saved = saved_choices(hermes_home)
    binary = resolve_binary(args.binary or saved.get("binary") or None)
    home = args.home or str(resolve_home(saved=saved, hermes_home=hermes_home))
    schedule = normalize_schedule(saved)
    if not args.yes:
        binary = _ask("microscope-mem executable (name on PATH or path)",
                      binary or "microscope-mem")
        home = _ask("Empty Microscope home for this profile (created, yours alone)", home)
        print("Candle embeddings stay ON (local, no API key). This is not optional.")
        for key, label in (("heartbeat_seconds", "Heartbeat seconds"),
                           ("consolidation_seconds", "Consolidation seconds"),
                           ("reflection_seconds", "Reflection seconds"),
                           ("dream_seconds", "Dream consolidation seconds"),
                           ("backup_seconds", "Backup seconds")):
            schedule[key] = int(_ask(label, str(schedule[key])))
    schedule = normalize_schedule(schedule)
    cfg = LivingConfig(binary=binary, home=home, schedule=schedule)
    living = LivingMemory(binary=binary, home=home, config=cfg,
                          hermes_home=hermes_home)
    living.ensure_home()
    cfg_path = Path(home).expanduser() / "living-config.json"
    cfg.save(cfg_path)
    # Profile-scoped setup choices, intervals numeric: provider, CLI and
    # service for this profile read exactly this file.
    hermes_home.mkdir(parents=True, exist_ok=True)
    choices = {"binary": binary, "home": str(living.home), **schedule}
    (hermes_home / "microscope.json").write_text(
        json.dumps(choices, indent=2), encoding="utf-8")
    print(json.dumps({"profile_home": str(hermes_home),
                      "home": str(living.home), "config": str(cfg_path),
                      "candle_embedding": True, "schedule": schedule,
                      "next": "hermes-microscope install-service"}, indent=2))
    return 0

def cmd_install_service(args):
    living = _living(args)
    hermes_home = _hermes_home(args)
    slug = _profile_slug(hermes_home)
    system = platform.system()
    if system == "Linux":
        src, dest = TEMPLATES / "systemd", Path.home() / ".config/systemd/user"
        files = [(f"microscope-living-{slug}.service", "microscope-living.service"),
                 (f"microscope-living-{slug}.timer", "microscope-living.timer")]
        hint = (f"systemctl --user daemon-reload && systemctl --user "
                f"enable --now microscope-living-{slug}.service")
    elif system == "Darwin":
        src, dest = TEMPLATES / "launchd", Path.home() / "Library/LaunchAgents"
        files = [(f"ai.microscope.living.{slug}.plist", "ai.microscope.living.plist")]
        hint = f"launchctl load ~/Library/LaunchAgents/ai.microscope.living.{slug}.plist"
    elif system == "Windows":
        src, dest = TEMPLATES / "windows", hermes_home / "microscope-living"
        files = [("install-task.ps1", "install-task.ps1"),
                 ("microscope-living.xml", "microscope-living.xml")]
        hint = "powershell -ExecutionPolicy Bypass -File install-task.ps1"
    else:
        print(f"unsupported OS {system}; run: hermes-microscope daemon"); return 1
    dest.mkdir(parents=True, exist_ok=True)
    written = []
    for dest_name, src_name in files:
        text = (src / src_name).read_text(encoding="utf-8") \
            .replace("__HERMES_HOME__", str(hermes_home)) \
            .replace("__PROFILE__", slug) \
            .replace("__HOME__", str(living.home)) \
            .replace("__BINARY__", living.binary or "microscope-mem") \
            .replace("__USER_HOME__", str(Path.home()))
        (dest / dest_name).write_text(text, encoding="utf-8")
        written.append(str(dest / dest_name))
    print(json.dumps({"profile": slug, "profile_home": str(hermes_home),
                      "written": written, "enable": hint}, indent=2))
    return 0

def main(argv=None):
    p = argparse.ArgumentParser(prog="hermes-microscope")
    p.add_argument("--binary"); p.add_argument("--home"); p.add_argument("--config")
    p.add_argument("--hermes-home", help="Hermes profile directory (default: HERMES_HOME or ~/.hermes)")
    p.add_argument("--profile", help="Hermes profile name (default profile: ~/.hermes)")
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
    if args.cmd == "setup": return cmd_setup(args)
    if args.cmd == "install-service": return cmd_install_service(args)
    living = _living(args)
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
