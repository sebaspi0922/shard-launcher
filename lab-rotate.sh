#!/usr/bin/env bash
# LAB: change of key, carried by the packages. A signs; then A signs packages that bring A+B; then B
# signs. Whoever updates in between never touches a key. Also: turning it off, deleting it, purge.
# Usage: rotate.sh <bins 0.2.1> <bins 0.2.2> <image>
set -euo pipefail
here=$PWD
tar_old=$(realpath "$1") tar_new=$(realpath "$2") img=$3
mkdir rot && cd rot
key() { mkdir -m 700 "$1"; GNUPGHOME=$PWD/$1 gpg --batch --quiet --passphrase '' --quick-generate-key "Key $1 <$1@example.invalid>" rsa4096 sign never; GNUPGHOME=$PWD/$1 gpg --armor --export > "$1.asc"; }
key A; key B; cat A.asc B.asc > AB.asc
# The number of the package goes on its own; the programs inside say 0.2.1 or 0.2.2.
pack() { # <version> <public key> <bins>
    (cd "$here"; rm -rf target; tar -xf "$3"; export SHARD_ADD_REPO=on SHARD_VERSION=$1 SHARD_REPO_KEY=$here/rot/$2
     bash tools/release/deb.sh; bash tools/release/rpm.sh) > "pack-$1.log" 2>&1 || { cat "pack-$1.log"; exit 1; }
}
pack 0.2.1 A.asc "$tar_old"; pack 0.2.2 AB.asc "$tar_new"; pack 0.2.3 AB.asc "$tar_new"
mkdir p1 p2 p3; cp ../dist/*-0.2.1-*.{deb,rpm} p1; cp p1/* ../dist/*-0.2.2-*.{deb,rpm} p2; cp p2/* ../dist/*-0.2.3-*.{deb,rpm} p3
build() { GNUPGHOME=$PWD/$1 SHARD_REPO_KEY=$PWD/$2 bash ../tools/release/linux-repo.sh "$3" "$4" > "$4.log" 2>&1 || { cat "$4.log"; exit 1; }; }
build A A.asc p1 s1; build A AB.asc p2 s2; build B AB.asc p3 s3
source ../tools/release/smoke-box.sh
host=packages.shardlauncher.com net=rot-$$ server=
stop() { docker rm -f $box $server > /dev/null 2>&1; docker network rm $net > /dev/null 2>&1; box=; cleanup; }
trap stop EXIT
mkdir -p "$work/server"
openssl req -x509 -newkey rsa:2048 -nodes -days 2 -subj "/CN=$host" -addext "subjectAltName=DNS:$host" -keyout "$work/server/key.pem" -out "$work/server/cert.pem" 2> /dev/null
sed -n "/^cat > .*serve.py/,/^PY$/p" ../tools/release/smoke-linux-repo.sh | sed '1d;$d' > "$work/server/serve.py"
docker network create $net > /dev/null
server=$(docker run -d --network $net --network-alias $host -v "$work/server:/server:ro" python:3-alpine python /server/serve.py)
docker exec -d "$server" python -m http.server 80 -d /server/www
serve() { rm -rf "$work/server/www"; cp -r "$1" "$work/server/www"; }
serve s1
open_box "$img" --network $net -v "$PWD:/rot:ro"
if [[ $family == apt ]]; then
    pm update; pm install ca-certificates
    docker cp -q "$work/server/cert.pem" "$box:/usr/local/share/ca-certificates/test.crt"; root update-ca-certificates > /dev/null 2>&1
    kind=deb source=/etc/apt/sources.list.d/shard-launcher.sources
    up() { pm update; pm upgrade; }
else
    docker cp -q "$work/server/cert.pem" "$box:/etc/pki/ca-trust/source/anchors/test.pem"; root update-ca-trust
    kind=rpm source=/etc/yum.repos.d/shard-launcher.repo
    up() { pm upgrade --refresh; }
fi
is() { [[ $(installed) == "$1" ]] || { cat "$work/pm.log"; fail "$2: $(installed), expected $1"; }; echo "$image: $2: OK"; }
pm install "/rot/p1/Shard-0.2.1-linux-x86_64.$kind"; is 0.2.1 "from the file"
[[ $family == apt ]] || { pm install --refresh shard-launcher; pm reinstall shard-launcher; }
serve s2; up; is 0.2.2 "signed by A, brings A+B"
serve s3; up; is 0.2.3 "signed by B"
[[ $family == apt ]] || root rpm -q gpg-pubkey --qf '%{version} %{summary}\n' || true

# What the app says: with the repository, and with it turned off.
notice() { # <expected text> <name of the screenshot>
    printf '{"schema":1,"version":"9.0.0","files":{"linux-x86_64-%s":{"url":"https://example.invalid/Shard-9.0.0-linux-x86_64.%s","size":1,"sha256":"00","signature":"x"}}}' $kind $kind > "$work/server/www/latest.json"
    docker exec -u ana -e HOME=/home/ana -e SHARD_UPDATE_URL=http://$host/latest.json "$box" shard update | tee "$work/notice"
    grep -qF "$1" "$work/notice" || fail "shard update does not say: $1"
    docker exec -u ana -e HOME=/home/ana -e DISPLAY=":$n" -e SHARD_TRAY=0 -e SHARD_UPDATE_URL=http://$host/latest.json "$box" sh -c 'timeout 40 shard-ui' > "$work/ui.log" 2>&1 &
    sleep 32; mkdir -p shots; import -display ":$n" -window root "shots/${image//[:\/]/-}-$2.png"; wait $! || true
}
if [[ $family == apt ]]; then
    with="sudo apt update && sudo apt install shard-launcher"
    without="sudo apt install ./Shard-9.0.0-linux-x86_64.deb"
    off="Enabled: no"
else
    with="sudo dnf upgrade --refresh shard-launcher"
    without="sudo dnf install ./Shard-9.0.0-linux-x86_64.rpm"
    off="enabled=0"
fi
user shard-ui --seed /home/ana/.local/share/shard
notice "$with" repository
root cp $source /root/kept; root sh -c "sed -i 's/^enabled=1/enabled=0/' $source; [ $family = dnf ] || echo '$off' >> $source"
notice "$without" turned-off
root sh -c "cat /root/kept > $source"

# Turned off by the person: it stays off after an update of the package from a file.
if [[ $family == apt ]]; then
    root sh -c "echo 'Enabled: no' >> $source"
    pm install --allow-downgrades "/rot/p2/Shard-0.2.2-linux-x86_64.deb"
    root grep -q '^Enabled: no' $source || fail "it was turned on again"
    up; is 0.2.2 "turned off, no updates"
    root sed -i '/^Enabled/d' $source; root cat $source | cmp - s3/shard-launcher.sources || fail "it is not the same file"
    root rm $source
    pm install "/rot/p3/Shard-0.2.3-linux-x86_64.deb"
    ! root test -e $source || fail "a deleted file came back"
    echo "$image: deleted, it does not come back: OK"
    pm remove shard-launcher; pm install "/rot/p3/Shard-0.2.3-linux-x86_64.deb"; pm purge shard-launcher
    ! root test -e $source || fail "purge left the source"
    # Someone who set it up by hand with the same file: no question, and purge takes it away.
    docker cp -q s3/shard-launcher.sources "$box:$source"; root chown root:root $source
    pm install "/rot/p3/Shard-0.2.3-linux-x86_64.deb"; pm remove shard-launcher
    root test -e $source || fail "remove deleted the source"
    pm update; pm purge shard-launcher
    ! root test -e $source || fail "purge left the source that was there before"
else
    root sed -i 's/^enabled=1/enabled=0/' $source
    pm downgrade "/rot/p2/Shard-0.2.2-linux-x86_64.rpm"
    root grep -q '^enabled=0' $source || fail "it was turned on again"
    up; is 0.2.2 "turned off, no updates"
    root sed -i 's/^enabled=0/enabled=1/' $source
    pm remove shard-launcher
    ! root test -e $source || fail "removing left the .repo"
fi
echo "$image: source file, on, off and removed: OK"
