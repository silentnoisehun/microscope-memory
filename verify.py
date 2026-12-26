#!/usr/bin/env python3
"""certXiv v11 DEFAULT replay: extended 18-source benchmark checks.

Decodes base64 inputs from certxiv/v11/inputs/ into a temp dir and runs
certxiv/v11/verify_v11.py (62 checks: headline, strict finite-pool cap,
matched controls, contrast CIs, drifted experiment). Stdlib+numpy.
"""
import base64, pathlib, shutil, subprocess, sys, tempfile
HERE = pathlib.Path(__file__).resolve().parent
DATA = HERE / "certxiv" / "v11"
def decode(name, parts):
    if parts == 1:
        raw = (DATA / "inputs" / f"{name}.b64").read_bytes()
    else:
        raw = b"".join((DATA / "inputs" / f"{name}.b64.part{i:02d}").read_bytes() for i in range(parts))
    return base64.b64decode(raw)
with tempfile.TemporaryDirectory() as td:
    td = pathlib.Path(td)
    (td / "inputs").mkdir()
    shutil.copy(DATA / "verify_v11.py", td / "verify_v11.py")
    shutil.copy(DATA / "expected_v11.json", td / "expected_v11.json")
    for name, parts in [("corpus-v6.jsonl.gz",1),("controls_results_v10.json",1),
                        ("embeddings-f32.bin.gz",7),("transformed_embeddings.jsonl.gz",5)]:
        (td / "inputs" / name).write_bytes(decode(name, parts))
    r = subprocess.run([sys.executable, str(td / "verify_v11.py")], cwd=td)
    sys.exit(r.returncode)
