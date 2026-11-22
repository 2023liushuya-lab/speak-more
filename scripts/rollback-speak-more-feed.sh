#!/usr/bin/env bash
# Emergency rollback of the public Speak More update feed (latest.json) to an earlier release.
# Safe by default: prints dry-run summary unless --apply is passed.
set -euo pipefail

usage() {
  echo "用法: $0 <target-version> [--apply]" >&2
  echo "例:   $0 0.1.0-beta.4" >&2
  echo "      $0 0.1.0-beta.4 --apply" >&2
  exit 1
}

if [ $# -lt 1 ] || [ $# -gt 2 ]; then
  usage
fi

TARGET="$1"
APPLY=0
if [ "${2:-}" = "--apply" ]; then
  APPLY=1
elif [ -n "${2:-}" ]; then
  usage
fi

if ! [[ "$TARGET" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]]; then
  echo "错误：目标版本号必须是合法 SemVer 格式 (拿到 '$TARGET')" >&2
  exit 1
fi

REPO="2023liushuya-lab/speak-more-downloads"
TAG="v$TARGET"
ARCHIVE="SpeakMore-macOS-arm64.app.tar.gz"
WORK=$(mktemp -d "${TMPDIR:-/tmp}/speak-more-rollback.XXXXXX")
trap 'rm -rf "$WORK"' EXIT

echo "▶ 克隆更新源仓库 $REPO ..."
git clone --quiet --depth 1 "https://github.com/$REPO.git" "$WORK/feed"

MANIFEST_SRC="$WORK/feed/history/${TAG}.latest.json"
if [ -f "$MANIFEST_SRC" ]; then
  echo "✓ 找到历史清单：$MANIFEST_SRC"
  cp "$MANIFEST_SRC" "$WORK/target.latest.json"
else
  echo "▶ 仓库 history/ 未包含 ${TAG}.latest.json，尝试从 Release $TAG 下载 latest.json ..."
  curl --fail --location --retry 3 --silent --show-error \
    "https://github.com/$REPO/releases/download/$TAG/latest.json" \
    -o "$WORK/target.latest.json"
fi

node - "$WORK/target.latest.json" "$TARGET" "$REPO" "$ARCHIVE" <<'JS'
const fs = require('node:fs');
const [file, target, repo, archive] = process.argv.slice(2);
const manifest = JSON.parse(fs.readFileSync(file, 'utf8'));
if (manifest.version !== target) {
  throw Error(`清单版本不匹配：期望 ${target}，实际 ${manifest.version}`);
}
const expectedUrl = `https://github.com/${repo}/releases/download/v${target}/${archive}`;
const actualUrl = manifest.platforms?.['darwin-aarch64']?.url;
if (actualUrl !== expectedUrl) {
  throw Error(`更新包 URL 不匹配：期望 ${expectedUrl}，实际 ${actualUrl}`);
}
if (!manifest.platforms?.['darwin-aarch64']?.signature) {
  throw Error('目标清单缺少 darwin-aarch64 签名');
}
JS

echo "▶ 校验 Release $TAG 的线上附件完整性 ..."
curl --fail --location --retry 3 --silent --show-error \
  "https://github.com/$REPO/releases/download/$TAG/SHA256SUMS.txt" \
  -o "$WORK/SHA256SUMS.txt"
curl --fail --location --retry 3 --silent --show-error \
  "https://github.com/$REPO/releases/download/$TAG/$ARCHIVE" \
  -o "$WORK/$ARCHIVE"
(cd "$WORK" && grep "  $ARCHIVE\$" SHA256SUMS.txt | shasum -a 256 -c -)

CURRENT="(none)"
if [ -f "$WORK/feed/latest.json" ]; then
  CURRENT=$(node -p "JSON.parse(require('node:fs').readFileSync(process.argv[1],'utf8')).version" "$WORK/feed/latest.json")
fi

echo
echo "当前公开 feed 版本：$CURRENT"
echo "目标回滚 feed 版本：$TARGET"

if [ "$APPLY" -ne 1 ]; then
  echo
  echo "[DRY-RUN] 未修改远端仓库。确认执行请加 --apply："
  echo "  bash scripts/rollback-speak-more-feed.sh $TARGET --apply"
  exit 0
fi

cp "$WORK/target.latest.json" "$WORK/feed/latest.json"
git -C "$WORK/feed" add latest.json
if git -C "$WORK/feed" diff --cached --quiet; then
  echo "feed/latest.json 已是 $TARGET，无需提交。"
  exit 0
fi
git -C "$WORK/feed" commit -m "Rollback Speak More feed to $TARGET"
git -C "$WORK/feed" push "git@github.com:$REPO.git" HEAD:main

echo
echo "✓ 已将公开更新源回滚至 $TARGET。"
echo "提醒：已升级到更高版本的客户端因 SemVer 降级保护不会自动回退，请引导受影响用户使用目标版本 DMG 或通过安全模式恢复。"
