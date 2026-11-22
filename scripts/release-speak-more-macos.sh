#!/usr/bin/env bash
# Build the signed beta from this clean commit, stage the public release, then advance the feed.
set -euo pipefail
root=$(git rev-parse --show-toplevel)
cd "$root"
app=openless-all/app
version=$(node -p "require('./$app/package.json').version")
tag="v$version"
repo=2023liushuya-lab/speak-more-downloads
notes="docs/releases/$version-release-notes.md"
key=${SPEAK_MORE_SIGNING_KEY:-"$HOME/.tauri/speak-more/update.key"}
[[ $(uname -sm) = 'Darwin arm64' && -s "$notes" && -s "$key" ]]
[[ -z $(git status --porcelain --untracked-files=all) ]] || { echo 'Use a clean release worktree.' >&2; exit 1; }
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
codesign --verify --strict --deep "$bundle"
mkdir "$out/volume"
ditto "$bundle" "$out/volume/Speak More.app"
ln -s /Applications "$out/volume/Applications"
hdiutil create -quiet -format UDZO -volname 'Speak More' -srcfolder "$out/volume" "$out/$dmg"
hdiutil verify "$out/$dmg"
COPYFILE_DISABLE=1 tar -czf "$out/$archive" -C "$(dirname "$bundle")" 'Speak More.app'
"$app/node_modules/.bin/tauri" signer sign --app-version "$version" -f "$key" "$out/$archive" >/dev/null
git archive --format=tar.gz --prefix="SpeakMore-$version/" -o "$out/$source" HEAD -- LICENSE UPSTREAM.md RELEASING.md scripts openless-all/app "$notes"
node - "$out" "$version" "$repo" "$archive" "$notes" "$commit" <<'JS'
const fs = require('node:fs');
const [dir,version,repo,archive,notes,commit] = process.argv.slice(2);
const manifest = {version, notes:fs.readFileSync(notes,'utf8').trim(), pub_date:new Date().toISOString(), platforms:{
  'darwin-aarch64': {url:`https://github.com/${repo}/releases/download/v${version}/${archive}`, signature:fs.readFileSync(`${dir}/${archive}.sig`,'utf8').trim()}
}};
fs.writeFileSync(`${dir}/latest.json`, JSON.stringify(manifest,null,2)+'\n');
fs.writeFileSync(`${dir}/BUILD_INFO.json`,JSON.stringify({version,commit,arch:'arm64',signing:'ad-hoc',notarized:false},null,2)+'\n');
JS
(cd "$out" && shasum -a 256 "$dmg" "$archive" "$archive.sig" "$source" latest.json BUILD_INFO.json > SHA256SUMS.txt)
node "$app/scripts/verify-release-update.mjs" "$out"
# Hold the expected feed parent across publication. A concurrent release cannot be overwritten.
git clone --quiet --depth 1 "https://github.com/$repo.git" "$out/feed"
if [[ -f "$out/feed/latest.json" ]]; then
  node - "$out/feed/latest.json" "$version" <<'JS'
const semver=require('./openless-all/app/node_modules/semver');
if(!semver.gt(process.argv[3],require(process.argv[2]).version)) throw Error('Feed already at or above release version');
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
cp "$out/latest.json" "$out/feed/latest.json"
git -C "$out/feed" add latest.json
git -C "$out/feed" commit -m "Publish Speak More $version"
git -C "$out/feed" push "git@github.com:$repo.git" HEAD:main
echo "Published $tag from $commit"
