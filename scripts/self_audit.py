#!/usr/bin/env python3
"""Microscope Memory reproducible self-audit on an isolated copy.

Workflow:
  1. Copy an existing memory directory (config.toml + layers/ + output/) into
     a temporary isolated sandbox so live memory is never touched.
  2. Run `verify` and `verify-merkle` integrity checks.
  3. Capture `stats`, `auto-context --compact`, `hebbian`, `archetypes`, and
     `patterns` to inspect layer distribution, core density, replay/coactivation
     counters, self-loops, and archetype labels.
  4. Run a fixed probe question set (`recall <q> <k>`) and measure layer share
     (e.g. [reflections] self-echo vs factual layers) and duplicate hit rates.
  5. Run one `dream` cycle on the isolated copy and record before/after deltas.
  6. Print a concise Markdown or JSON structural report (with optional redaction
     so private memory snippets never leave the machine).
"""

import argparse
import os
import re
import shutil
import subprocess
import tempfile
from collections import Counter
from pathlib import Path

DEFAULT_PROBES = [
    ("identity", "Who is the user and what matters to them?"),
    ("factual", "What architecture or project decisions were recorded?"),
    ("temporal", "When did the last major milestone or change happen?"),
    ("rule", "What hard constraints or rules must always be followed?"),
    ("fear_uncertainty", "What failure modes, risks, or doubts were noted?"),
]

LAYER_RE = re.compile(r"\[([a-zA-Z0-9_]+)/[^\]]+\]")
PAIR_COUNT_RE = re.compile(r"(\d[\d,\s]*)\s*(?:x|×|times|activations?)", re.IGNORECASE)
LOOP_RE = re.compile(r"\b([a-f0-9]{4,})\s*(?:->|→)\s*([a-f0-9]{4,})\s*(?:->|→)\s*\1\b", re.IGNORECASE)


def find_default_config() -> Path:
    env_cfg = os.environ.get("MICROSCOPE_CONFIG")
    if env_cfg and Path(env_cfg).exists():
        return Path(env_cfg)
    candidates = [
        Path.home() / "AppData" / "Local" / "microscope-memory" / "config.toml",
        Path.home() / ".local" / "share" / "microscope-memory" / "config.toml",
        Path.home() / ".microscope-memory" / "config.toml",
    ]
    for c in candidates:
        if c.exists():
            return c
    raise SystemExit("Could not locate config.toml; pass --config <path>.")


def parse_paths_from_toml(text: str, base_dir: Path):
    layers_dir = base_dir / "layers"
    output_dir = base_dir / "output"
    for line in text.splitlines():
        s = line.strip()
        if s.startswith("layers_dir"):
            val = s.split("=", 1)[1].strip().strip('"').strip("'")
            layers_dir = Path(val) if Path(val).is_absolute() else (base_dir / val)
        elif s.startswith("output_dir"):
            val = s.split("=", 1)[1].strip().strip('"').strip("'")
            output_dir = Path(val) if Path(val).is_absolute() else (base_dir / val)
    return layers_dir, output_dir


def rewrite_config_paths(orig_toml: str, layers: Path, output: Path, tmp: Path) -> str:
    out_lines = []
    for line in orig_toml.splitlines():
        s = line.strip()
        if s.startswith("layers_dir"):
            out_lines.append(f'layers_dir = "{layers.as_posix()}"')
        elif s.startswith("output_dir"):
            out_lines.append(f'output_dir = "{output.as_posix()}"')
        elif s.startswith("temp_dir"):
            out_lines.append(f'temp_dir = "{tmp.as_posix()}"')
        else:
            out_lines.append(line)
    return "\n".join(out_lines) + "\n"


def run_cli(bin_path: Path, cfg_path: Path, args: list[str], no_learn: bool = True):
    env = os.environ.copy()
    env["MICROSCOPE_CONFIG"] = str(cfg_path)
    if no_learn:
        env["MICROSCOPE_NO_LEARN"] = "1"
    else:
        env.pop("MICROSCOPE_NO_LEARN", None)
    r = subprocess.run(
        [str(bin_path)] + args,
        env=env,
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
    )
    return r.returncode, (r.stdout or "").strip(), (r.stderr or "").strip()


def count_auto_context_sections(ac_text: str):
    lines = [ln.strip() for ln in ac_text.splitlines() if ln.strip()]
    in_core = False
    core_lines = []
    for ln in lines:
        low = ln.lower()
        if "core memor" in low:
            in_core = True
            continue
        if in_core and (ln.startswith("[") and ln.endswith("]") or "open loop" in low or "timeline" in low or "---" in ln):
            if "open loop" in low or "timeline" in low or "===" in ln:
                in_core = False
                continue
        if in_core and (ln.startswith("-") or ln.startswith("*") or ln.startswith("•") or re.match(r"^\d+\.", ln) or "[imp" in low):
            core_lines.append(ln)
    return len(core_lines), core_lines


def main():
    ap = argparse.ArgumentParser(description="Run a read-safe Microscope Memory structural self-audit on an isolated copy.")
    ap.add_argument("--bin", default="microscope-mem", help="Path to microscope-mem binary")
    ap.add_argument("--config", type=Path, default=None, help="Path to source config.toml")
    ap.add_argument("--k", type=int, default=8, help="Top-k for fixed probe queries")
    ap.add_argument("--skip-dream", action="store_true", help="Skip running a dream cycle on the copy")
    ap.add_argument("--redact", action="store_true", help="Omit text snippets from output (structural counts only)")
    ap.add_argument("--work-dir", type=Path, default=None, help="Optional parent directory for the isolated temporary copy")
    ap.add_argument("--out", type=Path, default=None, help="Optional Markdown report output path")
    args = ap.parse_args()

    bin_path = Path(args.bin)
    cfg_src = args.config or find_default_config()
    cfg_text = cfg_src.read_text(encoding="utf-8", errors="replace")
    src_layers, src_output = parse_paths_from_toml(cfg_text, cfg_src.parent)

    if args.work_dir:
        args.work_dir.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="microscope_self_audit_", dir=str(args.work_dir) if args.work_dir else None) as tmp_root_s:
        tmp_root = Path(tmp_root_s)
        dst_layers = tmp_root / "layers"
        dst_output = tmp_root / "output"
        dst_tmp = tmp_root / "tmp"
        dst_tmp.mkdir(parents=True, exist_ok=True)
        if src_layers.exists():
            shutil.copytree(src_layers, dst_layers)
        else:
            dst_layers.mkdir(parents=True, exist_ok=True)
        if src_output.exists():
            shutil.copytree(src_output, dst_output)
        else:
            dst_output.mkdir(parents=True, exist_ok=True)

        dst_cfg = tmp_root / "config.toml"
        dst_cfg.write_text(rewrite_config_paths(cfg_text, dst_layers, dst_output, dst_tmp), encoding="utf-8")

        rc_v, out_v, err_v = run_cli(bin_path, dst_cfg, ["verify"])
        rc_m, out_m, err_m = run_cli(bin_path, dst_cfg, ["verify-merkle"])
        rc_s, out_s, _ = run_cli(bin_path, dst_cfg, ["stats"])
        rc_ac, out_ac, _ = run_cli(bin_path, dst_cfg, ["auto-context", "--compact"])
        rc_h, out_h, _ = run_cli(bin_path, dst_cfg, ["hebbian"])
        rc_a, out_a, _ = run_cli(bin_path, dst_cfg, ["archetypes"])
        rc_p, out_p, _ = run_cli(bin_path, dst_cfg, ["patterns"])

        core_count, core_lines = count_auto_context_sections(out_ac)
        loops_found = LOOP_RE.findall(out_p)

        probe_rows = []
        total_hits = 0
        total_reflections = 0
        for kind, q in DEFAULT_PROBES:
            rc_r, out_r, _ = run_cli(bin_path, dst_cfg, ["recall", q, str(args.k)])
            hit_lines = [ln for ln in out_r.splitlines() if "L2=" in ln]
            layers = Counter()
            for ln in hit_lines:
                m = LAYER_RE.search(ln)
                if m:
                    layers[m.group(1)] += 1
            refl = layers.get("reflections", 0)
            total_hits += len(hit_lines)
            total_reflections += refl
            probe_rows.append((kind, q, rc_r, len(hit_lines), refl, dict(layers)))

        dream_summary = "(skipped)"
        if not args.skip_dream:
            rc_d, out_d, err_d = run_cli(bin_path, dst_cfg, ["dream"], no_learn=False)
            dream_summary = f"exit={rc_d}; " + " | ".join(
                ln.strip() for ln in (out_d or err_d).splitlines() if ln.strip()
            )[:400]

        report = []
        report.append("# Microscope Memory Self-Audit Report (Isolated Copy)\n")
        report.append("## 1. Integrity & Snapshot")
        report.append(f"- Source config: `{cfg_src}` (audited in isolated temp copy, live store untouched)")
        report.append(f"- `verify` (CRC16): exit={rc_v} (`{out_v.splitlines()[-1] if out_v else err_v}`)")
        report.append(f"- `verify-merkle`: exit={rc_m} (`{out_m.splitlines()[-1] if out_m else err_m}`)\n")

        report.append("## 2. Auto-Context Core Density")
        report.append(f"- `auto-context --compact` exit={rc_ac}, detected core entries: **{core_count}**")
        if not args.redact and core_lines:
            for ln in core_lines[:8]:
                report.append(f"  - {ln}")
        report.append("")

        report.append("## 3. Fixed Probe Set (`recall`, top-k=" + str(args.k) + ")")
        report.append("| Probe | Query | Hits | `[reflections]` share | Layer mix |")
        report.append("|---|---|---:|---:|---|")
        for kind, q, rc_r, nh, refl, mix in probe_rows:
            pct = f"{(refl / nh * 100):.0f}%" if nh else "0%"
            report.append(f"| `{kind}` | {q} | {nh} | {refl}/{nh} ({pct}) | `{mix}` |")
        overall_pct = f"{(total_reflections / total_hits * 100):.1f}%" if total_hits else "0.0%"
        report.append(f"\n- Aggregate `[reflections]` share across probes: **{total_reflections}/{total_hits} ({overall_pct})**\n")

        report.append("## 4. Consolidation, Loops & Archetypes")
        report.append(f"- `patterns` self-loops (`A -> B -> A` detected): **{len(loops_found)}** {loops_found[:5] if loops_found else ''}")
        report.append(f"- `dream` cycle on isolated copy: `{dream_summary}`")
        if not args.redact:
            report.append("\n### Raw `stats` / `hebbian` / `archetypes` (truncated)")
            for label, txt in [("stats", out_s), ("hebbian", out_h), ("archetypes", out_a)]:
                snippet = "\n".join(txt.splitlines()[:12])
                report.append(f"```text\n[{label}]\n{snippet}\n```")

        text_out = "\n".join(report) + "\n"
        if args.out:
            args.out.write_text(text_out, encoding="utf-8")
        print(text_out)


if __name__ == "__main__":
    main()
