#!/usr/bin/env bash
###############################################################################
# make-deb.sh: runs inside a clean container of the target system, started by packaging/build-deb.sh.
# Builds arsandbox-tc against this system's libraries, stages the package tree, computes Depends for
# this system and writes /out/arsandbox-tc-<version>-<label>.deb.
# Inputs: FAMILY, LABEL, VERSION; the source tree at /src, read-only
# (the package's own files from /src/packaging/deb); /out, where the .deb goes.
###############################################################################
set -euo pipefail
die() { echo "make-deb: ERROR: $*" >&2; exit 1; }
: "${FAMILY:?}" "${LABEL:?}" "${VERSION:?}"

SRC=/src
DEB=$SRC/packaging/deb
W=/build                      # dpkg-shlibdeps wants ./debian/control and the tree in ./debian/<package>
S=$W/debian/arsandbox-tc
PKGVER="$VERSION~$FAMILY"     # per-family suffix, so apt never takes the two builds for the same package
DEBFILE=/out/arsandbox-tc-$VERSION-$LABEL.deb

# --- 1. build tools and Rust ---
# libudev-dev: with it the built-in libusb watches devices through udev, as the systems' own libusb does.
export DEBIAN_FRONTEND=noninteractive
apt-get update -q
apt-get install -y -q --no-install-recommends ca-certificates curl gcc libc6-dev pkg-config libudev-dev dpkg-dev file
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y -q --profile minimal --default-toolchain stable
. "$HOME/.cargo/env"
rustc --version

# --- 2. the program, linked against this system's libraries ---
# The build folder is outside the read-only source; --locked builds exactly the crates in Cargo.lock.
CARGO_TARGET_DIR=$W/target cargo build --release --locked -p arsandbox-tc --manifest-path "$SRC/Cargo.toml"
BIN=$W/target/release/arsandbox-tc

# --- 3. the package tree ---
rm -rf "$W/debian" && mkdir -p "$S/DEBIAN"
install -D -m755 "$BIN" "$S/usr/bin/arsandbox-tc"
strip --strip-unneeded "$S/usr/bin/arsandbox-tc"   # as dh_strip does
# Shaders and colour maps as the source has them today. Other parts are still writing them: a folder that
# does not exist yet ships empty, so the package's layout is fixed from the start.
for d in shaders etc; do
	mkdir -p "$S/usr/share/arsandbox-tc/$d"
	if [ -d "$SRC/arsandbox-tc/share/$d" ]; then
		cp -R "$SRC/arsandbox-tc/share/$d/." "$S/usr/share/arsandbox-tc/$d/"
		echo "make-deb: arsandbox-tc/share/$d: $(find "$S/usr/share/arsandbox-tc/$d" -type f | wc -l) files"
	else
		echo "make-deb: arsandbox-tc/share/$d does not exist yet: /usr/share/arsandbox-tc/$d ships empty"
	fi
done
install -D -m644 "$DEB/arsandbox-tc.desktop" "$S/usr/share/applications/arsandbox-tc.desktop"
install -D -m644 "$DEB/arsandbox-tc-setup.desktop" "$S/usr/share/applications/arsandbox-tc-setup.desktop"
# AppStream data: without it, and the <pkgname> in it, Debian's Software neither lists nor removes the package.
install -D -m644 "$DEB/io.github.r_spring.arsandbox_tc.metainfo.xml" \
	"$S/usr/share/metainfo/io.github.r_spring.arsandbox_tc.metainfo.xml"
install -D -m644 "$DEB/69-arsandbox-tc-kinect.rules" "$S/usr/lib/udev/rules.d/69-arsandbox-tc-kinect.rules"
install -D -m644 "$DEB/copyright" "$S/usr/share/doc/arsandbox-tc/copyright"
# The libraries' licences, beside the program's data: minimal Ubuntu and Docker images drop /usr/share/doc except copyright.
install -D -m644 "$SRC/packaging/THIRD-PARTY.txt" "$S/usr/share/arsandbox-tc/THIRD-PARTY.txt"
# The source may come from a umask-007 checkout: folders 0755, files 0644, the program 0755 (dpkg-deb makes all root:root).
chmod -R u+rwX,go+rX,go-w "$S"

# --- 4. Depends ---
# dpkg-shlibdeps maps each library the program is linked with to this system's package; a library with no
# package fails the build.
cd "$W"
printf 'Source: arsandbox-tc\n\nPackage: arsandbox-tc\nArchitecture: amd64\n' >debian/control
shlibs="$(dpkg-shlibdeps -O "$S/usr/bin/arsandbox-tc" 2>shlibdeps.log)" || { cat shlibdeps.log >&2; die "dpkg-shlibdeps failed"; }
! grep 'no dependency information found for' shlibdeps.log || die "a linked library has no package"
libdeps="$(sed -n 's/^shlibs:Depends=//p' <<<"$shlibs")"
[ -n "$libdeps" ] || die "dpkg-shlibdeps found no library dependencies"
# winit and glutin open OpenGL (GLX, EGL), X11 and Wayland at run time (dlopen), so neither ldd nor
# dpkg-shlibdeps sees them. packaging/test-deb.sh checks that each library they open is there after install.
RUNTIME="libgl1, libegl1, libx11-6, libx11-xcb1, libxcursor1, libxi6, libxcb1, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libwayland-cursor0, libwayland-egl1"
DEPENDS="$libdeps, $RUNTIME"
echo "make-deb: Depends: $DEPENDS"

# --- 5. control data and the .deb ---
(cd "$S" && find . -path ./DEBIAN -prune -o -type f -printf '%P\0' | xargs -0 md5sum) >"$S/DEBIAN/md5sums"
sed -e "s#@VERSION@#$PKGVER#" -e "s#@DEPENDS@#$DEPENDS#" -e "s#@SIZE@#$(du -sk --exclude=DEBIAN "$S" | cut -f1)#" \
	"$DEB/control.in" >"$S/DEBIAN/control"
install -m755 "$DEB/postinst" "$S/DEBIAN/postinst"
dpkg-deb --root-owner-group -Zxz --build "$S" "$DEBFILE"
# The container runs as root: the file gets the owner of the output folder, which is right with rootful
# and with rootless docker (a fixed uid is not: rootless docker maps it to another one).
chown --reference=/out "$DEBFILE"
dpkg-deb -I "$DEBFILE"
dpkg-deb -c "$DEBFILE"
