#!/bin/sh
# Puts the binaries a CI run built into dist/. Usage: scripts/vendor.sh <run-id>
# Needs an authenticated `gh`. Commit the result to release it.
set -eu
run=${1:?usage: scripts/vendor.sh <ci-run-id>}
root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

repo=$(git -C "$root" remote get-url origin | sed -E 's#\.git$##; s#.*[:/]([^/]+/[^/]+)$#\1#')
gh api "repos/$repo/actions/runs/$run/artifacts" --jq '.artifacts[] | select(.name | startswith("bin-")) | .id' |
  while read -r id; do
    gh api "repos/$repo/actions/artifacts/$id/zip" >"$tmp/$id.zip"
    unzip -q -o "$tmp/$id.zip" -d "$tmp"
  done
for name in reflector-linux-x86_64 reflector-linux-aarch64 reflector-darwin-x86_64 reflector-darwin-aarch64 reflector.exe; do
  [ -f "$tmp/$name" ] || { echo "run $run did not build $name" >&2; exit 1; }
  cp "$tmp/$name" "$root/dist/$name"
  chmod +x "$root/dist/$name"
done
cd "$root/dist"
sha256sum reflector-* reflector.exe >SHA256SUMS
# The sources these binaries were built from, so CI can tell when they are out of date.
git -C "$root" rev-parse HEAD:src HEAD:Cargo.lock >SOURCE
cd "$root"
git add dist
git update-index --add --chmod=+x dist/reflector dist/reflector-* dist/reflector.exe
cat dist/SHA256SUMS
