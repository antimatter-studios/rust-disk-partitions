#!/usr/bin/env bash
# The builders run concurrently in a simulated kernel namespace.
set -euo pipefail
exec python3 "$(dirname "$0")/oracle-builder-names.py"
