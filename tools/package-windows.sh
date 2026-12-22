#!/usr/bin/env bash
# Package a built Windows x64 ACP binary with release assets and checksums.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
EXE="${1:-$ROOT/target/x86_64-pc-windows-gnu/release/clawseed.exe}"
OUT_DIR="${OUT_DIR:-$ROOT/target/windows-dist}"
VERSION="${VERSION:-$(awk -F'"' '/^version = / { print $2; exit }' "$ROOT/Cargo.toml")}"

if [[ ! -f "$EXE" ]]; then
  echo "Windows binary not found: $EXE" >&2
  exit 1
fi

PKG_NAME="clawseed-windows-x64-acp"
PKG_DIR="$OUT_DIR/$PKG_NAME"
rm -rf "$PKG_DIR"
mkdir -p "$PKG_DIR"

cp "$EXE" "$PKG_DIR/clawseed.exe"
cp "$ROOT/packaging/windows/README-Windows.txt" "$PKG_DIR/README-Windows.txt"
cp "$ROOT/packaging/windows/clawseed.toml.example" "$PKG_DIR/clawseed.toml.example"

(
  cd "$PKG_DIR"
  sha256sum clawseed.exe README-Windows.txt clawseed.toml.example > SHA256SUMS.txt
)

ZIP_PATH="$OUT_DIR/$PKG_NAME-$VERSION.zip"
python3 - "$PKG_DIR" "$ZIP_PATH" <<'PY'
import sys, zipfile
from pathlib import Path
src = Path(sys.argv[1])
out = Path(sys.argv[2])
out.parent.mkdir(parents=True, exist_ok=True)
with zipfile.ZipFile(out, "w", compression=zipfile.ZIP_DEFLATED) as archive:
    for path in sorted(src.iterdir()):
        if path.is_file():
            archive.write(path, f"{src.name}/{path.name}")
PY

echo "Package: $ZIP_PATH"
echo "Contents:"
ls -lh "$PKG_DIR"
echo "SHA256: $(sha256sum "$ZIP_PATH" | awk '{print $1}')"
