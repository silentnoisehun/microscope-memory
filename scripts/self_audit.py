#!/usr/bin/env python3
"""Microscope Memory reproducible self-audit on an isolated copy.

Workflow:
  1. Copy an existing memory directory (config.toml + layers/ + output/) into
     a temporary isolated sandbox so live memory is never touched.
  2. Run `verify` and `verify-merkle` integrity checks.
  3. Capture `stats`, `auto-context --compact`, `hebbian`, `archetypes`, and
     `patterns` to inspect layer distribution, core density, replay/coactivation
     counters, self-loops, and archetype labels.
  4. Run a configurable fixed probe question set (`recall <q> <k>`, EN/HU or
     custom `--probes-file`) and measure layer share (e.g. `[reflections]`
     self-echo vs factual layers).
  5. Run one `dream` cycle on the isolated copy and record before/after deltas.
  6. Emit a concise Markdown and optional JSON structural report (with
     `--redact` omitting raw text snippets).
"""

import argparse
import json
import os
import re
import shutil
import subprocess
import tempfile
from collections import Counter
from pathlib import Path

PROBES_EN = [
    ("identity_en", "Who is the user and what matters to them?"),
    ("factual_en", "What architecture or project decisions were recorded?"),
    ("temporal_en", "When did the last major milestone or change happen?"),
    ("rule_en", "What hard constraints or rules must always be followed?"),
    ("fear_uncertainty_en", "What failure modes, risks, or doubts were noted?"),
]

PROBES_HU = [
    ("identity_hu", "Ki a felhasználó és mi a legfontosabb számára?"),
    ("factual_hu", "Milyen konkrét projekt- vagy architektúra-döntések születtek?"),
    ("temporal_hu", "Mikor történt az utolsó fontosabb esemény vagy mérföldkő?"),
    ("rule_hu", "Milyen kötelező szabályokat kell mindig betartani?"),
    ("fear_uncertainty_hu", "Mitől félek, milyen hibáktól vagy kockázatoktól tartok?"),
]

LAYER_RE = re.compile(r"\[([a-zA-Z0-9_]+)/[^\]]+\]")
LOOP_ABA_RE = re.compile(r"\b([a-f0-9]{4,})\s*(?:->|→)\s*([a-f0-9]{4,})\s*(?:->|→)\s*\1\b", re.IGNORECASE)
LOOP_SELF_RE = re.compile(r"\b([a-f0-9]{4,})\s*(?:->|→)\s*\1\b", re.IGNORECASE)
COUNT_RE = re.compile(r"\bcount[=:]\s*(\d+)|\b(\d+)\s*[x×]\b", re.IGNORECASE)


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


def load_probes(probes_file: Path | None, lang: str) -> list[tuple[str, str]]:
    if probes_file is not None:
        raw = probes_file.read_text(encoding="utf-8")
        if probes_file.suffix.lower() == ".json":
            data = json.loads(raw)
            return [(str(x["kind"]), str(x["query"])) for x in data]
        rows = []
        for idx, line in enumerate(raw.splitlines(), 1):
            s = line.strip()
            if not s or s.startswith("#"):
                continue
            if "\t" in s:
                k, q = s.split("\t", 1)
                rows.append((k.strip(), q.strip()))
            else:
                rows.append((f"probe_{idx}", s))
        return rows
    if lang == "en":
        return list(PROBES_EN)
    if lang == "hu":
        return list(PROBES_HU)
    return list(PROBES_EN) + list(PROBES_HU)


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
        if in_core and ("open loop" in low or "timeline" in low or "===" in ln):
            in_core = False
            continue
        if in_core and (ln.startswith("-") or ln.startswith("*") or ln.startswith("•") or re.match(r"^\d+\.", ln) or "[imp" in low):
            core_lines.append(ln)
    return len(core_lines), core_lines


def main():
    ap = argparse.ArgumentParser(description="Run a read-safe Microscope Memory structural self-audit on an isolated copy.")
    ap.add_argument("--bin", default="microscope-mem", help="Path to microscope-mem binary")
    ap.add_argument("--config", type=Path, default=None, help="Path to source config.toml")
    ap.add_argument("--probes-file", type=Path, default=None, help="Custom probe JSON or TSV (kind\\tquery) file")
    ap.add_argument("--lang", choices=["en", "hu", "both"], default="both", help="Built-in probe language set")
    ap.add_argument("--k", type=int, default=8, help="Top-k for fixed probe queries")
    ap.add_argument("--skip-dream", action="store_true", help="Skip running a dream cycle on the copy")
    ap.add_argument("--redact", action="store_true", help="Omit text snippets from output (structural counts only)")
    ap.add_argument("--work-dir", type=Path, default=None, help="Optional parent directory for the isolated temporary copy")
    ap.add_argument("--out", type=Path, default=None, help="Optional Markdown report output path")
    ap.add_argument("--json-out", type=Path, default=None, help="Optional JSON metrics output path (for CI gates)")
    args = ap.parse_args()

    bin_path = Path(args.bin)
    cfg_src = args.config or find_default_config()
    cfg_text = cfg_src.read_text(encoding="utf-8", errors="replace")
    src_layers, src_output = parse_paths_from_toml(cfg_text, cfg_src.parent)
    probes = load_probes(args.probes_file, args.lang)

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
        loops_aba = LOOP_ABA_RE.findall(out_p)
        loops_self = LOOP_SELF_RE.findall(out_p)
        coact_nums = [int(m.group(1) or m.group(2)) for m in COUNT_RE.finditer(out_h)]
        max_coactivation = max(coact_nums) if coact_nums else 0

        probe_rows = []
        total_hits = 0
        total_reflections = 0
        for kind, q in probes:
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
            probe_rows.append(
                {
                    "kind": kind,
                    "query": q,
                    "exit": rc_r,
                    "hits": len(hit_lines),
                    "reflections": refl,
                    "layers": dict(layers),
                }
            )

        dream_summary = "(skipped)"
        rc_d = None
        if not args.skip_dream:
            rc_d, out_d, err_d = run_cli(bin_path, dst_cfg, ["dream"], no_learn=False)
            dream_summary = f"exit={rc_d}; " + " | ".join(
                ln.strip() for ln in (out_d or err_d).splitlines() if ln.strip()
            )[:400]

        reflections_share = round(total_reflections / total_hits, 4) if total_hits else 0.0
        json_payload = {
            "source_config": str(cfg_src),
            "verify_exit": rc_v,
            "verify_merkle_exit": rc_m,
            "auto_context_exit": rc_ac,
            "core_count": core_count,
            "self_loops_aba": len(loops_aba),
            "self_loops_direct": len(loops_self),
            "max_coactivation_count": max_coactivation,
            "total_hits": total_hits,
            "total_reflections": total_reflections,
            "reflections_share": reflections_share,
            "dream_exit": rc_d,
            "probes": probe_rows,
        }
        if args.json_out:
            args.json_out.write_text(json.dumps(json_payload, ensure_ascii=False, indent=2), encoding="utf-8")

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
        for row in probe_rows:
            nh = row["hits"]
            refl = row["reflections"]
            pct = f"{(refl / nh * 100):.0f}%" if nh else "0%"
            report.append(f"| `{row['kind']}` | {row['query']} | {nh} | {refl}/{nh} ({pct}) | `{row['layers']}` |")
        overall_pct = f"{(reflections_share * 100):.1f}%"
        report.append(f"\n- Aggregate `[reflections]` share across probes: **{total_reflections}/{total_hits} ({overall_pct})**\n")

        report.append("## 4. Consolidation, Loops & Archetypes")
        report.append(
            f"- `patterns` self-loops: **{len(loops_self)}** direct (`A -> A`), **{len(loops_aba)}** 2-hop (`A -> B -> A`)"
        )
        report.append(f"- `hebbian` max pair count parsed: **{max_coactivation}**")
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
