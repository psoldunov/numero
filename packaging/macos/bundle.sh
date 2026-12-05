#!/usr/bin/env bash
# Builds target/bundle/Numero.app from a release build of numero-app and
# signs it ad hoc. `just bundle` runs it.
#
# Runs on macOS, in the dev shell or with cargo on PATH. It builds for the Mac
# it runs on, arm64 on Apple silicon.
#
# The bundle:
#   Contents/Info.plist              packaging/macos/Info.plist
#   Contents/MacOS/numero-app        the app, CFBundleExecutable
#   Contents/Resources/numero.icns   crates/numero-app/assets/app-icon
#
# The signature is ad hoc: the app runs on this Mac, but Gatekeeper refuses it
# on another until it is signed with a Developer ID and notarized.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
here="$root/packaging/macos"
app="$root/target/bundle/Numero.app"
target="$root/target"
icns="$root/crates/numero-app/assets/app-icon/numero.icns"

# Prints the supplied message to stderr with a bundle prefix and exits 1.
fail() {
    echo "bundle: $*" >&2
    exit 1
}

# Exits with an error unless the host is macOS and Cargo and the icon exist.
check_host() {
    [ "$(uname -s)" = Darwin ] || fail "the Mac app builds on macOS only"
    command -v cargo >/dev/null || fail "no cargo; run this inside the dev shell"
    [ -f "$icns" ] || fail "no icon at $icns"
}

# Prints the workspace package version from Cargo.toml, or prints nothing
# if the field is absent. Propagates an awk read error.
workspace_version() {
    awk '
        /^\[/ { in_package = ($0 == "[workspace.package]") }
        in_package && /^version[[:space:]]*=/ {
            gsub(/^[^"]*"|"[^"]*$/, "")
            print
            exit
        }
    ' "$root/Cargo.toml"
}

# Assembles the bundle from the executable argument, icon and versioned plist.
# Exits if the version is missing or any assembly step fails.
make_app() {
    local version
    version=$(workspace_version)
    [ -n "$version" ] || fail "no workspace version in Cargo.toml"

    rm -rf "$app"
    mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
    sed "s|@version@|$version|g" "$here/Info.plist" >"$app/Contents/Info.plist"
    plutil -lint -s "$app/Contents/Info.plist"
    printf 'APPL????' >"$app/Contents/PkgInfo"
    cp "$1" "$app/Contents/MacOS/numero-app"
    cp "$icns" "$app/Contents/Resources/numero.icns"
}

# Inspects the bundled binary and exits with an error naming any libraries
# it loads from /nix/store.
check_app() {
    if otool -L "$app/Contents/MacOS/numero-app" | grep -q /nix/store; then
        fail "numero-app links a library from /nix/store: $(otool -L "$app/Contents/MacOS/numero-app" | grep /nix/store)"
    fi
}

# Signs the bundle ad hoc, verifies it, and exits if either command fails.
sign_app() {
    codesign --force --deep -s - "$app"
    codesign --verify --deep --strict "$app"
}

# Builds, assembles and signs the app, then prints its path and size.
# Exits if any build or packaging step fails.
main() {
    local host
    check_host
    host=$(rustc -vV | sed -n 's/^host: //p')
    cargo build --manifest-path "$root/Cargo.toml" --target-dir "$target" --target "$host" --release --locked -p numero-app
    make_app "$target/$host/release/numero-app"
    check_app
    sign_app
    echo "bundle: built $app ($(du -sh "$app" | cut -f1)), signed ad hoc"
}

main "$@"
