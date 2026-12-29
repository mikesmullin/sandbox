#!/usr/bin/env bash
set -euo pipefail
here=$(cd "$(dirname "$0")/.." && pwd)
home=${SBOX_VM_HOME:-${XDG_DATA_HOME:-$HOME/.local/share}/sbox/vm}
firecracker=1.19.0
kernel=6.18.71

usage() {
  cat <<EOF
scripts/vm.sh firecracker      get Firecracker $firecracker, with its checksum
scripts/vm.sh kernel           build the guest kernel $kernel
scripts/vm.sh image NAME       make a VM image of a container image, such as sbox-desktop:latest
scripts/vm.sh all              all of it, with the desktop and the shell image
They go to $home
EOF
}

get_firecracker() {
  local name=firecracker-v$firecracker-x86_64 url=https://github.com/firecracker-microvm/firecracker/releases/download/v$firecracker tmp
  tmp=$(mktemp -d "$home/tmp.XXXXXX")
  curl -fsSL -o "$tmp/$name.tgz" "$url/$name.tgz"
  curl -fsSL -o "$tmp/sum" "$url/$name.tgz.sha256.txt"
  (cd "$tmp" && sha256sum -c sum && tar -xzf "$name.tgz")
  install -m 755 "$tmp/release-v$firecracker-x86_64/$name" "$home/firecracker"
  rm -rf "$tmp"
  "$home/firecracker" --version | head -1
}

build_kernel() {
  local tmp src config=https://raw.githubusercontent.com/firecracker-microvm/firecracker/v$firecracker/resources/guest_configs/microvm-kernel-ci-x86_64-6.18.config
  tmp=$(mktemp -d "$home/tmp.XXXXXX")
  src=$tmp/linux-$kernel
  curl -fsSL -o "$tmp/linux-$kernel.tar.xz" "https://cdn.kernel.org/pub/linux/kernel/v6.x/linux-$kernel.tar.xz"
  curl -fsSL -o "$tmp/sums" https://cdn.kernel.org/pub/linux/kernel/v6.x/sha256sums.asc
  (cd "$tmp" && grep " linux-$kernel.tar.xz\$" sums | sha256sum -c - && tar -xf "linux-$kernel.tar.xz")
  curl -fsSL -o "$src/.config" "$config"
  cat "$here/vm/kernel.config" >>"$src/.config"
  make -C "$src" -s olddefconfig
  make -C "$src" -s -j"${JOBS:-$(nproc)}" vmlinux
  install -m 644 "$src/vmlinux" "$home/vmlinux.new"
  mv "$home/vmlinux.new" "$home/vmlinux"
  install -m 644 "$src/.config" "$home/vmlinux.config"
  rm -rf "$tmp"
  echo "$home/vmlinux"
}

build_image() {
  local from=$1 tmp tag=localhost/sbox-vm-build:$$
  [[ $from =~ ^[A-Za-z0-9][A-Za-z0-9._/:-]*$ ]] || { echo "this is no image name: $from" >&2; exit 2; }
  [[ $from == *:* ]] || from=$from:latest
  tmp=$(mktemp -d "$home/tmp.XXXXXX")
  cp "$here"/vm/guest/* "$tmp/"
  podman image inspect "$from" | python3 -I -c '
import json, shlex, sys
c = json.load(sys.stdin)[0]["Config"]
out = sys.argv[1]
argv = (c.get("Entrypoint") or []) + (c.get("Cmd") or [])
open(out + "/cmd", "w").write("#!/bin/busybox sh\nexec " + shlex.join(argv) + "\n")
open(out + "/env", "w").write("".join("%s=%s\n" % (k, shlex.quote(v)) for k, v in (e.split("=", 1) for e in c.get("Env") or [])))
open(out + "/workdir", "w").write((c.get("WorkingDir") or "/") + "\n")
' "$tmp"
  cat >"$tmp/Containerfile" <<EOF
FROM $from
USER 0
COPY init /sbin/sbox-init
COPY setup /sbin/sbox-setup
COPY run /sbin/sbox-run
COPY door /sbin/sbox-door
COPY inittab /etc/inittab
COPY cmd env workdir /etc/sbox/
RUN chmod 755 /sbin/sbox-init /sbin/sbox-setup /sbin/sbox-run /sbin/sbox-door /etc/sbox/cmd && mkdir -p /sbox/disk /sbox/root /sbox/old
EOF
  podman build -q -t "$tag" "$tmp" >/dev/null
  podman unshare bash -euc '
    root=$(podman image mount "$1")
    trap "podman image unmount \"$1\" >/dev/null" EXIT
    kb=$(du -sxk --apparent-size "$root" | cut -f1)
    files=$(find "$root" -xdev | wc -l)
    mkfs.ext4 -q -F -m 0 -O ^has_journal -N $((files + 1024)) -L sbox -d "$root" "$2" "$((kb * 5 / 4 + 65536))k"
  ' _ "$tag" "$tmp/disk"
  podman rmi -f "$tag" >/dev/null
  local sum name=${from//[\/:]/_}
  sum=$(sha256sum "$tmp/disk" | cut -c1-16)
  mkdir -p "$home/images/$name"
  chmod 444 "$tmp/disk"
  mv -f "$tmp/disk" "$home/images/$name/$sum.ext4"
  ln -sfn "$sum.ext4" "$home/images/$name/current"
  rm -rf "$tmp"
  du -h "$home/images/$name/$sum.ext4"
}

mkdir -p "$home/images"
case ${1:-} in
  firecracker) get_firecracker ;;
  kernel) build_kernel ;;
  image) [[ $# -eq 2 ]] || { usage; exit 2; }; build_image "$2" ;;
  all) get_firecracker; build_kernel; build_image sbox-desktop:latest; build_image sbox-headless:latest ;;
  *) usage; exit 2 ;;
esac
