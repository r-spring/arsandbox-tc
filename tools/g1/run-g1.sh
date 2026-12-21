#!/usr/bin/env bash
# AR Sandbox TC: gate G1 (same result on Linux). Runs TC on the G0 inputs with the G0 scripts and compares every
# picture and dump with the G0 record in docs/results/G0-2026-12-20/.
#
# Usage: tools/g1/run-g1.sh <G0 run folder with streams/> <empty output folder>
#   The G0 run folder is the one tools/reference/run-reference.sh wrote (the streams are not stored in the repo).
# Needs: xvfb-run, xz, sha256sum; a release build (cargo build --release).
# Runs under Xvfb only and with WAYLAND_DISPLAY unset, so no window opens on the desktop.
# Exit code: the number of failed checks.
set -u
here=$(cd "$(dirname "$0")/../.." && pwd)
g0=${1:?G0 run folder}; out=${2:?output folder}
rec="$here/docs/results/G0-2026-12-20"
tc="$here/target/release/arsandbox-tc"
[ -x "$tc" ] || { echo "Build first: cargo build --release"; exit 255; }
mkdir -p "$out"
fails=0
# The runs' own settings, never the user's sandbox.toml: plain colours, as the C++ reference ran (srgb=0).
printf 'colorMode = "plain"\n' > "$out/sandbox.toml"
check() { echo "$ $*"; "$@" || fails=$((fails + 1)); }

# xvfb-run passes its auth file path to Xvfb unquoted, so its own TMPDIR must hold no space.
run_tc() {
    local t="${TMPDIR:-/tmp}"
    TMPDIR="${XDG_RUNTIME_DIR:-/tmp}" xvfb-run -a -s "-screen 0 1920x1440x24" env -u WAYLAND_DISPLAY TMPDIR="$t" "$tc" "$@"
}

for scene in maui maui2; do
    s="$g0/streams/$scene"
    common=(--cpp-edge-walls --settings "$out/sandbox.toml" --source "file:$s" --box-layout "$s-boxlayout.txt" --projector-matrix "$s-matrix.dat" --window 1600x1200 --fixed-step 0.0333333)
    d="$out/$scene-terrain"; mkdir -p "$d"
    printf '%s\n' "150 dumpFiltered $d/filtered-150.dump" "150 screenshot $d/150.png" "200 useContourLines off" \
        "210 screenshot $d/210.png" > "$d/script.txt"
    echo "== $scene terrain"
    run_tc "${common[@]}" --frames 210 --script "$d/script.txt" > "$d/log.txt" 2>&1 || fails=$((fails + 1))
    xz -dc "$rec/dumps/$scene-filtered-150.dump.xz" > "$d/g0-filtered-150.dump"
    check "$tc" compare-dumps "$d/filtered-150.dump" "$d/g0-filtered-150.dump" 0
    for f in 150 210; do check "$tc" compare-pictures "$d/$f.png" "$rec/$scene-$f.png"; done

    d="$out/$scene-water"; mkdir -p "$d"
    printf '%s\n' "150 addWater 0.8" "250 addWater -0.8" "260 dumpWater $d/water-260.dump" "260 screenshot $d/260.png" \
        "300 addWater -0.8" "350 dumpWater $d/water-350.dump" "350 screenshot $d/350.png" \
        "400 dumpWater $d/water-400.dump" "400 screenshot $d/400.png" > "$d/script.txt"
    echo "== $scene water"
    run_tc "${common[@]}" --frames 400 --script "$d/script.txt" > "$d/log.txt" 2>&1 || fails=$((fails + 1))
    for f in 260 350 400; do
        xz -dc "$rec/dumps/$scene-water-$f.dump.xz" > "$d/g0-water-$f.dump"
        check "$tc" compare-dumps "$d/water-$f.dump" "$d/g0-water-$f.dump" 0.001
        check "$tc" compare-pictures "$d/$f.png" "$rec/$scene-$f.png"
    done
done

echo "== filter dumps (300 frames per scene, checked against filter-dumps.sha256)"
for scene in maui maui2 islandmorph; do
    d="$out/$scene-filter-dump-1"; mkdir -p "$d"
    "$tc" filter-dump "$g0/streams/$scene" "$g0/streams/$scene-boxlayout.txt" 300 "$d/$scene" > /dev/null || fails=$((fails + 1))
done
(cd "$out" && grep -E '^[0-9a-f]+ +[a-z0-9]+-filter-dump-1/' "$rec/filter-dumps.sha256" | sha256sum -c --quiet) \
    && echo "PASS 900 filter dumps byte-identical" || { echo "FAIL filter dumps"; fails=$((fails + 1)); }

echo "== $fails failed"
exit "$fails"
