#!/usr/bin/env bash
set -euo pipefail
. "$(dirname "$0")/tools.sh"
blood-browser screenshot "http://127.0.0.1:${SBOX_PORT:-3000}/storybook?find=$1" --delay-ms 400 --settle-ms 20000 --viewport "${3:-1600x950}" -o "$2"
