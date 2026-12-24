#!/bin/sh
# Apply the uinput rule now instead of at the next start. There may be no udev, in a container.
if [ "$1" = configure ] && command -v udevadm >/dev/null; then
    udevadm control --reload || true
    udevadm trigger --subsystem-match=misc --sysname-match=uinput || true
fi
