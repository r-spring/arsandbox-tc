#!/usr/bin/env bash
# Writes packaging/THIRD-PARTY.txt, the licences of every library in the Linux and Windows programs.
# Run it after changing dependencies; the release workflow fails while the committed file is out of date.
# Needs: cargo install --locked cargo-about --features cli
set -euo pipefail
# --frozen: licence texts from the crates themselves, not from a web service, so every machine writes the same file.
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
cargo fetch --locked   # the crates' own licence files, for --frozen below
cargo about generate --frozen --fail -c packaging/about.toml -m arsandbox-tc/Cargo.toml -o packaging/THIRD-PARTY.txt packaging/about.hbs
