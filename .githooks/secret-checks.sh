#!/bin/sh
scan_secrets() {
    scanner=$(git config --local --path --get squo.gitleaksPath || printf '%s\n' gitleaks)
    if ! command -v "$scanner" >/dev/null 2>&1; then
        echo 'Install Gitleaks or set squo.gitleaksPath before committing or pushing.' >&2
        exit 1
    fi
    "$scanner" git --redact=100 --no-banner "$@"
}
