# Feature Specification: Install the Reader on an e-reader

**Feature branch:** `reader-install`
**Created:** 2026-12-26 · **Status:** Accepted 2026-12-26, FR-013 and FR-018 changed 2026-12-27; built for the command line on Linux, not run on a device
**Builds on:** [001-install-from-stock](../001-install-from-stock/spec.md),
[002-device-description](../002-device-description/spec.md) · **Consumes:**
[images spec 006](https://github.com/GlassineOS/images/blob/main/specs/006-reader-image/spec.md)
(the Reader image and its updates) · **Decisions:**
[0014](https://docs.glassine.org/decisions/0014-installation-and-provisioning/),
[0016](https://docs.glassine.org/decisions/0016-reader-variant-and-32-bit-arm/)

## Context

The Reader is GlassineOS for a small e-ink device. Its first device is the Tolino Vision 3
HD. That device differs from the ones the installer knows in four ways:

- Its boot loader starts unsigned systems from memory over USB, so nothing has to be
  unlocked and no boot loader is replaced.
- Its storage has the older kind of partition table: at most four main entries, no partition
  names, and a short number that identifies the disk.
- The start of the storage, before and between the maker's partitions, holds things that
  exist nowhere else: the boot loader, the serial number, the hardware description and the
  panel's own waveform. The maker's boot partition lies in the middle of them.
- The boot loader picks a system by the partition's position in the table and can be asked
  to start a second one once.

GlassineOS takes the whole device. Keeping the maker's system beside it is not offered: the
storage is small, and the person decided so for the first device.

What is said here about the boot loader was read from its program. Shown on one device on
2026-12-26: it starts systems from memory, and at a running Linux's request it starts the
second partition once and the first again after that. A statement marked **(to be shown)**
has not been seen on a device yet.

## Terms

| Term | Meaning |
|---|---|
| the memory system | a small Linux the installer starts from memory; it goes when the device is switched off |
| the protected area | everything from the first sector to the end of the maker's logo, sectors 0 to 38911, except the partition entries of the first sector |
| the table | the partition entries and the disk's identifying number in the first sector |
| trial partition | the second partition, which the boot loader can start once |

## User scenarios

### Scenario 1 – See what would happen (P1)

**Given** a supported reader in its boot loader mode, connected to a computer,
**When** the person runs the check,
**Then** the memory system starts, the device is recognised, and the plan says in plain
words: the maker's system, books and settings go; what is kept; what is backed up and
where; how long it takes. Nothing on the storage has changed, and switching the reader off
and on starts the maker's system.

### Scenario 2 – Install (P1)

**Given** a confirmed plan and a verified backup,
**When** the installation runs,
**Then** every part is written and compared, the reader restarts into GlassineOS and shows
its first screen the right way up. The installer says that it can't see that screen, what the
person should see and by when, and what to do if it doesn't come.

### Scenario 3 – The cable comes out (P1)

**Given** an installation that is cut off at any moment, by the cable, the computer or an
empty battery,
**When** the person puts the reader into its boot loader mode and runs the installer again,
**Then** it recognises the unfinished installation, says so, and finishes it. At no moment
is the boot loader mode out of reach.

### Scenario 4 – Back to the maker's system (P1)

**Given** the backup made before the installation,
**When** the person asks to restore it,
**Then** the reader has the maker's system, books and settings as they were, and the
installer has compared what it wrote with the backup.

### Scenario 5 – Another reader that looks alike (P1)

**Given** a reader of another model, or the same model with another panel or table,
**When** the person runs the check,
**Then** the installer says what it found and what it expected, and offers no installation.

### Edge cases

- The battery is low: the installation doesn't start, and the message says what to do.
- The device has bad or odd contents in the protected area (no waveform, no voltage in the
  power chip): refused before anything is written.
- The backup's place lacks room, or the backup's second read differs: refused.
- Two readers are connected: the installer asks for one to be unplugged.

## Requirements

### Recognise and check

- **FR-001**: The device is recognised from its boot loader's answers and, in the memory
  system, from the hardware description on the storage, the panel power chip and the table.
  All must fit the description; a near match is refused with what differs.
- **FR-002**: The check starts the memory system and writes nothing to the storage. In the
  memory system the storage is write-protected until a confirmed plan is carried out.
- **FR-003**: The memory system never powers the panel with a voltage that wasn't read from
  this unit. Without one the screen stays off, and the installation is refused.
- **FR-004**: Below a battery level the description names, the installation doesn't start.

### Keep what can't be replaced

- **FR-005**: The whole storage is backed up before the first write, with a second read that
  must agree. Switching the backup off (001 FR-009a) is not offered for this device: its
  protected area can't be had from anywhere else.
- **FR-006**: The protected area is never written, by any step, in any state. The part of
  the memory system that writes refuses it itself; it doesn't rely on the plan being right.
- **FR-007**: The first sector is written once, as the last step of FR-010, with only the
  table changed; every other byte of it is the one read before.
- **FR-008**: The serial number, the waveform and the panel's voltage stay on the reader
  and in the person's backup. They are not shown, logged or sent anywhere.

### Layout and order

- **FR-009**: The new partitions all begin after the protected area: a boot partition and a
  trial partition of the same size, the system partition and the data partition. The table's
  identifying number is the same on every unit, so that the image can name its partitions.
  For the Tolino Vision 3 HD, in sectors of 512 bytes, with the number `474c5352`:

  | Partition | First sector | Size |
  |---|---|---|
  | 1, boot | 40960 | 65536 (32 MiB) |
  | 2, trial | 106496 | 65536 (32 MiB) |
  | 3, system | 172032 | 3145728 (1.5 GiB) |
  | 4, data | 3317760 | to the end of the storage |
- **FR-010**: The installation writes in this order: the data and system partitions with
  the base, the trial partition, the boot partition, then the table. Each write is read back
  from the storage and compared before the next begins. Until the table is written the boot
  loader still finds the maker's boot partition, whose content is untouched.
- **FR-011**: From the first write until the table is written, the maker's system may no
  longer start completely, as its partitions are being replaced. The plan says so. It also
  says that parts of the old books and settings can stay readable, with the right tools, in
  space that GlassineOS hasn't used yet: the installation doesn't overwrite all of it.
- **FR-012**: After every single write, whatever comes next, the boot loader mode can be
  reached with the buttons. No step may use a boot loader operation that erases the data
  partition or asks the maker's recovery to do so.
- **FR-013**: The boot and the trial partition get the same boot image, and the restart goes
  into the boot partition. (Until 2026-12-27 this asked for the trial partition first. With
  the same image in both that shows nothing more, and the installed system has no way to
  report to the computer.) The installer names the way on in case nothing appears. The trial
  partition is for updates (images spec 006).

### The result

- **FR-014**: The installed system has the layout the online updates of the Reader expect
  (images spec 006), so that its first update needs no further preparation.
- **FR-015**: The installed system reads the waveform and the voltage from the reader
  itself. The image holds neither.
- **FR-016**: The person sets the Reader up on the device: language, time zone, Wi-Fi.
- **FR-017**: Restoring the backup writes the partitions first and the table last, and
  leaves the protected area alone as long as it is still what the backup holds. If it
  differs, the installer stops and says so. The maker's table has entries in the protected
  area, so it isn't checked like a new one: a restore is asked for separately, changes only
  the table's bytes in the first sector, and writes nothing else below the protected
  area's end. A restore that was cut short is remembered with the backup: until it has
  been run again to its end, no installation starts.

- **FR-018**: Over a finished installation the person can install anew, with the same or
  another release and the folder of the first installation. It is asked for and confirmed
  separately, and says that the installed system and everything saved in it goes and isn't
  backed up. The backup of the maker's system stays as it is. FR-006, FR-010 and FR-012
  apply; after a cut the same command finishes it.

## Success criteria

- **SC-001**: With writes recorded, the check changes no byte of the storage.
- **SC-002**: In an emulated reader, an installation cut off after each single write is
  finished by a second run, and the protected area is unchanged every time.
  The same with a write that reads back otherwise: it stops there, and says which.
- **SC-003**: A plan altered to write into the protected area is refused by the writing part.
- **SC-004**: On the device: check, installation, one online update with a failed trial
  start that falls back, and a restore to the maker's system, each seen by a person.

## Assumptions

- One computer with Linux at first; the browser comes later.
- The person can press two buttons for some seconds; the installer shows how.
- The first installation on a device happens only with its owner's explicit go, given right
  before the first write.
