#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

resolve_release_tag() {
    if [[ -n "${RELEASE_TAG:-}" ]]; then
        printf '%s\n' "$RELEASE_TAG"
    elif [[ "${GITHUB_REF:-}" == refs/tags/* && -n "${GITHUB_REF_NAME:-}" ]]; then
        printf '%s\n' "$GITHUB_REF_NAME"
    else
        local ver
        ver="$(sed -n 's/^version = "\([^"]*\)"/\1/p' "$ROOT_DIR/crates/agy-tools/Cargo.toml" | head -n 1)"
        printf 'v%s\n' "${ver:-0.1.0}"
    fi
}

TAG="$(resolve_release_tag)"
if [[ ! "$TAG" =~ ^[A-Za-z0-9._-]+$ ]]; then
    echo "Invalid release tag: $TAG" >&2
    exit 1
fi
ARCH="$(uname -m)"
DIST_DIR="$ROOT_DIR/dist"
ARCHIVE_BASE="agy-cli-tools-${TAG}-linux-${ARCH}"

echo "Building agy-cli-tools (${TAG}, linux-${ARCH})..."

(
    cd "$ROOT_DIR/web"
    bun install --frozen-lockfile
    bun run build
)

cargo test --workspace --locked
cargo build --release --workspace --locked

rm -rf "$DIST_DIR"
mkdir -p "$DIST_DIR"

STAGE_DIR="$(mktemp -d)"
trap 'rm -rf "$STAGE_DIR"' EXIT

PKG_DIR="$STAGE_DIR/$ARCHIVE_BASE"
mkdir -p "$PKG_DIR"

install -m 755 "$ROOT_DIR/target/release/agy-statusline" "$PKG_DIR/agy-statusline"
install -m 755 "$ROOT_DIR/target/release/agy-tools" "$PKG_DIR/agy-tools"
ln -sfn agy-tools "$PKG_DIR/agt"
cp -f "$ROOT_DIR/README.md" "$ROOT_DIR/README.zh-CN.md" "$ROOT_DIR/LICENSE" "$PKG_DIR/"

tar -C "$STAGE_DIR" -czf "$DIST_DIR/${ARCHIVE_BASE}.tar.gz" "$ARCHIVE_BASE"
install -m 755 "$ROOT_DIR/target/release/agy-statusline" "$DIST_DIR/agy-statusline-linux-${ARCH}"
install -m 755 "$ROOT_DIR/target/release/agy-tools" "$DIST_DIR/agy-tools-linux-${ARCH}"

(
    cd "$DIST_DIR"
    sha256sum "${ARCHIVE_BASE}.tar.gz" "agy-statusline-linux-${ARCH}" "agy-tools-linux-${ARCH}" > SHA256SUMS.txt
)

ls -lh "$DIST_DIR"
