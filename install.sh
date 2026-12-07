#!/bin/bash
# Install the latest ORBIT release into /Applications.
#
#   curl -fsSL https://raw.githubusercontent.com/chandrakiranmalkapuram/orbit/main/install.sh | bash
#
# Downloading with curl (rather than a browser) means macOS does not attach
# the "downloaded from the internet" quarantine flag, so ORBIT opens without
# the unidentified-developer warning.
set -euo pipefail

DMG_URL="https://github.com/chandrakiranmalkapuram/orbit/releases/latest/download/ORBIT-macOS.dmg"
APP_NAME="ORBIT.app"
DEST="/Applications"

if [ "$(uname -s)" != "Darwin" ]; then
  echo "ORBIT runs on macOS only." >&2
  exit 1
fi
if [ "$(uname -m)" != "arm64" ]; then
  echo "This ORBIT build needs a Mac with Apple Silicon (M1 or newer)." >&2
  exit 1
fi

work="$(mktemp -d)"
mount_point="$work/mnt"
cleanup() {
  hdiutil detach "$mount_point" -quiet >/dev/null 2>&1 || true
  rm -rf "$work"
}
trap cleanup EXIT

echo "Downloading ORBIT..."
curl -fL --progress-bar -o "$work/ORBIT.dmg" "$DMG_URL"

echo "Installing to ${DEST}..."
mkdir -p "$mount_point"
hdiutil attach "$work/ORBIT.dmg" -nobrowse -readonly -quiet -mountpoint "$mount_point"

if [ ! -d "$mount_point/$APP_NAME" ]; then
  echo "The download did not contain $APP_NAME." >&2
  exit 1
fi

# Quit a running copy so it can be replaced.
osascript -e 'quit app "ORBIT"' >/dev/null 2>&1 || true

if [ -w "$DEST" ]; then
  rm -rf "$DEST/$APP_NAME"
  ditto "$mount_point/$APP_NAME" "$DEST/$APP_NAME"
else
  echo "Your password is needed to write to ${DEST}."
  sudo rm -rf "$DEST/$APP_NAME"
  sudo ditto "$mount_point/$APP_NAME" "$DEST/$APP_NAME"
fi

# Clear the flag too, in case an earlier browser download left it behind.
xattr -dr com.apple.quarantine "$DEST/$APP_NAME" 2>/dev/null || true

echo "ORBIT is installed. Opening it now..."
open "$DEST/$APP_NAME"
