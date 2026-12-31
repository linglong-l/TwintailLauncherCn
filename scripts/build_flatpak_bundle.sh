#!/usr/bin/env bash
set -euo pipefail

# Build a single-file Flatpak bundle (.flatpak) for the fork without publishing or
# maintaining a Flatpak repository. The temporary OSTree repository is deleted after
# `flatpak build-bundle` produces the artifact.

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

APP_ID="io.github.linglong_l.TwintailLauncherCn"
VERSION="$(node -p "require('./package.json').version" 2>/dev/null || true)"
if [ -z "$VERSION" ]; then
    VERSION="$(python3 -c "import json; print(json.load(open('package.json'))['version'])")"
fi
ARCH="${ARCH:-x86_64}"
FLATPAK_ARCH="${FLATPAK_ARCH:-$ARCH}"
# Flatpak branch stored in metadata; this is not a hosted repository.
BRANCH="${FLATPAK_BRANCH:-stable}"
RUNTIME="${FLATPAK_RUNTIME:-org.gnome.Platform//50}"
OUT_DIR="${OUT_DIR:-$ROOT/dist-packages}"
OUT_FILE="$OUT_DIR/twintaillauncher-cn_${VERSION}_${FLATPAK_ARCH}.flatpak"
# Upstream builds Linux releases on ubuntu-22.04 (glibc 2.35). Keep every ELF
# shipped in the bundle at or below that baseline.
GLIBC_MAX="${GLIBC_MAX:-2.35}"
if [[ ! "$GLIBC_MAX" =~ ^[0-9]+(\.[0-9]+)+$ ]]; then
    echo "error: invalid GLIBC_MAX '$GLIBC_MAX' (expected e.g. 2.35)" >&2
    exit 1
fi

if ! command -v flatpak >/dev/null 2>&1; then
    echo "error: flatpak CLI is required to build a Flatpak bundle" >&2
    exit 1
fi

# Locate prebuilt release binary/resources; build them if missing.
TARGET_TRIPLE="${TARGET_TRIPLE:-x86_64-unknown-linux-gnu}"
TARGET_DIR="$ROOT/src-tauri/target/$TARGET_TRIPLE/release"
if [ -z "${FLATPAK_BIN:-}" ]; then
    if [ ! -x "$TARGET_DIR/twintaillauncher-cn" ]; then
        TARGET_DIR="$ROOT/src-tauri/target/release"
    fi
    if [ ! -x "$TARGET_DIR/twintaillauncher-cn" ]; then
        echo "Release binary not found; building without bundles..."
        if [ "$FLATPAK_ARCH" = "x86_64" ]; then
            pnpm tauri build --no-bundle --target "$TARGET_TRIPLE"
            TARGET_DIR="$ROOT/src-tauri/target/$TARGET_TRIPLE/release"
        else
            pnpm tauri build --no-bundle
            TARGET_DIR="$ROOT/src-tauri/target/release"
        fi
    fi
fi
BIN="${FLATPAK_BIN:-$TARGET_DIR/twintaillauncher-cn}"
RES_DIR="${FLATPAK_RES_DIR:-}"
if [ -z "$RES_DIR" ]; then
    for candidate in "$TARGET_DIR/resources" "$TARGET_DIR/build/resources"; do
        if [ -d "$candidate" ]; then RES_DIR="$candidate"; break; fi
    done
fi
if [ ! -x "$BIN" ] || [ -z "$RES_DIR" ]; then
    echo "error: missing release binary or resources under $TARGET_DIR" >&2
    exit 1
fi
if [ ! -f "$RES_DIR/game-manifests-cn/repository.json" ]; then
    echo "error: bundled China manifests are missing under $RES_DIR/game-manifests-cn" >&2
    exit 1
fi
if ! flatpak info "$RUNTIME" >/dev/null 2>&1; then
    echo "error: Flatpak runtime '$RUNTIME' is not installed. Install it with: flatpak install $RUNTIME" >&2
    exit 1
fi

# Tauri's tray backend dlopens libayatana-appindicator3 at runtime, but the GNOME
# runtime does not ship indicator/dbusmenu libraries. Bundle them under /app/lib,
# which is included by /etc/ld.so.conf inside the Flatpak sandbox.
APPINDICATOR_LIBS=(
    libayatana-appindicator3.so.1
    libayatana-indicator3.so.7
    libayatana-ido3-0.4.so.0
    libdbusmenu-gtk3.so.4
    libdbusmenu-glib.so.4
)
APPINDICATOR_LIBS_DIR="${FLATPAK_APPINDICATOR_LIBS_DIR:-}"
find_appindicator_lib() {
    local name="$1"
    local dir
    if [ -n "$APPINDICATOR_LIBS_DIR" ] && [ -e "$APPINDICATOR_LIBS_DIR/$name" ]; then
        printf '%s\n' "$APPINDICATOR_LIBS_DIR/$name"
        return 0
    fi
    for dir in \
        "/usr/lib/${FLATPAK_ARCH}-linux-gnu" \
        "/lib/${FLATPAK_ARCH}-linux-gnu" \
        /usr/lib64 /lib64 /usr/lib /lib; do
        if [ -e "$dir/$name" ]; then
            printf '%s\n' "$dir/$name"
            return 0
        fi
    done
    return 1
}

WORK="$(mktemp -d)"
cleanup() {
    rm -rf "$WORK"
}
trap cleanup EXIT
BUILD_DIR="$WORK/build"
REPO_DIR="$WORK/repo"
mkdir -p "$REPO_DIR" "$OUT_DIR"

# Use the installed runtime as the build SDK to assemble the prebuilt Tauri binary.
# This avoids requiring a multi-gigabyte SDK download for local bundle creation.
flatpak build-init --arch="$FLATPAK_ARCH" "$BUILD_DIR" "$APP_ID" "$RUNTIME" "$RUNTIME"

install -Dm755 "$BIN" "$BUILD_DIR/files/bin/twintaillauncher-cn"
install -Dm755 "$RES_DIR/reaper" "$BUILD_DIR/files/lib/twintaillauncher-cn/resources/reaper"
install -Dm755 "$RES_DIR/winetricks" "$BUILD_DIR/files/lib/twintaillauncher-cn/resources/winetricks"
install -Dm644 "$RES_DIR/hkrpg_patch.dll" "$BUILD_DIR/files/lib/twintaillauncher-cn/resources/hkrpg_patch.dll"
install -Dm644 "$RES_DIR/suspend_start.exe" "$BUILD_DIR/files/lib/twintaillauncher-cn/resources/suspend_start.exe"
mkdir -p "$BUILD_DIR/files/lib/twintaillauncher-cn/resources/locales"
cp -r "$RES_DIR/locales/." "$BUILD_DIR/files/lib/twintaillauncher-cn/resources/locales/"
mkdir -p "$BUILD_DIR/files/lib/twintaillauncher-cn/resources/game-manifests-cn"
cp -r "$RES_DIR/game-manifests-cn/." "$BUILD_DIR/files/lib/twintaillauncher-cn/resources/game-manifests-cn/"

for lib in "${APPINDICATOR_LIBS[@]}"; do
    if ! lib_src="$(find_appindicator_lib "$lib")"; then
        echo "error: missing $lib (Tauri tray backend requires libayatana-appindicator3)" >&2
        echo "hint: install libayatana-appindicator3 or set FLATPAK_APPINDICATOR_LIBS_DIR to a directory containing: ${APPINDICATOR_LIBS[*]}" >&2
        exit 1
    fi
    install -Dm755 "$lib_src" "$BUILD_DIR/files/lib/$lib"
done

install -Dm644 "$ROOT/flatpak/$APP_ID.desktop" "$BUILD_DIR/files/share/applications/$APP_ID.desktop"
install -Dm644 "$ROOT/flatpak/$APP_ID.metainfo.xml" "$BUILD_DIR/files/share/metainfo/$APP_ID.metainfo.xml"
install -Dm644 "$ROOT/src-tauri/icons/32x32.png" "$BUILD_DIR/files/share/icons/hicolor/32x32/apps/$APP_ID.png"
install -Dm644 "$ROOT/src-tauri/icons/128x128.png" "$BUILD_DIR/files/share/icons/hicolor/128x128/apps/$APP_ID.png"
install -Dm644 "$ROOT/src-tauri/icons/128x128@2x.png" "$BUILD_DIR/files/share/icons/hicolor/256x256@2/apps/$APP_ID.png"
install -Dm644 "$ROOT/LICENSE" "$BUILD_DIR/files/share/licenses/$APP_ID/LICENSE"

is_elf() {
    [ "$(od -An -tx1 -N4 -- "$1" 2>/dev/null | tr -d ' \n')" = "7f454c46" ]
}

max_glibc_symbol() {
    readelf --wide --version-info "$1" 2>/dev/null \
        | grep -oE 'GLIBC_[0-9]+(\.[0-9]+)+' \
        | sed 's/^GLIBC_//' \
        | sort -Vu \
        | tail -n1 || true
}

check_glibc_baseline() {
    local file="$1" max
    is_elf "$file" || return 0
    if ! command -v readelf >/dev/null 2>&1; then
        echo "error: readelf (binutils) is required to verify the GLIBC baseline" >&2
        exit 1
    fi
    max="$(max_glibc_symbol "$file")"
    [ -n "$max" ] || return 0
    if [ "$(printf '%s\n%s\n' "$GLIBC_MAX" "$max" | sort -V | tail -n1)" != "$GLIBC_MAX" ]; then
        echo "error: ${file#"$BUILD_DIR/files/"} requires GLIBC_$max, exceeds baseline GLIBC_$GLIBC_MAX (Ubuntu 22.04 LTS)" >&2
        echo "hint: use libraries built against an older glibc, e.g. extracted Debian bookworm appindicator libs via FLATPAK_APPINDICATOR_LIBS_DIR" >&2
        return 1
    fi
    echo "GLIBC baseline ok: ${file#"$BUILD_DIR/files/"} (max GLIBC_$max <= $GLIBC_MAX)"
}

echo "Checking GLIBC baseline (max GLIBC_$GLIBC_MAX)..."
while IFS= read -r -d '' elf; do
    check_glibc_baseline "$elf" || exit 1
done < <(find "$BUILD_DIR/files" -type f -print0 | sort -z)

flatpak build-finish "$BUILD_DIR" \
    --command=twintaillauncher-cn \
    --socket=x11 \
    --socket=pulseaudio \
    --device=all \
    --share=ipc \
    --share=network \
    --allow=devel \
    --allow=multiarch \
    --allow=per-app-dev-shm \
    --filesystem=/media \
    --filesystem=/run/media \
    --filesystem=/mnt \
    --filesystem=~/.var/app/com.valvesoftware.Steam \
    --filesystem=~/.local/share/Steam \
    --filesystem=~/.steam \
    --filesystem=~/.local/share/applications \
    --filesystem=~/.config/MangoHud:ro \
    --filesystem=xdg-run/tray-icon:create \
    --filesystem=xdg-run/gamescope-0:rw \
    --talk-name=org.kde.StatusNotifierWatcher \
    --talk-name=org.freedesktop.FileManager1 \
    --talk-name=org.freedesktop.FileChooser \
    --talk-name=org.freedesktop.Notifications \
    --env=DBUS_FATAL_WARNINGS=0 \
    --env=PROTON_DEBUG_DIR=/var/tmp

flatpak build-export --arch="$FLATPAK_ARCH" --no-update-summary "$REPO_DIR" "$BUILD_DIR" "$BRANCH" >/dev/null
flatpak build-bundle --arch="$FLATPAK_ARCH" "$REPO_DIR" "$OUT_FILE" "$APP_ID" "$BRANCH" >/dev/null

echo "Built Flatpak bundle: $OUT_FILE"
