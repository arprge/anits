#!/bin/sh

set -eu

REPO="arprge/anits"
BIN_NAME="anits"

detect_target() {
    os="$(uname -s)"
    arch="$(uname -m)"
    case "${os}:${arch}" in
        Linux:x86_64)
            echo "x86_64-unknown-linux-gnu"
            ;;
        Darwin:arm64|Darwin:aarch64)
            echo "aarch64-apple-darwin"
            ;;
        Darwin:x86_64)
            echo "x86_64-apple-darwin"
            ;;
        *)
            echo ""
            ;;
    esac
}

verify_sha256() {
    archive="$1"
    checksum_file="$2"
    expected="$(awk '{print $1}' "$checksum_file")"
    if command -v sha256sum >/dev/null 2>&1; then
        actual="$(sha256sum "$archive" | awk '{print $1}')"
    elif command -v shasum >/dev/null 2>&1; then
        actual="$(shasum -a 256 "$archive" | awk '{print $1}')"
    else
        echo "Warning: neither sha256sum nor shasum found; skipping checksum verification." >&2
        return 0
    fi
    if [ "$actual" != "$expected" ]; then
        echo "Error: checksum mismatch for $archive" >&2
        return 1
    fi
}

install_prebuilt() {
    target="$1"
    if ! command -v curl >/dev/null 2>&1 || ! command -v tar >/dev/null 2>&1; then
        return 1
    fi

    tag="$(curl -fsSL "https://api.github.com/repos/${REPO}/releases/latest" \
        | sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' \
        | head -n 1)"
    if [ -z "$tag" ]; then
        return 1
    fi

    archive="${BIN_NAME}-${tag}-${target}.tar.gz"
    base_url="https://github.com/${REPO}/releases/download/${tag}"

    tmp_dir="$(mktemp -d)"
    trap 'rm -rf "$tmp_dir"' EXIT

    echo "Downloading prebuilt binary (${tag}, ${target})..."
    if ! curl -fsSL "${base_url}/${archive}" -o "${tmp_dir}/${archive}"; then
        return 1
    fi
    if ! curl -fsSL "${base_url}/${archive}.sha256" -o "${tmp_dir}/${archive}.sha256"; then
        echo "Error: failed to download checksum for ${archive}" >&2
        return 1
    fi
    verify_sha256 "${tmp_dir}/${archive}" "${tmp_dir}/${archive}.sha256"

    tar -xzf "${tmp_dir}/${archive}" -C "$tmp_dir"

    cargo_bin="${CARGO_HOME:-$HOME/.cargo}/bin"
    if [ -n "${CARGO_HOME:-}" ] || [ -d "$cargo_bin" ] || command -v cargo >/dev/null 2>&1; then
        install_dir="$cargo_bin"
    else
        install_dir="$HOME/.local/bin"
    fi
    mkdir -p "$install_dir"

    if command -v install >/dev/null 2>&1; then
        install -m 755 "${tmp_dir}/${BIN_NAME}" "${install_dir}/${BIN_NAME}"
    else
        cp "${tmp_dir}/${BIN_NAME}" "${install_dir}/${BIN_NAME}"
        chmod 755 "${install_dir}/${BIN_NAME}"
    fi

    echo "Installed ${BIN_NAME} (${tag}) to ${install_dir}/${BIN_NAME}"
    case ":${PATH:-}:" in
        *":${install_dir}:"*) ;;
        *)
            echo "Note: add ${install_dir} to your PATH to run '${BIN_NAME}' directly."
            ;;
    esac
    return 0
}

if [ -f "Cargo.toml" ] && grep -q '^name = "anits"' Cargo.toml 2>/dev/null; then
    if ! command -v cargo >/dev/null 2>&1; then
        echo "Error: Rust's cargo toolchain is required to build from a local checkout." >&2
        exit 1
    fi
    cargo install --path . --locked
else
    target="$(detect_target)"
    if [ -n "$target" ] && install_prebuilt "$target"; then
        :
    elif command -v cargo >/dev/null 2>&1; then
        echo "Prebuilt binary unavailable for this platform; falling back to cargo install..."
        cargo install anits --locked
    else
        echo "Error: No prebuilt binary for $(uname -s)/$(uname -m) and cargo is not installed." >&2
        echo "Install Rust via https://rustup.rs and re-run." >&2
        exit 1
    fi
fi

echo ""
echo "anits is installed! Run 'anits' to launch."
