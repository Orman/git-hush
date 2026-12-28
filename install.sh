#!/bin/sh
# Installs git-hush from its GitHub release and checks the download's SHA-256.
# Options: GIT_HUSH_INSTALL_DIR (default ~/.local/bin), GIT_HUSH_DOWNLOAD_URL
set -eu

main() {
    base="${GIT_HUSH_DOWNLOAD_URL:-https://github.com/Orman/git-hush/releases/latest/download}"
    dir="${GIT_HUSH_INSTALL_DIR:-$HOME/.local/bin}"

    case "$(uname -s)" in
        Linux) os=unknown-linux-musl ;;
        Darwin) os=apple-darwin ;;
        *) die "no ready-made build for $(uname -s). See the README for other ways to install." ;;
    esac
    case "$(uname -m)" in
        x86_64 | amd64) cpu=x86_64 ;;
        arm64 | aarch64) cpu=aarch64 ;;
        *) die "no ready-made build for $(uname -m). See the README for other ways to install." ;;
    esac
    file="git-hush-$cpu-$os.tar.gz"

    tmp="$(mktemp -d)"
    trap 'rm -rf "$tmp"' EXIT
    echo "Downloading $file..."
    curl -fsSL "$base/$file" -o "$tmp/$file" || die "download failed"
    curl -fsSL "$base/SHA256SUMS" -o "$tmp/SHA256SUMS" || die "download failed"

    want="$(awk -v f="$file" '$2 == f { print $1 }' "$tmp/SHA256SUMS")"
    if command -v sha256sum >/dev/null 2>&1; then
        got="$(sha256sum "$tmp/$file")"
    else
        got="$(shasum -a 256 "$tmp/$file")"
    fi
    [ -n "$want" ] && [ "$want" = "${got%% *}" ] || die "the download doesn't match its checksum. Nothing was installed."

    tar -xzf "$tmp/$file" -C "$tmp"
    mkdir -p "$dir"
    for b in git-hush git-remote-hush; do
        cp "$tmp/$b" "$dir/$b.new"
        chmod 755 "$dir/$b.new"
        mv -f "$dir/$b.new" "$dir/$b"
    done
    echo "Installed to $dir"
    case ":$PATH:" in
        *":$dir:"*) echo "Next, inside a project: git hush setup <url>" ;;
        *) echo "Add this line to your shell profile, then open a new terminal:"
           echo "  export PATH=\"$dir:\$PATH\"" ;;
    esac
}

die() {
    echo "error: $1" >&2
    exit 1
}

main
