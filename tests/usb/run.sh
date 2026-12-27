#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-or-later
# run.sh PROGRAMS: as root in a Debian container (make docker-usb-test, which builds the
# programs first, static): `reader check` against
# the reader's writer over USB, in a virtual machine whose kernel (Debian's) simulates the
# controller at both ends. It has no limit on a transfer's length, unlike the reader's:
# readerwrite/src/ffs_tests.rs has that one. A reader isn't needed.
set -eu
here=$(cd "$(dirname "$0")" && pwd)
W=$(mktemp -d /tmp/usbtest.XXXXXX)
R=$W/root
bin=$(cd "$1" && pwd)
export DEBIAN_FRONTEND=noninteractive
apt-get -qq update > /dev/null
apt-get -qq install -y --no-install-recommends qemu-system-x86 busybox-static kmod xz-utils cpio python3 > /dev/null
cd "$W"
K=$(apt-cache depends linux-image-amd64 | sed -n 's/.*Depends: linux-image-//p' | head -n 1)
apt-get -qq download "linux-image-$K" > /dev/null
mkdir -p x "$R/bin" "$R/modules" "$R/w" "$R/proc" "$R/sys" "$R/dev"
dpkg-deb -x linux-image-*.deb x
[ -d x/lib/modules ] && base=x || base=x/usr
depmod -b "$base" "$K"
for m in virtio_pci virtio_blk configfs libcomposite dummy_hcd usb_f_fs; do
	modprobe -d "$base" -S "$K" --show-depends $m
done | sed -n 's/^insmod \([^ ]*\).*/\1/p' | awk '!s[$0]++' > order
while read -r f; do
	n=$(basename "$f" .xz)
	xz -dc "$f" > "$R/modules/$n"
	echo "$n" >> "$R/modules/list"
done < order
cp "$(command -v busybox)" "$R/bin/busybox"
cp "$here/init" "$R/init"
chmod 755 "$R/init"
cp "$bin/glassine-install" "$bin/glassine-readerwrite" "$R/w/"
python3 -I "$here/make.py" disk.img "$R/release"
(cd "$R" && find . | cpio -o -H newc 2> /dev/null | gzip -1 > ../initrd.gz)
timeout 600 qemu-system-x86_64 -m 1024 -smp 2 -nographic -no-reboot -kernel "x/boot/vmlinuz-$K" -initrd initrd.gz \
	-append "console=ttyS0 quiet panic=1" -drive if=virtio,format=raw,file=disk.img > log < /dev/null || true
tr -d '\r' < log | sed -n '/USBTEST/,$p'
[ "$(grep -c 'USBTEST ok' log)" = 4 ] && ! grep -q 'USBTEST FAIL' log && grep -q 'USBTEST end' log
