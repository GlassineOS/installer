# Feature Specification: The installer window

**Feature branch:** `installer-window`
**Created:** 2026-12-06 · **Status:** Draft
**Builds on:** [001-install-from-stock](../001-install-from-stock/spec.md) (Scenario 5, a
PC; FR-017, where the installer runs), [005-installer-drive-from-the-browser](../005-installer-drive-from-the-browser/spec.md)
· **Consumed by:** [images spec 004](https://github.com/GlassineOS/images/blob/main/specs/004-installer-drive/spec.md)
(the live session of the installer drive) · **Decisions:**
[0014](https://docs.glassine.org/decisions/0014-installation-and-provisioning/),
[0015](https://docs.glassine.org/decisions/0015-installer-stack/) · **Interface owned:** the
channel between the screens and the installer (below)

## Context

The installer's screens are web pages. In a browser they load the installer's core
themselves and reach devices over USB. On a PC started from the installer drive there is no
such browser: the person is in GlassineOS's own desktop, and the installer has to read
this PC's disks and firmware and write to them, which a page can't.

On Linux, the installer therefore has a window of its own: a small program that shows the
same screens in the system's web view and gives them a local channel to the installer
program (`glassine-install`), which does everything the screens ask for. The window has no
installer logic. Windows' wrapper is not decided (decision 0015).

## Terms

| Term | Meaning |
|---|---|
| the window | the program that shows the screens on Linux |
| the channel | the way the screens and the installer program talk inside one computer |
| the helper | the privileged program of the session that carries out what the screens ask for, by running the installer program |

## User scenarios

### Scenario 1 – The screens in a window (P1)

**Given** a Linux desktop session with the installer's window installed,
**When** the person opens it,
**Then** it shows the installer's start screen in a window of its own, with the same look
as in a browser. In the live session of an installer drive the start screen offers to
install on this PC; it doesn't offer to connect a device, which needs a browser that can
talk to USB devices (the screen says so and where to find one).

### Scenario 2 – This PC, read only (P1)

**Given** the window on a PC started from the installer drive,
**When** the person chooses to install on this PC,
**Then** the screens show what this PC is (its disks, the systems on them, the firmware's
state), what an installation would keep, back up and replace, and the plan, all from the
installer program's own answers for this machine. Nothing is written to any disk or to the
firmware by these screens.

### Scenario 3 – Confirm and install (P1)

**Given** the plan on the confirm screen,
**When** the person confirms it (every box and typed name the plan needs, then the
"Install as planned" control),
**Then** the installer runs that plan and nothing else: the screens show each step, the
one that is running with its progress, and the end, and offer to restart the PC. The
installer program refuses to run a plan other than the one the screens showed when the
person confirmed.

### Scenario 4 – The window goes away (P1)

**Given** an installation that is writing,
**When** the person closes the window, or it ends abnormally,
**Then** the installation goes on to its end. The window opened again shows the installation
that is running, or its end; after a cut of the whole session (a power cut) it offers to
carry on from the installation's record.

### Scenario 5 – Things that don't work (P2)

**Given** the installer program is missing, refuses the plan (Secure Boot on, a disk too
small, the drive chosen as the target) or fails during a step,
**When** the screens ask it,
**Then** the window says what was refused or what failed in the installer's own words,
what was and wasn't written, and the way out (the record, the backup, the resume), exactly
as the installer's command line would; the window never answers for the installer.

## Requirements

### The window

- **FR-001**: The window is one program that shows the installer's screens, as they are
  in the installer's pages (the same files the browser shows, with the core built for the
  browser: the screens' read-only answers on a PC come from the installer program, not
  from a second copy of its logic), in the system's web view. It has a title, an icon and
  an entry of its own among the desktop's apps, and opens one window: starting it again
  raises the first.
- **FR-002**: The window loads only the installer's own pages from files on this computer.
  It opens no network connection and follows no link that leaves them; an address that
  isn't the installer's own is opened by nothing. It is not a browser.
- **FR-003**: In the window, the pages know they are in the window (not in a browser) and
  use the channel instead of USB. The start screen offers only what the window can do:
  installing on this PC. The screens of the drive's download page (spec 005) work as in a
  browser.

### The channel

- **FR-004**: The channel carries a small set of requests from the screens to the window,
  each answered with a record of the installer's, in the installer's own formats (the
  facts of this PC, the check and plan records, the installation record's view): the
  facts of this PC; the state of the installation, with the notes and progress since the
  last request; start an installation with the screens' answers (choices, hardware
  answers, the developer's switch) and the plan the person confirmed, with the text of the
  control; stop it at the next safe point; carry on from a record; restart the PC. It is
  versioned. The window passes requests on and answers with what comes back; it adds no
  answer of its own except "no installer program".
- **FR-005**: The installer program, run by the helper, is the only code that reads this
  PC's disks and firmware or writes to them. The window runs as the session's ordinary
  user. The helper runs only the installer program (and the restart), with arguments the
  channel's requests can make and no others.
- **FR-006**: The installer program has a machine-readable mode: the progress of each
  step and its notes as lines of records instead of text meant for a person, and a
  confirmation that is given as the text of the control and the plan confirmed rather than
  typed on its input. The typed form stays as it is. In both, the installer shows the plan
  and its artifacts and runs only the plan confirmed; a confirmation of another plan is
  refused and nothing is written.
- **FR-007**: The installation is a process of the session, not of the window (Scenario 4).
  Its state is the record's file and the installer's output, which the helper keeps while
  the session runs; the window reads them. Stopping, resuming and cancelling work as the
  installer's command line does (the record, the `.cancel` file).

### Testing

- **FR-008**: The installer's CI shows the screens against the channel with a simulated
  installer program and the installer's own records, headless and without a device: every
  screen of the PC's path from start to the end of an installation, and the failure cases
  of Scenario 5 (refused plan, failed step, no installer program). It also runs the
  installer program's machine-readable mode against a simulated PC, with a cut after every
  write, as the installer's tests do for the text mode, and a confirmation of a plan other
  than the one shown. The window itself is built and run headless in CI far enough to load
  its pages and answer a request.
- **FR-009**: The window and the installer program are exercised together by the QEMU test
  of the installer drive (images spec 004, FR-011): a person's clicks on the screens, an
  installation on a blank virtual disk, the window killed mid-install.

## Contracts

| Contract | Owned / consumed | Version | Spec location |
|---|---|---|---|
| The channel between the screens and the installer | owned | this spec | FR-004 |
| The installer program's machine-readable mode | owned | this spec | FR-006 |
| Check, plan and installation-record formats | owned | their format numbers | spec 001, 002 |

## Device scope and risk

PCs: x86-64, UEFI. Like the PC steps behind it, the window has run in QEMU only. It writes
nothing itself; the only writes are the installer program's, after the person's
confirmation, under the installer's own rules (a verified backup first, every step's
escape). Devices connected by USB are not reached from the window.

## Out of scope

- The Windows wrapper (undecided); macOS.
- Connecting devices (fastboot, emergency mode) from the window: a browser does that.
- Making the installer drive (spec 005 does that in any browser).

## Success criteria

- **SC-001**: In the QEMU test of the installer drive, the window shows every screen of
  the PC's path with a screenshot that is not blank, and the install from it ends with the
  installed disk starting GlassineOS.
- **SC-002**: A window killed during an install leaves an install that ends complete, or
  that carries on from its record, in every cut the tests make.
