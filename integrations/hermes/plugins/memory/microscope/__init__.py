"""Directory-provider entry point. Requires hermes-microscope-provider package,
or copy src/hermes_microscope beside this file."""
try:
    from hermes_microscope import MicroscopeMemoryProvider
except ImportError:
    import sys
    from pathlib import Path
    sys.path.insert(0, str(Path(__file__).resolve().parents[3] / "src"))
    from hermes_microscope import MicroscopeMemoryProvider

def register(ctx):
    ctx.register_memory_provider(MicroscopeMemoryProvider())
