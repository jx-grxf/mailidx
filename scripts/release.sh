#!/bin/bash
# Builds everything a release needs into dist/: a signed and notarized universal binary as tar.gz,
# the .mcpb bundle for Claude Desktop, server.json for the MCP registry and the Homebrew formula.
# It publishes nothing.
#
# usage: scripts/release.sh [--skip-notarize]
#
# Notarization needs a keychain profile (MAILIDX_NOTARY_PROFILE, default "mailidx"). Create it once:
#   xcrun notarytool store-credentials mailidx --apple-id <id> --team-id <team>
set -euo pipefail
cd "$(dirname "$0")/.."

notarize=1
[[ "${1:-}" == "--skip-notarize" ]] && notarize=0
profile="${MAILIDX_NOTARY_PROFILE:-mailidx}"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)"
identity="$(security find-identity -v -p codesigning | awk '/"Developer ID Application: / { print $2; exit }')"
if [[ -z "$identity" ]]; then
  echo "No Developer ID Application certificate in the keychain." >&2
  exit 1
fi
if [[ $notarize == 1 ]] && ! xcrun notarytool history --keychain-profile "$profile" >/dev/null 2>&1; then
  echo "No notarytool profile \"$profile\". See the top of this script, or pass --skip-notarize for a trial run." >&2
  exit 1
fi

rm -rf dist
scripts/build-universal.sh >/dev/null
codesign --force --sign "$identity" --timestamp --options runtime --identifier io.github.jx-grxf.mailidx \
  --entitlements packaging/entitlements.plist dist/mailidx
codesign --verify --strict dist/mailidx
[[ "$(dist/mailidx --version)" == "mailidx $version" ]]

if [[ $notarize == 1 ]]; then
  # A bare binary cannot carry a stapled ticket; macOS looks it up online on first start.
  ditto -c -k dist/mailidx dist/notarize.zip
  xcrun notarytool submit dist/notarize.zip --keychain-profile "$profile" --wait
  rm dist/notarize.zip
  codesign --verify --strict --check-notarization -R=notarized dist/mailidx
fi

sum() { shasum -a 256 "$1" | cut -d' ' -f1; }
fill() { sed -e "s/@VERSION@/$version/g" -e "s/@SHA256@/${2:-}/g" "$1"; }

cd dist
tar -czf mailidx-macos-universal.tar.gz mailidx
shasum -a 256 mailidx-macos-universal.tar.gz > mailidx-macos-universal.tar.gz.sha256

mkdir -p bundle/server
cp mailidx bundle/server/
fill ../packaging/manifest.json > bundle/manifest.json
cp ../LICENSE bundle/
(cd bundle && zip -qrX ../mailidx.mcpb .)
rm -r bundle

fill ../packaging/server.json "$(sum mailidx.mcpb)" > server.json
fill ../packaging/mailidx.rb "$(sum mailidx-macos-universal.tar.gz)" > mailidx.rb
ls -lh
[[ $notarize == 1 ]] || echo "Not notarized: for testing only."
