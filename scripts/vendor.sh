#!/bin/sh
# Puts the binaries a CI run built into dist/. Usage: scripts/vendor.sh <run-id>
# Needs an authenticated `gh`. Commit the result to release it.
set -eu
run=${1:?usage: scripts/vendor.sh <ci-run-id>}
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

gh run download "$run" --dir "$tmp"
for name in reflector-linux-x86_64 reflector-linux-aarch64 reflector-darwin-x86_64 reflector-darwin-aarch64 reflector-windows-x86_64.exe; do
  cp "$tmp/$name/$name" "$root/dist/$name"
  chmod +x "$root/dist/$name"
done
cd "$root/dist"
sha256sum reflector-* >SHA256SUMS
# The sources these binaries were built from, so CI can tell when they are out of date.
git -C "$root" rev-parse HEAD:src HEAD:Cargo.lock >SOURCE
git -C "$root" update-index --add --chmod=+x dist/reflector dist/reflector-*
cat SHA256SUMS
