import json, os, sys, tempfile, tomllib
from pathlib import Path
from unittest import mock
sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "src"))
from hermes_microscope import MicroscopeMemoryProvider, cli
from hermes_microscope.client import MicroscopeClient, render_config, resolve_binary
from hermes_microscope.living import LivingConfig, LivingMemory, normalize_schedule

ROOT = Path(__file__).resolve().parents[1]

def fake_binary(d, name="microscope-mem"):
    p = Path(d)/name
    p.write_text("#!/usr/bin/env python3\nimport sys,json\n"
                 "for line in sys.stdin:\n"
                 " r=json.loads(line)\n"
                 " if r['method']=='initialize': print(json.dumps({'jsonrpc':'2.0','id':r['id'],'result':{}}),flush=True)\n"
                 " elif r['params'].get('name')=='memory_store': print(json.dumps({'jsonrpc':'2.0','id':r['id'],'result':{'content':[{'type':'text','text':'stored'}]}}),flush=True)\n"
                 " else: print(json.dumps({'jsonrpc':'2.0','id':r['id'],'result':{'content':[{'type':'text','text':'recall: default setup works'}]}}),flush=True)\n")
    p.chmod(0o755)
    return p

def test_one_home_per_profile_defaults_cli_service():
    with tempfile.TemporaryDirectory() as d:
        a = Path(d)/"profiles"/"coder"; b = Path(d)/"profiles"/"personal"
        a.mkdir(parents=True); b.mkdir(parents=True)
        with mock.patch.dict(os.environ, {}, clear=True):
            pa = MicroscopeMemoryProvider(hermes_home=a)
            pb = MicroscopeMemoryProvider(hermes_home=b)
            pa.initialize("s", hermes_home=str(a)); pb.initialize("s", hermes_home=str(b))
            assert pa._client.home == a/"microscope-home"
            assert pb._client.home == b/"microscope-home"
            assert pa._client.home != pb._client.home
            # CLI for profile A reads only A's choices, never B's.
            (a/"microscope.json").write_text(json.dumps({"binary":"/bin/true","home":str(a/"chosen"),"heartbeat_seconds":"123"}))
            (b/"microscope.json").write_text(json.dumps({"binary":"/bin/false","home":str(b/"chosen"),"heartbeat_seconds":999}))
            living = cli._living(mock.Mock(config=None,binary=None,home=None,hermes_home=str(a),profile=None))
            assert living.home == a/"chosen"
            assert living.config.schedule["heartbeat_seconds"] == 123
            assert isinstance(living.config.schedule["heartbeat_seconds"], int)

def test_saved_choices_before_availability_and_path_default():
    with tempfile.TemporaryDirectory() as d:
        bindir = Path(d)/"bin"; bindir.mkdir(); fake_binary(bindir)
        profile = Path(d)/"profile"; profile.mkdir()
        (profile/"microscope.json").write_text(json.dumps({"binary":"microscope-mem"}))
        env = {"PATH": str(bindir), "HOME": d}
        with mock.patch.dict(os.environ, env, clear=True):
            assert resolve_binary("microscope-mem") == str(bindir/"microscope-mem")
            p = MicroscopeMemoryProvider(hermes_home=profile)
            assert p.is_available() is True
            assert p._client.binary == str(bindir/"microscope-mem")

def test_intervals_numeric_schema_save_and_load():
    p = MicroscopeMemoryProvider()
    schema = {x["key"]: x for x in p.get_config_schema()}
    for key in ("heartbeat_seconds","consolidation_seconds","reflection_seconds","dream_seconds","backup_seconds"):
        assert schema[key]["type"] == "integer"
        assert isinstance(schema[key]["default"], int)
    assert normalize_schedule({"heartbeat_seconds":"42"})["heartbeat_seconds"] == 42
    with tempfile.TemporaryDirectory() as d:
        p.save_config({"binary":"microscope-mem","home":"","heartbeat_seconds":"42"}, d)
        saved = json.loads((Path(d)/"microscope.json").read_text())
        assert saved["heartbeat_seconds"] == 42 and isinstance(saved["heartbeat_seconds"], int)
        cfgp = Path(d)/"living.json"; cfgp.write_text(json.dumps({"schedule":{"heartbeat_seconds":"7"}}))
        assert LivingConfig.load(cfgp).schedule["heartbeat_seconds"] == 7

def test_default_setup_recall():
    with tempfile.TemporaryDirectory() as d:
        bindir = Path(d)/"bin"; bindir.mkdir(); fake_binary(bindir)
        profile = Path(d)/"profiles"/"coder"; profile.mkdir(parents=True)
        env = {"PATH": str(bindir)+":/usr/bin:/bin", "HOME": d, "HERMES_HOME": str(profile)}
        with mock.patch.dict(os.environ, env, clear=True):
            assert cli.main(["--hermes-home", str(profile), "setup", "--yes"]) == 0
            choices = json.loads((profile/"microscope.json").read_text())
            assert choices["home"] == str(profile/"microscope-home")
            assert isinstance(choices["heartbeat_seconds"], int)
            p = MicroscopeMemoryProvider(hermes_home=profile)
            assert p.is_available() is True
            p.initialize("s", hermes_home=str(profile))
            assert "default setup works" in p.handle_tool_call("microscope_recall", {"query":"works?"})
            p.shutdown()

def test_windows_toml_paths():
    text = render_config(Path(r"C:\Users\mate\microscope-home"))
    data = tomllib.loads(text)
    assert data["paths"]["layers_dir"].endswith("layers")
    assert "C:" in data["paths"]["layers_dir"]
    assert data["embedding"]["provider"] == "candle"
    assert data["embedding"]["model_revision"] == "1110a243fdf4706b3f48f1d95db1a4f5529b4d41"

def test_minimum_release_documented():
    readme = (ROOT/"README.md").read_text()
    assert "2.1.3" in readme and "minimum" in readme.lower()

if __name__ == "__main__":
    test_one_home_per_profile_defaults_cli_service()
    test_saved_choices_before_availability_and_path_default()
    test_intervals_numeric_schema_save_and_load()
    test_default_setup_recall()
    test_windows_toml_paths()
    test_minimum_release_documented()
    print("teknium profile review tests OK")
