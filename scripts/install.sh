#!/bin/sh
# Install the latest published Hilo release binary for macOS or Linux.
set -eu

repo="ThienTai1/hilo"
install_dir="${HILO_INSTALL_DIR:-$HOME/.local/bin}"

case "$(uname -s)" in
    Darwin) os="apple-darwin" ;;
    Linux) os="unknown-linux-gnu" ;;
    *)
        echo "install.sh: unsupported operating system: $(uname -s)" >&2
        exit 1
        ;;
esac

case "$(uname -m)" in
    arm64 | aarch64) arch="aarch64" ;;
    x86_64 | amd64) arch="x86_64" ;;
    *)
        echo "install.sh: unsupported architecture: $(uname -m)" >&2
        exit 1
        ;;
esac

target="$arch-$os"

if [ -z "${HILO_VERSION:-}" ]; then
    api_url="https://api.github.com/repos/$repo/releases/latest"
    if [ -n "${GITHUB_TOKEN:-}" ]; then
        tag="$(curl -fsSL -H "Authorization: Bearer $GITHUB_TOKEN" "$api_url" |
            sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' |
            head -n 1)"
    else
        tag="$(curl -fsSL "$api_url" |
            sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' |
            head -n 1)"
    fi
else
    tag="$HILO_VERSION"
fi

if [ -z "$tag" ]; then
    echo "install.sh: could not determine the latest Hilo release tag" >&2
    exit 1
fi

asset="hilo-$target"
base_url="https://github.com/$repo/releases/download/$tag/$asset"
tmp_dir="$(mktemp -d)"
trap 'rm -rf "$tmp_dir"' EXIT INT TERM

echo "Downloading Hilo $tag ($target)…"
curl -fsSL "$base_url" -o "$tmp_dir/$asset"
curl -fsSL "$base_url.sha256" -o "$tmp_dir/$asset.sha256"

expected="$(awk '{print $1}' "$tmp_dir/$asset.sha256" | tr '[:upper:]' '[:lower:]')"
if command -v shasum >/dev/null 2>&1; then
    actual="$(shasum -a 256 "$tmp_dir/$asset" | awk '{print $1}')"
else
    actual="$(sha256sum "$tmp_dir/$asset" | awk '{print $1}')"
fi

if [ "$expected" != "$actual" ]; then
    echo "install.sh: checksum verification failed for $asset" >&2
    exit 1
fi

mkdir -p "$install_dir"
chmod +x "$tmp_dir/$asset"
mv -f "$tmp_dir/$asset" "$install_dir/hilo"
echo "Installed $install_dir/hilo ($tag)"
case ":$PATH:" in
    *":$install_dir:"*) ;;
    *) echo "Add $install_dir to your PATH if it is not already there." ;;
esac
