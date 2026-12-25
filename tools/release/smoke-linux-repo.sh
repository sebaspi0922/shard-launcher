#!/usr/bin/env bash
# Tests a built repository (linux-repo.sh) on clean systems (docker), before it is published. It is
# served as it is, at its real address: only the systems of the test see that server, over HTTPS
# with a certificate made here. On each one, with sample data in the home folder of a normal user:
#   - the repository is added with the commands of the guide, and Shard installed from it;
#   - the usual update of the system brings the new version, and the app opens (SMOKE_SHOTS);
#   - it goes back to the previous version and stays there while it is held;
#   - a changed signature, index or package, or someone else's key, is refused;
#   - removing it leaves nothing, and the home folder is as it was after each step.
# SMOKE_BEFORE=<folder> is the repository as it was before the new version. Without it, the
# previous version is installed from the same one; if there is only one, those steps are skipped.
# SMOKE_ADDS=<folder> has the .deb and .rpm of the previous version, made with SHARD_ADD_REPO=on: the
# first of them is installed from its file and it is the one that adds the repository.
# Usage: smoke-linux-repo.sh <folder of the repository> [image...]
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
site=$(realpath "${1:?folder of the repository}")
before=$(realpath "${SMOKE_BEFORE:-$site}")
shift
[[ $# -gt 0 ]] || set -- debian:13 ubuntu:24.04 ubuntu:26.04 fedora:44 fedora:45
# shellcheck source=smoke-box.sh
source "$here/smoke-box.sh"

url=$(sed -n 's|^URIs: \(https://.*\)/apt$|\1|p' "$site/shard-launcher.sources")
host=${url#https://}
host=${host%%/*}
folder=${url#"https://$host"}
# The newest version for the system of the test, or the one before with `2`. They can be different
# for apt and dnf: a release may have only one of the two packages.
newest() {
    if [[ $family == apt ]]; then
        sed -n 's/^Version: //p' "$1/apt/dists/stable/main/binary-amd64/Packages"
    else
        find "$1/rpm/stable" -name '*.rpm' | sed 's|.*/shard-launcher-\(.*\)-1\.x86_64\.rpm$|\1|'
    fi | sort -V | tail -n "${2:-1}" | head -n 1
}

# The server.
net=shard-repo-$$
server=
stop() {
    [[ -n "$box" ]] && docker rm -f "$box" > /dev/null 2>&1
    [[ -n "$server" ]] && docker rm -f "$server" > /dev/null 2>&1
    docker network rm "$net" > /dev/null 2>&1
    box=
    cleanup
}
trap stop EXIT
mkdir -p "$work/server/www"
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=$host" -addext "subjectAltName=DNS:$host" \
    -keyout "$work/server/key.pem" -out "$work/server/cert.pem" 2> /dev/null
cat > "$work/server/serve.py" <<'PY'
import functools, http.server, ssl
# 1.1 keeps the connection open: apt discards what comes from one that is closed without a goodbye.
http.server.SimpleHTTPRequestHandler.protocol_version = "HTTP/1.1"
handler = functools.partial(http.server.SimpleHTTPRequestHandler, directory="/server/www")
httpd = http.server.ThreadingHTTPServer(("", 443), handler)
context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
context.load_cert_chain("/server/cert.pem", "/server/key.pem")
httpd.socket = context.wrap_socket(httpd.socket, server_side=True)
httpd.serve_forever()
PY
docker network create "$net" > /dev/null
server=$(docker run -d --network "$net" --network-alias "$host" -v "$work/server:/server:ro" \
    python:3-alpine python /server/serve.py)
served="$work/server/www$folder"
serve() { rm -rf "$served"; mkdir -p "$(dirname "$served")"; cp -r "$1" "$served"; }

# Forgets what the system knows of our repository, so that it asks for everything again.
forget() {
    if [[ $family == apt ]]; then
        root sh -c "rm -f /var/lib/apt/lists/${host}_* /var/cache/apt/archives/shard-launcher*"
    else
        root sh -c 'rm -rf /var/cache/libdnf5/shard-launcher-*'
    fi
}
# What people run every day, with the packages of the whole system.
update_system() {
    if [[ $family == apt ]]; then pm update; pm upgrade; else pm upgrade --refresh; fi
}
# Usage: refused <what was changed> <what the system has to say> [options of dnf]
refused() {
    forget
    if [[ $family == apt ]]; then try_pm update || true; cp "$work/pm.log" "$work/update.log"; else : > "$work/update.log"; fi
    if try_pm install "${@:3}" shard-launcher; then fail "accepted $1"; fi
    cat "$work/pm.log" >> "$work/update.log"
    grep -qiE "$2" "$work/update.log" || { cat "$work/update.log" >&2; fail "did not refuse $1 for that reason"; }
    if installed > /dev/null 2>&1; then fail "installed $1"; fi
    echo "refused: $1"
    serve "$site"
}
# Changes one byte of a file, whatever it was. Usage: damage <file> <position>
damage() {
    local byte
    byte=$(od -An -tu1 -j "$2" -N 1 "$1")
    # shellcheck disable=SC2059
    printf "\\x$(printf %x $((byte ^ 1)))" | dd of="$1" bs=1 seek="$2" conv=notrunc status=none
}
# Someone else's key, to sign with it.
export GNUPGHOME="$work/other"
mkdir -m 700 "$GNUPGHOME"
gpg --batch --quiet --passphrase '' --quick-generate-key 'Someone else <else@example.invalid>' rsa3072 sign never 2> /dev/null

# The commands of the guide.
add_repo() {
    if [[ $family == apt ]]; then
        root wget -qO /etc/apt/sources.list.d/shard-launcher.sources "$url/shard-launcher.sources"
    else
        root curl -fsSLo /etc/pki/rpm-gpg/RPM-GPG-KEY-shard-launcher "$url/shard-launcher.asc"
        root curl -fsSLo /etc/yum.repos.d/shard-launcher.repo "$url/shard-launcher.repo"
    fi
}

mkdir "$work/adds"
[[ -z "${SMOKE_ADDS-}" ]] || cp "$SMOKE_ADDS"/* "$work/adds"

for image in "$@"; do
    open_box "$image" --network "$net" -v "$work/adds:/adds:ro"
    new=$(newest "$site")
    if [[ $before != "$site" ]]; then old=$(newest "$before"); else old=$(newest "$site" 2); fi
    serve "$before"
    if [[ $family == apt ]]; then
        pm update
        pm install ca-certificates wget
        docker cp -q "$work/server/cert.pem" "$box:/usr/local/share/ca-certificates/test.crt"
        root update-ca-certificates > /dev/null 2>&1
        kind=deb source=/etc/apt/sources.list.d/shard-launcher.sources
    else
        docker cp -q "$work/server/cert.pem" "$box:/etc/pki/ca-trust/source/anchors/test.pem"
        root update-ca-trust
        kind=rpm source=/etc/yum.repos.d/shard-launcher.repo
    fi
    if [[ -z "${SMOKE_ADDS-}" ]]; then
        add_repo
        [[ $family == dnf ]] || pm update
    fi

    if [[ $old != "$new" ]]; then
        if [[ -n "${SMOKE_ADDS-}" ]]; then
            pm install "/adds/Shard-${old/\~/-}-linux-x86_64.$kind"
            root cat "$source" | cmp - "$site/${source##*/}" || fail "the package adds another repository"
        elif [[ $before != "$site" ]]; then
            pm install shard-launcher
        elif [[ $family == apt ]]; then
            # After a change of key, the older version brings the file as it was before.
            pm install -o Dpkg::Options::=--force-confold "shard-launcher=$old"
        else
            pm install "shard-launcher-$old"
        fi
        [[ $(installed) == "$old" ]] || fail "$old is not installed"
        seed
        serve "$site"
        update_system
        [[ $(installed) == "$new" ]] || { cat "$work/pm.log" >&2; fail "the update did not bring $new"; }
        same_home "updating"
    else
        pm install shard-launcher
        seed
    fi
    [[ $(user shard --version) == "shard ${new/\~/-}" ]] || fail "shard is not $new"
    open_app "$new"
    close_app

    if [[ $old != "$new" ]]; then
        home
        if [[ $family == apt ]]; then
            pm install --allow-downgrades "shard-launcher=$old"
            root apt-mark hold shard-launcher > /dev/null
        else
            pm downgrade "shard-launcher-$old"
            root dnf -y versionlock add shard-launcher > /dev/null 2>&1
        fi
        update_system
        [[ $(installed) == "$old" ]] || fail "it did not go back to $old and stay there"
        same_home "going back"
        [[ $(user shard --version) == "shard ${old/\~/-}" ]] || fail "shard is not $old"
        open_app "back-to-$old"
        close_app
        if [[ $family == apt ]]; then
            root apt-mark unhold shard-launcher > /dev/null
        else
            root dnf -y versionlock delete shard-launcher > /dev/null 2>&1
        fi
    fi

    home
    files=$(package_files)
    if [[ $family == apt ]]; then pm purge shard-launcher; else pm remove shard-launcher; fi
    same_home "removing"
    no_trace "$files" "removing"

    # If the packages set up the repository, removing Shard took it away.
    add_repo
    if [[ $family == apt ]]; then
        release="$served/apt/dists/stable/InRelease"
        index="$served/apt/dists/stable/main/binary-amd64"
        sed -i 's/^Date: .*/Date: Tue, 01 Dec 2026 00:00:00 UTC/' "$release"
        refused "a changed InRelease" 'BADSIG|bad signature|not signed|verification failed'
        gpg --batch --yes --quiet --output "$work/Release" --decrypt "$release" 2> /dev/null || true
        gpg --batch --yes --quiet --clearsign --output "$release" "$work/Release"
        refused "an InRelease signed by someone else" 'NO_PUBKEY|missing key|not signed|verification failed'
        find "$index" -type f -name '[0-9a-f]*' -exec sh -c 'zcat -f "$1" | sed "s/^Depends: /Depends: bash, /" > "$1.x"; mv "$1.x" "$1"' _ {} \;
        rm "$index"/Packages*
        refused "a changed list of packages" 'unexpected size|hash sum mismatch'
        damage "$served/apt/pool/shard-launcher_${new}_amd64.deb" 100000
        refused "a changed .deb" 'hash sum mismatch'
    else
        repo="$served/rpm/stable"
        check=--setopt=shard-launcher.repo_gpgcheck=1
        sed -i 's/<revision>/<revision>1/' "$repo/repodata/repomd.xml"
        refused "a changed repomd.xml" 'signature|GPG|PGP' "$check"
        gpg --batch --yes --quiet --armor --detach-sign "$repo/repodata/repomd.xml"
        refused "a repomd.xml signed by someone else" 'signature|GPG|PGP' "$check"
        damage "$(echo "$repo"/repodata/*-primary.xml*)" 200
        refused "a changed list of packages" 'checksum'
        damage "$repo/shard-launcher-$new-1.x86_64.rpm" 100000
        refused "a changed .rpm" 'checksum'
    fi
    # Nothing but the change was in the way.
    forget
    [[ $family == dnf ]] || pm update
    pm install shard-launcher
    if [[ $family == apt ]]; then pm purge shard-launcher; else pm remove shard-launcher; fi
    root rm -f "$source" /etc/pki/rpm-gpg/RPM-GPG-KEY-shard-launcher
    same_home "the changed repositories"
    echo "$image, $(glibc): OK"
done
echo "smoke-linux-repo: OK"
