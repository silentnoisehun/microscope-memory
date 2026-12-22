"""Microscope Memory provider for Hermes Agent — a living memory home."""
from .provider import MicroscopeMemoryProvider, register, RULES_BLOCK
from .living import LivingMemory, LivingConfig

__all__ = ["MicroscopeMemoryProvider", "register", "RULES_BLOCK",
           "LivingMemory", "LivingConfig"]
__version__ = "0.2.0"
