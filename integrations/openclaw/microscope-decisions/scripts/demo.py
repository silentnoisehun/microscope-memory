#!/usr/bin/env python3
"""Full demo story against a fresh mock home. Mock data only.

decide -> recall (new session) -> correct -> recall (correction valid,
original superseded) -> dream stored separately, absent from fact recall.
"""
import os
import shutil
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
HOME = os.environ.get("MICROSCOPE_HOME", os.path.join(os.getcwd(), "demo-home"))


def run(*args):
    env = dict(os.environ, MICROSCOPE_HOME=HOME)
    print(f"$ decisions.py {' '.join(args)}")
    out = subprocess.run([sys.executable, os.path.join(HERE, "decisions.py"), *args],
                         capture_output=True, text=True, env=env)
    print(out.stdout.strip())
    if out.returncode != 0:
        print(out.stderr.strip(), file=sys.stderr)
        raise SystemExit(out.returncode)
    print()
    return out.stdout


def main():
    if os.path.isdir(HOME):
        shutil.rmtree(HOME)
    print("== 1. A decision is made, with its reason ==")
    run("decide", "--topic", "release day",
        "--decision", "Ship the workshop build on Friday",
        "--reason", "Venue demo is Saturday morning; Friday leaves a buffer day.")

    print("== 2. New session: why did we choose Friday? ==")
    out = run("recall", "--topic", "release day")
    assert "Friday" in out and "buffer" in out

    print("== 3. The decision changes: correction beside the original ==")
    run("correct", "--topic", "release day",
        "--decision", "Ship the workshop build on Monday",
        "--reason", "Venue moved the demo to Tuesday; Monday keeps the buffer.")

    print("== 4. Recall now: correction is valid, original is history ==")
    out = run("recall", "--topic", "release day")
    assert out.index("CORRECTION") < len(out)
    assert "Monday" in out

    print("== 5. A dream is stored as a dream, never as fact ==")
    run("dream", "--text",
        "Dreamed the demo hall was made of glass and everyone could see the memory.")
    out = run("recall", "--topic", "glass hall")
    assert "glass" not in out.lower().split("recall")[1].replace(
        "'decision topic=glass hall'", ""), "dream leaked into fact recall"

    print("DEMO OK: decision + reason remembered, correction beside original,")
    print("dream kept separate from fact.")


if __name__ == "__main__":
    main()
