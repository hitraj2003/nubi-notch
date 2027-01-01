#!/usr/bin/env bash
# Runs a command in Ubuntu that can reach the iPhone, through usb_bridge.py. As root:
#   wsl -d Ubuntu-24.04 -u root -- bash /mnt/c/Fig/projects/Nubi/versions/G/spikes/phone-build/on_iphone.sh xtool install /root/work/IrohTry/xtool/NubiPhone.ipa
pkill -f 'usb_bridge.py$' || true
python3 "$(dirname "$0")/usb_bridge.py" & bridge=$!
trap 'kill $bridge' EXIT
sleep 1
export USBMUXD_SOCKET_ADDRESS=127.0.0.1:27015
"$@"
