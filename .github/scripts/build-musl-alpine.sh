#!/bin/sh
# Build and test the packages for a musl target inside Alpine (run by publish.yml).
#
# A musl cdylib has to link the same libc and libgcc_s that Alpine's node loads at runtime.
# Cross-linking from a glibc runner cannot do that (no musl libgcc_s there), so build natively.
#
# Env: PKGS (space-separated package dirs), TARGET (musl triple), HOST_OWNER (uid:gid that
# should own the files written to the mounted workspace).
set -eu
: "${PKGS:?}" "${TARGET:?}" "${HOST_OWNER:?}"

trap 'chown -R "$HOST_OWNER" /w' EXIT
cd /w

apk add --no-cache curl gcc g++ make perl musl-dev linux-headers
curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain stable
. "$HOME/.cargo/env"

# Link libc dynamically so the addon shares Alpine's libc instead of carrying its own.
export RUSTFLAGS="-C target-feature=-crt-static"

for pkg in $PKGS; do
  echo "==> Building $pkg ($TARGET)"
  (cd "packages/$pkg" && npx napi build --platform --release --target "$TARGET")
done
for pkg in $PKGS; do
  echo "==> Testing $pkg (alpine)"
  (cd "packages/$pkg" && node --test)
done
