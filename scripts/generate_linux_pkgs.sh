#!/usr/bin/env bash
set -euo pipefail

# ──────────────────────────────────────────────────────────────────────────────
# Usage: generate_linux_pkgs.sh [version] [type]
#   version — Release tag (e.g. ttl-v2.5.5-cn.3); defaults to package.json version
#   type    — aur (default)
#
# Generates PKGBUILDs for AUR-compatible local packages:
#   ttl-bin/PKGBUILD          — Binary package (pre-built .deb)
#   ttl-stable-src/PKGBUILD   — Source package (builds from source)
#   ttl-git/PKGBUILD          — Git package (tracks the fork branch)
# ──────────────────────────────────────────────────────────────────────────────

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/.." && pwd)"

VERSION="${1:-}"
TYPE="${2:-aur}"

if [ -z "$VERSION" ]; then
    if [ -f "$REPO_ROOT/package.json" ]; then
        PKG_JSON_VERSION="$(node -p "require('$REPO_ROOT/package.json').version" 2>/dev/null || true)"
        if [ -z "$PKG_JSON_VERSION" ]; then
            PKG_JSON_VERSION="$(python3 -c "import json; print(json.load(open('$REPO_ROOT/package.json'))['version'])")"
        fi
        VERSION="ttl-v${PKG_JSON_VERSION}"
    else
        echo "Usage: $0 [version] [type]" >&2
        echo "  type: aur" >&2
        exit 1
    fi
fi

if [ "$TYPE" != "aur" ]; then
    echo "Error: unsupported package type '$TYPE' (supported: aur)" >&2
    exit 1
fi

# Point AUR PKGBUILDs at this fork by default; override with REPO_URL / GIT_BRANCH when needed.
REPO_URL="${REPO_URL:-https://github.com/linglong-l/TwintailLauncherCn}"
GIT_BRANCH="${GIT_BRANCH:-cn-linglongl}"
REPO_NAME="${REPO_URL##*/}"

case "$TYPE" in
    aur)
        PKGV="${VERSION#ttl-v}"
        # Arch pkgver cannot contain '-' (e.g. 2.5.5-cn.3 -> 2.5.5.cn.3);
        # keep the original tag version in _tagver for release URLs.
        ARCH_PKGVER="${PKGV//-/.}"
        PKGDESC="TTL_Linglong-l - fork launcher for mainland China games"
        DEPENDS="('cairo' 'desktop-file-utils' 'gdk-pixbuf2' 'glib2' 'gtk3' 'hicolor-icon-theme' 'pango' 'webkit2gtk-4.1' 'libappindicator-gtk3' 'libayatana-appindicator' 'mangohud')"
        OPTDEPENDS="('gamemode: Feral Interactive gamemode utility' 'gamescope: ValveSoftware gamescope session utility')"
        MAKEDEPENDS="('git' 'openssl' 'appmenu-gtk-module' 'libappindicator-gtk3' 'librsvg' 'cargo' 'pnpm' 'nodejs')"
        ARCH="('x86_64' 'aarch64')"
        LICENSE="('GPL-3.0-only')"
        SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
        TEMPLATE_DIR="$SCRIPT_DIR/templates"

        echo "VERSION is: $VERSION"
        echo "PKGVER is: $ARCH_PKGVER"

        # Download debs and calculate checksums
        TMPDIR=$(mktemp -d)
        trap "rm -rf $TMPDIR" EXIT

        x86_64_url="$REPO_URL/releases/download/$VERSION/twintaillauncher-cn_${PKGV}_amd64.deb"
        aarch64_url="$REPO_URL/releases/download/$VERSION/twintaillauncher-cn_${PKGV}_arm64.deb"

        echo "Downloading and calculating checksums..."
        if [ -n "${LOCAL_DEB_DIR:-}" ]; then
            cp "$LOCAL_DEB_DIR/twintaillauncher-cn_${PKGV}_amd64.deb" "$TMPDIR/twintaillauncher-cn-${PKGV}.deb"
            if [ -f "$LOCAL_DEB_DIR/twintaillauncher-cn_${PKGV}_arm64.deb" ]; then
                cp "$LOCAL_DEB_DIR/twintaillauncher-cn_${PKGV}_arm64.deb" "$TMPDIR/twintaillauncher-cn-${PKGV}-arm64.deb"
                aarch64_sum=$(sha256sum "$TMPDIR/twintaillauncher-cn-${PKGV}-arm64.deb" | cut -d' ' -f1)
            else
                aarch64_sum="SKIP"
            fi
        else
            curl -fsSL "$x86_64_url" -o "$TMPDIR/twintaillauncher-cn-${PKGV}.deb"
            if curl -fsSL "$aarch64_url" -o "$TMPDIR/twintaillauncher-cn-${PKGV}-arm64.deb"; then
                aarch64_sum=$(sha256sum "$TMPDIR/twintaillauncher-cn-${PKGV}-arm64.deb" | cut -d' ' -f1)
            else
                rm -f "$TMPDIR/twintaillauncher-cn-${PKGV}-arm64.deb"
                aarch64_sum="SKIP"
                echo "Warning: aarch64 deb not available at $aarch64_url; checksum set to SKIP" >&2
            fi
        fi
        x86_64_sum=$(sha256sum "$TMPDIR/twintaillauncher-cn-${PKGV}.deb" | cut -d' ' -f1)

        # Generate ttl-bin/PKGBUILD
        mkdir -p ttl-bin/
        sed -e "s/@PKGVER@/$ARCH_PKGVER/g" \
            -e "s/@TAGVER@/$PKGV/g" \
            -e "s|@REPO_URL@|$REPO_URL|g" \
            -e "s/@PKGDESC@/$PKGDESC/g" \
            -e "s/@DEPENDS@/$DEPENDS/g" \
            -e "s/@OPTDEPENDS@/$OPTDEPENDS/g" \
            -e "s/@ARCH@/$ARCH/g" \
            -e "s/@LICENSE@/$LICENSE/g" \
            -e "s/@X86_64_SUM@/$x86_64_sum/g" \
            -e "s/@AARCH64_SUM@/$aarch64_sum/g" \
            "$TEMPLATE_DIR/PKGBUILD_bin.in" > ttl-bin/PKGBUILD

        # Generate ttl-stable-src/PKGBUILD
        mkdir -p ttl-stable-src/
        sed -e "s/@PKGVER@/$ARCH_PKGVER/g" \
            -e "s/@TAGVER@/$PKGV/g" \
            -e "s|@REPO_URL@|$REPO_URL|g" \
            -e "s/@REPO_NAME@/$REPO_NAME/g" \
            -e "s/@PKGDESC@/$PKGDESC/g" \
            -e "s/@DEPENDS@/$DEPENDS/g" \
            -e "s/@OPTDEPENDS@/$OPTDEPENDS/g" \
            -e "s/@MAKEDEPENDS@/$MAKEDEPENDS/g" \
            -e "s/@ARCH@/$ARCH/g" \
            -e "s/@LICENSE@/$LICENSE/g" \
            "$TEMPLATE_DIR/PKGBUILD_stable_src.in" > ttl-stable-src/PKGBUILD

        # Generate ttl-git/PKGBUILD
        # Track the configured fork branch for the -git package.
        if [ "${SKIP_GIT_FETCH:-0}" = "1" ] || ! git fetch --no-tags origin "+refs/heads/${GIT_BRANCH}:refs/remotes/origin/${GIT_BRANCH}"; then
            echo "Warning: could not fetch origin/${GIT_BRANCH}; using local ref" >&2
        fi
        GIT_REF="origin/${GIT_BRANCH}"
        if ! git rev-parse --verify "${GIT_REF}" >/dev/null 2>&1; then
            GIT_REF="${GIT_BRANCH}"
        fi
        GIT_COMMIT_COUNT=$(git rev-list --count "${GIT_REF}")
        GIT_COMMIT_HASH=$(git rev-parse --short=7 "${GIT_REF}")
        GIT_PKGVER="r${GIT_COMMIT_COUNT}.${GIT_COMMIT_HASH}"
        echo "GIT_PKGVER is: $GIT_PKGVER"

        mkdir -p ttl-git/
        sed -e "s/@GIT_PKGVER@/$GIT_PKGVER/g" \
            -e "s|@REPO_URL@|$REPO_URL|g" \
            -e "s/@GIT_BRANCH@/$GIT_BRANCH/g" \
            -e "s/@PKGDESC@/$PKGDESC/g" \
            -e "s/@DEPENDS@/$DEPENDS/g" \
            -e "s/@OPTDEPENDS@/$OPTDEPENDS/g" \
            -e "s/@MAKEDEPENDS@/$MAKEDEPENDS/g" \
            -e "s/@ARCH@/$ARCH/g" \
            -e "s/@LICENSE@/$LICENSE/g" \
            "$TEMPLATE_DIR/PKGBUILD_git.in" > ttl-git/PKGBUILD

        echo "Generated PKGBUILDs:"
        echo "  ttl-bin/PKGBUILD"
        echo "  ttl-stable-src/PKGBUILD"
        echo "  ttl-git/PKGBUILD"
        ;;
    flathub)
        echo "Error: flathub manifest generation not implemented"
        exit 1
        ;;
esac
