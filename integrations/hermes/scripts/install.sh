#!/usr/bin/env bash
set -euo pipefail
# Full install: provider + empty home + living daemon autostart.
pip install "$(dirname "$0")/.."
hermes-microscope setup --yes "$@"
hermes-microscope install-service
echo "Done. Health: hermes-microscope health"
