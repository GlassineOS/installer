# Feature Specification: Install GlassineOS from the stock system

**Feature branch:** `install-from-stock`
**Created:** 2026-11-12 · **Status:** spec, for review; partly built, see the README's Status
**Decision:** [docs 0014](https://docs.glassine.org/decisions/0014-installation-and-provisioning/)
· **Builds on:** [docs 0010](https://docs.glassine.org/decisions/0010-root-and-deployments/)
(bases, deployments), [docs 0008](https://docs.glassine.org/decisions/0008-bring-your-own-stock-kernel/)
(vendor files), boot [001](https://github.com/GlassineOS/boot/blob/main/specs/001-deployments/spec.md)
(tries and acceptance), boot [006](https://github.com/GlassineOS/boot/blob/main/specs/006-device-data-storage-access/spec.md)
(device data)

## Summary

A person takes a machine as it came from its maker, a PC or an e-ink device, and ends with
GlassineOS booted on it. They don't type commands and don't need to know how the machine
starts. The installer finds out what the machine is, shows a plan of everything it will
keep, back up and replace, does exactly that plan after one confirmation, and declares
success only once GlassineOS has booted and been accepted.

The same check runs on machines GlassineOS doesn't support. It writes nothing and says what
the machine would need.

Everything device-specific comes from a device description and the backend of the device's
platform family (0014). This flow is the same for every device.

## User scenarios

### Scenario 1 – Install on a supported device (P1)

**Given** a supported device in its stock state and, for a device, a computer it is
connected to,
**When** the person starts the installer and follows its screens,
**Then** the installer recognises the device, shows the plan in plain language, asks for one
confirmation, backs up, installs, and restarts the device into GlassineOS. It reports
success only after that boot has been accepted. At no point is the person asked to type a
command, find a file, or choose a partition.

### Scenario 2 – Check any machine without changing it (P1)

**Given** any machine, supported or not,
**When** the person runs the check,
**Then** nothing on the machine is written, and the person gets a report: what the machine
is, whether GlassineOS supports it, which capabilities it has and lacks, what an
installation would keep, back up and replace, and the space it would need. For an
unsupported machine, the report says what is missing and can be shared with the people
who add devices. It holds no personal data and no value unique to the unit.

### Scenario 3 – Nothing irreplaceable is lost (P1)

**Given** a device with data unique to the unit (calibration, values the stock system knows
and GlassineOS can't read),
**When** it is installed,
**Then** never-write partitions are only read; each unit-specific value the description
names is captured before the first write and is in place in the installed system; a full
image of every disk the installation writes to (its partition table and every partition,
enough to undo any damage) is on the person's computer or a disk they chose, verified
before the first write; and the plan names each image's location and size.
**And given** too little room for the backup, or a person who doesn't want one, **when**
they switch the backup off, **then** the plan says plainly that going back to the maker's
system and repairing damage from it are then impossible, the switch is its own choice,
and the unit-specific values are still captured.

### Scenario 4 – An installation that is cut off (P1)

**Given** an installation at any step,
**When** the cable is pulled, the battery dies, or the computer crashes,
**Then** on the next start of the installer it recognises the half-installed device and
either resumes from the last completed step or restores the backup. The device always
ends in one of three states: its previous system boots, GlassineOS boots, or the
installer can finish or undo the installation. The plan named each step's escape before the
person confirmed it.

### Scenario 5 – A PC (P1)

**Given** a PC that starts from UEFI, with the installer started from removable media
(the installer drive, which the browser installer helps the person make: 005),
**When** the person installs,
**Then** the flow is the one of Scenario 1. The plan states, for every operating system
found on the PC, whether it is kept and still startable or replaced. Replacing one is never
the default and is confirmed by name. GlassineOS gets its own boot, system and data
partitions in the free space of the disk the person picks. A PC whose firmware enforces
Secure Boot is refused at the check, with how to switch it off (FR-016b). So is writing to a
disk that holds a Windows volume Windows didn't shut down fully, with how to (FR-016c).
The plan also asks for the language and the keyboard layout the installed system starts
with (FR-012d).

### Scenario 6 – Keep the stock system (P2)

**Given** a device whose description says the stock system can be kept,
**When** the person chooses to keep it,
**Then** both systems start, and the plan says how the person picks one at start-up.

### Scenario 7 – Repair, reinstall, go back (P2)

**Given** a device with GlassineOS installed,
**When** the person starts the installer,
**Then** it recognises the installation and offers: repair (boot and recovery put back,
deployments and the person's storage kept), reinstall (a fresh deployment, the person's
storage kept), and back to stock (the backup restored). Each goes through the same
plan and confirmation.

### Scenario 8 – A new device needs no new flow (P3)

**Given** a new device whose platform family already has a backend,
**When** someone adds its description,
**Then** the installer supports it with no change to the flow or its screens beyond the
texts the description provides.

### Edge cases

- The device is recognised, but by signals that contradict each other (a model name that
  doesn't match its hardware): it is treated as unsupported, and the report shows the
  conflict.
- Not enough space for the plan, on the computer or on the machine (a disk, or a fixed
  partition, smaller than what the installer's release states GlassineOS's system
  partition needs, 002 FR-019a): refused at the plan, before anything is written. Where
  no release states it yet (a dry run), the plan says the size isn't known and doesn't
  refuse for it.
- A required device-data file or unit-specific value can't be read: refused at the plan,
  with which one and why.
- The computer loses the backup between backup and install (disk full, removed): the
  install doesn't start.
- Not enough room for the backup where the person chose: the plan offers another place
  (another disk) or installing without it (FR-009a).
- The installer's own disk (the removable media it runs from): inspecting names it, and
  the plan never writes to it and never puts the backup of a disk it writes to on it.
  Where inspecting can't tell which disk that is, a backup to the installer's media while
  the plan writes to a removable disk is refused, since it could image that disk onto
  itself.
- The person cancels after confirming: the installer stops at the next point the plan names
  as safe, and offers to resume or undo.
- A resume is given another release or another backup than the ones the installation
  record holds (a different folder, a changed file): refused before anything reaches the
  device, also when the steps that first used them are done and only later steps read
  them (the partition layout, the backed-up partition table).
- A step that only special hardware can escape (an emergency-mode cable): the plan asks
  whether the person has it, and without it the plan has no such step, or the device is
  refused.

## Requirements

### Inspect and plan

- **FR-001**: Inspecting writes nothing to the machine: no partition, no boot setting, no
  file.
- **FR-002**: The device is recognised from its hardware and firmware (SoC, board,
  bootloader, storage layout), never from a user-visible model name alone.
- **FR-003**: The plan lists every partition and every boot setting the installation reads,
  backs up, replaces or creates, the backup image of each disk (FR-009), every operating
  system found and what happens to it, the space needed, the capabilities the result will
  have and lack, and each step's escape.
- **FR-004**: Partitions the description doesn't classify are never written.
- **FR-005**: The plan exists both as screens a person reads and as a record a program
  reads. The installer can produce it without installing (the dry run).

### Confirm and carry out

- **FR-006**: The person confirms the whole plan once, and also by name any operating system
  that will be replaced.
- **FR-007**: The installer carries out the confirmed plan and nothing else. A step it
  can't take as planned stops the installation at that step and reports it. The installer
  never substitutes another step.
- **FR-008**: Each step's outcome is recorded as it completes, on the computer and, once the
  device can hold it, on the device, so an installation can be resumed or undone (Scenario
  4).

### Keep what can't be replaced

- **FR-009**: By default the plan backs up every disk it writes to as one full image per
  disk: the disk's partition table and all its partitions, so that any damage can be
  undone, not only what the plan replaces.
  - Each image is stored compressed. It holds the partition table's copies, everything
    outside the partitions, and every partition whole, except for the free space of the
    file systems the installer reads (ext2/3/4, btrfs, NTFS, FAT12/16/32): of those it
    holds the blocks their own allocation metadata marks as used. A file system it
    doesn't read, or one whose metadata fails a check (a checksum, a free count, two
    copies that must agree) or that wasn't shut down cleanly (a journal or log not yet
    replayed, a volume marked dirty, Windows' Fast Startup), is held whole. When unsure,
    the image holds more, never less.
  - Blocks that read as zeros are recorded as zeros rather than stored.
  - Each image is verified before the first write: the stored copy is read back and
    compared with the disk read again, range by range.
  - "Restoring the disk" (FR-009b) gives back the same file systems: every block that was
    in use and every metadata block reads as it did, as do the partition table and
    everything outside the partitions. The free space inside the file systems is not
    preserved and may hold other bytes afterwards.
  - Each image is stored somewhere other than the disks the plan changes: the person's
    computer, the installer's removable media, or another disk the person chose.
  - Disks the plan doesn't write to aren't imaged, and stay untouched.
  - The plan shows, before the person confirms, each image's disk, its size and where it
    goes.
- **FR-009b**: On a PC, the installer restores a backup made by FR-009 onto the disk it was
  made of, or onto another disk of the same size and sector size, after the person
  confirms it by name. It refuses a disk in use (a file system mounted, swap) or the disk
  the backup is on.
  - The whole stored copy is checked against its manifest before the first write.
  - Each range is written only where the disk differs from it, then read back. The
    primary partition table's region is written last.
  - The firmware's boot entries and boot order the backup holds are put back. Boot
    entries added since stay, outside the boot order.
  - A restore that is cut off is run again and goes on where the disk still differs.
  - A restore reads backups of format 1 (the disk's every byte) and of format 2.
- **FR-009a**: The backup can be switched off, on a PC and on a device, so that an
  installation also works with little free space. Switching it off is a choice of its own
  with its consequence stated (no way back to the maker's system, no repair from the
  backup), never a side effect. The unit-specific values of FR-010 are captured either way.
- **FR-010**: Unit-specific values the description names are captured before the first
  write and placed into the installed system.
- **FR-011**: Vendor files are read from the device, used, and deleted from the computer
  after the installation. They are never uploaded or kept in a cache.

### The result

- **FR-012**: The installation has the layout of 0010: the system partition with a base, the
  first deployment, the person's storage on the data partition, the device data from the
  device's list, and the GlassineOS recovery (FR-016a); where the plan keeps another
  system, its recovery stays reachable as the secondary.
- **FR-012b**: Where the description's steps leave the data partition without a file
  system (a resize that destroys what is on it, or a new partition), the installed system
  formats it at its first start. The installer doesn't format it, and the plan says it is emptied.
- **FR-012a**: Where the installer makes the partitions (a PC), it makes three in the free
  space of the chosen disk, with the sizes the description gives (002 FR-014a): the boot
  partition, the system partition and userdata, the data partition of 002 FR-018c, which
  takes the rest of the free space and has a least size below which the plan is refused.
  It gives each the standard partition type for its role (userdata, which has none: the
  Linux file-system type), records each one's unique partition ID in the installation
  record, and writes the system partition's and userdata's IDs into the first kernel
  set's command line ([boot 010](https://github.com/GlassineOS/boot/blob/main/specs/010-uefi-deployments/spec.md)
  FR-005) as the identity keys of boot's [command line](https://github.com/GlassineOS/boot/blob/main/docs/boot.md#command-line-keys). No disk goes into a base's or a deployment's file system table. Where a
  device's partitions have fixed names, its description names them instead and no keys
  are written. The recovery rebuilds a lost boot entry from the installation record.
  The installer leaves every partition the plan doesn't remove where it was, with its
  entry in the partition table and its bytes unchanged; a kept system's partitions and
  its EFI system partition stay byte for byte as they were.
- **FR-012c**: On a PC the installer writes in this order, each write read back from the
  disk (not from a cache) and compared before the next begins: the backup (FR-009) or,
  with it switched off, the firmware's boot entries and boot order kept beside the
  record; the partition table, its backup copy before its primary; the system
  partition, as the release's prepared image; the boot partition, a new file system laid
  out as boot's [boot-partition.md](https://github.com/GlassineOS/boot/blob/main/docs/boot-partition.md)
  gives it, holding the boot loader at its own path and at the firmware's removable-media
  path, the first kernel set (its initramfs assembled from the release's parts), the
  release's recovery image and default splash where it has them, and both slots of the
  loader record naming them, the same record in each, and the settings record of FR-012d
  where the plan has one; its boot sector is written after
  everything but the record's second slot, which goes last, so a cut leaves either no
  file system or one valid slot; then the firmware boot entry. Userdata is left for the first start (FR-012b).
  - Before the first write the installer keeps, beside the record, the disk's partition
    table as it was and the unique IDs it gives the new partitions, so a resumed step
    writes the same bytes, and it refuses a disk whose table is neither that one nor
    one this installation wrote.
  - It writes only the disk the plan names, only the table's two copies and the
    partitions it made, never the disk it runs from or holds the backup on.
  - The firmware boot entry is one entry, made only at installation and recognised as
    the installation's by the boot partition's unique ID: a resumed or repeated step
    reuses it. It goes first in the boot order; every other entry and its place in the
    order stay as they were. Nothing else in the firmware's settings is written.
- **FR-012d**: Where the description offers them (a PC), the person chooses the language
  and the keyboard layout of the installed system as choices of the plan, from the short
  lists the description gives, each with a default (English (US) and the US layout). They
  are shown in the plan, confirmed with it and kept in the record like every choice, and
  the installer writes them with the boot partition's files as boot's settings record
  ([boot-partition.md](https://github.com/GlassineOS/boot/blob/main/docs/boot-partition.md),
  "The settings record"). The installed system starts with that language and that layout
  on its console until the person changes them there, and removes the record once it has
  applied them. The installed system's first-run setup still asks for the language and the
  keyboard layout (and the location), with the installer's two answers already selected:
  one tap confirms them, and the person can change them there. An id the description doesn't
  offer is refused at the plan, like any choice.
- **FR-012e**: On a PC the check recognises the systems on the disks by what can be read
  without mounting, read-only, and names each one. A system is a partition holding a known
  kind of system (Windows, macOS, Linux), by its partition type or file system. A btrfs file
  system is read for the `os-release` that names its system, wherever the layout keeps it:
  the default subvolume, the top level, or else a bounded search of the subvolumes and
  directories below them (a few levels deep, the newest first). No layout is special: a
  system whose `os-release` can't be read is "a Linux system", never given a name the check
  didn't read. The boot entries on the disk's EFI system partitions
  (systemd-boot's `loader/entries`, GRUB's configuration) are evidence too: an entry names the
  partition it starts by unique partition ID or file system ID, and gives it its title. An
  encrypted (LUKS) volume is shown as "an encrypted volume, contents unknown"; it is a
  system the plan can replace only where a boot entry names it (or where its partition type
  says Linux), otherwise the person can still erase the whole disk (FR-012f). A system the
  check can't read is never assumed absent: the plan says what it doesn't know. The check
  names a refused disk's systems and offers the ways to make room (FR-012g).
- **FR-012f**: The person can choose, for the disk GlassineOS goes on, to erase it whole, with
  or without a recognised system on it. It is a choice of its own, never preselected, and
  the plan then makes a new partition table holding only GlassineOS's partitions (its boot
  partition is the disk's EFI system partition). The plan lists every partition that is
  lost, each with its size and what the installer knows of it (the system's name, "an
  encrypted volume, contents unknown", its file system, "unknown data"), recognised or not,
  and the firmware boot entries that start from the disk (they stay in the firmware's list
  and start nothing). It goes through the confirmation like every plan, with words that
  state the loss, and it is refused for the disk the installer runs from. The backup (FR-009)
  holds the disk first; nothing is written before the confirmation.
- **FR-012g**: Where the disk GlassineOS goes on has no room, the check and the plan offer,
  right there, both ways to make it as choices the person can take with one action: replace
  the systems on the disk, and erase the whole disk (FR-012f); only erasing where the disk
  holds no system the plan can replace. Neither is chosen for the person. Taking one
  opens the plan that carries it, which lists what is lost, and it goes through the
  confirmation like every plan: a replaced system is confirmed by typing its name, an erased
  disk by typing the word "erase". The words never send the person to another program to
  do it.
- **FR-013**: The installation is complete only when the device has booted the first
  deployment and it has been accepted (boot 001). Until then, the installer shows the
  installation as unfinished.
- **FR-014**: The installation record (on the device and the computer) holds the device's
  identity, the description's version, the installer's version, the resulting layout, the
  first deployment, the capabilities, and the backup's location.

### Devices and backends

- **FR-015**: The flow, its screens and its checks are the same for every device. What
  differs comes from the description and the backend.
- **FR-016**: A device lacking a capability the system needs to boot safely is refused
  with the reason. One lacking an optional capability is installed without it, as the plan
  says.
- **FR-016a**: An installation whose description says the device's GlassineOS recovery
  needs something that isn't there yet (the recovery isn't built) is refused for people,
  with what is missing. A developer who asks may run it: the plan leaves out the steps that
  write the recovery, names them and what is missing, says plainly that the device ends
  without the GlassineOS recovery and what its recovery partition holds instead, and goes
  on with the other steps.
- **FR-016b**: Where the installation makes the firmware start GlassineOS through a
  firmware boot entry (a PC), the check reads whether the firmware enforces Secure Boot,
  without writing ([boot 010](https://github.com/GlassineOS/boot/blob/main/specs/010-uefi-deployments/spec.md)
  FR-036). While it does, the installation is refused, for developers too, with the reason
  (the firmware would not start GlassineOS) and how to switch it off in the firmware's
  set-up. In set-up mode (no keys enrolled) the firmware starts GlassineOS: it is installed,
  and the plan says that enrolling keys later stops GlassineOS from starting. Where the
  state can't be read (the firmware's variables aren't readable where the check runs), the
  plan says it is unknown and that GlassineOS starts only with it off, and doesn't refuse
  for that alone: a wrong guess leaves a firmware that doesn't start GlassineOS while the
  other systems still start, and the install medium itself doesn't start with Secure Boot
  on.
- **FR-016c**: On a PC the check reads, without writing, whether each Windows (NTFS) volume
  was shut down fully: it was not when its `hiberfil.sys` holds a hibernation image
  (Windows hibernated, or shut down with Fast Startup), when the volume is marked dirty, or
  when its log holds changes not yet written. Windows comes back to the state it saved
  rather than to what the disk holds, so writing next to such a volume, or backing it up
  and restoring it, can lose data on it.
  - While such a volume is on a disk the installation writes to, the installation is
    refused, for developers too. The reason names the volume, says why, and says how to
    shut Windows down fully: hold Shift while choosing Shut down, or turn off Fast Startup
    in the power options and shut down.
  - Where the plan replaces that volume, it isn't refused: the plan says that what Windows
    saved there is lost and how to shut Windows down fully; the backup holds the volume
    whole (FR-009).
  - Where the volume is on a disk the installation doesn't write to, the plan says so, with
    the same advice, and doesn't refuse.
- **FR-017**: The installer runs from Linux, Windows or a browser on a computer connected
  to the device, and on a PC from removable media started on that PC. The browser installer
  offers that medium on any computer, checked against its release, with how to write it
  and start the PC from it (005).
- **FR-018**: The installer reaches a device through the connections its description
  names, such as its boot loader's own USB protocol or a mode of its stock system. Where a
  boot loader departs from its protocol's standard, the description says how, and the
  installer works with the boot loader as it shipped. Installing never needs the boot
  loader changed first.
- **FR-018a**: A boot loader operation the description marks never to send (one that
  erases more than it writes, 002 FR-011a) is never sent, by any step and on any run.
  Where a boot loader's own partition-table write is unsafe, the installation writes the
  table, the partitions it creates and the slot flags through a GlassineOS RAM environment
  that it first writes to a partition the boot loader starts, as the description says
  (002 FR-011a).
- **FR-019**: Inspecting reports which of the device's connections the installer can use
  from where it runs (a browser can use fewer than a program on the computer). With none,
  the report says so and where the installation can run instead. The plan uses only
  connections the running installer has.

## Key entities

- **Device description**: how to recognise a device, how the installer reaches it
  (FR-018), its capabilities, its partitions
  (never-write, back up, replace, create), its device data, its unit-specific values, its
  backend, the texts it shows.
- **Backend**: the steps for one platform family (devices that start from an Android
  bootloader; PCs that start from UEFI).
- **Plan**: everything an installation will do, with each step's escape.
- **Backup**: one full image of each disk the installation writes to, and the captured
  values, stored off those disks (FR-009).
- **Installation record**: what was installed, on what, with which versions.

## The PC backup (an owned format, versioned)

A PC backup is a folder:

- `manifest.json`, written last: `backup_format` (2), `kind` (`pc`), the firmware's boot
  settings file with its SHA-256, and for each disk its identity (index, size, logical
  sector size, kind, model), its image's file name, the SHA-256 of the image's stream, and
  what the image holds (bytes of data, bytes of zeros, free bytes left out, the number of
  records, and for each partition its file system and whether it was held by its used
  blocks or whole, with why).
- `efivars.json`: the firmware's boot entries and boot order, name to hex.
- `disk<N>.img.gz`: the image's stream, gzip-compressed. A stream longer than one file on
  the backup's storage may be (FAT32: 4 GiB) goes on in `disk<N>.img.gz.1`, `.2`, …; the
  files in that order are one compressed stream.

The image's stream (integers little-endian):

- a header: the bytes `GLIMG` and a zero byte, the image format (16 bits, 2), the disk's
  size (64 bits), its logical sector size (32 bits);
- records in increasing disk order, none overlapping, each a tag byte, an offset and a
  length (64 bits each): `D` is followed by that many bytes and their SHA-256 (at most
  16 MiB a record); `Z` by nothing, the range read as zeros;
- an end record `E` whose offset field is the number of data bytes and whose length field
  the number of records before it.

A range no record names was free space of a file system. A restore writes every `D` and
`Z` range and leaves the rest of the disk as it finds it. In a backup of format 1 the
stream is the disk's every byte, with no header, the manifest's SHA-256 is the disk's and
there is no `image` field; a restore reads it as one range of data. A change an older reader would
misread raises `backup_format`.

## Success criteria

- **SC-001**: People who have never used a command line install GlassineOS on a supported
  device from its stock state using only the installer. In a test with at least five such
  people, at least four finish without help.
- **SC-002**: Inspecting a machine leaves every partition byte-identical, verified by
  comparing the machine before and after.
- **SC-003**: With an interruption injected after every step of the plan, every run ends
  in one of the three states of Scenario 4.
- **SC-004**: Going back to stock restores the partition table, everything outside the
  partitions and every block in use or holding metadata byte-identical to the backup; every
  file system checks clean and holds the same files with the same contents. Free space
  inside the file systems is not part of this.
- **SC-005**: The Note Air and a UEFI PC are installed by the same flow. Neither has a
  screen or check the other lacks, apart from the texts of their descriptions.

## Assumptions

- Bases come as the send streams of 0013. Where a base comes from (built on the computer or
  downloaded) is not this feature's concern.
- First-boot setup runs after the accepted boot and isn't part of the installer.
- The GlassineOS recovery is the same on every machine (0014); on a machine that keeps
  another system, that system's own recovery stays as the secondary one it hands over to.
- A resume relies on what the computer saved before each write: the record's intent for
  the step and, for a step that changes a partition in place (a boot image), the
  partition's original as read before the first write. The program on the computer forces
  both to its disk before it writes to the device. A browser can't: a file it writes is
  either the old or the new one, but nothing makes sure the new one is on the disk, so a
  power cut or a crash of the computer's system during a write step can lose both. A
  resume after that can't tell a half-written partition from an untouched one and would
  take the half-written one as the original. This is a risk of the browser route that the
  installer doesn't detect; the way back is the full backup (FR-009).
