# SPDX-License-Identifier: GPL-2.0-or-later
"""make.py DISK RELEASE: an invented reader's storage and a small release for it."""
import hashlib
import json
import struct
import sys
from pathlib import Path

SECTORS = 7_500_000
WAVEFORM = 1_300_000  # over 1 MiB: its reading takes several long replies
MODES, RANGES = 3, 4

disk, release = map(Path, sys.argv[1:])

first = bytearray(b"\x11" * 512)
for i, (kind, start, count) in enumerate([(0x0C, 2048, 4096), (0x83, 41000, 1000), (0x83, 50000, 15000), (0, 0, 0)]):
    first[446 + 16 * i : 462 + 16 * i] = bytes(4) + bytes([kind]) + bytes(3) + struct.pack("<II", start, count)
first[510:] = b"\x55\xaa"

hardware = bytearray(512)
hardware[:15] = b"HW CONFIG v0.0 "
hardware[16], hardware[26], hardware[47] = 40, 6, 5

waveform = bytearray((i * 7 + i // 512) & 255 for i in range(WAVEFORM))
waveform[0x25], waveform[0x26], waveform[0x2A] = MODES - 1, RANGES - 1, 1
data = 0x30 + RANGES + 1
waveform[data + 8 * MODES : data + 8 * MODES + 8] = struct.pack("<Q", 1000)
for i in range(MODES * RANGES):
    record = bytearray(16)
    record[0], record[1], record[15] = i, 200, (i + 200) & 255
    waveform[data + 1000 + 16 * i : data + 1016 + 16 * i] = record

with open(disk, "wb") as f:
    f.truncate(SECTORS * 512)
    f.write(first)
    f.seek(0x80000)
    f.write(hardware)
    f.seek(0x700000 - 16)
    f.write(bytes.fromhex("fff5afff78563412") + struct.pack("<I", WAVEFORM) + bytes(4) + waveform)

release.mkdir(parents=True)
artifacts = {}
for role, kind in [("base", "btrfs-pool-image"), ("kernel", "raw-image"), ("ram-environment", "raw-image")]:
    b = role.encode() * 1000
    (release / role).write_bytes(b)
    artifacts[role] = {"file": role, "kind": kind, "size": len(b), "sha256": hashlib.sha256(b).hexdigest(), "min_partition_bytes": 1 << 20}
manifest = {"release_format": 1, "target": "tolino-vision3hd", "build": "20260101-000000", "trial": False, "artifacts": artifacts, "missing": []}
(release / "release.json").write_text(json.dumps(manifest))
