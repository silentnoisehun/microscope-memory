#!/usr/bin/env python3
"""Fail-closed README <-> code sync check (zero cost, no LLM, no network).

Máté's rule, 2026-12-25: the README must follow the code automatically,
not by someone remembering. This check runs in CI (standards job) and
from the gatekeeper audit; any drift below is a hard failure with the
stale item named, never a silent pass.

Checked, all derived from the code, none trusted from the README:
  * crate version (Cargo.toml) is the README "Current release"
  * src/**/*.rs line and file counts: one pinned marker, and EVERY
    place the count appears (headline and TL;DR table) must match both
    the marker and the recount
  * dimension axes D9 (time), D10 (entity), D11 (self) are documented,
    with the last dimension's place held and no consciousness claim
  * the BM25 lexical channel is documented
  * MCP tool count and write-tool count match src/mcp_schema.rs /
    src/mcp.rs, and every dimension tool is named in the README
  * the lib-test count marker exists and the Tests section and the
    metrics table agree with it (the count itself is measured by
    `cargo test --lib`; update the marker when it changes)

Usage: python3 scripts/check_readme_sync.py [--root DIR]
Exit 0 = in sync. Exit 1 = stale items listed. Exit 2 = cannot check.
"""
import argparse
import pathlib
import re
import sys

DIMENSION_TOOLS = [
    "memory_as_of",
    "memory_entity",
    "memory_entity_declare",
    "memory_entity_link",
    "memory_dimensions",
    "memory_self_link",
    "memory_self_recall",
]


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--root", default=str(pathlib.Path(__file__).resolve().parent.parent))
    args = ap.parse_args()
    root = pathlib.Path(args.root)
    readme_path = root / "README.md"
    cargo_path = root / "Cargo.toml"
    if not readme_path.is_file() or not cargo_path.is_file():
        print("README-SYNC: cannot check, README.md or Cargo.toml missing", file=sys.stderr)
        return 2
    readme = readme_path.read_text(encoding="utf-8")
    cargo = cargo_path.read_text(encoding="utf-8")
    stale = []

    # Version: Cargo.toml is truth, README must name it as current release.
    m = re.search(r'^version\s*=\s*"([^"]+)"', cargo, re.M)
    if not m:
        print("README-SYNC: cannot check, no version in Cargo.toml", file=sys.stderr)
        return 2
    version = m.group(1)
    if f"Current release: v{version}" not in readme:
        stale.append(f"version: Cargo.toml is {version}, README 'Current release' does not say v{version}")

    # Source size: recount, compare with the single pinned marker and
    # with EVERY textual occurrence of the count, so no second copy
    # (e.g. the TL;DR table) can drift from the headline unnoticed.
    rs_files = sorted((root / "src").rglob("*.rs"))
    total_lines = sum(len(p.read_text(encoding="utf-8", errors="replace").splitlines()) for p in rs_files)
    marker = re.search(r"<!-- readme-sync: source-lines=(\d+) source-files=(\d+) -->", readme)
    if not marker:
        stale.append("source size: '<!-- readme-sync: source-lines=N source-files=M -->' marker missing")
    elif (int(marker.group(1)), int(marker.group(2))) != (total_lines, len(rs_files)):
        stale.append(
            f"source size marker: pinned {int(marker.group(1)):,} lines / {marker.group(2)} files, "
            f"code is {total_lines:,} lines / {len(rs_files)} files"
        )
    occurrences = [
        ("headline", r"written in ([\d,]+) lines of pure Rust \(`src/\*\*/\*\.rs`, (\d+) files"),
        ("TL;DR table", r"\| Lines of code \(`src/\*\*/\*\.rs`\) \| ([\d,]+) \((\d+) files"),
    ]
    for label, pattern in occurrences:
        found = re.findall(pattern, readme)
        if not found:
            stale.append(f"source size: {label} count not found")
        for lines_s, files_s in found:
            if (int(lines_s.replace(",", "")), int(files_s)) != (total_lines, len(rs_files)):
                stale.append(
                    f"source size ({label}): README says {int(lines_s.replace(',', '')):,} lines / "
                    f"{files_s} files, code is {total_lines:,} lines / {len(rs_files)} files"
                )

    # Dimensions D9/D10/D11 + BM25 channel + honest last-dimension wording.
    for marker, label in [
        ("D9", "D9 time dimension"),
        ("D10", "D10 entity dimension"),
        ("D11", "D11 self dimension"),
        ("BM25", "BM25 lexical channel"),
        ("docs/DIMENSIONS_D9_D10.md", "dimensions doc link"),
        ("time_space.bin", "D9 time space file"),
        ("entity_space.bin", "D10 entity space file"),
        ("self_space.bin", "D11 self space file"),
        ("spaces-build", "spaces migration CLI"),
        ("spaces-check", "spaces comparison CLI"),
    ]:
        if marker not in readme:
            stale.append(f"missing in README: {label} ({marker})")
    if "no claim of consciousness" not in readme:
        stale.append("missing in README: 'no claim of consciousness' (last dimension wording)")

    # MCP tools: count from schema, write tools from mcp.rs.
    schema = (root / "src" / "mcp_schema.rs").read_text(encoding="utf-8")
    tool_names = sorted(set(re.findall(r'"name":\s*"([a-z_]+)"', schema)))
    mcp_rs = (root / "src" / "mcp.rs").read_text(encoding="utf-8")
    write_block = re.search(r"const WRITE_TOOLS[^=]*=\s*&\[(.*?)\];", mcp_rs, re.S)
    write_tools = re.findall(r'"([a-z_]+)"', write_block.group(1)) if write_block else []
    if f"{len(tool_names)} tools" not in readme:
        stale.append(f"MCP tools: code exposes {len(tool_names)} tools, README does not say '{len(tool_names)} tools'")
    if f"{len(write_tools)} write" not in readme:
        stale.append(f"MCP write tools: code has {len(write_tools)}, README does not say '{len(write_tools)} write'")
    visible = len(tool_names) - len(write_tools)
    if f"{visible} tools are visible" not in readme:
        stale.append(f"MCP read-only visible: code gives {visible}, README does not say '{visible} tools are visible'")
    for tool in DIMENSION_TOOLS:
        if tool not in tool_names:
            stale.append(f"dimension tool {tool} missing from src/mcp_schema.rs (code regressed?)")
        elif f"`{tool}`" not in readme:
            stale.append(f"dimension tool {tool} not documented in README")

    # Lib-test count: one marker, Tests section and table must agree.
    marker = re.search(r"<!-- readme-sync: lib-tests=(\d+) -->", readme)
    if not marker:
        stale.append("lib-test count: '<!-- readme-sync: lib-tests=N -->' marker missing")
    else:
        n = marker.group(1)
        if f"**{n} passed" not in readme:
            stale.append(f"lib-test count: marker says {n}, Tests section does not say '**{n} passed'")
        if f"{n} library tests" not in readme:
            stale.append(f"lib-test count: marker says {n}, metrics table does not say '{n} library tests'")

    if stale:
        print("README-SYNC FAIL — README lags the code:", file=sys.stderr)
        for item in stale:
            print(f"  STALE: {item}", file=sys.stderr)
        print("Fix README.md (and the lib-tests marker after `cargo test --lib`), then re-run.", file=sys.stderr)
        return 1
    print(
        f"README-SYNC OK: v{version}, {total_lines:,} lines / {len(rs_files)} files, "
        f"{len(tool_names)} MCP tools ({len(write_tools)} write), D9/D10/D11 + BM25 documented."
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
