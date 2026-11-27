#!/usr/bin/env bash
# Raises the patch number of the app version by one (0.1.4 -> 0.1.5) everywhere it is written down:
# Cargo.toml ([workspace.package]; every crate, both apps and all packages take it from there), the
# workspace crates in Cargo.lock, and the release in the Linux AppStream metadata (with today's date).
#   scripts/bump-version.sh           bumps the working tree (deploy.sh; deploy.ps1 has its own copy)
#   scripts/bump-version.sh --staged  bumps the staged files and the working tree, unless the commit
#                                     already raises the version over HEAD's (.githooks/pre-commit)
# Prints the new version.
set -euo pipefail
cd "$(dirname "$0")/.."

FILES=(Cargo.toml Cargo.lock packaging/linux/com.ceofraud.nzbsweeper.metainfo.xml)

# Only up to the closing quote: a Windows checkout has CRLF line endings.
version_of() { sed -n 's/^version = "\([^"]*\)".*/\1/p' | head -1; }
next_version() { echo "${1%.*}.$(( ${1##*.} + 1 ))"; }

# Copies a file's content from stdin to stdout with version $2 in place of $1; $3 names the file.
# Only the version text changes, so CRLF line endings stay as they are (BINMODE: Git Bash's awk would
# drop the \r otherwise; other awks ignore it).
rewrite() {
    awk -v BINMODE=3 -v old="$1" -v new="$2" -v file="$3" -v today="$(date +%Y-%m-%d)" '
        file == "Cargo.toml" && !done && index($0, "version = \"" old "\"") == 1 { sub(/"[^"]*"/, "\"" new "\""); done = 1 }
        file == "Cargo.lock" && /^name = "sweeper-/ { member = 1; print; next }
        file == "Cargo.lock" && member && index($0, "version = \"" old "\"") == 1 { sub(/"[^"]*"/, "\"" new "\"") }
        file == "Cargo.lock" { member = 0 }
        file ~ /metainfo/ && !done && /<release version="/ { sub(/version="[^"]*"/, "version=\"" new "\""); sub(/date="[^"]*"/, "date=\"" today "\""); done = 1 }
        { print }'
}

update_working_tree() { # old new
    local f tmp
    for f in "${FILES[@]}"; do
        tmp="$(mktemp)"
        rewrite "$1" "$2" "$f" < "$f" > "$tmp"
        cat "$tmp" > "$f"
        rm -f "$tmp"
    done
}

working="$(version_of < Cargo.toml)"
[[ "$working" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || { echo "bump-version: no x.y.z version in Cargo.toml" >&2; exit 1; }

if [[ "${1:-}" != --staged ]]; then
    new="$(next_version "$working")"
    update_working_tree "$working" "$new"
    echo "$new"
    exit 0
fi

head="$(git show HEAD:Cargo.toml 2>/dev/null | version_of || true)"
staged="$(git show :Cargo.toml | version_of)"
if [[ -z "$head" || "$staged" != "$head" ]]; then
    echo "$staged" # the first commit, or the version was already raised and staged
    exit 0
fi
# A deploy since the last commit already raised the working tree's version: commit that one.
if [[ "$working" != "$head" ]]; then new="$working"; else new="$(next_version "$head")"; fi

# Only the version lines go into the index, not other unstaged edits of these files.
for f in "${FILES[@]}"; do
    mode="$(git ls-files -s -- "$f" | cut -d' ' -f1)"
    blob="$(git show ":$f" | rewrite "$head" "$new" "$f" | git hash-object -w --stdin)"
    git update-index --cacheinfo "$mode,$blob,$f"
done
[[ "$working" == "$new" ]] || update_working_tree "$working" "$new"
echo "$new"
