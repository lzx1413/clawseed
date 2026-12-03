#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p data
file=data/longmemeval_s_cleaned.json
sha=d6f21ea9d60a0d56f34a05b609c79c88a451d2ae03597821ea3d5a9678c3a442
verify() { echo "$sha  $1" | sha256sum --check --status; }
if [[ -f "$file" ]] && verify "$file"; then exit 0; fi
part=$(mktemp data/longmemeval.XXXXXXXX)
trap 'rm -f "$part"' EXIT
curl --fail --location --retry 3 --output "$part" 'https://huggingface.co/datasets/xiaowu0162/longmemeval-cleaned/resolve/98d7416c24c778c2fee6e6f3006e7a073259d48f/longmemeval_s_cleaned.json?download=true'
verify "$part" || { echo 'LongMemEval SHA-256 mismatch' >&2; exit 1; }
mv "$part" "$file"
