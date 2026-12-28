#!/bin/zsh
# Builds Lensed Face Flasher for Mac through SelfStore (Developer ID, notarized) and publishes it as a GitHub release.
#
#   scripts/release-flasher.sh ["Release notes"]
#
# Steps:
#   1. Build the app in the SelfStore running on this Mac: archive, Developer ID signing, notarization, .dmg + .zip.
#   2. Check the result: stapled, accepted by Gatekeeper, the build it says it is.
#   3. Push the branch and release LensedFaceFlasher-<version>.dmg / .zip on GitHub (tag flasher-v<version>-<build>).
#      The release is not marked as the latest, and its tag doesn't start with "v", so faces and the flasher
#      itself keep reading firmware from the v<version> releases (scripts/release.sh).
#
# Set up signing in SelfStore ▸ Settings first. Needs `gh auth login`.
#
# Env: SELFSTORE_URL (default http://localhost:8765), DRAFT=1 to create a draft release,
# DRY_RUN=1 to build, check and download only (no pushes or releases; uncommitted changes are built too).
set -euo pipefail
cd "${0:A:h}/.."
ROOT=$PWD
API=${SELFSTORE_URL:-http://localhost:8765}/api
NOTES=${1:-}
SCHEME=LensedFaceFlasher
APP="Lensed Face Flasher"
XCODEPROJ=$ROOT/flasher/LensedFaceFlasher.xcodeproj

say() { print -P "%F{cyan}==>%f $*"; }
die() { print -P "%F{red}error:%f $*" >&2; exit 1; }
json() { python3 -c "import json,sys; d=json.load(sys.stdin); print(eval(sys.argv[1]))" "$1"; }

if [[ ${DRY_RUN:-0} != 1 ]]; then
  command -v gh >/dev/null || die "Install the GitHub CLI: brew install gh"
  gh auth status >/dev/null 2>&1 || die "Run gh auth login first"
  REPO=$(gh repo view --json nameWithOwner -q .nameWithOwner) || die "No GitHub repo for this checkout"
  [[ -z $(git status --porcelain) ]] || die "Commit your changes first: the release is tagged at the commit that is built."
  COMMIT=$(git rev-parse HEAD)
fi
curl -sf "$API/info" >/dev/null || die "SelfStore isn't running at $API. Open SelfStore on this Mac."

# 1. Build. Registering a project that is already there starts a new build of it.
STARTED=0
cancel() {
  local rc=$?
  trap - EXIT INT TERM
  if (( STARTED )); then curl -s -X POST "$API/projects/$ID/cancel" >/dev/null || true; fi
  exit $rc
}
trap cancel EXIT
trap 'exit 130' INT TERM
say "Building the Mac app…"
ID=$(curl -sf -X POST "$API/projects" -H 'Content-Type: application/json' \
  -d "{\"path\":\"$XCODEPROJ\",\"scheme\":\"$SCHEME\",\"platform\":\"macos\",\"build\":true}" | json 'd["id"]') || die "Couldn't start the build"
STARTED=1
last=""
while true; do
  sleep 5
  P=$(curl -sf "$API/projects/$ID") || continue
  state=$(print -r -- $P | json 'd.get("state","")')
  step=$(print -r -- $P | json 'd.get("step") or ""')
  [[ $step != $last ]] && { echo "   $step"; last=$step; }
  case $state in
    succeeded) STARTED=0; break ;;
    failed|cancelled) STARTED=0; die "Build $state: $(print -r -- $P | json 'd.get("error") or d.get("step")'). Log: $API/projects/$ID/log" ;;
  esac
done
VERSION=$(print -r -- $P | json 'd.get("version") or ""')
BUILD=$(print -r -- $P | python3 -c 'import json,re,sys; m=re.search(r"\((\d+)\)", json.load(sys.stdin).get("step") or ""); print(m.group(1) if m else "")')
[[ -n $VERSION && -n $BUILD ]] || die "The build didn't report a version and build number"
[[ $(print -r -- $P | json 'd.get("notarized") is True') == True ]] || die "The build wasn't notarized (set up Developer ID signing in SelfStore ▸ Settings)"

# 2. Download and check.
OUT=$(mktemp -d); mkdir $OUT/check
for kind in dmg zip; do
  apath=$(print -r -- $P | json "[a['path'] for a in d.get('artifacts') or [] if a['name'].endswith('.$kind')][0]")
  curl -sf "${API%/api}$apath" -o $OUT/$SCHEME-$VERSION.$kind || die "Couldn't download the .$kind"
done
xcrun stapler validate $OUT/$SCHEME-$VERSION.dmg >/dev/null || die "The dmg isn't stapled"
ditto -x -k $OUT/$SCHEME-$VERSION.zip $OUT/check
CHECK=($OUT/check/*.app(N))
(( ${#CHECK} == 1 )) || die "The zip doesn't hold exactly one app"
CHECK=$CHECK[1]
xcrun stapler validate $CHECK >/dev/null || die "The app in the zip isn't stapled"
spctl -a -t exec $CHECK 2>/dev/null || die "Gatekeeper doesn't accept the app in the zip"
[[ $(/usr/libexec/PlistBuddy -c 'Print :CFBundleVersion' $CHECK/Contents/Info.plist) == $BUILD ]] || die "The zip isn't build $BUILD"
MINOS=$(/usr/libexec/PlistBuddy -c 'Print :LSMinimumSystemVersion' $CHECK/Contents/Info.plist)
ARCHS=$(lipo -archs $CHECK/Contents/MacOS/*)
rm -rf $OUT/check
if [[ ${DRY_RUN:-0} == 1 ]]; then say "Dry run: built $VERSION ($BUILD), notarized, macOS $MINOS or later, $ARCHS → $OUT"; exit 0; fi

# 3. Push and release.
TAG=flasher-v$VERSION-$BUILD
NOTES="${NOTES:-$APP $VERSION}

Requires macOS $MINOS or later. Download \`$SCHEME-$VERSION.dmg\`, open it and drag $APP to Applications. Connect the face with a USB-C data cable, pick a firmware version and press Flash Firmware."
say "Releasing $TAG on $REPO"
git push -q origin HEAD
gh release create $TAG $OUT/$SCHEME-$VERSION.dmg $OUT/$SCHEME-$VERSION.zip --target $COMMIT --latest=false \
  --title "$APP $VERSION ($BUILD)" --notes "$NOTES" ${DRAFT:+--draft}
say "Done: https://github.com/$REPO/releases/tag/$TAG"
