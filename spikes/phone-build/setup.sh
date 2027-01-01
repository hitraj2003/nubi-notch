#!/usr/bin/env bash
# Puts Swift, xtool and the USB tools into Ubuntu 24.04 on WSL. Run as root, after the Windows restart:
#   wsl -d Ubuntu-24.04 -u root -- bash /mnt/c/Fig/projects/Nubi/versions/G/spikes/phone-build/setup.sh
# Files already in target/helpers/phone-downloads are used; anything missing is downloaded.
# The Apple sign-in ("xtool setup") is not here: the owner types it.
set -euo pipefail
V=6.4.4
U=https://download.swift.org/swift-$V-release/ubuntu2404/swift-$V-RELEASE/swift-$V-RELEASE-ubuntu24.04.tar.gz
X=https://github.com/xtool-org/xtool/releases/download/1.27.0/xtool-x86_64.AppImage
XSUM=7cab2f13ae19225909b64b3a82db4018f360ce54dd75f59de6865e64ea025ef3
HAVE=$(cd "$(dirname "$0")/../.." && pwd)/target/helpers/phone-downloads
D=$(mktemp -d); trap 'rm -rf "$D"' EXIT

get() { if [ -s "$HAVE/$2" ]; then cp "$HAVE/$2" "$D/$2"; else curl -fsSL --retry 3 "$1" -o "$D/$2"; fi; }

# These do not depend on each other. Every one must succeed.
pids=()
( export DEBIAN_FRONTEND=noninteractive; apt-get update -q; apt-get install -yq binutils git gnupg2 libc6-dev \
  libcurl4-openssl-dev libedit2 libgcc-13-dev libncurses-dev libpython3-dev libsqlite3-0 libstdc++-13-dev libxml2-dev \
  libz3-dev pkg-config tzdata zip unzip zlib1g-dev libfuse2t64 usbmuxd libimobiledevice-utils ) > "$D/apt.log" 2>&1 & pids+=($!)
get "$U" swift.tgz & pids+=($!)
get "$U.sig" swift.sig & pids+=($!)
get https://www.swift.org/keys/all-keys.asc keys.asc & pids+=($!)
get "$X" xtool & pids+=($!)
ok=1; for p in "${pids[@]}"; do wait "$p" || ok=0; done
[ $ok = 1 ] || { tail -n 20 "$D/apt.log"; echo "A download or package failed"; exit 1; }

echo "$XSUM  $D/xtool" | sha256sum -c -
export GNUPGHOME="$D/gpg"; mkdir -m 700 "$GNUPGHOME"
gpg -q --import "$D/keys.asc"; gpg --verify "$D/swift.sig" "$D/swift.tgz"

mkdir -p /opt/swift; tar xzf "$D/swift.tgz" -C /opt/swift --strip-components=1
echo 'export PATH=/opt/swift/usr/bin:$PATH' > /etc/profile.d/swift.sh
install -m 755 "$D/xtool" /usr/local/bin/xtool
/opt/swift/usr/bin/swift --version; xtool --help | head -n 3; usbmuxd --version
