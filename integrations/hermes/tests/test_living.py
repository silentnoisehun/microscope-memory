import sys, tempfile, json
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))
from hermes_microscope import MicroscopeMemoryProvider, RULES_BLOCK
from hermes_microscope.living import LivingMemory

def fake_runner(calls):
    def run(argv, env):
        calls.append(argv)
        assert "MICROSCOPE_CONFIG" in env
        return 0, f"ok {' '.join(argv[1:])}"
    return run

def test_daemon_dry_run_and_steps():
    with tempfile.TemporaryDirectory() as d:
        calls = []
        living = LivingMemory(binary="/bin/true", home=Path(d) / "home",
                              runner=fake_runner(calls))
        plan = living.run_daemon(dry_run=True)
        assert plan["dry_run"] and "heartbeat" in plan["plan"]["due_now"]
        assert calls == []  # dry-run runs nothing
        result = living.run_daemon(duration=0.2, tick_seconds=0.05)
        ran = {r["step"] for r in result["ran"]}
        assert {"heartbeat", "consolidation", "reflection", "dream", "backup"} <= ran
        state = json.loads((Path(d) / "home" / "living-state.json").read_text())
        assert state["last"]["dream"]["rc"] == 0
        health = living.health()
        assert health["candle_embedding"] and health["ok"]
    print("daemon dry-run + steps OK")

def test_backup_restore_export_guard():
    with tempfile.TemporaryDirectory() as d:
        living = LivingMemory(binary="/bin/true", home=Path(d) / "home",
                              runner=fake_runner([]))
        living.ensure_home()
        (Path(d) / "home" / "layers" / "note.txt").write_text("tea")
        archive = living.backup()
        assert archive.exists()
        target = living.restore(archive, target_home=Path(d) / "restored")
        assert (target / "layers" / "note.txt").read_text() == "tea"
        # living home is never silently overwritten
        (Path(d) / "home" / "output" / "meta.bin").write_bytes(b"x")
        try:
            living.restore(archive)
            raise AssertionError("restore should refuse living home")
        except RuntimeError:
            pass
    print("backup/restore guard OK")

def test_candle_mandatory():
    with tempfile.TemporaryDirectory() as d:
        living = LivingMemory(binary="/bin/true", home=Path(d) / "home")
        cfg = living.ensure_home()
        cfg.write_text(cfg.read_text().replace('provider = "candle"',
                                               'provider = "none"'))
        try:
            living.ensure_home()
            raise AssertionError("non-candle config must be refused")
        except RuntimeError as e:
            assert "candle" in str(e)
    print("candle mandatory OK")

def test_rules_block():
    for phrase in ("never fact", "No recall, no claim", "Unknown stays unknown",
                   "beside the original", "Secrets are never stored"):
        assert phrase in RULES_BLOCK, phrase
    print("rules block OK")

if __name__ == "__main__":
    test_daemon_dry_run_and_steps()
    test_backup_restore_export_guard()
    test_candle_mandatory()
    test_rules_block()
