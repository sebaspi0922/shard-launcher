#!/usr/bin/env bash
# Installs Horizon from its real public release with the `shard` CLI, in a throwaway data
# folder, and checks that `engines status` sees it. The install runs the real `horizon-client
# --launch-api`: no account and no window. Runs on Linux bash, macOS 3.2 and Windows Git Bash.
# Only network errors are retried. If the newest nightly has no package for this system, Shard
# installs the newest one that does, and so does this; if no release has it, this fails like any
# other error (`version_not_found`): Shard offers Horizon on the three.
# Usage: smoke-horizon.sh <shard executable>
#        GH_TOKEN (optional) is only used if GitHub's anonymous API quota is spent.
set -euo pipefail
bin=${1:?path to the executable}
work=$(mktemp -d)
server=
trap '[[ -z "$server" ]] || kill "$server" 2>/dev/null || true; rm -rf "$work" || true' EXIT
mkdir "$work/www" "$work/data"
# Native path for shard.exe in Git Bash.
data=$work/data
if command -v cygpath > /dev/null; then data=$(cygpath -m "$data"); fi
cli() { "$bin" --json --data-dir "$data" "$@"; }
failed_with() { jq -e "$1" "$work/install.json" > /dev/null; }

# GitHub also answers 403 to a client it rejects, and that must fail. Asking for the quota does
# not spend it.
quota_spent() {
    curl --silent --show-error --fail --retry 3 https://api.github.com/rate_limit |
        jq -e '.resources.core.remaining == 0' > /dev/null
}

# The quota is per IP and hosted runners share theirs: the same live list, asked for with the
# token, is served from here. The CLI still downloads the package and checks its signature.
list_with_token() {
    local port=8767 py
    printf 'header = "Authorization: Bearer %s"\n' "$GH_TOKEN" |
        curl --silent --show-error --fail --location --retry 3 --config - \
            --output "$work/www/releases" \
            "https://api.github.com/repos/horizon-rust/horizon/releases?per_page=100"
    py=$(command -v python3 || command -v python)
    "$py" -m http.server "$port" --bind 127.0.0.1 --directory "$work/www" > "$work/http.log" 2>&1 &
    server=$!
    echo "{\"horizon_releases_url\": \"http://127.0.0.1:$port/releases\"}" > "$work/data/settings.json"
}

for attempt in 1 2 3; do
    status=0
    cli engines install horizon > "$work/install.json" || status=$?
    cat "$work/install.json"
    [[ "$status" != 0 ]] || break
    if [[ -n "${GH_TOKEN:-}" && -z "$server" ]] &&
        failed_with '.error == "http_status" and (.cause | IN("forbidden", "rate_limited"))
            and (.message | contains("api.github.com"))' && quota_spent; then
        echo "GitHub's anonymous API quota is spent: listing the releases with the token" >&2
        list_with_token
    elif ! failed_with '.error == "network"
            or (.error == "http_status" and (.cause | IN("server_error", "rate_limited")))'; then
        echo "engines install horizon exited with $status" >&2
        exit 1
    fi
    if [[ "$attempt" == 3 ]]; then
        echo "engines install horizon: no network after $attempt attempts" >&2
        exit 1
    fi
    sleep $((attempt * 20))
done

cli engines status --edition horizon > "$work/status.json"
cat "$work/status.json"
jq -e --slurpfile installed "$work/install.json" \
    '$installed[0].tag as $tag | length == 1 and .[0].id == "horizon"
        and .[0].detected.version == $tag and .[0].builds == [$tag]' \
    "$work/status.json" > /dev/null || {
    echo "engines status does not list the build that was just installed" >&2
    exit 1
}
echo "Horizon $(jq -r .tag "$work/install.json" | tr -d '\r') installed from its release: OK"
