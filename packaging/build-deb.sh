#!/usr/bin/env bash
###############################################################################
# build-deb.sh: build the arsandbox-tc .deb in a clean container per system family, so the program is
# compiled against the libraries of the system it is for.
#
# Usage:  packaging/build-deb.sh [debian13] [debian12] [ubuntu24.04] [ubuntu22.04]    (default: all)
# Output: dist/arsandbox-tc-<version>-<label>.deb (label: debian13, debian12, mint22-ubuntu24.04, mint21-ubuntu22.04)
# Needs:  docker, network (base image, Rust toolchain, crates). Each build starts from the bare base image
#         and leaves no container, image or build cache behind (docker run --rm, no docker build).
###############################################################################
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
[ $# -gt 0 ] || set -- debian13 debian12 ubuntu24.04 ubuntu22.04

# Family: base image, and the label in the file name (the systems its users will recognise).
family_of() {
	case "$1" in
		debian13) echo debian:trixie debian13 ;;
		debian12) echo debian:bookworm debian12 ;;
		ubuntu24.04) echo ubuntu:24.04 mint22-ubuntu24.04 ;;
		ubuntu22.04) echo ubuntu:22.04 mint21-ubuntu22.04 ;;
		*) echo "build-deb: unknown system family '$1' (known: debian13 debian12 ubuntu24.04 ubuntu22.04)" >&2; return 1 ;;
	esac
}

# The program's own version, the first version line of arsandbox-tc/Cargo.toml ([package]).
VERSION="$(sed -n '/^version = "/{s/^version = "\([^"]*\)"$/\1/p;q}' "$ROOT/arsandbox-tc/Cargo.toml")"
[ -n "$VERSION" ] || { echo "build-deb: no version line in arsandbox-tc/Cargo.toml" >&2; exit 1; }

mkdir -p "$ROOT/dist"
for fam in "$@"; do
	info="$(family_of "$fam")"
	read -r base label <<<"$info"
	echo "== building $fam on $base, version $VERSION"
	# The source read-only, so the build cannot change it; --init so Ctrl-C reaches the build.
	docker run --rm --init -v "$ROOT:/src:ro" -v "$ROOT/dist:/out" \
		-e FAMILY="$fam" -e LABEL="$label" -e VERSION="$VERSION" \
		"$base" bash /src/packaging/deb/make-deb.sh
done
ls -l "$ROOT/dist"
