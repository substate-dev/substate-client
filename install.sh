#!/bin/sh
# curl -fsSL https://substate.dev/install | sh
# Optional: sh -s -- --skills --login
# SUBSTATE_INSTALL_DIR defaults to ~/.local/bin. Set SUBSTATE_VERSION to pin a release.
set -eu

fail() { printf 'Substate install failed. %s\n' "$*" >&2; exit 1; }
fetch() {
    curl -q --proto '=https' --proto-redir '=https' --fail --silent --show-error \
        --location --retry 2 --connect-timeout 15 --output "$2" "$1"
}
checksum() {
    if command -v shasum >/dev/null 2>&1; then shasum -a 256 "$1"
    else sha256sum "$1"; fi
}

# Releases sign SHA256SUMS with this Ed25519 key (base64
# SubjectPublicKeyInfo). substate update reads this line from its own copy.
key=MCowBQYDK2VwAyEAi1aaCAAR5EuvdKBWfOM5Q5eGqhamZ7tWwUwFUB6hg3M=
# macOS ships LibreSSL, and OpenSSL before 3.0 cannot verify Ed25519 files.
ed25519() {
    command -v openssl >/dev/null 2>&1 || return 1
    case "$(openssl version 2>/dev/null)" in
        'OpenSSL '[3-9].*|'OpenSSL '[1-9][0-9].*) return 0 ;;
        *) return 1 ;;
    esac
}
# Code signing authenticates macOS archives below. On Linux, openssl checks
# the release signature when it can, before anything is unpacked or run.
authenticate() {
    fetch "$releases/download/v$version/SHA256SUMS.sig" "$tmp/SHA256SUMS.sig" 2>/dev/null \
        || fail 'The release is not signed.'
    if ! ed25519; then
        echo 'Warning: OpenSSL 3 was not found, so only the release checksum was checked.' >&2
        return
    fi
    printf -- '-----BEGIN PUBLIC KEY-----\n%s\n-----END PUBLIC KEY-----\n' "$key" >"$tmp/key.pem"
    openssl pkeyutl -verify -pubin -inkey "$tmp/key.pem" -rawin -in "$1" \
        -sigfile "$tmp/SHA256SUMS.sig" >/dev/null 2>&1 || fail 'Release signature mismatch.'
}

# Colour only at a terminal that wants it, as the client does.
if [ -t 1 ] && [ -z "${NO_COLOR:-}" ] && [ "${TERM:-dumb}" != dumb ]; then
    bold=$(printf '\033[1m') dim=$(printf '\033[2m') cyan=$(printf '\033[36m')
    green=$(printf '\033[32m') plain=$(printf '\033[0m')
else
    bold='' dim='' cyan='' green='' plain=''
fi
command_line() { printf '  %s%s%s\n' "$cyan" "$1" "$plain"; }

# The question is the client's own (tracking.rs), which //substate:start_check compares.
confirm_start() {
    printf '\n%sTrack this repository with Substate?%s ' "$bold" "$plain"
    printf "%sAny team you're in sees its sessions, branches and file names.%s [y/N] " "$dim" "$plain"
    if ! read -r answer; then printf '\n'; return 1; fi
    case "$answer" in [Yy]|[Yy][Ee][Ss]) return 0 ;; *) return 1 ;; esac
}

offer_start() {
    if [ "$(git rev-parse --is-inside-work-tree 2>/dev/null)" != true ]; then
        if ! command -v git >/dev/null 2>&1; then
            printf '\nInstall Git, then in your repository run\n'
        else
            printf '\nNext, in your Git repository run\n'
        fi
    # In curl | sh, stdin carries the script. Read the answer from the terminal.
    elif [ -t 1 ] && [ -z "${CI:-}" ] && confirm_start 2>/dev/null </dev/tty; then
        "$1" track </dev/tty
        "$1" start </dev/tty
        return
    else
        printf '\nTo start later, run in this repository\n'
    fi
    command_line 'substate track'
    command_line 'substate start'
}

main() {
    skills=no
    login=no
    version_only=no
    sums_only=no
    for option in "$@"; do
        case "$option" in
            --skills) skills=yes ;;
            --login) login=yes ;;
            --print-version) version_only=yes ;;
            --fetch-sums) sums_only=yes ;;
            --help) echo 'Usage: sh install.sh [--skills] [--login]'; return ;;
            *) fail "Unknown option $option" ;;
        esac
    done
    case "$(uname -sm)" in
        'Darwin arm64') platform=darwin-arm64 ;;
        'Linux x86_64') platform=linux-x86_64 ;;
        *) fail 'Use macOS on Apple Silicon or Linux on x86-64.' ;;
    esac
    dir=${SUBSTATE_INSTALL_DIR:-"$HOME/.local/bin"}
    case "$dir" in /*) ;; *) fail 'Choose an absolute SUBSTATE_INSTALL_DIR.' ;; esac
    dest=$dir/substate
    if [ -L "$dest" ] || { [ -e "$dest" ] && [ ! -f "$dest" ]; }; then
        fail "Refusing to replace $dest. Update it with its package manager."
    fi
    mkdir -p "$dir"
    tmp=$(mktemp -d "$dir/.substate.XXXXXXXX")
    trap 'rm -rf "${tmp:?}"' EXIT
    trap 'exit 1' HUP INT TERM
    releases=https://github.com/substate-dev/substate-client/releases
    version=${SUBSTATE_VERSION:-}
    if [ -z "$version" ]; then
        fetch "$releases/latest/download/VERSION" "$tmp/version"
        version=$(cat "$tmp/version")
    fi
    case "$version" in ''|*[!0-9.]*) fail 'Invalid release version.' ;; esac
    printf '%s\n' "$version" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || fail 'Use a version such as 0.1.0.'
    if [ "$version_only" = yes ]; then
        printf '%s\n' "$version"
        return
    fi
    # substate update checks the signature itself, then passes the file back.
    if [ "$sums_only" = yes ]; then
        fetch "$releases/download/v$version/SHA256SUMS" "$dir/SHA256SUMS"
        fetch "$releases/download/v$version/SHA256SUMS.sig" "$dir/SHA256SUMS.sig"
        return
    fi
    name=substate-client-$version-$platform.tar.gz
    sums=${SUBSTATE_RELEASE_SUMS:-}
    if [ -z "$sums" ]; then
        sums=$tmp/SHA256SUMS
        fetch "$releases/download/v$version/SHA256SUMS" "$sums"
        [ "$platform" = darwin-arm64 ] || authenticate "$sums"
    fi
    expected=$(awk -v name="$name" '$2 == name { print $1 }' "$sums")
    fetch "$releases/download/v$version/$name" "$tmp/$name"
    actual=$(cd "$tmp" && checksum "$name" | cut -d ' ' -f 1)
    [ -n "$expected" ] && [ "$actual" = "$expected" ] || fail 'Archive checksum mismatch.'
    tar -xzf "$tmp/$name" -C "$tmp" substate/bin/substate
    file=$tmp/substate/bin/substate
    [ -f "$file" ] && [ ! -L "$file" ] || fail 'Missing executable.'
    chmod 755 "$file"
    if [ "$platform" = darwin-arm64 ]; then
        /usr/bin/codesign --verify --strict -R='anchor apple generic and identifier "dev.substate.cli" and certificate leaf[subject.OU] = "7754LSCV7X"' "$file"
    fi
    [ "$("$file" --version)" = "substate $version" ] || fail 'Client version mismatch.'
    if [ -f "$dest" ]; then
        if ! cmp -s "$file" "$dest"; then
            # Preserve the running binary and active listeners until the user switches.
            if [ -e "$dest.next" ] || [ -L "$dest.next" ]; then fail "Check $dest.next before retrying."; fi
            ln "$file" "$dest.next"
            printf 'Staged Substate %s at %s.next. Your current client is still active.\n' "$version" "$dest"
            echo 'Follow https://github.com/substate-dev/substate-client/blob/main/INSTALL.md#upgrade-or-roll-back before using new options.'
            return
        fi
    else
        ln "$file" "$dest"
    fi
    printf '%sSubstate %s is installed%s at %s\n' "$green" "$version" "$plain" "$dest"
    case ":${PATH:-}:" in
        *:"$dir":*) ;;
        *)
            if [ "$dir" = "${HOME:-}/.local/bin" ]; then
                printf '\nYour shell does not find it yet. Add this to its profile\n'
                command_line 'export PATH="$HOME/.local/bin:$PATH"'
            else
                printf '\nAdd %s to your PATH.\n' "$dir"
            fi ;;
    esac
    if [ "$skills" = yes ]; then "$dest" skills install; fi
    if [ "$login" = yes ]; then "$dest" login
    elif [ "$skills" = no ]; then offer_start "$dest"
    else echo 'In a Git worktree, run substate login to connect your account.'; fi
}

main "$@"
