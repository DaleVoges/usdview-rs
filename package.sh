#!/usr/bin/env bash
# Linux: builds usdview-rs against a stock OpenUSD and copies it into one
# folder that runs on its own:
#   dist/usdview-rs/
#     usdview-rs, usdview-rs-app   (run usdview-rs)
#     resources/                   (the default dome light's HDRI)
#     renderers.json
#     usd/                         (OpenUSD: lib, plugin, libraries)
#
#   USD_ROOT=/path/to/openusd ./package.sh [out-dir]
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
usd_root="${USD_ROOT:?set USD_ROOT to an OpenUSD install (see README)}"
out="${1:-$here/dist/usdview-rs}"
config="$here/config/renderers.json"
[ -f "$here/config/renderers.local.json" ] && config="$here/config/renderers.local.json"
[ -f "$usd_root/include/pxr/pxr.h" ] || { echo "No OpenUSD at $usd_root" >&2; exit 1; }

export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$here/target-usd}"
cargo build --release -p usdview-rs -p usdview-rs-launcher

rm -rf "$out"
mkdir -p "$out/resources"
cp "$CARGO_TARGET_DIR/release/usdview-rs" "$CARGO_TARGET_DIR/release/usdview-rs-app" "$out/"
find "$here/resources" -maxdepth 1 -type f ! -name '*.rat' ! -name '*.tx' -exec cp {} "$out/resources/" \;

# USD finds its plugins (lib/usd/*/plugInfo.json) relative to its libraries,
# so the install is copied whole, minus what only building needs.
mkdir -p "$out/usd"
for d in lib plugin libraries resources; do
    [ -d "$usd_root/$d" ] && cp -a "$usd_root/$d" "$out/usd/"
done
rm -rf "$out/usd/lib/cmake" "$out/usd/lib/pkgconfig"
find "$out/usd" -name '*.a' -delete

# The shipped config, minus renderers this package can't run.
python3 - "$config" "$out/renderers.json" <<'PY'
import json, sys
config = json.load(open(sys.argv[1]))
config["renderers"] = [r for r in config.get("renderers", []) if r.get("usd") != "bundled"]
json.dump(config, open(sys.argv[2], "w"), indent=4)
PY
echo "Packaged into $out ($(du -sh "$out" | cut -f1))"
