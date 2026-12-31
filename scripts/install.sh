#!/usr/bin/env bash
set -euo pipefail

REPO="${AGY_TOOLS_REPO:-Mgrsc/agy-cli-tools}"
CLI_DIR="${AGY_CLI_DIR:-$HOME/.gemini/antigravity-cli}"
BIN_DIR="${AGY_BIN_DIR:-$HOME/.local/bin}"
INSTALL_BIN_DIR="$CLI_DIR/bin"

OS="$(uname -s)"
if [[ "$OS" != "Linux" ]]; then
    echo "Error: prebuilt release binaries currently support Linux only (detected: $OS)." >&2
    exit 1
fi

ARCH="$(uname -m)"
case "$ARCH" in
    x86_64|aarch64) ;;
    *)
        echo "Error: unsupported architecture '$ARCH' (supported: x86_64, aarch64)." >&2
        exit 1
        ;;
esac

for cmd in curl tar install sha256sum; do
    if ! command -v "$cmd" >/dev/null 2>&1; then
        echo "Error: required command '$cmd' not found." >&2
        exit 1
    fi
done

resolve_tag() {
    if [[ -n "${AGY_VERSION:-}" ]]; then
        printf '%s\n' "$AGY_VERSION"
        return
    fi
    if [[ $# -gt 0 && -n "$1" ]]; then
        printf '%s\n' "$1"
        return
    fi
    local api_url="https://api.github.com/repos/${REPO}/releases/latest"
    local tag
    tag="$(curl -fsSL -H "Accept: application/vnd.github+json" "$api_url" \
        | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' \
        | head -n 1)"
    if [[ -z "$tag" ]]; then
        echo "Error: failed to resolve latest release tag from $api_url" >&2
        exit 1
    fi
    printf '%s\n' "$tag"
}

TAG="$(resolve_tag "${1:-}")"
if [[ ! "$TAG" =~ ^[A-Za-z0-9._-]+$ ]]; then
    echo "Error: invalid release tag '$TAG'." >&2
    exit 1
fi

ARCHIVE="agy-cli-tools-${TAG}-linux-${ARCH}.tar.gz"
BASE_URL="https://github.com/${REPO}/releases/download/${TAG}"

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

echo "Installing agy-cli-tools ${TAG} (linux-${ARCH})..."
curl -fsSL "${BASE_URL}/${ARCHIVE}" -o "$TMP_DIR/${ARCHIVE}"
curl -fsSL "${BASE_URL}/SHA256SUMS.txt" -o "$TMP_DIR/SHA256SUMS.txt"

(
    cd "$TMP_DIR"
    grep -F " ${ARCHIVE}" SHA256SUMS.txt | sha256sum -c - >/dev/null
)
echo "SHA-256 verified."

tar -xzf "$TMP_DIR/${ARCHIVE}" -C "$TMP_DIR"
EXTRACTED="$TMP_DIR/agy-cli-tools-${TAG}-linux-${ARCH}"

mkdir -p "$INSTALL_BIN_DIR" "$BIN_DIR"
install -m 755 "$EXTRACTED/agy-statusline" "$INSTALL_BIN_DIR/agy-statusline.new"
mv -f "$INSTALL_BIN_DIR/agy-statusline.new" "$INSTALL_BIN_DIR/agy-statusline"
install -m 755 "$EXTRACTED/agy-tools" "$INSTALL_BIN_DIR/agy-tools.new"
mv -f "$INSTALL_BIN_DIR/agy-tools.new" "$INSTALL_BIN_DIR/agy-tools"

ln -sfn agy-tools "$INSTALL_BIN_DIR/agt"
ln -sfn "$INSTALL_BIN_DIR/agy-statusline" "$BIN_DIR/agy-statusline"
ln -sfn "$INSTALL_BIN_DIR/agy-tools" "$BIN_DIR/agy-tools"
ln -sfn "$INSTALL_BIN_DIR/agy-tools" "$BIN_DIR/agt"

if [[ "${AGY_SKIP_STATUSLINE:-0}" != "1" ]]; then
    "$INSTALL_BIN_DIR/agy-tools" statusline install || true
fi

echo "Installed to $INSTALL_BIN_DIR and linked in $BIN_DIR:"
"$INSTALL_BIN_DIR/agy-tools" --version
"$INSTALL_BIN_DIR/agy-statusline" --version

if [[ ":$PATH:" != *":$BIN_DIR:"* ]]; then
    echo ""
    echo "Note: $BIN_DIR is not in your PATH. Add this to your shell profile:"
    echo "  export PATH=\"$BIN_DIR:\$PATH\""
fi
