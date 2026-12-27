#!/usr/bin/env bash
# Writes Numero's launcher entry for an install: the asset in
# crates/numero-app/assets/linux, with the lines an install changes.
#
#   desktop-entry.sh <source .desktop> <destination .desktop> [program]
#
# `program` is what Exec starts; it defaults to the bare name, found on PATH.
# Nix passes the store path, so the entry works whatever PATH the launcher has.
# Exec quoting comes first, then the backslashes are escaped for the entry's
# string value. Percent signs in the program name are literal.
#
# The destination's file name is the app id, dev.soldunov.numero: the
# GlobalShortcuts portal and the compositor find the entry by it. The asset
# keeps its short name; the installs rename it and patch Exec with `%U`.
set -euo pipefail

source=${1:?usage: desktop-entry.sh <source> <destination> [program]}
destination=${2:?usage: desktop-entry.sh <source> <destination> [program]}
program=${3:-numero-app}

case $program in
*$'\n'* | *$'\r'*) printf 'desktop-entry: program path contains a line break\n' >&2; exit 1 ;;
esac
program=${program//\\/\\\\}
program=${program//\"/\\\"}
program=${program//\`/\\\`}
program=${program//\$/\\\$}
program=${program//%/%%}
program=${program//\\/\\\\}

mkdir -p "$(dirname "$destination")"
{
    while IFS= read -r line; do
        case $line in
        Exec=*) printf 'Exec="%s" %%U\n' "$program" ;;
        *) printf '%s\n' "$line" ;;
        esac
    done <"$source"
} >"$destination"
chmod 644 "$destination"
