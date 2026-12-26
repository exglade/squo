#!/bin/sh
# Sourced by both Git hooks. Keep identifiers and matching content out of logs.
load_secret_checks() {
    scanner=$(git config --local --path --get squo.gitleaksPath || printf '%s\n' gitleaks)
    if ! command -v "$scanner" >/dev/null 2>&1; then
        echo 'Install Gitleaks or set squo.gitleaksPath before committing or pushing.' >&2
        exit 1
    fi
    private_markers=$(git config --local --get-all squo.privateMarker || true)
}

check_private_markers() {
    [ -n "$private_markers" ] || return 0
    if [ "$1" = --cached ]; then
        paths=$(git -c core.quotePath=false ls-files --cached)
        source_name='the index'
    else
        paths=$(git -c core.quotePath=false ls-tree -r --name-only "$1")
        source_name=$1
    fi
    while IFS= read -r marker; do
        [ -n "$marker" ] || continue
        if printf '%s\n' "$paths" | grep -Fiqw -- "$marker"; then
            printf 'Private identifier in a filename in %s.\n' "$source_name" >&2
            exit 1
        fi
        if git grep -FIiqw -e "$marker" "$1" --; then
            printf 'Private identifier in tracked text in %s.\n' "$source_name" >&2
            exit 1
        else
            status=$?
            [ "$status" -eq 1 ] || exit "$status"
        fi
    done <<EOF
$private_markers
EOF
}
