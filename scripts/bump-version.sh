#!/usr/bin/env bash
# Updates all version fields across Rust and frontend manifests in one shot.
# Run from the repo root: ./scripts/bump-version.sh <new-version>
set -euo pipefail

VERSION="${1:?Usage: $0 <version>  (e.g. 0.2.0)}"

# Validate semver-ish format (digits + dots + optional pre-release label)
if ! [[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[a-zA-Z0-9._-]+)?$ ]]; then
    echo "Error: '$VERSION' does not look like a valid version (expected X.Y.Z or X.Y.Z-label)"
    exit 1
fi

REPO_ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$REPO_ROOT"

bump_cargo() {
    local file="$1"
    # Replace only the first `version = "..."` line (the [package] field)
    # — avoids touching dependency version constraints further down the file.
    # `1,/re/` instead of GNU-only `0,/re/`: line 1 is `[package]`, never the
    # version line. `-i.bak` + rm works with both GNU sed and BSD sed (macOS).
    sed -i.bak "1,/^version = /s|^version = ['\"][^'\"]*['\"]|version = \"$VERSION\"|" "$file"
    rm "$file.bak"
    echo "  updated $file"
}

bump_json_field() {
    local file="$1"
    # Replace top-level "version" JSON field (the first occurrence is sufficient
    # for both package.json and tauri.conf.json).
    sed -i.bak "s|\"version\": \"[^\"]*\"|\"version\": \"$VERSION\"|" "$file"
    rm "$file.bak"
    echo "  updated $file"
}

echo "Bumping to $VERSION …"
bump_cargo orchestrator-be/Cargo.toml
bump_cargo desktop-app/src-tauri/Cargo.toml
bump_json_field desktop-app/package.json
bump_json_field desktop-app/src-tauri/tauri.conf.json

echo "  syncing root package-lock.json …"
npm install --prefix "$REPO_ROOT" --package-lock-only --silent
echo "  updated package-lock.json"

# Updates only the workspace crates' versions in Cargo.lock; every other
# dependency stays at its locked version.
echo "  syncing Cargo.lock …"
cargo update --workspace --quiet
echo "  updated Cargo.lock"

echo ""
echo "Done. Next steps:"
echo "  1. Review: git diff"
echo "  2. ./scripts/check-version.sh $VERSION   (verify every file is in sync)"
echo "  3. Commit, PR, merge to main"
echo "  4. git tag v$VERSION && git push origin v$VERSION"
