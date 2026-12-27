#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-or-later
# As root, in the toolchain's container (make docker-block-test): builds and
# runs tests/block.rs on a loop device over a scratch file of 64 MiB, marked
# read-only first.
set -eu
export CARGO_TARGET_DIR=/tmp/block-target
cargo test -q -p glassine-installer-readerwrite --test block --no-run
truncate -s 64M /tmp/block-disk
L=$(losetup -f)
losetup "$L" /tmp/block-disk
# the mark outlives the loop device's file: the next user of it would find it read-only
trap 'blockdev --setrw "$L"; losetup -d "$L"' EXIT
blockdev --setro "$L"
GLASSINE_TEST_BLOCK=$L cargo test -q -p glassine-installer-readerwrite --test block -- --nocapture
