#!/usr/bin/env bash
# Clone pinned upstream references into upstream/ (gitignored).
set -euo pipefail
cd "$(dirname "$0")/.."
mkdir -p upstream
fetch() { # name tag
  [ -d "upstream/$1" ] || git clone --depth 1 --branch "$2" "https://github.com/sKuhLight/$1" "upstream/$1"
}
fetch Axis v0.11.0-beta
fetch ForgeFX v0.9.0-beta
fetch forgefx-midi v0.7.0
(cd upstream/forgefx-midi && npm ci)
