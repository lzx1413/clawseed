#!/usr/bin/env bash
# Build the per-user Windows setup.exe (NSIS) for ClawSeed ACP Agent.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BINARY="${1:-$ROOT/target/x86_64-pc-windows-gnu/release/clawseed.exe}"
VERSION="${VERSION:-$(awk -F'"' '/^version = / { print $2; exit }' "$ROOT/Cargo.toml")}"
OUT_DIR="${OUT_DIR:-$ROOT/target/windows-dist}"
OUT_FILE="${OUT_FILE:-$OUT_DIR/ClawSeed-Setup-$VERSION-x64.exe}"
VERSION4="$(python3 -c 'import sys; p=sys.argv[1].split("."); print(".".join((p + ["0","0","0","0"])[:4]))' "$VERSION")"

if [[ ! -f "$BINARY" ]]; then
  echo "Windows binary not found: $BINARY" >&2
  exit 1
fi
BINARY="$(cd "$(dirname "$BINARY")" && pwd)/$(basename "$BINARY")"

MAKENSIS="${MAKENSIS:-}"
if [[ -z "$MAKENSIS" ]]; then
  if command -v makensis >/dev/null 2>&1; then
    MAKENSIS="$(command -v makensis)"
  elif [[ -x /tmp/nsisroot/usr/bin/makensis ]]; then
    MAKENSIS=/tmp/nsisroot/usr/bin/makensis
  elif [[ -x "/mnt/c/Program Files (x86)/NSIS/makensis.exe" ]]; then
    MAKENSIS="/mnt/c/Program Files (x86)/NSIS/makensis.exe"
  elif [[ -x "/mnt/c/Program Files/NSIS/makensis.exe" ]]; then
    MAKENSIS="/mnt/c/Program Files/NSIS/makensis.exe"
  else
    echo "makensis (NSIS 3.x) not found. Install nsis or set MAKENSIS." >&2
    exit 1
  fi
fi

if [[ -z "${NSISDIR:-}" ]]; then
  for candidate in /tmp/nsisroot/usr/share/nsis /usr/share/nsis; do
    if [[ -d "$candidate" ]]; then
      export NSISDIR="$candidate"
      break
    fi
  done
fi

mkdir -p "$OUT_DIR"
OUT_DIR="$(cd "$OUT_DIR" && pwd)"
OUT_FILE="$OUT_DIR/$(basename "$OUT_FILE")"
cd "$ROOT/packaging/windows"
"$MAKENSIS" -V2 \
  "-DVERSION=$VERSION" \
  "-DVERSION4=$VERSION4" \
  "-DBINARY=$BINARY" \
  "-DOUTFILE=$OUT_FILE" \
  clawseed.nsi

echo "Installer: ${OUT_FILE}"
echo "SHA256: $(sha256sum "$OUT_FILE" | awk '{print $1}')"
