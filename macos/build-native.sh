#!/bin/bash
# Build Orion.app and its disk image from a clean commit, for one architecture.
# Usage: bash macos/build-native.sh arm64|x64 [extracted orion-win64.zip folder]
# Works with the Bash 3.2 of macOS.
set -euo pipefail
cd -- "$(dirname -- "$0")/.."
[[ $(uname -s) == Darwin ]] || { echo 'Use macOS.' >&2; exit 1; }
arch=${1:-} portable=${2:-}
case $arch in
    arm64) target=aarch64-apple-darwin ;;
    x64) target=x86_64-apple-darwin ;;
    *) echo 'Usage: bash macos/build-native.sh arm64|x64 [portable folder]' >&2; exit 2 ;;
esac
commit=$(git rev-parse HEAD)
clean() { [[ -z $(git status --porcelain --untracked-files=all) ]]; }
clean || { echo 'Use a clean checkout.' >&2; exit 1; }
id=${ORION_BUILD_ID:-${commit:0:12}-$(date -u +%Y%m%d%H%M%S)}
[[ $id =~ ^${commit:0:12}-[0-9]{14}$ ]] || { echo 'Build ID does not match the checkout.' >&2; exit 1; }
export ORION_BUILD_ID="$id" ORION_SOURCE_COMMIT="$commit" MACOSX_DEPLOYMENT_TARGET=14.0
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/launcher/src-tauri/target}"
version=$(node -p "require('./launcher/package.json').version")
out=$CARGO_TARGET_DIR/macos-$arch
[[ ! -e $out ]] || { echo "Move or delete the previous build first: $out" >&2; exit 1; }
pnpm --dir launcher install --frozen-lockfile
pnpm --dir launcher build
cargo build --release --locked --target "$target" --manifest-path launcher/src-tauri/Cargo.toml
if [[ $(git rev-parse HEAD) != "$commit" ]] || ! clean; then
    echo 'The checkout changed during the build.' >&2
    exit 1
fi
mkdir -p "$out/image"
app=$out/image/Orion.app
python3 -B macos/bundle.py "$app" --native "$CARGO_TARGET_DIR/$target/release/larp-launcher" \
    --arch "$arch" --commit "$commit" --version "$version" --build-id "$id" ${portable:+--portable "$portable"}
# An ad hoc signature only seals the files. It does not say who made them, and
# Gatekeeper treats the application as one from an unidentified developer.
codesign --force --sign - "$app"
codesign --verify --strict "$app"
ln -s /Applications "$out/image/Applications"
image=$out/Orion-macos-$arch.dmg
hdiutil create -quiet -volname Orion -srcfolder "$out/image" -format UDZO "$image"
hdiutil verify -quiet "$image"
hash=$(shasum -a 256 < "$image")
printf 'BuildId=%s\nMacImage=%s\nMacImageSha256=%s\n' "$id" "$image" "${hash%% *}"
