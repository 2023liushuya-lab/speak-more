#!/usr/bin/env bash
# Sync-update or verify the Speak More version across five files.
# Usage:
#     ./scripts/bump-version.sh 0.1.0-beta.5
#     ./scripts/bump-version.sh --check
#
# Locations checked/updated together:
#   - openless-all/app/package.json                "version": "X.Y.Z[-pre]"
#   - openless-all/app/package-lock.json           root package version + nested refs
#   - openless-all/app/src-tauri/tauri.conf.json   "version": "X.Y.Z[-pre]"
#   - openless-all/app/src-tauri/Cargo.toml        version = "X.Y.Z[-pre]" ([package])
#   - openless-all/app/src-tauri/Cargo.lock        synced for package "openless"

set -euo pipefail

SEMVER_RE='^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$'
CHECK_ONLY=0
NEW=""

if [ "${1:-}" = "--check" ]; then
  CHECK_ONLY=1
elif [ "${1:-}" = "" ]; then
  echo "用法: $0 <new-version> | --check" >&2
  echo "例:   $0 0.1.0-beta.5" >&2
  exit 1
else
  NEW="$1"
  if ! [[ "$NEW" =~ $SEMVER_RE ]]; then
    echo "错误：版本号必须是合法 SemVer 格式 (拿到 '$NEW')" >&2
    exit 1
  fi
fi

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
APP="$REPO_ROOT/openless-all/app"

PKG_JSON="$APP/package.json"
PKG_LOCK="$APP/package-lock.json"
TAURI_CONF="$APP/src-tauri/tauri.conf.json"
CARGO_TOML="$APP/src-tauri/Cargo.toml"
CARGO_LOCK="$APP/src-tauri/Cargo.lock"

for f in "$PKG_JSON" "$PKG_LOCK" "$TAURI_CONF" "$CARGO_TOML" "$CARGO_LOCK"; do
  if [ ! -f "$f" ]; then
    echo "错误：找不到 $f" >&2
    exit 1
  fi
done

if [ "$CHECK_ONLY" -eq 1 ]; then
  NEW=$(node -p "require('$PKG_JSON').version")
  if ! [[ "$NEW" =~ $SEMVER_RE ]]; then
    echo "错误：package.json 中的版本号不是合法 SemVer (拿到 '$NEW')" >&2
    exit 1
  fi
else
  # package.json + package-lock.json: npm version updates both without a git tag.
  echo "▶ 升 package.json + package-lock.json → $NEW"
  ( cd "$APP" && npm version "$NEW" --no-git-tag-version --allow-same-version > /dev/null )

  echo "▶ 升 tauri.conf.json → $NEW"
  node - "$TAURI_CONF" "$NEW" <<'JS'
const fs = require('node:fs');
const [file, next] = process.argv.slice(2);
const data = JSON.parse(fs.readFileSync(file, 'utf8'));
data.version = next;
fs.writeFileSync(file, JSON.stringify(data, null, 2) + '\n');
JS

  # Cargo.toml: replace only the version line inside [package] so dependency versions stay untouched.
  echo "▶ 升 Cargo.toml → $NEW"
  awk -v new="$NEW" '
    /^\[package\]$/ { in_package = 1 }
    /^\[/ && !/^\[package\]$/ { in_package = 0 }
    in_package && !done && /^version = "[^"]+"$/ {
      sub(/"[^"]+"/, "\"" new "\"")
      done = 1
    }
    { print }
  ' "$CARGO_TOML" > "$CARGO_TOML.tmp"
  mv "$CARGO_TOML.tmp" "$CARGO_TOML"

  echo "▶ 同步 Cargo.lock"
  ( export PATH="$HOME/.cargo/bin:$PATH"; cd "$APP/src-tauri" && cargo update -p openless 2>&1 | tail -5 )
fi

# Verify consistency across all five files.
PKG=$(node -p "require('$PKG_JSON').version")
LOCK_ROOT=$(node -p "require('$PKG_LOCK').version")
LOCK_NESTED=$(node -p "require('$PKG_LOCK').packages[''].version")
TAU=$(node -p "require('$TAURI_CONF').version")
CRG=$(awk '
  /^\[package\]$/ { in_package = 1; next }
  /^\[/ { in_package = 0 }
  in_package && /^version = "[^"]+"$/ { gsub(/^version = "|"$/, ""); print; exit }
' "$CARGO_TOML")
CARGO_LOCK_VER=$(awk '
  /^name = "openless"$/ { found = 1; next }
  found && /^version = "[^"]+"$/ { gsub(/^version = "|"$/, ""); print; exit }
' "$CARGO_LOCK")

echo "===== 验证版本一致性 ====="
printf '%-24s %s\n' 'package.json:'          "$PKG"
printf '%-24s %s\n' 'package-lock root:'     "$LOCK_ROOT"
printf '%-24s %s\n' 'package-lock nested:'   "$LOCK_NESTED"
printf '%-24s %s\n' 'tauri.conf.json:'       "$TAU"
printf '%-24s %s\n' 'Cargo.toml:'            "$CRG"
printf '%-24s %s\n' 'Cargo.lock (openless):' "$CARGO_LOCK_VER"

mismatch=0
for v in "$PKG" "$LOCK_ROOT" "$LOCK_NESTED" "$TAU" "$CRG" "$CARGO_LOCK_VER"; do
  if [ "$v" != "$NEW" ]; then mismatch=1; fi
done

if [ "$mismatch" -ne 0 ]; then
  echo
  echo "::error::版本号未对齐（期望 $NEW）— 请检查上述五处版本文件" >&2
  exit 1
fi

echo
echo "✓ 五处版本全部一致：$NEW"

if [ "$CHECK_ONLY" -eq 0 ]; then
  echo
  echo "下一步建议（遵循 AGENTS.md / RELEASING.md）："
  echo "  1. 更新 docs/releases/$NEW-release-notes.md 与 README.en.md 下载版本链接"
  echo "  2. 提交 PR 合并至 main 并切到干净的 main"
  echo "  3. 运行 bash scripts/release-speak-more-macos.sh（将创建 tag v$NEW 并推送更新源）"
fi
