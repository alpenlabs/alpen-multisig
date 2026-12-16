#!/usr/bin/env bash
#
# linux-package-digests.sh — print the SHA-256 of the `desktop-app` binary
# inside each Linux package (.deb, .rpm, AppImage) in a Tauri bundle directory.
#
# `tauri build` patches target/release/desktop-app with the package type
# before building each package, so the shipped binaries differ per package
# and target/release/desktop-app only matches the last package built. Hashing
# the binary extracted from each package gives the digest of what a signer
# actually installs.
#
# Used by .github/workflows/release.yml (to publish the reference) and by
# scripts/verify-reproducible-build.sh (to compare a local rebuild), so both
# compute the digests the same way.
#
# Usage:
#   scripts/linux-package-digests.sh target/release/bundle
#
# Requires dpkg-deb and bsdtar (Debian/Ubuntu package: libarchive-tools).

set -euo pipefail

BUNDLE_DIR="$(cd "${1:?usage: $0 path/to/target/release/bundle}" && pwd)"
BINARY_PATH="usr/bin/desktop-app"

# Exactly one package of the given kind, or fail: hashing the wrong file
# silently would publish a wrong reference.
single_package() {
	local kind="$1"
	local extension="$2"
	local matches=()
	shopt -s nullglob
	matches=("$BUNDLE_DIR/$kind"/*."$extension")
	shopt -u nullglob
	if [[ ${#matches[@]} != 1 ]]; then
		echo "expected exactly one .$extension in $BUNDLE_DIR/$kind, found ${#matches[@]}" >&2
		exit 1
	fi
	echo "${matches[0]}"
}

DEB="$(single_package deb deb)"
RPM="$(single_package rpm rpm)"
APPIMAGE="$(single_package appimage AppImage)"

work_dir="$(mktemp -d)"
trap 'rm -rf "$work_dir"' EXIT

# Extract each package into its own folder: member names differ between
# formats (`usr/bin/...` in the .deb, `./usr/bin/...` in the .rpm).
mkdir "$work_dir/deb" "$work_dir/rpm" "$work_dir/appimage"
dpkg-deb -x "$DEB" "$work_dir/deb"
# Not rpm2cpio: on Ubuntu 24.04 it exits with 1 even after writing the full archive.
bsdtar -xf "$RPM" -C "$work_dir/rpm"
# The AppImage runtime extracts its own squashfs payload into
# squashfs-root/ in the current directory; no FUSE needed.
chmod +x "$APPIMAGE"
(cd "$work_dir/appimage" && "$APPIMAGE" --appimage-extract > /dev/null)

digest() {
	local binary="$1"
	if [[ ! -f "$binary" ]]; then
		echo "missing $binary" >&2
		exit 1
	fi
	sha256sum "$binary" | cut -d' ' -f1
}

# Assign first: under `set -e`, a failing `$(...)` inside `echo` is ignored.
deb_digest="$(digest "$work_dir/deb/$BINARY_PATH")"
rpm_digest="$(digest "$work_dir/rpm/$BINARY_PATH")"
appimage_digest="$(digest "$work_dir/appimage/squashfs-root/$BINARY_PATH")"

echo "binary(deb)          $deb_digest"
echo "binary(rpm)          $rpm_digest"
echo "binary(appimage)     $appimage_digest"
