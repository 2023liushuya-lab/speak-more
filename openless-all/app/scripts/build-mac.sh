#!/usr/bin/env bash
# One-shot build of the macOS release .app / .dmg.
#
# macOS NSXxxUsageDescription entries live in src-tauri/Info.plist and are merged by Tauri
# before generating the .app and .dmg, so an uploaded DMG never carries a stale Info.plist.
#
# Usage: run from the app/ directory
#     MACOS_BUILD_MODE=development INSTALL=0 ./scripts/build-mac.sh # local ad-hoc build
#     MACOS_BUILD_MODE=distribution INSTALL=0 ./scripts/build-mac.sh # Developer ID + notarization
# Distribution is the default and requires an already installed signing identity.
# INSTALL=1 explicitly copies the verified app to /Applications after it has exited.

set -euo pipefail

cd "$(dirname "$0")/.."

fail() {
  echo "✗ $*" >&2
  exit 1
}

MACOS_BUILD_MODE="${MACOS_BUILD_MODE:-distribution}"
INSTALL="${INSTALL:-0}"
case "$INSTALL" in 0 | 1) ;; *) fail "INSTALL 仅支持 0 或 1" ;; esac
case "$MACOS_BUILD_MODE" in
  development)
    # Local builds never import identities or contact the notary service.
    unset APPLE_CERTIFICATE APPLE_CERTIFICATE_PASSWORD APPLE_ID APPLE_PASSWORD APPLE_TEAM_ID
    unset APPLE_API_KEY APPLE_API_ISSUER APPLE_API_KEY_PATH
    export APPLE_SIGNING_IDENTITY="-"
    echo "▶ development：本地 ad-hoc 构建，未公证，不保证跨构建保留系统授权"
    ;;
  distribution)
    [ -n "${APPLE_SIGNING_IDENTITY:-}" ] && [ "$APPLE_SIGNING_IDENTITY" != "-" ] \
      || fail "distribution 需要已安装的有效 Developer ID Application；本地无证书构建请显式设置 MACOS_BUILD_MODE=development INSTALL=0"
    [ -z "${APPLE_CERTIFICATE:-}" ] && [ -z "${APPLE_CERTIFICATE_PASSWORD:-}" ] \
      || fail "请先自行安装签名身份；此脚本不导入 APPLE_CERTIFICATE 或修改钥匙串"
    unset APPLE_CERTIFICATE APPLE_CERTIFICATE_PASSWORD
    # Read only public identity metadata. Never print credential values or private keys.
    if ! MACOS_DISTRIBUTION_TEAM="$(security find-identity -v -p codesigning 2> /dev/null | node -e '
      let text = "";
      process.stdin.setEncoding("utf8");
      process.stdin.on("data", part => text += part);
      process.stdin.on("end", () => {
        const wanted = process.env.APPLE_SIGNING_IDENTITY;
        const matches = [...text.matchAll(/^\s*\d+\)\s+([0-9A-Fa-f]{40})\s+"([^"]+)"/gm)]
          .filter(([, hash, name]) => name.startsWith("Developer ID Application:")
            && (name === wanted || hash.toUpperCase() === wanted.toUpperCase()));
        const team = matches.length === 1 && /\(([A-Z0-9]+)\)$/.exec(matches[0][2]);
        if (!team) process.exit(1);
        process.stdout.write(team[1]);
      });
    ')"; then
      fail "未找到唯一且有效的 Developer ID Application 身份；未开始构建"
    fi
    MACOS_NOTARY_ARGS=()
    if [ -n "${APPLE_API_KEY:-}${APPLE_API_ISSUER:-}${APPLE_API_KEY_PATH:-}" ]; then
      [ -n "${APPLE_API_KEY:-}" ] && [ -n "${APPLE_API_ISSUER:-}" ] \
        && [ -n "${APPLE_API_KEY_PATH:-}" ] && [ -f "$APPLE_API_KEY_PATH" ] && [ -r "$APPLE_API_KEY_PATH" ] \
        || fail "App Store Connect 公证配置不完整（需要 Key ID、Issuer 和可读的密钥路径）；未开始构建"
      [ -z "${APPLE_ID:-}${APPLE_PASSWORD:-}${APPLE_TEAM_ID:-}" ] \
        || fail "请只配置一种公证认证方式；未开始构建"
      unset APPLE_ID APPLE_PASSWORD APPLE_TEAM_ID
      MACOS_NOTARY_ARGS=(--key "$APPLE_API_KEY_PATH" --key-id "$APPLE_API_KEY" --issuer "$APPLE_API_ISSUER")
    else
      unset APPLE_API_KEY APPLE_API_ISSUER APPLE_API_KEY_PATH
      [ -n "${APPLE_ID:-}" ] && [ -n "${APPLE_PASSWORD:-}" ] && [ -n "${APPLE_TEAM_ID:-}" ] \
        || fail "distribution 缺少完整公证凭据；未开始构建"
      [ "$APPLE_TEAM_ID" = "$MACOS_DISTRIBUTION_TEAM" ] \
        || fail "公证 Team ID 与签名身份不一致；未开始构建"
      MACOS_NOTARY_ARGS=(--apple-id "$APPLE_ID" --password "$APPLE_PASSWORD" --team-id "$APPLE_TEAM_ID")
    fi
    # Authenticate with a read-only request before removing old outputs or compiling.
    if ! xcrun notarytool history "${MACOS_NOTARY_ARGS[@]}" --output-format json < /dev/null > /dev/null 2>&1; then
      fail "公证认证失败或 Apple 服务不可达；未开始构建"
    fi
    echo "▶ distribution：Developer ID 身份与公证认证已验证"
    ;;
  *) fail "MACOS_BUILD_MODE 仅支持 development 或 distribution" ;;
esac

PRODUCT_NAME="$(node -e '
  const value = require("./src-tauri/tauri.conf.json").productName;
  if (typeof value !== "string" || !value || value === "." || value === ".." || /[/\\\x00-\x1f\x7f]/.test(value)) process.exit(1);
  process.stdout.write(value);
')" || fail "tauri.conf.json 的 productName 无效"
APP_VERSION="$(node -e '
  const value = require("./src-tauri/tauri.conf.json").version;
  if (typeof value !== "string" || !/^[0-9A-Za-z.+-]+$/.test(value)) process.exit(1);
  process.stdout.write(value);
')" || fail "tauri.conf.json 的 version 无效"
APP="src-tauri/target/release/bundle/macos/${PRODUCT_NAME}.app"
INFO="$APP/Contents/Info.plist"
DMG_DIR="src-tauri/target/release/bundle/dmg"

source scripts/macos-build-env.sh
echo "▶ Cargo release codegen units: ${CARGO_PROFILE_RELEASE_CODEGEN_UNITS} (macOS only)"
echo "▶ Cargo release strip: ${CARGO_PROFILE_RELEASE_STRIP} (macOS only)"
echo "▶ Rust proc-macro host wrapper: ${RUSTC_WRAPPER}"

# Optional speech dependencies are downloaded into owned modules, never linked into this build.
echo "▶ tauri build"
TAURI_BUILD_ARGS=(build --ci)
case "$(uname -m)" in
  arm64)
    MAC_BUNDLE_ARCH="aarch64"
    TAURI_BUILD_ARGS+=(--config src-tauri/tauri.macos.conf.json)
    ;;
  x86_64)
    MAC_BUNDLE_ARCH="x64"
    ;;
  *)
    echo "✗ 不支持的 macOS 构建架构：$(uname -m)"
    exit 1
    ;;
esac
if [ -n "${TAURI_SIGNING_PRIVATE_KEY:-}" ] || [ -n "${TAURI_SIGNING_PRIVATE_KEY_PATH:-}" ]; then
  TAURI_BUILD_ARGS+=(--config '{"bundle":{"createUpdaterArtifacts":true}}')
fi
DMG_PATH="$DMG_DIR/${PRODUCT_NAME}_${APP_VERSION}_${MAC_BUNDLE_ARCH}.dmg"

# Remove deliverables, keep Cargo caches. Hot builds reuse binaries with old timestamps, so
# bundle freshness can't be judged from compiled-file mtimes; a failed Tauri run must not leave
# the previous round's installer in place either.
rm -rf "$APP"
rm -f "$DMG_PATH" "${APP}.tar.gz" "${APP}.tar.gz.sig"
TAURI_BUILD_ARGS+=(-- --locked --timings)
if [ "$MAC_BUNDLE_ARCH" = "aarch64" ]; then
  # Tauri skips Finder AppleScript in CI. Write deterministic Finder metadata
  # into its temporary image before Tauri compresses and signs the final DMG.
  DMG_LAYOUT_ENV_DIR="$(mktemp -d "${TMPDIR:-/tmp}/openless-dmg-python.XXXXXX")"
  cleanup_dmg_environment() { rm -rf "$DMG_LAYOUT_ENV_DIR"; }
  trap cleanup_dmg_environment EXIT
  python3 -m venv "$DMG_LAYOUT_ENV_DIR"
  DMG_LAYOUT_PYTHON="$DMG_LAYOUT_ENV_DIR/bin/python3"
  "$DMG_LAYOUT_PYTHON" -m pip install --quiet --disable-pip-version-check \
    --only-binary=:all: --no-deps --require-hashes -r scripts/macos-dmg-requirements.txt
  "$DMG_LAYOUT_PYTHON" scripts/macos-dmg-layout.test.py
  CI=true TAURI_BUNDLER_DMG_IGNORE_CI=false \
    OPENLESS_DMG_LAYOUT_ROOT="$PWD" OPENLESS_DMG_LAYOUT_PYTHON="$DMG_LAYOUT_PYTHON" \
    OPENLESS_DMG_LAYOUT_STAMP="$DMG_LAYOUT_ENV_DIR/layout-applied" \
    PATH="$PWD/scripts/macos-dmg-bin:$PATH" npm run tauri -- "${TAURI_BUILD_ARGS[@]}"
  if [ ! -s "$DMG_LAYOUT_ENV_DIR/layout-applied" ]; then
    echo "✗ Tauri 未调用 DMG 布局步骤，中止交付"
    exit 1
  fi
  "$DMG_LAYOUT_PYTHON" scripts/macos-dmg-layout.py verify "$DMG_PATH"
  cleanup_dmg_environment
  trap - EXIT
else
  npm run tauri -- "${TAURI_BUILD_ARGS[@]}"
fi

if [ ! -f "$APP/Contents/MacOS/openless" ]; then
  echo "✗ $APP 缺失或不是本次构建的产物（打包未完成），中止"
  exit 1
fi
# The DMG is always generated by Tauri (with the signing/notarization chain); a hand-rolled
# hdiutil DMG bypasses those steps and the bundle contract tests explicitly forbid it. Missing
# DMG = fail, no fallback.
if [ ! -f "$DMG_PATH" ]; then
  echo "✗ 未找到本次构建的 DMG：$DMG_PATH（tauri build 未完成打包）"
  exit 1
fi

echo "▶ 校验 Info.plist / 签名"
/usr/libexec/PlistBuddy -c "Print :NSMicrophoneUsageDescription" "$INFO" > /dev/null
bash scripts/check-macos-audio-usage-description.sh "$INFO"
codesign -d --entitlements :- "$APP" 2> /dev/null | grep -q "com.apple.security.device.audio-input"
codesign --verify --deep --strict --verbose=2 "$APP" 2>&1 | tail -2

# A stale legacy resource must never leak into the new application bundle.
if [ -e "$APP/Contents/MacOS/mlx.metallib" ] || [ -e "$APP/Contents/Resources/mlx.metallib" ]; then
  echo "✗ app 包含已下架的 MLX 运行资源"
  exit 1
fi
if [ -n "${TAURI_SIGNING_PRIVATE_KEY:-}" ] || [ -n "${TAURI_SIGNING_PRIVATE_KEY_PATH:-}" ]; then
  test -f "${APP}.tar.gz" || {
    echo "✗ 未找到 Tauri updater archive"
    exit 1
  }
fi

if [ "$MACOS_BUILD_MODE" = distribution ]; then
  MACOS_SIGNATURE_METADATA="$(codesign -dvv "$APP" 2>&1)"
  printf '%s\n' "$MACOS_SIGNATURE_METADATA" | grep -q '^Authority=Developer ID Application:' \
    || fail "distribution 产物没有 Developer ID Application 签名"
  printf '%s\n' "$MACOS_SIGNATURE_METADATA" | grep -Fxq "TeamIdentifier=$MACOS_DISTRIBUTION_TEAM" \
    || fail "distribution 产物签名团队与预检身份不一致"
  echo "▶ 校验 Gatekeeper 与公证票据"
  spctl --assess --type execute --verbose=2 "$APP"
  xcrun stapler validate "$APP"
  xcrun stapler validate "$DMG_PATH"
fi

if [ "$INSTALL" = "1" ]; then
  if pgrep -x openless > /dev/null; then
    fail "请先自行退出正在运行的应用，再用 INSTALL=1 安装；不会自动结束录音进程"
  fi
  INSTALL_PATH="/Applications/${PRODUCT_NAME}.app"
  echo "▶ 装到 /Applications"
  rm -rf "$INSTALL_PATH"
  cp -R "$APP" /Applications/
  echo "✓ 装好了：$INSTALL_PATH"
  echo "  打开方式：open \"$INSTALL_PATH\""
fi
