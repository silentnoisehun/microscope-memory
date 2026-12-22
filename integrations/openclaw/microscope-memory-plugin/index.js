import { definePluginEntry } from "openclaw/plugin-sdk/plugin-entry";
import { register } from "./src/microscope.js";

export default definePluginEntry({
  id: "microscope-memory",
  name: "Microscope Memory",
  description: "Local memory home for OpenClaw: corrections beside originals, dreams never as fact, candle embeddings.",
  kind: "memory",
  register,
});
