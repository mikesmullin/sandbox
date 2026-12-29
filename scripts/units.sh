#!/usr/bin/env bash
set -euo pipefail
port="${SBOX_PORT:-3000}"
curl -fsS --retry 5 --retry-connrefused --retry-delay 1 "http://127.0.0.1:$port/_vein/bundle" | node -e '
const names = process.argv.slice(1), all = JSON.parse(require("fs").readFileSync(0)).units, name = u => u.component ?? u.page ?? "collections/" + u.collection
for (const n of names) if (!all.some(u => name(u) === n)) { console.log(n + ": there is no such unit"); process.exitCode = 1 }
let bad = 0
for (const u of all) {
  if (names.length && !names.includes(name(u))) continue
  for (const i of u.issues) { console.log(name(u) + " " + i.level + " " + i.at + ": " + i.why); if (i.level === "error") bad++ }
  if (names.length && !u.issues.length) console.log(name(u) + ": ok, " + (u.components ? u.components.length + " components" : (u.states?.length ?? 0) + " states"))
}
if (bad) process.exitCode = 1
' "$@"
