#!/usr/bin/env bash
###############################################################################
# test-deb.sh: install test for an arsandbox-tc .deb in a fresh container.
#
#   packaging/test-deb.sh <path-to.deb> <base-image> [output-dir]
#   e.g. packaging/test-deb.sh dist/arsandbox-tc-0.1.0-debian13.deb debian:trixie
#
# Installs the .deb with apt (dependencies resolve the way a graphical installer would); checks that the
# program finds the libraries it is linked with and the ones it opens at run time, and that the installed
# files are in place; validates both menu entries (desktop-file-validate) and the AppStream file
# (appstreamcli validate); runs `arsandbox-tc --version` as an ordinary user; removes the package and checks
# that none of its files remain. Logs go to output-dir (default dist/test-<image>). Needs only docker; the
# container is always removed. Exit 0 = all checks passed.
#
# Carried over from the C++ package's test (fork, packaging/test-deb.sh): install, libraries, menu entries,
# AppStream data, removal. Its runs of the program under Xvfb wait for the program's window (part 6).
###############################################################################
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

DEB="${1:-}" IMAGE="${2:-}"
if [ ! -f "$DEB" ] || [ -z "$IMAGE" ]; then
	echo "usage: $0 <path-to.deb> <base-image> [output-dir]" >&2
	exit 2
fi
OUT="${3:-$ROOT/dist/test-${IMAGE//[^A-Za-z0-9._-]/_}}"
mkdir -p "$OUT"

# The libraries winit and glutin open at run time (from the crates' sources: glutin api/egl and api/glx,
# x11-dl as winit's X11 backend opens it, x11rb's dl-libxcb, xkbcommon-dl, wayland-sys). Each must come in
# through packaging/deb/make-deb.sh's RUNTIME list.
DLOPEN="libGL.so.1 libEGL.so.1 libX11.so.6 libX11-xcb.so.1 libXcursor.so.1 libXi.so.6 libxcb.so.1 libxkbcommon.so.0 libxkbcommon-x11.so.0 libwayland-client.so.0 libwayland-cursor.so.0 libwayland-egl.so.1"
DESK=/usr/share/applications/arsandbox-tc.desktop
SDESK=/usr/share/applications/arsandbox-tc-setup.desktop
META=/usr/share/metainfo/io.github.r_spring.arsandbox_tc.metainfo.xml
RULE=/usr/lib/udev/rules.d/69-arsandbox-tc-kinect.rules

# --- results ------------------------------------------------------------------
RESULTS=() FAILED=0
pass() { RESULTS+=("PASS  $1: $2"); echo "PASS  $1: $2"; }
fail() { RESULTS+=("FAIL  $1: $2"); echo "FAIL  $1: $2"; FAILED=$((FAILED+1)); }
summary() {
	echo
	echo "=== $(basename "$DEB") on $IMAGE ==="
	printf '%s\n' "${RESULTS[@]}"
	if [ "$FAILED" -eq 0 ] && [ "${#RESULTS[@]}" -gt 0 ]; then
		echo "RESULT: PASS (${#RESULTS[@]} checks)    output: $OUT"
	else
		echo "RESULT: FAIL ($FAILED of ${#RESULTS[@]} checks failed)    output: $OUT"
	fi
}

# --- container ------------------------------------------------------------------
CID=""
cleanup() { [ -z "$CID" ] || docker rm -f "$CID" >/dev/null 2>&1 || true; }
trap cleanup EXIT
trap 'exit 130' INT TERM
root() { docker exec "$CID" bash -c "$1"; }
# Prints what a command said, then "exit <status>", whatever the status: for checks that judge both.
said() { docker exec "$@" 2>&1 && echo "exit 0" || echo "exit $?"; }

# --- 1. fresh container, install the .deb --------------------------------------
echo "--- starting $IMAGE"
CID="$(docker run -d --init --name "arsandbox-tc-test-$$" "$IMAGE" sleep infinity)" || { fail container "cannot start $IMAGE"; summary; exit 1; }
docker cp "$DEB" "$CID:/tmp/" >/dev/null || { fail install "cannot copy $DEB into the container"; summary; exit 1; }
echo "--- apt-get install ./$(basename "$DEB")"
if root "export DEBIAN_FRONTEND=noninteractive; cd /tmp && apt-get update -q && apt-get install -y ./$(basename "$DEB")" \
	>"$OUT/install.log" 2>&1; then
	pass install "$(root "dpkg-query -W -f '\${Package} \${Version}' arsandbox-tc"), log: install.log"
	# The version the program should report: the package's, without the per-family suffix.
	VERSION="$(root "dpkg-query -W -f '\${Version}' arsandbox-tc")" VERSION="${VERSION%%~*}"
else
	fail install "apt-get install failed: $(grep -E '^E:|Depends:' "$OUT/install.log" | head -3 | tr '\n' ' ')"
	summary; exit 1
fi

# --- 2. libraries and installed files (before any test tool is added) -----------
linked="$(root "ldd /usr/bin/arsandbox-tc" 2>&1 || true)"
if [ -n "$linked" ] && ! grep -q 'not found' <<<"$linked"; then
	pass libraries "ldd: $(awk '/=>/ {print $1}' <<<"$linked" | tr '\n' ' ')all found"
else fail libraries "ldd /usr/bin/arsandbox-tc: $(grep 'not found' <<<"$linked" | tr '\n' ' ')"; fi

missing="$(root "for so in $DLOPEN; do ldconfig -p | grep -qF \"\$so (libc6,x86-64)\" || echo \$so; done" || true)"
if [ -z "$missing" ]; then pass "run-time libraries" "the $(wc -w <<<"$DLOPEN") libraries winit and glutin open are installed"
else fail "run-time libraries" "not installed: $(tr '\n' ' ' <<<"$missing")"; fi

if root '[ "$(stat -c "%U:%G %a" /usr/bin/arsandbox-tc)" = "root:root 755" ]'; then pass program "/usr/bin/arsandbox-tc, root:root 755"
else fail program "/usr/bin/arsandbox-tc missing, or not root:root 755: $(root 'stat -c "%U:%G %a" /usr/bin/arsandbox-tc' 2>&1 || true)"; fi

if root "[ -d /usr/share/arsandbox-tc/shaders ] && [ -d /usr/share/arsandbox-tc/etc ]"; then
	pass "share folders" "/usr/share/arsandbox-tc: shaders $(root 'find /usr/share/arsandbox-tc/shaders -type f | wc -l') files, etc $(root 'find /usr/share/arsandbox-tc/etc -type f | wc -l') files"
else fail "share folders" "/usr/share/arsandbox-tc/shaders or etc missing"; fi

if root "grep -qx 'Exec=arsandbox-tc' $DESK && grep -qx 'Name=AR Sandbox TC' $DESK \
	&& grep -qx 'Exec=arsandbox-tc --setup' $SDESK && grep -qx 'Name=AR Sandbox TC: set up' $SDESK"; then
	pass "menu entries" "$(root "grep -h -m1 '^Name=' $DESK $SDESK | tr '\n' ' '")run arsandbox-tc and arsandbox-tc --setup"
else fail "menu entries" "$DESK or $SDESK missing, or a Name or Exec line is not as expected"; fi

# Each id once, each with the uaccess tag (the cameras 02ae and 02bf, and the audio devices 02ad and 02be that hold the
# newer models' serial numbers); the file's number below 73, where 73-seat-late.rules applies uaccess.
tagged=1
for id in 02ae 02bf 02ad 02be; do
	root "[ \"\$(grep -c 'ATTR{idVendor}==\"045e\", ATTR{idProduct}==\"$id\", TAG+=\"uaccess\"' $RULE)\" = 1 ]" || tagged=0
done
if [ "$tagged" = 1 ] && [ "$(basename "$RULE" | cut -c1-2)" -lt 73 ]; then
	pass "udev rule" "$RULE: 045e:02ae, 02bf, 02ad and 02be tagged uaccess"
else fail "udev rule" "$RULE missing, or it does not tag each of 045e:02ae, 02bf, 02ad and 02be with uaccess once"; fi

if root "grep -q 'License: GPL-2+' /usr/share/doc/arsandbox-tc/copyright && grep -q 'License: GPL-3+' /usr/share/doc/arsandbox-tc/copyright \
	&& [ -f /usr/share/common-licenses/GPL-2 ] && [ -f /usr/share/common-licenses/GPL-3 ] \
	&& grep -q 'Used by:' /usr/share/arsandbox-tc/THIRD-PARTY.txt"; then
	pass copyright "/usr/share/doc/arsandbox-tc/copyright: GPL-2+ (source), GPL-3+ (program); both texts in /usr/share/common-licenses; libraries' licences in /usr/share/arsandbox-tc/THIRD-PARTY.txt"
else fail copyright "/usr/share/doc/arsandbox-tc/copyright missing or not naming GPL-2+ and GPL-3+, or /usr/share/arsandbox-tc/THIRD-PARTY.txt missing"; fi

# --- 3. validators, installed only now so they cannot stand in for a missing dependency ---
if ! root "export DEBIAN_FRONTEND=noninteractive; apt-get install -y --no-install-recommends desktop-file-utils appstream" \
	>"$OUT/test-tools.log" 2>&1; then
	fail "test tools" "cannot install desktop-file-utils and appstream (see test-tools.log)"; summary; exit 1
fi
for d in "$DESK" "$SDESK"; do
	v="$(said "$CID" desktop-file-validate "$d")"
	if [ "$v" = "exit 0" ]; then pass "desktop-file-validate" "$d: no errors, warnings or hints"
	else fail "desktop-file-validate" "$d: $(tr '\n' ' ' <<<"$v")"; fi
done

# Valid with no error or warning, names the package, launches an installed menu entry, mode 644.
v="$(said "$CID" appstreamcli validate --no-net "$META")"
docker cp "$CID:$META" "$OUT/" >/dev/null 2>&1 || true
if grep -qx 'exit 0' <<<"$v" && ! grep -qE '^[EW]: ' <<<"$v" \
	&& root "grep -q '<pkgname>arsandbox-tc</pkgname>' $META && [ -f /usr/share/applications/\$(sed -n 's#.*<launchable type=\"desktop-id\">\(.*\)</launchable>.*#\1#p' $META) ] \
		&& [ \"\$(stat -c %a $META)\" = 644 ]"; then
	pass "AppStream data" "$META: <pkgname>arsandbox-tc</pkgname>, launchable installed; appstreamcli validate --no-net: $(grep -v '^exit' <<<"$v" | tr '\n' ' ')"
else fail "AppStream data" "$META: appstreamcli validate --no-net: $(tr '\n' ' ' <<<"$v"); or no <pkgname>arsandbox-tc</pkgname>, launchable not installed, or mode not 644"; fi

# --- 4. the program answers, as an ordinary user ---------------------------------
root "useradd -m tester"
v="$(said -u tester -w /home/tester "$CID" arsandbox-tc --version)"
printf '%s\n' "$v" >"$OUT/version.log"
if grep -qx 'exit 0' <<<"$v" && grep -qF "$VERSION" <<<"$v"; then pass "--version" "$(head -1 <<<"$v")"
else fail "--version" "expected exit 0 and $VERSION; arsandbox-tc --version said: $(tr '\n' ' ' <<<"$v")"; fi

# --- 5. remove: no file of the package remains --------------------------------
left="$(docker exec -i "$CID" bash -s <<'EOF' 2>&1 || true
dpkg -L arsandbox-tc >/tmp/files
export DEBIAN_FRONTEND=noninteractive
apt-get remove -y arsandbox-tc >/tmp/remove.log 2>&1 || { echo "apt-get remove failed"; exit 0; }
while IFS= read -r f; do if [ -f "$f" ] || [ -L "$f" ]; then echo "$f"; fi; done </tmp/files
for d in /usr/share/arsandbox-tc /usr/share/doc/arsandbox-tc; do [ ! -e "$d" ] || echo "$d"; done
dpkg-query -W -f '${db:Status-Status}\n' arsandbox-tc 2>/dev/null | grep -vx 'not-installed' | sed 's/^/dpkg status: /' || true
EOF
)"
docker cp "$CID:/tmp/remove.log" "$OUT/remove.log" >/dev/null 2>&1 || true
nfiles="$(root "grep -c . /tmp/files" || true)"
if [ -z "$left" ]; then pass remove "apt-get remove: none of the package's $nfiles paths is left as a file, /usr/share/arsandbox-tc gone"
else fail remove "after apt-get remove: $(tr '\n' ' ' <<<"$left") (see remove.log)"; fi

summary
[ "$FAILED" -eq 0 ]
