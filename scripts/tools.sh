root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"
export PATH="$HOME/.blood/bin:$HOME/.local/bin:$PATH"

if [[ -z "${BLOOD_WASM_LD:-}" ]]; then
  BLOOD_WASM_LD="$(command -v wasm-ld || find "$(rustc --print sysroot 2>/dev/null)" -path '*gcc-ld/wasm-ld' 2>/dev/null | head -1)"
  export BLOOD_WASM_LD
fi
[[ -n "$BLOOD_WASM_LD" ]] || { echo "There is no wasm-ld. Install lld, or set BLOOD_WASM_LD." >&2; exit 1; }

wasm() { blood build vein.web.root -o web/public/vein.wasm --emit cdylib --target wasm32-unknown-unknown "$@"; }
server() { blood build sbox.main -o .build/sbox.bare "$@" && pack; }

pack() {
  local list; list="$(cd "$root" && find units web/public -type f | LC_ALL=C sort)"
  local out=.build/sbox.pack f
  : > "$out"
  while IFS= read -r f; do printf '%s %s\n' "$(wc -c < "$f" | tr -d ' ')" "$f"; cat "$f"; done <<< "$list" >> "$out"
  { cat .build/sbox.bare "$out"; printf 'SBOXPACK%024d' "$(wc -c < "$out" | tr -d ' ')"; } > .build/sbox.new
  chmod +x .build/sbox.new
  mv .build/sbox.new .build/sbox
}
gateway() { blood build sbox.lan.main -o .build/sbox-lan "$@"; }

bandage() {
  local v=0.2.0 sum=43d508a6e057efebcef180f60c52d5eec6c434164974324547af03bab940138d
  local bin=".build/tools/bandage-$v"
  if [[ ! -x "$bin" ]]; then
    mkdir -p .build/tools
    curl -fsSL -o "$bin.tar.gz" "https://github.com/anveld-dev/bandage/releases/download/v$v/bandage-linux-x86_64.tar.gz"
    echo "$sum  $bin.tar.gz" | sha256sum -c --quiet
    tar xzf "$bin.tar.gz" -C .build/tools
    mv .build/tools/bandage "$bin"
    rm "$bin.tar.gz"
  fi
  "$bin" "$@"
}
