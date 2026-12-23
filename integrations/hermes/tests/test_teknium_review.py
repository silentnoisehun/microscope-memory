import json, os, sys, tempfile, time
from pathlib import Path
from unittest import mock
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))
from hermes_microscope import MicroscopeMemoryProvider
from hermes_microscope.client import MicroscopeClient, child_env, MODEL_REVISION
from hermes_microscope.living import LivingMemory
from hermes_microscope import cli

ROOT = Path(__file__).resolve().parents[1]
TOOLS = ["microscope_remember","microscope_recall","microscope_correct",
         "microscope_dream","microscope_status","microscope_health",
         "microscope_backup","microscope_export"]

def test_backup_export_tools_have_no_dest_and_ignore_it():
    p = MicroscopeMemoryProvider(client=mock.Mock(home=Path(tempfile.mkdtemp())))
    for tool in p.get_tool_schemas():
        if tool["name"] in ("microscope_backup", "microscope_export"):
            assert "dest" not in tool["parameters"].get("properties", {}), tool
    with tempfile.TemporaryDirectory() as d:
        living = LivingMemory(binary="/bin/true", home=Path(d)/"home",
                              runner=lambda argv, env: (0, "ok"))
        p._living = lambda: living
        outside = Path(d)/"outside.tar.gz"
        result = Path(p.handle_tool_call("microscope_backup", {"dest": str(outside)}))
        assert not outside.exists()
        assert result.parent == Path(d)/"home"/"backups" and result.exists()
        outside2 = Path(d)/"outside.mscope"
        result2 = Path(p.handle_tool_call("microscope_export", {"dest": str(outside2)}))
        assert not outside2.exists()
        assert result2.parent == Path(d)/"home"/"exports"

def test_child_env_is_small():
    env = {"PATH":"/bin","HOME":"/home/x","LANG":"hu_HU.UTF-8","LC_ALL":"C",
           "HF_HOME":"/hf","HF_HUB_CACHE":"/hf/hub","OPENAI_API_KEY":"secret",
           "HERMES_TOKEN":"secret2","AWS_SECRET_ACCESS_KEY":"secret3"}
    with mock.patch.dict(os.environ, env, clear=True):
        got = child_env("/home/x/config.toml")
        living = LivingMemory(binary="/bin/true", home="/home/x")
        got2 = living.env()
    for got_env in (got, got2):
        assert got_env["MICROSCOPE_CONFIG"].endswith("config.toml")
        assert got_env["PATH"] == "/bin" and got_env["HOME"] == "/home/x"
        assert got_env["LANG"] == "hu_HU.UTF-8" and got_env["HF_HOME"] == "/hf"
        assert not any("SECRET" in k or "TOKEN" in k or "API_KEY" in k for k in got_env)

def test_saved_config_is_read_and_one_home():
    with tempfile.TemporaryDirectory() as d:
        hermes_home = Path(d)/"hermes"; hermes_home.mkdir()
        chosen = Path(d)/"chosen-home"
        (hermes_home/"microscope.json").write_text(json.dumps(
            {"binary":"/bin/true","home":str(chosen),"heartbeat_seconds":123}))
        fake = mock.Mock(); fake.home = Path(d)/"other"; fake.binary = ""
        fake.ensure_home.return_value = chosen/"config.toml"
        p = MicroscopeMemoryProvider(client=fake)
        with mock.patch.dict(os.environ, {}, clear=True):
            p.initialize("s1", hermes_home=str(hermes_home))
        assert fake.home == chosen, fake.home
        assert fake.binary == "/bin/true"
        # CLI/background reads the same saved choices (~/.hermes/microscope.json)
        with mock.patch.dict(os.environ, {"HOME": d}, clear=True):
            (Path(d)/".hermes").mkdir()
            (Path(d)/".hermes"/"microscope.json").write_text(json.dumps(
                {"binary":"/bin/true","home":str(chosen),"heartbeat_seconds":123}))
            living = cli._living(mock.Mock(config=None, binary=None, home=None))
        assert living.home == chosen
        assert living.config.schedule["heartbeat_seconds"] == 123

def test_explicit_home_not_overridden_by_initialize():
    with tempfile.TemporaryDirectory() as d:
        c = MicroscopeClient(binary="/bin/true", home=Path(d)/"explicit")
        p = MicroscopeMemoryProvider(client=c)
        p.initialize("s", hermes_home=d)
        assert c.home == Path(d)/"explicit"

def test_timeout_stderr_drain_and_restart():
    with tempfile.TemporaryDirectory() as d:
        script = Path(d)/"fake-mem"
        script.write_text(
            "#!/usr/bin/env python3\n"
            "import sys, json, time\n"
            "for line in sys.stdin:\n"
            "    req=json.loads(line)\n"
            "    if req['method']=='initialize':\n"
            "        print(json.dumps({'jsonrpc':'2.0','id':req['id'],'result':{}}), flush=True)\n"
            "    else:\n"
            "        sys.stderr.write('x'*200000); sys.stderr.flush(); time.sleep(30)\n")
        script.chmod(0o755)
        home = Path(d)/"home"; (home/"output").mkdir(parents=True)
        (home/"output"/"meta.bin").write_bytes(b"x")
        c = MicroscopeClient(binary=str(script), home=home, timeout=0.5)
        started = time.time()
        try:
            c.status(); raise AssertionError("stall must time out")
        except TimeoutError:
            pass
        assert time.time() - started < 10
        # process was restarted (fresh, initialized) instead of left stalled
        assert c._proc is not None and c._proc.poll() is None
        c.close()

def test_readme_and_plugin_yaml():
    readme = (ROOT/"README.md").read_text()
    assert "Hugging Face" in readme and "first" in readme.lower()
    assert MODEL_REVISION in readme
    assert "nothing leaves" not in readme
    for rel in ("plugin.yaml", "plugins/memory/microscope/plugin.yaml"):
        text = (ROOT/rel).read_text()
        assert "provides_tools" in text, rel
        for name in TOOLS:
            assert name in text, (rel, name)

if __name__ == "__main__":
    test_backup_export_tools_have_no_dest_and_ignore_it()
    test_child_env_is_small()
    test_saved_config_is_read_and_one_home()
    test_explicit_home_not_overridden_by_initialize()
    test_timeout_stderr_drain_and_restart()
    test_readme_and_plugin_yaml()
    print("teknium review tests OK")
