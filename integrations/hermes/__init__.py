"""Catalog entry point: register the Microscope memory provider."""
import sys
from pathlib import Path

_src = Path(__file__).resolve().parent / "src"
if str(_src) not in sys.path:
    sys.path.insert(0, str(_src))

from hermes_microscope import MicroscopeMemoryProvider  # noqa: E402


def register(ctx):
    ctx.register_memory_provider(MicroscopeMemoryProvider())
