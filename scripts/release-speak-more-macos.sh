#!/usr/bin/env bash
# Enforce release gates, build the signed beta from clean synced main, stage the
# public release, archive the previous feed manifest for rollback, then advance the feed.
set -euo pipefail
export PATH="$HOME/.cargo/bin:$PATH"
root=$(git rev-parse --show-toplevel)
cd "$root"
app=openless-all/app
version=$(node -p "require('./$app/package.json').version")
tag="v$version"
repo=2023liushuya-lab/speak-more-downloads
notes="docs/releases/$version-release-notes.md"
key=${SPEAK_MORE_SIGNING_KEY:-"$HOME/.tauri/speak-more/update.key"}
local_identity=${SPEAK_MORE_LOCAL_SIGNING_IDENTITY:-}
signing_mode=ad-hoc
if [[ -n "$local_identity" ]]; then
  [[ "$local_identity" =~ ^[0-9A-Fa-f]{40}$ ]] || { echo 'SPEAK_MORE_LOCAL_SIGNING_IDENTITY must be a 40-hex SHA-1 certificate fingerprint.' >&2; exit 1; }
  signing_mode=local-certificate
fi

[[ $(uname -sm) = 'Darwin arm64' ]] || { echo 'Requires Apple Silicon macOS (Darwin arm64).' >&2; exit 1; }
[[ -s "$notes" ]] || { echo "Missing or empty release notes: $notes" >&2; exit 1; }
[[ -s "$key" ]] || { echo "Missing signing key: $key" >&2; exit 1; }
[[ -z $(git status --porcelain --untracked-files=all) ]] || { echo 'Use a clean release worktree.' >&2; exit 1; }

# Gate 1: Release only from clean synced main unless explicitly overridden.
if [[ "${SPEAK_MORE_ALLOW_NON_MAIN_RELEASE:-0}" != "1" ]]; then
  branch=$(git rev-parse --abbrev-ref HEAD)
  [[ "$branch" = "main" ]] || { echo "Refusing release from branch '$branch'; switch to clean main." >&2; exit 1; }
  git fetch origin main --quiet
  [[ $(git rev-parse HEAD) = $(git rev-parse origin/main) ]] || { echo 'Local main is not synced with origin/main.' >&2; exit 1; }
fi

# Gate 2: All 5 version files must agree before building.
bash "$root/scripts/bump-version.sh" --check

# Gate 3: Public README download link must already point to this version.
grep -q "v$version" README.en.md || { echo "README.en.md does not reference v$version yet." >&2; exit 1; }

# Gate 4: Mandatory automated checks before building artifacts.
(cd "$app" && npm test && cargo test --locked -p openless-core)

commit=$(git rev-parse HEAD)
out=$(mktemp -d "${TMPDIR:-/tmp}/speak-more-release.XXXXXX")
echo "Release staging: $out"
dmg="SpeakMore-$version-macOS-arm64.dmg"
archive=SpeakMore-macOS-arm64.app.tar.gz
source="SpeakMore-$version-source.tar.gz"
bundle="$root/$app/src-tauri/target/release/bundle/macos/Speak More.app"
export CI=true APPLE_SIGNING_IDENTITY=-
unset TAURI_SIGNING_PRIVATE_KEY TAURI_SIGNING_PRIVATE_KEY_PATH
(cd "$app" && npm ci --prefer-offline --no-audit --no-fund && npm run tauri build -- --ci --bundles app --config src-tauri/tauri.macos.conf.json -- --locked)
[[ $(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$bundle/Contents/Info.plist") = "$version" ]]
node "$app/scripts/sign-macos-dev.mjs" "$bundle"
if [[ -n "$local_identity" ]]; then
  node "$app/scripts/sign-macos-local.mjs" sign --identity "$local_identity" "$bundle"
  echo "Signed release bundle with local certificate identity $local_identity (notarized=false)."
fi
codesign --verify --strict --deep "$bundle"
mkdir "$out/volume"
ditto "$bundle" "$out/volume/Speak More.app"
ln -s /Applications "$out/volume/Applications"
if command -v uv >/dev/null 2>&1; then
  uv venv --quiet "$out/dmg-python"
  dmg_python="$out/dmg-python/bin/python"
  uv pip install --python "$dmg_python" --quiet --require-hashes --only-binary=:all: --no-deps -r "$app/scripts/macos-dmg-requirements.txt"
else
  python3 -m venv "$out/dmg-python"
  dmg_python="$out/dmg-python/bin/python3"
  "$dmg_python" -m pip install --quiet --disable-pip-version-check --only-binary=:all: --no-deps --require-hashes -r "$app/scripts/macos-dmg-requirements.txt"
fi
"$dmg_python" "$app/scripts/macos-dmg-layout.test.py"
"$dmg_python" "$app/scripts/macos-dmg-layout.py" build "$out/volume" "$out/$dmg" 'Speak More'
COPYFILE_DISABLE=1 tar -czf "$out/$archive" -C "$(dirname "$bundle")" 'Speak More.app'
"$app/node_modules/.bin/tauri" signer sign --app-version "$version" -f "$key" "$out/$archive" >/dev/null
git archive --format=tar.gz --prefix="SpeakMore-$version/" -o "$out/$source" HEAD -- LICENSE UPSTREAM.md RELEASING.md scripts openless-all/app "$notes"
node - "$out" "$version" "$repo" "$archive" "$notes" "$commit" "$signing_mode" <<'JS'
const fs = require('node:fs');
const [dir,version,repo,archive,notes,commit,signing] = process.argv.slice(2);
const manifest = {version, notes:fs.readFileSync(notes,'utf8').trim(), pub_date:new Date().toISOString(), platforms:{
  'darwin-aarch64': {url:`https://github.com/${repo}/releases/download/v${version}/${archive}`, signature:fs.readFileSync(`${dir}/${archive}.sig`,'utf8').trim()}
}};
fs.writeFileSync(`${dir}/latest.json`, JSON.stringify(manifest,null,2)+'\n');
fs.writeFileSync(`${dir}/BUILD_INFO.json`,JSON.stringify({version,commit,arch:'arm64',signing,notarized:false},null,2)+'\n');
JS
(cd "$out" && shasum -a 256 "$dmg" "$archive" "$archive.sig" "$source" latest.json BUILD_INFO.json > SHA256SUMS.txt)
node "$app/scripts/verify-release-update.mjs" "$out"

# Gate 5: Zero-dependency SemVer monotonic check against live feed.
git clone --quiet --depth 1 "https://github.com/$repo.git" "$out/feed"
if [[ -f "$out/feed/latest.json" ]]; then
  node - "$out/feed/latest.json" "$version" <<'JS'
const fs = require('node:fs');
function parseSemver(v) {
  const m = String(v).trim().match(/^(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z.-]+))?$/);
  if (!m) throw Error('Invalid SemVer: ' + v);
  return {
    core: [Number(m[1]), Number(m[2]), Number(m[3])],
    pre: m[4] ? m[4].split('.').map((p) => (/^\d+$/.test(p) ? Number(p) : p)) : null,
  };
}
function cmpSemver(a, b) {
  const pa = parseSemver(a);
  const pb = parseSemver(b);
  for (let i = 0; i < 3; i++) {
    if (pa.core[i] !== pb.core[i]) return pa.core[i] - pb.core[i];
  }
  if (!pa.pre && !pb.pre) return 0;
  if (!pa.pre) return 1;
  if (!pb.pre) return -1;
  const len = Math.max(pa.pre.length, pb.pre.length);
  for (let i = 0; i < len; i++) {
    if (i >= pa.pre.length) return -1;
    if (i >= pb.pre.length) return 1;
    const x = pa.pre[i];
    const y = pb.pre[i];
    if (x === y) continue;
    if (typeof x === 'number' && typeof y === 'number') return x - y;
    if (typeof x === 'number') return -1;
    if (typeof y === 'number') return 1;
    return x < y ? -1 : 1;
  }
  return 0;
}
const current = JSON.parse(fs.readFileSync(process.argv[2], 'utf8')).version;
if (cmpSemver(process.argv[3], current) <= 0) {
  throw Error(`Feed already at or above release version (${current} >= ${process.argv[3]})`);
}
JS
fi

gh release create "$tag" -R "$repo" --draft --title "Speak More $version" --notes-file "$notes" "$out/$dmg" "$out/$archive" "$out/$archive.sig" "$out/$source" "$out/latest.json" "$out/BUILD_INFO.json" "$out/SHA256SUMS.txt"
gh release edit "$tag" -R "$repo" --draft=false --prerelease

# Verify every served byte before any running client can discover the release.
mkdir "$out/downloaded"
while read -r hash file; do
  curl --fail --location --retry 4 --silent --show-error "https://github.com/$repo/releases/download/$tag/$file" -o "$out/downloaded/$file"
done < "$out/SHA256SUMS.txt"
(cd "$out/downloaded" && shasum -a 256 -c ../SHA256SUMS.txt)

# Gate 6: Preserve previous feed manifest under history/ for emergency rollback.
if [[ -f "$out/feed/latest.json" ]]; then
  prev_version=$(node -p "JSON.parse(require('node:fs').readFileSync(process.argv[1],'utf8')).version" "$out/feed/latest.json")
  mkdir -p "$out/feed/history"
  cp "$out/feed/latest.json" "$out/feed/history/v${prev_version}.latest.json"
  git -C "$out/feed" add history/
fi

cp "$out/latest.json" "$out/feed/latest.json"
git -C "$out/feed" add latest.json
git -C "$out/feed" commit -m "Publish Speak More $version"
git -C "$out/feed" push "git@github.com:$repo.git" HEAD:main
echo "Published $tag from $commit"
