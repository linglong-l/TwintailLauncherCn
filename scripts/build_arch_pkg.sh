#!/usr/bin/env bash
set -euo pipefail

# Build a native Arch Linux package (.pkg.tar.zst) from the built .deb using makepkg.
# Usage: build_arch_pkg.sh [deb-file] [out-dir]
#   deb-file — defaults to the x86_64 Tauri deb for the version in package.json
#   out-dir  — defaults to ./dist-packages

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="$(node -p "require('$ROOT/package.json').version" 2>/dev/null || true)"
if [ -z "$VERSION" ]; then
    VERSION="$(python3 -c "import json; print(json.load(open('$ROOT/package.json'))['version'])")"
fi
# Arch pkgver only allows alphanumerics, dots and underscores (no hyphen).
ARCH_PKGVER="${VERSION//-/.}"

DEB="${1:-$ROOT/src-tauri/target/release/bundle/deb/twintaillauncher-cn_${VERSION}_amd64.deb}"
OUT_DIR="${2:-$ROOT/dist-packages}"
if [ ! -f "$DEB" ]; then
    echo "error: deb not found: $DEB" >&2
    exit 1
fi

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
DEB_NAME="$(basename "$DEB")"
cp "$DEB" "$WORK/$DEB_NAME"
DEB_SUM="$(sha256sum "$WORK/$DEB_NAME" | cut -d' ' -f1)"

cat > "$WORK/PKGBUILD" <<EOF
pkgname=twintaillauncher-cn
pkgver=${ARCH_PKGVER}
pkgrel=1
pkgdesc='TTL_Linglong-l - fork launcher for mainland China games'
arch=('x86_64')
url=https://github.com/linglong-l/TwintailLauncherCn
license=('GPL-3.0-only')
depends=('cairo' 'desktop-file-utils' 'gdk-pixbuf2' 'glib2' 'gtk3' 'hicolor-icon-theme' 'pango' 'webkit2gtk-4.1' 'libappindicator-gtk3' 'libayatana-appindicator' 'mangohud')
optdepends=('gamemode: Feral Interactive gamemode utility' 'gamescope: ValveSoftware gamescope session utility')
options=('!debug')
provides=("twintaillauncher-cn")
conflicts=("twintaillauncher-cn-git" "twintaillauncher-cn-bin")
source=("${DEB_NAME}")
sha256sums=('${DEB_SUM}')

build() {
    bsdtar -x -f data.tar.gz
}

package() {
    cp -a usr "\$pkgdir/"
}
EOF

# --nodeps: this step only repacks an already-built deb, so Arch's pacman database
# is not needed (and archlinux:base-devel has none); depends are still written to .PKGINFO.
if command -v makepkg >/dev/null 2>&1 && command -v bsdtar >/dev/null 2>&1; then
    (cd "$WORK" && makepkg --noconfirm --clean --nodeps)
elif command -v docker >/dev/null 2>&1; then
    docker run --rm -u "$(id -u):$(id -g)" -v "$WORK:/pkg" -w /pkg \
        archlinux:base-devel makepkg --noconfirm --clean --nodeps
else
    echo "error: makepkg + bsdtar or docker is required to build the Arch package" >&2
    exit 1
fi

mkdir -p "$OUT_DIR"
shopt -s nullglob
PKGS=("$WORK"/twintaillauncher-cn-*.pkg.tar.zst)
if [ "${#PKGS[@]}" -ne 1 ]; then
    echo "error: expected exactly one .pkg.tar.zst in $WORK, found ${#PKGS[@]}" >&2
    exit 1
fi
mv "${PKGS[0]}" "$OUT_DIR/"
echo "Built Arch package: $OUT_DIR/$(basename "${PKGS[0]}")"
