#!/bin/sh
# 输出 CHANGELOG.md 中某个版本的说明。用法：scripts/release-notes.sh 0.1.2
cd "$(dirname "$0")/.."
notes=$(awk -v v="## $1" '$0 == v {on=1; next} /^## / {on=0} on' CHANGELOG.md | sed '/./,$!d')
[ -n "$notes" ] || { echo "CHANGELOG.md 里没有 $1 的说明" >&2; exit 1; }
printf '%s\n' "$notes"
