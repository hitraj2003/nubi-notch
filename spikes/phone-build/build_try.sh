#!/usr/bin/env bash
# Builds the trial app in Ubuntu with the running PC's code (target/phone-try/serve.txt) filled in, then installs it on the iPhone. As root.
set -euo pipefail
export PATH=/opt/swift/usr/bin:$PATH
here=$(cd "$(dirname "$0")" && pwd); work=/root/work/IrohTry
code=$(grep -m1 -oE '^endpoint[a-z0-9]+' "$here/../../target/phone-try/serve.txt")
cp "$here"/NubiPhone/Package.* "$here/NubiPhone/xtool.yml" $work/
sed "s/var code = \"\"/var code = \"$code\"/" "$here/NubiPhone/Sources/NubiPhone/ContentView.swift" > $work/Sources/NubiPhone/ContentView.swift
grep -q "var code = \"endpoint" $work/Sources/NubiPhone/ContentView.swift
cd $work; xtool dev build --ipa 2>&1 | tail -3
bash "$here/on_iphone.sh" xtool install --usb $work/xtool/NubiPhone.ipa 2>&1 | tr '\r' '\n' | tail -2
