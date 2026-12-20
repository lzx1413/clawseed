#!/usr/bin/env bash
set -euo pipefail

# Build an offline Ubuntu + Node.js/npm + CPython/pip + Git runtime for Android.
# PRoot inputs come from Termux; guest interpreters are Linux/glibc builds.
# This is an independent ClawSeed recipe; no DSH engine or bridge is included.

ABI="${1:-arm64-v8a}"
case "$ABI" in
  arm64-v8a) DEFAULT_OUT="build/proot-runtime-arm64" ;;
  x86_64) DEFAULT_OUT="build/proot-runtime-x86_64" ;;
  *)
    printf 'Unsupported runtime ABI: %s (arm64-v8a or x86_64)\n' "$ABI" >&2
    exit 2
    ;;
esac
OUT="${2:-$DEFAULT_OUT}"
BASE_URL="${3:-https://example.com/clawseed/proot}"
PROOT_VERSION="${PROOT_VERSION:-5.1.107.105}"
NODE_VERSION="24.22.1"
PYTHON_VERSION="3.12.15"
GIT_VERSION="2.43.0"
PYTHON_RELEASE="20261021"
TALLOC_VERSION="2.6.0"
SHMEM_VERSION="0.7"
UBUNTU_VERSION="24.04.5"
TERMUX_REPO="https://packages.termux.dev/apt/termux-main"
UBUNTU_BASE_URL="${UBUNTU_BASE_URL:-https://mirrors.tuna.tsinghua.edu.cn/ubuntu-cdimage/ubuntu-base/releases/24.04/release}"
UBUNTU_BASE_FALLBACK_URL="${UBUNTU_BASE_FALLBACK_URL:-https://cdimage.ubuntu.com/ubuntu-base/releases/24.04/release}"
FETCH_ATTEMPTS="${FETCH_ATTEMPTS:-5}"
FETCH_RETRY_DELAY="${FETCH_RETRY_DELAY:-5}"
FETCH_RETRY_MAX_DELAY="${FETCH_RETRY_MAX_DELAY:-60}"

# Per-ABI hash-pinned inputs. The arm64 pins and URLs are unchanged.
case "$ABI" in
  arm64-v8a)
    UBUNTU_BASE_ARCH="arm64"
    TERMUX_ARCH="aarch64"
    NODE_ARCH="arm64"
    CPYTHON_TRIPLE="aarch64-unknown-linux-gnu"
    UBUNTU_BASE_SHA="a91d5a93010193712d346d761372b7c9db6dfcf093893161c64ca107f05914f2"
    NODE_SHA="dbabf7a1cbf947e6059ffad2c27b80041db97dea1e553b62afdee7f13fca336e"
    CPYTHON_SHA="b4567aa5a11f51b540c4dfd9e082ebf23e554f8ac17b85caa6cea23e83693394"
    PROOT_SHA256="${PROOT_SHA256:-da329490a50b9708d3be17357013cb3cd1c20b84c1849b51d437cb19ea2b1439}"
    TALLOC_SHA256="${TALLOC_SHA256:-9e1a28ccd53d96cf3f45ee51275f006f642cada4ee551dc38a1a96d4978d753d}"
    SHMEM_SHA256="${SHMEM_SHA256:-0da3a24d558b93c92bcf8d611e0826a99ff96e396b148e6cdf33b47c47c57ff6}"
    GIT_LOCK="proot-git-arm64.lock"
    ;;
  x86_64)
    UBUNTU_BASE_ARCH="amd64"
    TERMUX_ARCH="x86_64"
    NODE_ARCH="x64"
    CPYTHON_TRIPLE="x86_64-unknown-linux-gnu"
    UBUNTU_BASE_SHA="e77b6f10c2590cef872b33ee9f635a0e3fd1f57fb074c0e52b5c7f56147a0c86"
    NODE_SHA="6c172a9ab6718f7b801fb5a7bd486af2ee5e32758086a04b84fcce2aa77095e6"
    CPYTHON_SHA="6d7521138fd33afddc1ccd08abb007d9a2829e38117c2576f9efdc0ec73ce772"
    PROOT_SHA256="${PROOT_SHA256:-34ffe5451db21351365202c4932b0713d668628c34aad4a04046fe2dacc9e388}"
    TALLOC_SHA256="${TALLOC_SHA256:-55769ac31bb6ff4ac4ef3df9e12d4d78a48ac788047d3b45581bdcf577c93fff}"
    SHMEM_SHA256="${SHMEM_SHA256:-ffa9e4c87467b158b148d0ff92dda796aa038276c2075af3269cdcdb06f25797}"
    GIT_LOCK="proot-git-amd64.lock"
    ;;
esac

command -v curl >/dev/null || { printf 'curl is required\n' >&2; exit 1; }
command -v dpkg-deb >/dev/null || { printf 'dpkg-deb is required\n' >&2; exit 1; }
command -v ar >/dev/null || { printf 'ar is required\n' >&2; exit 1; }
command -v tar >/dev/null || { printf 'tar is required\n' >&2; exit 1; }
command -v xz >/dev/null || { printf 'xz is required\n' >&2; exit 1; }
command -v sha256sum >/dev/null || { printf 'sha256sum is required\n' >&2; exit 1; }
command -v python3 >/dev/null || { printf 'python3 is required\n' >&2; exit 1; }

CACHE="${CACHE_DIR:-$OUT/cache}"
STAGE="$OUT/stage"
ARCHIVE="$OUT/clawseed-proot-runtime-$ABI.tar.xz"
MANIFEST="$OUT/manifest.json"
RUNTIME_ID="ubuntu-$UBUNTU_VERSION-node-$NODE_VERSION-python-$PYTHON_VERSION-git-$GIT_VERSION-$ABI-r5"

rm -rf "$STAGE"
mkdir -p "$CACHE" "$STAGE/rootfs" "$STAGE/proot-libs" "$STAGE/licenses" "$OUT"

fetch() {
  local url="$1" destination="$2" expected="${3:-}"
  local attempt status code delay
  mkdir -p "$(dirname "$destination")"
  if [[ ! -f "$destination" ]]; then
    for ((attempt = 1; attempt <= FETCH_ATTEMPTS; attempt++)); do
      if status="$(curl -fL --connect-timeout 20 -sS -w '%{http_code}' \
        -o "$destination.part" "$url")"; then
        mv "$destination.part" "$destination" || return 1
        break
      else
        code=$?
        rm -f "$destination.part"
        if (( attempt == FETCH_ATTEMPTS )); then
          printf 'Download failed after %d attempts: %s (HTTP %s, curl exit %d)\n' \
            "$FETCH_ATTEMPTS" "$url" "${status:-000}" "$code" >&2
          return 1
        fi
        delay=$(( FETCH_RETRY_DELAY << (attempt - 1) ))
        if (( delay > FETCH_RETRY_MAX_DELAY )); then
          delay="$FETCH_RETRY_MAX_DELAY"
        fi
        printf 'Download attempt %d/%d failed: %s (HTTP %s, curl exit %d); retrying in %ss\n' \
          "$attempt" "$FETCH_ATTEMPTS" "$url" "${status:-000}" "$code" "$delay" >&2
        sleep "$delay"
      fi
    done
  fi
  if [[ -n "$expected" ]]; then
    local actual
    actual="$(sha256sum "$destination" | cut -d' ' -f1)"
    [[ "$actual" == "$expected" ]] || {
      rm -f "$destination"
      printf 'SHA-256 mismatch for %s: got %s want %s\n' "$destination" "$actual" "$expected" >&2
      exit 1
    }
  fi
}

ubuntu_base="ubuntu-base-${UBUNTU_VERSION}-base-${UBUNTU_BASE_ARCH}.tar.gz"
if ! fetch "$UBUNTU_BASE_URL/$ubuntu_base" "$CACHE/$ubuntu_base" "$UBUNTU_BASE_SHA"; then
  printf 'Primary Ubuntu Base mirror failed; retrying from %s\n' \
    "$UBUNTU_BASE_FALLBACK_URL" >&2
  fetch "$UBUNTU_BASE_FALLBACK_URL/$ubuntu_base" "$CACHE/$ubuntu_base" "$UBUNTU_BASE_SHA"
fi
tar -xzf "$CACHE/$ubuntu_base" -C "$STAGE/rootfs"

packages="$CACHE/Packages-$TERMUX_ARCH"
fetch "$TERMUX_REPO/dists/stable/main/binary-$TERMUX_ARCH/Packages" "$packages"

download_termux_deb() {
  local package="$1" version="$2" pin="$3"
  local record filename sha destination
  record="$(awk -v RS= -v p="$package" -v v="$version" \
    '$0 ~ "(^|\\n)Package: " p "\\n" && $0 ~ "\\nVersion: " v "\\n"' "$packages")"
  [[ -n "$record" ]] || { printf 'Termux package not found: %s %s\n' "$package" "$version" >&2; exit 1; }
  filename="$(sed -n 's/^Filename: //p' <<<"$record")"
  sha="$(sed -n 's/^SHA256: //p' <<<"$record")"
  [[ -z "$pin" || "$sha" == "$pin" ]] || { printf 'Unexpected Termux hash for %s\n' "$package" >&2; exit 1; }
  destination="$CACHE/$(basename "$filename")"
  fetch "$TERMUX_REPO/$filename" "$destination" "$sha" || return 1
  printf '%s' "$destination"
}

extract_deb() {
  local package="$1" destination="$2"
  local work="$OUT/deb-$(basename "$package")"
  rm -rf "$work"
  mkdir -p "$work" "$destination"
  ar x "$package" --output "$work"
  tar -xf "$work"/data.tar.* -C "$destination"
}

proot_deb="$(download_termux_deb proot "$PROOT_VERSION" "$PROOT_SHA256")"
talloc_deb="$(download_termux_deb libtalloc "$TALLOC_VERSION" "$TALLOC_SHA256")"
shmem_deb="$(download_termux_deb libandroid-shmem "$SHMEM_VERSION" "$SHMEM_SHA256")"

extract_deb "$proot_deb" "$OUT/proot-package"
extract_deb "$talloc_deb" "$OUT/talloc-package"
extract_deb "$shmem_deb" "$OUT/shmem-package"

cp "$OUT/proot-package/data/data/com.termux/files/usr/bin/proot" "$STAGE/proot"
cp "$OUT/proot-package/data/data/com.termux/files/usr/libexec/proot/loader" "$STAGE/proot-loader"
cp -L "$OUT/talloc-package/data/data/com.termux/files/usr/lib/libtalloc.so.$TALLOC_VERSION" "$STAGE/proot-libs/libtalloc.so.2"
cp "$OUT/shmem-package/data/data/com.termux/files/usr/lib/libandroid-shmem.so" "$STAGE/proot-libs/libandroid-shmem.so"
chmod 0755 "$STAGE/proot" "$STAGE/proot-loader"

node_archive="node-v$NODE_VERSION-linux-$NODE_ARCH.tar.xz"
python_archive="cpython-$PYTHON_VERSION+$PYTHON_RELEASE-$CPYTHON_TRIPLE-install_only_stripped.tar.gz"
fetch "https://nodejs.org/dist/v$NODE_VERSION/$node_archive" "$CACHE/$node_archive" "$NODE_SHA"
fetch "https://github.com/astral-sh/python-build-standalone/releases/download/$PYTHON_RELEASE/$python_archive" \
  "$CACHE/$python_archive" "$CPYTHON_SHA"
mkdir -p "$STAGE/rootfs/opt/node" "$STAGE/rootfs/opt/python" "$STAGE/rootfs/usr/local/bin" \
  "$STAGE/rootfs/workspace" "$STAGE/rootfs/root/.l2s" "$STAGE/rootfs/etc/ssl/certs"
tar -xJf "$CACHE/$node_archive" --strip-components=1 -C "$STAGE/rootfs/opt/node"
tar -xzf "$CACHE/$python_archive" --strip-components=1 -C "$STAGE/rootfs/opt/python"
# Keep interpreter, standard library, pip, npm and headers needed by native extensions.
for command in node npm npx; do
  ln -s "../../../opt/node/bin/$command" "$STAGE/rootfs/usr/local/bin/$command"
done
# CPython records sys._base_executable in pyvenv.cfg. A symlink under
# /usr/local/bin makes copy-mode venv look for stdlib there, then fall back to
# the standalone build prefix /install. exec the actual installation path.
for command in python python3; do
  cat > "$STAGE/rootfs/usr/local/bin/$command" <<'PYLAUNCHER'
#!/bin/sh
exec /opt/python/bin/python3 "$@"
PYLAUNCHER
  chmod 0755 "$STAGE/rootfs/usr/local/bin/$command"
done
for command in pip pip3; do
  ln -s "../../../opt/python/bin/$command" "$STAGE/rootfs/usr/local/bin/$command"
done
# Export Ubuntu's Git binaries, helpers, templates and runtime dependencies
# into the same guest layout as the other bundled tools, without running target
# architecture maintainer scripts on the build host. Keep upstream copyright notices.
while read -r hash path; do
  deb="$CACHE/${path##*/}"
  fetch "${UBUNTU_PORTS_URL:-https://snapshot.ubuntu.com/ubuntu/20261202T000000Z}/$path" "$deb" "$hash"
  dpkg-deb --extract "$deb" "$STAGE/rootfs"
done < "$(dirname "${BASH_SOURCE[0]}")/$GIT_LOCK"
test -x "$STAGE/rootfs/usr/bin/git"
test -x "$STAGE/rootfs/usr/lib/git-core/git-remote-https"
# pip's pinned distribution includes a Mozilla CA bundle. Reuse those exact bytes
# for Python's ssl and system clients; there is no build-host certificate input.
cp "$STAGE/rootfs/opt/python/lib/python3.12/site-packages/pip/_vendor/certifi/cacert.pem" \
  "$STAGE/rootfs/etc/ssl/certs/ca-certificates.crt"
ln -sf certs/ca-certificates.crt "$STAGE/rootfs/etc/ssl/cert.pem"
printf 'nameserver 1.1.1.1\nnameserver 8.8.8.8\n' > "$STAGE/rootfs/etc/resolv.conf"
cat > "$STAGE/licenses/SOURCE-METADATA.txt" <<EOF
PRoot: $PROOT_VERSION ($TERMUX_REPO), GPL-2.0
libtalloc: $TALLOC_VERSION (Termux), LGPL-3.0-or-later
libandroid-shmem: $SHMEM_VERSION (Termux), BSD-2-Clause
Ubuntu Base: $ubuntu_base (copyright files in rootfs/usr/share/doc)
Node.js: $NODE_VERSION (license in rootfs/opt/node/LICENSE)
CPython standalone: $PYTHON_VERSION+$PYTHON_RELEASE (licenses in rootfs/opt/python)
Git: $GIT_VERSION (Ubuntu Noble; package copyrights in rootfs/usr/share/doc)
CA bundle: pip vendored certifi in the hash-pinned CPython distribution
ClawSeed runtime: no DSH engine or bridge.
EOF
# Retain native upstream notices alongside the redistributable bundle.
cp "$OUT/shmem-package/data/data/com.termux/files/usr/share/doc/libandroid-shmem/copyright" \
  "$STAGE/licenses/libandroid-shmem.txt"
sed -n '1,/\*\//p' "$OUT/talloc-package/data/data/com.termux/files/usr/include/talloc.h" \
  > "$STAGE/licenses/libtalloc.txt"
fetch "https://raw.githubusercontent.com/termux/proot/v$PROOT_VERSION/COPYING" "$CACHE/proot-COPYING"
cp "$CACHE/proot-COPYING" "$STAGE/licenses/proot-COPYING.txt"

# Dereference hardlinks only; symlinks remain guest paths. Bound XZ dictionary
# size so Android can stream-decode with modest memory.
tar --hard-dereference -c -C "$STAGE" proot proot-loader proot-libs rootfs licenses | xz -T2 -6 > "$ARCHIVE"
python3 - "$MANIFEST" "$ARCHIVE" "$BASE_URL" "$ABI" "$RUNTIME_ID" "$NODE_VERSION" "$PYTHON_VERSION" "$GIT_VERSION" <<'PYMANIFEST'
import hashlib
import json
import pathlib
import sys
import tarfile
manifest_path, archive_path, base_url, abi, runtime_id, node, python, git = sys.argv[1:]
archive = pathlib.Path(archive_path)


def sha256_of(path):
    # hashlib.file_digest requires Python 3.11; keep the builder usable on 3.8.
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for block in iter(lambda: handle.read(1048576), b""):
            digest.update(block)
    return digest.hexdigest()


with tarfile.open(archive) as contents:
    unpacked = sum(entry.size for entry in contents if entry.isfile())
manifest = {
    "schema_version": 1,
    "runtime_version": runtime_id,
    "runtime_id": runtime_id,
    "abi": abi,
    "min_android": 26,
    "archive_size": archive.stat().st_size,
    "unpacked_size": unpacked,
    "archive_format": "tar.xz",
    "archive_url": base_url.rstrip("/") + "/" + archive.name,
    "archive_sha256": sha256_of(archive),
    "publisher_key_id": "clawseed-runtime",
    "components": {"node": node, "python": python, "git": git},
}
pathlib.Path(manifest_path).write_text(json.dumps(manifest, indent=2) + "\n")
print(f"Runtime archive: {archive.stat().st_size / 1048576:.2f} MiB; unpacked files: {unpacked / 1048576:.2f} MiB")
PYMANIFEST
printf 'Runtime ready: %s\nManifest: %s\n' "$ARCHIVE" "$MANIFEST"
