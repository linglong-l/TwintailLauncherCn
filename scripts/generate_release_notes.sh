#!/usr/bin/env bash
set -euo pipefail

# Generate GitHub Release notes with categorized changes since the previous ttl-v* tag,
# followed by SHA-256 checksums and verification instructions.
# Usage: generate_release_notes.sh <version> <sha256sums-file> <output-file> [manual-notes-file]

VERSION="${1:?usage: generate_release_notes.sh VERSION SHA256SUMS OUT [MANUAL_NOTES]}"
SUMS_FILE="$2"
OUT_FILE="$3"
MANUAL_NOTES="${4:-}"

TAG="ttl-v${VERSION}"
PREV_TAG=""
while IFS= read -r tag; do
    [ "$tag" = "$TAG" ] && continue
    if git merge-base --is-ancestor "$tag" HEAD 2>/dev/null; then
        PREV_TAG="$tag"
        break
    fi
done < <(git tag --list 'ttl-v*' --sort=-v:refname)

if [ -n "$PREV_TAG" ]; then
    CHANGE_RANGE="${PREV_TAG}..HEAD"
    CHANGE_TITLE="## 本次变动（自 ${PREV_TAG} 起）"
else
    CHANGE_RANGE="HEAD"
    CHANGE_TITLE="## 本次变动"
fi

declare -a NEW_ITEMS FIX_ITEMS DOC_ITEMS MAINT_ITEMS OTHER_ITEMS
while read -r hash subject; do
    [ -n "$hash" ] || continue
    item="- \`${hash}\` ${subject}"
    case "$subject" in
        feat*|feat\(*|新增*|add*|Add*)            NEW_ITEMS+=("$item") ;;
        fix*|fix\(*|修复*|hotfix*)                FIX_ITEMS+=("$item") ;;
        docs*|docs\(*|文档*)                      DOC_ITEMS+=("$item") ;;
        build*|build\(*|ci*|ci\(*|chore*|chore\(*|release*|perf*|refactor*|test*|style*|构建*|打包*)
            MAINT_ITEMS+=("$item") ;;
        *)                                       OTHER_ITEMS+=("$item") ;;
    esac
done < <(git log --format='%h %s' --no-merges "$CHANGE_RANGE")

emit_section() {
    local title="$1"
    shift
    if [ "$#" -gt 0 ]; then
        echo "### $title"
        echo
        printf '%s\n' "$@"
        echo
    fi
}

{
    echo "TTL_Linglong-l v${VERSION}"
    echo
    if [ -n "$MANUAL_NOTES" ] && [ -s "$MANUAL_NOTES" ]; then
        echo '## 发布说明'
        echo
        cat "$MANUAL_NOTES"
        echo
    fi
    echo "$CHANGE_TITLE"
    echo
    emit_section '新增' "${NEW_ITEMS[@]}"
    emit_section '修复' "${FIX_ITEMS[@]}"
    emit_section '文档' "${DOC_ITEMS[@]}"
    emit_section '构建与维护' "${MAINT_ITEMS[@]}"
    emit_section '其他' "${OTHER_ITEMS[@]}"
    echo '## SHA-256'
    echo
    echo '```'
    cat "$SUMS_FILE"
    echo '```'
    echo
    echo '校验命令（与附件置于同一目录）：'
    echo
    echo '```sh'
    echo 'sha256sum -c SHA256SUMS'
    echo '```'
} > "$OUT_FILE"
