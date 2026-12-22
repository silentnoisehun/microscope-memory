import sys, tempfile
from pathlib import Path
sys.path.insert(0, str(Path(__file__).resolve().parents[1]/"src"))
from hermes_microscope import MicroscopeMemoryProvider, register
from hermes_microscope.client import MicroscopeClient

class FakeClient:
    def __init__(self): self.calls=[]; self.home=Path(tempfile.mkdtemp())
    def available(self): return True
    def ensure_home(self): return self.home/"config.toml"
    def remember(self, text, **kw): self.calls.append(("remember",text,kw)); return "stored"
    def recall(self, q, k=8): self.calls.append(("recall",q,k)); return "memory: tea"
    def correct(self, text, subject=None, supersedes=None):
        self.calls.append(("correct",text,subject,supersedes)); return "corrected"
    def dream(self, text): self.calls.append(("dream",text)); return "dream stored"
    def status(self): return "blocks: 3"
    def close(self): pass

def test_register_and_tools():
    fake=FakeClient(); p=MicroscopeMemoryProvider(client=fake)
    class Ctx:
        def register_memory_provider(self, prov): self.prov=prov
    ctx=Ctx(); register(ctx)
    assert ctx.prov.name=="microscope"
    names=[t["name"] for t in p.get_tool_schemas()]
    assert names==["microscope_remember","microscope_recall","microscope_correct","microscope_dream","microscope_status","microscope_health","microscope_backup","microscope_export"]
    assert p.handle_tool_call("microscope_remember",{"text":"likes tea"})=="stored"
    assert "tea" in p.prefetch("drink?")
    assert p.handle_tool_call("microscope_correct",{"text":"coffee now","subject":"drink"})=="corrected"
    assert p.handle_tool_call("microscope_dream",{"text":"flying"})=="dream stored"
    assert "never fact" in p.system_prompt_block()
    p.sync_turn("hi","hello"); p._sync_thread.join(timeout=5)
    assert any(c[0]=="remember" and "User: hi" in c[1] for c in fake.calls)
    print("mock tests OK")

def test_empty_home_config_candle():
    with tempfile.TemporaryDirectory() as d:
        c=MicroscopeClient(binary="/bin/true", home=Path(d)/"home")
        cfg=c.ensure_home()
        text=cfg.read_text()
        assert 'provider = "candle"' in text
        assert (Path(d)/"home"/"layers").is_dir()
    print("empty home config OK")

if __name__=="__main__":
    test_register_and_tools(); test_empty_home_config_candle()
