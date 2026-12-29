#!/usr/bin/env bash
set -euo pipefail
. "$(dirname "$0")/tools.sh"
mkdir -p .build

stamp() { find vein web server workspace.blood -name '*.blood' -printf '%p %T@\n' | sort | sha256sum; }
wasm --release & a=$!
server --dev & b=$!
wait $a; wait $b
.build/sbox-b & app=$!
trap 'kill $app 2>/dev/null || true' EXIT

was="$(stamp)"
while kill -0 $app 2>/dev/null; do
  sleep 0.3
  now="$(stamp)"
  [[ "$now" == "$was" ]] && continue
  was="$now"
  wasm --release || continue
  if server --dev; then kill $app; wait $app 2>/dev/null || true; .build/sbox-b & app=$!; fi
done
