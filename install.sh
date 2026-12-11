#!/bin/sh
set -eu

REPO="${NULLCAST_REPO:-Cherie05/nullcast}"
VERSION="${NULLCAST_VERSION:-latest}"
INSTALL_DIR="${NULLCAST_INSTALL_DIR:-$HOME/.local/bin}"

need_cmd() {
    command -v "$1" >/dev/null 2>&1 || {
        echo "error: required command '$1' not found" >&2
        exit 1
    }
}

need_cmd curl
need_cmd tar

OS="$(uname -s)"
ARCH="$(uname -m)"

case "$OS" in
    Linux)
        case "$ARCH" in
            x86_64|amd64) TARGET="x86_64-unknown-linux-gnu" ;;
            *)
                echo "error: unsupported Linux architecture '$ARCH' (prebuilt binary: x86_64)" >&2
                exit 1
                ;;
        esac
        ;;
    Darwin)
        case "$ARCH" in
            arm64|aarch64) TARGET="aarch64-apple-darwin" ;;
            x86_64) TARGET="x86_64-apple-darwin" ;;
            *)
                echo "error: unsupported macOS architecture '$ARCH'" >&2
                exit 1
                ;;
        esac
        ;;
    *)
        echo "error: unsupported OS '$OS' (use install.ps1 on Windows)" >&2
        exit 1
        ;;
esac

if [ "$VERSION" = "latest" ]; then
    TAG="$(curl -fsSL "https://api.github.com/repos/$REPO/releases/latest" | sed -n 's/.*"tag_name": *"\([^"]*\)".*/\1/p' | head -n 1)"
    if [ -z "$TAG" ]; then
        echo "error: could not resolve latest release tag from https://github.com/$REPO/releases" >&2
        exit 1
    fi
    BASE_URL="https://github.com/$REPO/releases/download/$TAG"
else
    TAG="$VERSION"
    BASE_URL="https://github.com/$REPO/releases/download/$TAG"
fi

ARCHIVE="nullcast-${TAG}-${TARGET}.tar.gz"
TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

echo "Downloading $ARCHIVE ($TAG)..."
curl -fsSL "$BASE_URL/$ARCHIVE" -o "$TMP_DIR/$ARCHIVE"
curl -fsSL "$BASE_URL/SHA256SUMS" -o "$TMP_DIR/SHA256SUMS"

EXPECTED="$(grep " $ARCHIVE\$" "$TMP_DIR/SHA256SUMS" | awk '{print $1}' | head -n 1)"
if [ -z "$EXPECTED" ]; then
    echo "error: '$ARCHIVE' missing from SHA256SUMS" >&2
    exit 1
fi

if command -v sha256sum >/dev/null 2>&1; then
    ACTUAL="$(sha256sum "$TMP_DIR/$ARCHIVE" | awk '{print $1}')"
elif command -v shasum >/dev/null 2>&1; then
    ACTUAL="$(shasum -a 256 "$TMP_DIR/$ARCHIVE" | awk '{print $1}')"
else
    echo "error: neither sha256sum nor shasum found to verify checksum" >&2
    exit 1
fi

if [ "$EXPECTED" != "$ACTUAL" ]; then
    echo "error: SHA-256 verification failed! expected=$EXPECTED actual=$ACTUAL" >&2
    exit 1
fi

tar -xzf "$TMP_DIR/$ARCHIVE" -C "$TMP_DIR"
mkdir -p "$INSTALL_DIR"
install -m 755 "$TMP_DIR/nullcast-${TAG}-${TARGET}/nullcast" "$INSTALL_DIR/nullcast"

echo "Installed nullcast ($TAG) to $INSTALL_DIR/nullcast (SHA-256 verified)"
case ":${PATH}:" in
    *":${INSTALL_DIR}:"*) ;;
    *) echo "Note: add '$INSTALL_DIR' to your PATH to run 'nullcast' directly." ;;
esac
