#!/usr/bin/env bash
# ─────────────────────────────────────────────────────────────────────────────
# Build a realistic source tree and a mountable fake backup destination.
#
# WHY THIS EXISTS
#
# This machine has no Time Machine destination configured and no external drives
# attached. FireDrill's definition of done requires each phase to be
# demonstrated against real data, and a restore drill cannot be demonstrated
# against a backup that does not exist.
#
# So this creates one: a sparse disk image, mounted as its own volume, holding
# structurally accurate Time Machine and Carbon Copy Cloner backup trees with
# real media files in them. Drills against it perform real I/O across a real
# volume boundary — the only thing synthetic is who made the backup.
#
# It also plants deliberate damage (a byte-flipped video, a truncated image, a
# file whose bytes changed while its mtime did not) so that detection can be
# proven to fire, not merely proven not to crash.
#
# TWO VOLUMES, AND WHY
#
# macOS TCC-protects any volume it recognises as a Time Machine destination, and
# the protection covers the WHOLE VOLUME, not just the backup folder — `ls` on
# the root fails with EPERM. Measured on macOS 26.5.2, the exact trigger is the
# `Latest` symlink inside `Backups.backupdb/<host>/`; the tree and the
# `.com.apple.timemachine.supported` marker alone do not trigger it.
#
# So the fixture is split:
#
#   FireDrillBackup  CCC and generic backup shapes. Stays readable without
#                    Full Disk Access, so most work needs no TCC grant.
#   FireDrillTM      The Time Machine shape. Becomes unreadable the moment it
#                    is finished, which is exactly the real-world condition —
#                    and therefore the right way to test the PermissionDenied
#                    degradation path.
#
#     ./fixtures/make-fixtures.sh          build and mount
#     ./fixtures/make-fixtures.sh clean    unmount and delete
# ─────────────────────────────────────────────────────────────────────────────
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BUILD="$ROOT/fixtures/build"
IMAGE="$BUILD/firedrill-backup.sparseimage"
TM_IMAGE="$BUILD/firedrill-tm.sparseimage"
VOLUME_NAME="FireDrillBackup"
TM_VOLUME_NAME="FireDrillTM"
MOUNT="/Volumes/$VOLUME_NAME"
TM_MOUNT="/Volumes/$TM_VOLUME_NAME"
SOURCE="$BUILD/source"
HOSTNAME_TAG="firedrill-test-mac"
# Backups keep the full /Users/<name> prefix, so the fixture uses whoever runs it.
USER_NAME="$(id -un)"

clean() {
    for volume in "$MOUNT" "$TM_MOUNT"; do
        if [[ -d "$volume" ]]; then
            echo "→ Unmounting $volume"
            hdiutil detach "$volume" -quiet 2>/dev/null || \
                hdiutil detach "$volume" -force -quiet 2>/dev/null || true
        fi
    done
    rm -rf "$BUILD"
    echo "✓ Cleaned."
}

if [[ "${1:-}" == "clean" ]]; then
    clean
    exit 0
fi

have_ffmpeg=0
command -v ffmpeg >/dev/null 2>&1 && have_ffmpeg=1

mkdir -p "$BUILD"

# ── Source tree ──────────────────────────────────────────────────────────────
echo "→ Building source tree at $SOURCE"
rm -rf "$SOURCE"
mkdir -p "$SOURCE/Documents/invoices" \
         "$SOURCE/Projects/wedding-2026/footage" \
         "$SOURCE/Projects/wedding-2026/exports" \
         "$SOURCE/Projects/brand-film/footage" \
         "$SOURCE/Photos/2026-08"

printf 'Invoice 0041\nClient: Example Post\nAmount: 42000 INR\n' > "$SOURCE/Documents/invoices/0041.txt"
printf 'Invoice 0042\nClient: Example Studios\nAmount: 88000 INR\n' > "$SOURCE/Documents/invoices/0042.txt"
printf '# Brand film\n\nShot list and notes.\n' > "$SOURCE/Projects/brand-film/notes.md"

# A few megabytes of incompressible data, so throughput measurements and the
# multi-chunk hashing path are both exercised by something realistic.
for name in a b c; do
    dd if=/dev/urandom of="$SOURCE/Projects/wedding-2026/footage/raw-$name.dat" \
        bs=1m count=6 status=none
done
dd if=/dev/urandom of="$SOURCE/Photos/2026-08/DSC_0001.raw" bs=1m count=3 status=none
dd if=/dev/urandom of="$SOURCE/Photos/2026-08/DSC_0002.raw" bs=1m count=3 status=none

if [[ "$have_ffmpeg" -eq 1 ]]; then
    echo "→ Generating real H.264 media with ffmpeg"
    ffmpeg -hide_banner -loglevel error -y \
        -f lavfi -i "testsrc=size=640x360:rate=25:duration=6" \
        -f lavfi -i "sine=frequency=440:duration=6" \
        -c:v libx264 -preset ultrafast -pix_fmt yuv420p -c:a aac \
        "$SOURCE/Projects/wedding-2026/exports/ceremony.mp4"
    ffmpeg -hide_banner -loglevel error -y \
        -f lavfi -i "testsrc2=size=640x360:rate=25:duration=4" \
        -c:v libx264 -preset ultrafast -pix_fmt yuv420p \
        "$SOURCE/Projects/brand-film/footage/take-01.mp4"
    ffmpeg -hide_banner -loglevel error -y \
        -f lavfi -i "testsrc=size=800x600:duration=1" -frames:v 1 \
        "$SOURCE/Photos/2026-08/proof.png"
else
    echo "⚠  ffmpeg not found — skipping media generation."
    echo "   Decode verification cannot be demonstrated without it: brew install ffmpeg"
fi

# ── Volume 1: readable backup shapes ─────────────────────────────────────────
if [[ ! -f "$IMAGE" ]]; then
    echo "→ Creating a 3 GB sparse image for the readable backup volume"
    hdiutil create -size 3g -fs "HFS+" -volname "$VOLUME_NAME" \
        -type SPARSE -quiet "${IMAGE%.sparseimage}"
fi
if [[ ! -d "$MOUNT" ]]; then
    echo "→ Mounting $MOUNT"
    hdiutil attach "$IMAGE" -quiet
fi

# Carbon Copy Cloner shape: a mirrored tree plus CCC's own marker directory.
CCC_ROOT="$MOUNT/CCC Backup"
mkdir -p "$CCC_ROOT/.ccc_private" "$CCC_ROOT/Users/$USER_NAME"
ditto "$SOURCE" "$CCC_ROOT/Users/$USER_NAME" 2>/dev/null
printf 'Carbon Copy Cloner task metadata (fixture)\n' > "$CCC_ROOT/.ccc_private/task.plist"

# A plain rsync-style folder backup with no vendor marker at all, so detection
# has to fall back to directory-signature heuristics and report low confidence.
PLAIN_ROOT="$MOUNT/nightly-rsync"
mkdir -p "$PLAIN_ROOT"
ditto "$SOURCE/Documents" "$PLAIN_ROOT/Documents" 2>/dev/null

# ── Volume 2: the Time Machine shape ─────────────────────────────────────────
if [[ ! -f "$TM_IMAGE" ]]; then
    echo "→ Creating a 3 GB sparse image for the Time Machine volume"
    hdiutil create -size 3g -fs "HFS+" -volname "$TM_VOLUME_NAME" \
        -type SPARSE -quiet "${TM_IMAGE%.sparseimage}"
fi
if [[ ! -d "$TM_MOUNT" ]]; then
    echo "→ Mounting $TM_MOUNT"
    hdiutil attach "$TM_IMAGE" -quiet
fi

TM_ROOT="$TM_MOUNT/Backups.backupdb/$HOSTNAME_TAG"
for stamp in "2026-08-20-031500" "2026-08-23-041200"; do
    DEST="$TM_ROOT/$stamp/Macintosh HD/Users/$USER_NAME"
    mkdir -p "$DEST"
    ditto "$SOURCE" "$DEST" 2>/dev/null
done
touch "$TM_MOUNT/.com.apple.timemachine.supported"

# ── Deliberate damage ────────────────────────────────────────────────────────
# Detection has to be proven to FIRE, not merely proven not to crash.
# Planted BEFORE the `Latest` symlink, because that symlink locks the volume.
echo "→ Planting known damage in the older Time Machine snapshot"
OLD="$TM_ROOT/2026-08-20-031500/Macintosh HD/Users/$USER_NAME"

# 1. Bit rot: bytes changed, mtime preserved. Invisible to every backup tool.
ROT="$OLD/Photos/2026-08/DSC_0001.raw"
if [[ -f "$ROT" ]]; then
    STAMP=$(stat -f '%Sm' -t '%Y%m%d%H%M.%S' "$ROT")
    printf 'CORRUPT' | dd of="$ROT" bs=1 seek=1048576 conv=notrunc status=none
    touch -t "$STAMP" "$ROT"
fi

# 2. A video that copies fine and decodes corrupt — the failure that matters
#    most to a video editor, and the one only a decode check catches.
VID="$OLD/Projects/wedding-2026/exports/ceremony.mp4"
if [[ -f "$VID" ]]; then
    SIZE=$(stat -f '%z' "$VID")
    dd if=/dev/urandom of="$VID" bs=1 seek=$((SIZE / 2)) count=4096 conv=notrunc status=none
fi

# 3. A truncated image: opens as a file, fails to open as an image.
IMG="$OLD/Photos/2026-08/proof.png"
if [[ -f "$IMG" ]]; then
    SIZE=$(stat -f '%z' "$IMG")
    truncate -s $((SIZE / 3)) "$IMG" 2>/dev/null || true
fi

# 4. A file that exists in the source but was never backed up.
printf 'This exists only on the source. No backup has ever seen it.\n' \
    > "$SOURCE/Projects/brand-film/uncovered-note.txt"

# ── The lock trigger, applied last ───────────────────────────────────────────
# From here on the TM volume is unreadable without Full Disk Access.
echo "→ Creating the 'Latest' symlink (this locks $TM_MOUNT behind TCC)"
ln -sfn "2026-08-23-041200" "$TM_ROOT/Latest"

echo
echo "✓ Fixtures ready."
echo
echo "  source tree        $SOURCE"
echo
echo "  $MOUNT   (readable without Full Disk Access)"
echo "    CCC              $CCC_ROOT"
echo "    plain folder     $PLAIN_ROOT   (no vendor marker — low-confidence detection)"
echo
echo "  $TM_MOUNT       (TCC-locked, needs Full Disk Access)"
echo "    Time Machine     Backups.backupdb/$HOSTNAME_TAG, 2 snapshots"
echo
echo "  planted damage in the 2026-08-20 snapshot:"
echo "    bit rot          Photos/2026-08/DSC_0001.raw   (bytes changed, mtime preserved)"
echo "    bad decode       Projects/wedding-2026/exports/ceremony.mp4"
echo "    truncated        Photos/2026-08/proof.png"
echo "    uncovered        Projects/brand-film/uncovered-note.txt (source only)"
echo
if ls "$TM_MOUNT/" >/dev/null 2>&1; then
    echo "  This shell can read $TM_MOUNT — it already has Full Disk Access."
else
    echo "  This shell cannot read $TM_MOUNT (EPERM), which is expected and correct:"
    echo "  macOS locks the whole volume once it looks like a Time Machine destination."
    echo "  Grant Full Disk Access to your terminal, or to a signed FireDrill.app, to read it."
fi
echo
echo "  tear down with: ./fixtures/make-fixtures.sh clean"
