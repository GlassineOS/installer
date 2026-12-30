// SPDX-License-Identifier: GPL-2.0-or-later
//! The vocabularies of the description format: every name a description may
//! use, with what its parameters are. They are data, so the validator, the
//! schema and the planner read the same lists. A new entry is a format change
//! (FR-003): an entry says the formats it is in.

/// The type of a fact's value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FactType {
    /// A string, compared with `equals` / `one-of`.
    Text,
    /// A whole number (bytes for sizes), compared with `at-least` / `at-most` too.
    Number,
    /// Only `present` / `absent` make sense.
    Presence,
}

/// What a fact is about. FR-008 asks for required identity signals of at
/// least two different kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum FactKind {
    Usb,
    BootLoader,
    System,
    Storage,
    Firmware,
    Cpu,
    Board,
    Glassine,
    Installer,
    /// What a chip's boot ROM reports in its emergency mode (format 3).
    BootRom,
}

impl FactKind {
    pub fn name(self) -> &'static str {
        match self {
            FactKind::Usb => "usb",
            FactKind::BootLoader => "boot-loader",
            FactKind::System => "system",
            FactKind::Storage => "storage",
            FactKind::Firmware => "firmware",
            FactKind::Cpu => "cpu",
            FactKind::Board => "board",
            FactKind::Glassine => "glassine",
            FactKind::Installer => "installer",
            FactKind::BootRom => "boot-rom",
        }
    }
}

/// One fact key, or a family of them: `<name>` in `pattern` stands for one
/// path segment the description fills in (a variable, a partition name).
#[derive(Debug)]
pub struct FactKey {
    pub pattern: &'static str,
    pub ty: FactType,
    pub kind: FactKind,
    /// The mode kinds it can be observed in (`installer` = the installer's own
    /// records on the computer).
    pub modes: &'static [&'static str],
    /// A value unique to one unit: never in a description, never in a report.
    pub unit_unique: bool,
    /// The first format it is in.
    pub since: i64,
    pub doc: &'static str,
}

pub const ANY_DEVICE_USB: &[&str] = &["fastboot", "android-adb", "emergency-download", "glassine-ram", "glassine-usb"];
const STORAGE_MODES: &[&str] = &["fastboot", "android-adb", "emergency-download", "glassine-ram", "local"];

pub const FACT_KEYS: &[FactKey] = &[
    FactKey {
        pattern: "usb.vendor-id",
        ty: FactType::Text,
        kind: FactKind::Usb,
        modes: ANY_DEVICE_USB,
        unit_unique: false,
        since: 1,
        doc: "USB vendor id, four lower-case hex digits",
    },
    FactKey {
        pattern: "usb.product-id",
        ty: FactType::Text,
        kind: FactKind::Usb,
        modes: ANY_DEVICE_USB,
        unit_unique: false,
        since: 1,
        doc: "USB product id, four lower-case hex digits",
    },
    FactKey {
        pattern: "usb.interface.<name>",
        ty: FactType::Presence,
        kind: FactKind::Usb,
        modes: ANY_DEVICE_USB,
        unit_unique: false,
        since: 1,
        doc: "an interface with class-subclass-protocol <name> (hex, e.g. ff-42-03)",
    },
    FactKey {
        pattern: "usb.serial",
        ty: FactType::Text,
        kind: FactKind::Usb,
        modes: ANY_DEVICE_USB,
        unit_unique: true,
        since: 1,
        doc: "the USB serial number (unit-unique; never in a description)",
    },
    FactKey {
        pattern: "fastboot.var.<name>",
        ty: FactType::Text,
        kind: FactKind::BootLoader,
        modes: &["fastboot"],
        unit_unique: false,
        since: 1,
        doc: "the boot loader's answer to getvar:<name>; absent when it answers FAIL",
    },
    FactKey {
        pattern: "android.prop.<name>",
        ty: FactType::Text,
        kind: FactKind::System,
        modes: &["android-adb"],
        unit_unique: false,
        since: 1,
        doc: "a system property of the running stock Android",
    },
    FactKey {
        pattern: "storage.partition.<name>",
        ty: FactType::Presence,
        kind: FactKind::Storage,
        modes: STORAGE_MODES,
        unit_unique: false,
        since: 1,
        doc: "a partition named <name> exists",
    },
    FactKey {
        pattern: "storage.partition.<name>.size",
        ty: FactType::Number,
        kind: FactKind::Storage,
        modes: STORAGE_MODES,
        unit_unique: false,
        since: 1,
        doc: "the size of partition <name> in bytes",
    },
    FactKey {
        pattern: "storage.kind",
        ty: FactType::Text,
        kind: FactKind::Storage,
        modes: &["local"],
        unit_unique: false,
        since: 1,
        doc: "the kind of the first disk: emmc, ufs, nvme, sata, usb, other",
    },
    FactKey {
        pattern: "firmware.kind",
        ty: FactType::Text,
        kind: FactKind::Firmware,
        modes: &["local"],
        unit_unique: false,
        since: 1,
        doc: "how the machine starts: uefi or bios",
    },
    FactKey {
        pattern: "firmware.secure-boot",
        ty: FactType::Text,
        kind: FactKind::Firmware,
        modes: &["local"],
        unit_unique: false,
        since: 1,
        doc: "UEFI secure boot: on, off or setup",
    },
    FactKey {
        pattern: "cpu.arch",
        ty: FactType::Text,
        kind: FactKind::Cpu,
        modes: &["local"],
        unit_unique: false,
        since: 1,
        doc: "the processor architecture: x86-64 or arm64",
    },
    FactKey {
        pattern: "cpu.vendor",
        ty: FactType::Text,
        kind: FactKind::Cpu,
        modes: &["local"],
        unit_unique: false,
        since: 1,
        doc: "the processor's maker as the processor reports it",
    },
    FactKey {
        pattern: "board.vendor",
        ty: FactType::Text,
        kind: FactKind::Board,
        modes: &["local"],
        unit_unique: false,
        since: 1,
        doc: "the system's maker (SMBIOS)",
    },
    FactKey {
        pattern: "board.product",
        ty: FactType::Text,
        kind: FactKind::Board,
        modes: &["local"],
        unit_unique: false,
        since: 1,
        doc: "the system's product name (SMBIOS)",
    },
    FactKey {
        pattern: "board.serial",
        ty: FactType::Text,
        kind: FactKind::Board,
        modes: &["local"],
        unit_unique: true,
        since: 1,
        doc: "the system's serial number (unit-unique; never in a description)",
    },
    FactKey {
        pattern: "board.uuid",
        ty: FactType::Text,
        kind: FactKind::Board,
        modes: &["local"],
        unit_unique: true,
        since: 1,
        doc: "the system's UUID (unit-unique; never in a description)",
    },
    FactKey {
        pattern: "glassine.installation",
        ty: FactType::Presence,
        kind: FactKind::Glassine,
        modes: &["glassine-usb", "local"],
        unit_unique: false,
        since: 1,
        doc: "a GlassineOS installation record on the machine",
    },
    FactKey {
        pattern: "installer.backup-verified",
        ty: FactType::Presence,
        kind: FactKind::Installer,
        modes: &["installer"],
        unit_unique: false,
        since: 1,
        doc: "this job's backup is on the computer and verified",
    },
    FactKey {
        pattern: "installer.step.<name>",
        ty: FactType::Presence,
        kind: FactKind::Installer,
        modes: &["installer"],
        unit_unique: false,
        since: 1,
        doc: "the installer's record says step <name> completed",
    },
    // From format 3 on: what the boot ROM of an emergency download mode
    // reports in Sahara's command mode, before anything is sent.
    FactKey {
        pattern: "emergency.chip",
        ty: FactType::Text,
        kind: FactKind::BootRom,
        modes: &["emergency-download"],
        unit_unique: false,
        since: 3,
        doc: "the chip the boot ROM reports: the msm id, the upper 32 bits of its hardware id, eight lower-case hex digits (SDM636: 000cc0e1)",
    },
    FactKey {
        pattern: "emergency.pk-hash",
        ty: FactType::Text,
        kind: FactKind::BootRom,
        modes: &["emergency-download"],
        unit_unique: false,
        since: 3,
        doc: "the hash of the maker's signing key the boot ROM reports (the OEM PK hash, the SHA-256 or SHA-384 of the root certificate), lower-case hex; the same on every unit of a model",
    },
];

/// Words that mark a key or parameter as unit-unique even when no pattern
/// says so (`fastboot.var.serialno`, `android.prop.ro.serialno`, ...).
pub const UNIT_UNIQUE_WORDS: &[&str] = &[
    "serial",
    "uuid",
    "guid",
    "imei",
    "meid",
    "mac",
    "hostname",
    "wifi-addr",
    "bt-addr",
    "btaddr",
    "macaddr",
];

/// The reserved mode id for conditions the installer observes in its own
/// records on the computer (a backup's check, a step it completed).
pub const INSTALLER_MODE: &str = "installer";

/// Finds the fact key a concrete key belongs to and the parameter it fills.
pub fn fact_key(key: &str) -> Option<(&'static FactKey, Option<String>)> {
    fact_key_in(key, crate::format1::FORMAT)
}

/// [`fact_key`] among the keys of one format.
pub fn fact_key_in(key: &str, format: i64) -> Option<(&'static FactKey, Option<String>)> {
    for fk in FACT_KEYS.iter().filter(|k| k.since <= format) {
        match fk.pattern.find("<name>") {
            None if fk.pattern == key => return Some((fk, None)),
            None => {}
            Some(at) => {
                let (pre, post) = (&fk.pattern[..at], &fk.pattern[at + 6..]);
                if key.len() > pre.len() + post.len() && key.starts_with(pre) && key.ends_with(post) {
                    let param = &key[pre.len()..key.len() - post.len()];
                    // A parameter is one segment: `storage.partition.x.size` must not read as
                    // `storage.partition.<x.size>`.
                    if !param.is_empty() && !(post.is_empty() && fk.pattern.starts_with("storage.partition.") && param.contains('.')) {
                        return Some((fk, Some(param.to_string())));
                    }
                }
            }
        }
    }
    None
}

/// True when a key, or the parameter it fills, names a value unique to one unit.
pub fn looks_unit_unique(key: &str) -> bool {
    if let Some((fk, _)) = fact_key(key)
        && fk.unit_unique
    {
        return true;
    }
    let k = key.to_ascii_lowercase();
    k.split(['.', ':', '_', '-']).any(|seg| UNIT_UNIQUE_WORDS.contains(&seg)) || UNIT_UNIQUE_WORDS.iter().any(|w| w.len() > 4 && k.contains(w))
}

/// A named entry with a short meaning, for the plain vocabularies, and the
/// formats it is in (`since` to `until`, both included).
#[derive(Debug)]
pub struct Entry {
    pub id: &'static str,
    pub doc: &'static str,
    pub since: i64,
    pub until: i64,
}

/// An entry of every format.
pub const fn e(id: &'static str, doc: &'static str) -> Entry {
    Entry {
        id,
        doc,
        since: 1,
        until: i64::MAX,
    }
}

/// An entry from format `since` on.
pub const fn since(since: i64, id: &'static str, doc: &'static str) -> Entry {
    Entry {
        id,
        doc,
        since,
        until: i64::MAX,
    }
}

/// An entry of the formats up to `until`.
pub const fn until(until: i64, id: &'static str, doc: &'static str) -> Entry {
    Entry { id, doc, since: 1, until }
}

impl Entry {
    pub fn in_format(&self, format: i64) -> bool {
        self.since <= format && format <= self.until
    }
}

/// The ids of the latest format.
pub fn ids(list: &[Entry]) -> Vec<&'static str> {
    ids_in(list, crate::format1::FORMAT)
}

/// The ids of one format.
pub fn ids_in(list: &[Entry], format: i64) -> Vec<&'static str> {
    list.iter().filter(|e| e.in_format(format)).map(|e| e.id).collect()
}

pub const BACKENDS: &[Entry] = &[
    e("android-bootloader", "devices that start from an Android boot loader"),
    e("uefi-pc", "PCs that start from UEFI"),
];

pub const CONDITION_TESTS: &[Entry] = &[
    e("equals", "the fact has this value"),
    e("one-of", "the fact has one of these values"),
    e("present", "the fact exists (true)"),
    e("absent", "the fact does not exist (true)"),
    e("at-least", "the number is at least this"),
    e("at-most", "the number is at most this"),
];

/// A parameter of a vocabulary entry.
#[derive(Debug)]
pub struct Param {
    pub name: &'static str,
    pub ty: ParamType,
    pub required: bool,
    pub doc: &'static str,
    /// The first format it is in.
    pub since: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParamType {
    Text,
    Number,
    Bool,
    /// A size: bytes, or relative (FR-014a).
    Size,
    /// An artifact role.
    Artifact,
    /// A partition reference (a name, or `role:<role>`).
    Partition,
    /// A boot slot letter.
    Slot,
    /// A table of partition renames, old name = new name.
    Renames,
    /// A list of partitions to create, each `{ name, size, at_least?, role? }`.
    NewPartitions,
    /// An operation of the mode kind.
    Operation,
}

pub const fn p(name: &'static str, ty: ParamType, required: bool, doc: &'static str) -> Param {
    Param {
        name,
        ty,
        required,
        doc,
        since: 1,
    }
}

/// A parameter from format `since` on.
pub const fn p_since(since: i64, name: &'static str, ty: ParamType, required: bool, doc: &'static str) -> Param {
    Param {
        name,
        ty,
        required,
        doc,
        since,
    }
}

/// A mode kind with what it can do and the protocol operations a departure
/// can name.
#[derive(Debug)]
pub struct ModeKind {
    pub id: &'static str,
    pub doc: &'static str,
    pub backends: &'static [&'static str],
    pub operations: &'static [&'static str],
}

pub const MODE_KINDS: &[ModeKind] = &[
    ModeKind {
        id: "fastboot",
        doc: "the boot loader's fastboot protocol over USB",
        backends: &["android-bootloader"],
        operations: &[
            "getvar",
            "download",
            "flash",
            "erase",
            "boot-image",
            "reboot",
            "set-active",
            "fetch",
            "reboot-recovery",
            "flash-partition-table",
        ],
    },
    ModeKind {
        id: "android-adb",
        doc: "the stock Android system's adb over USB",
        backends: &["android-bootloader"],
        operations: &["getprop", "reboot", "reboot-bootloader", "reboot-recovery", "reboot-edl"],
    },
    ModeKind {
        id: "emergency-download",
        doc: "the SoC's emergency download mode (Qualcomm EDL); special hardware or a software route",
        backends: &["android-bootloader"],
        operations: &["read", "write", "erase", "reset"],
    },
    ModeKind {
        id: "glassine-ram",
        doc: "a GlassineOS environment the boot loader starts from memory (the ram-environment artifact), over USB; it reads the device's storage, and writes only ranges the installer armed in that start",
        backends: &["android-bootloader"],
        operations: &["read", "write", "reboot", "reboot-bootloader"],
    },
    ModeKind {
        id: "glassine-usb",
        doc: "a running GlassineOS or its recovery, over USB (not built yet)",
        backends: &["android-bootloader"],
        operations: &[],
    },
    ModeKind {
        id: "local",
        doc: "the installer running on the machine itself (a PC from removable media)",
        backends: &["uefi-pc"],
        operations: &["read", "write", "efi-variables"],
    },
];

pub fn mode_kind(id: &str) -> Option<&'static ModeKind> {
    MODE_KINDS.iter().find(|m| m.id == id)
}

pub const MODE_CAN: &[Entry] = &[
    e("identify", "answers enough to recognise the device"),
    e("read", "reads partitions or files"),
    e("write", "writes partitions or files"),
];

/// A departure from a mode's standard protocol (FR-011).
#[derive(Debug)]
pub struct Kind {
    pub id: &'static str,
    pub doc: &'static str,
    pub backends: &'static [&'static str],
    /// For departures and backup means: the mode kinds it applies to. For step
    /// kinds: the mode kinds a step of this kind can run in.
    pub modes: &'static [&'static str],
    pub params: &'static [Param],
}

use ParamType as T;

/// The departure kinds that exist from format 2 on; they stand after
/// format 1's in [`DEPARTURES`].
pub const DEPARTURES_SINCE_2: &[&str] = &["check-slot-flags"];

/// The departure kinds that exist from format 3 on; they stand last in
/// [`DEPARTURES`].
pub const DEPARTURES_SINCE_3: &[&str] = &[SIZES_REPORTED_ONLY, OEM_REBOOT_RECOVERY, STARTED_FROM_PARTITION];

/// The departure of an emergency mode whose programmer hangs on a read past
/// the end of a physical partition (spec 002 FR-011).
pub const SIZES_REPORTED_ONLY: &str = "sizes-reported-only";

/// The departure of a boot loader that restarts into its recovery partition
/// on its own `oem` verb, not the protocol's reboot-recovery (spec 002 FR-011).
pub const OEM_REBOOT_RECOVERY: &str = "oem-reboot-recovery";

/// The departure of a RAM environment the boot loader can't start sent over
/// USB: it is written to a partition the boot loader starts (spec 002 FR-011).
pub const STARTED_FROM_PARTITION: &str = "started-from-partition";

/// The departure kinds of `format`.
pub fn departures(format: i64) -> &'static [Kind] {
    let n = DEPARTURES.len();
    if format >= 3 {
        DEPARTURES
    } else if format == 2 {
        &DEPARTURES[..n - DEPARTURES_SINCE_3.len()]
    } else {
        &DEPARTURES[..n - DEPARTURES_SINCE_3.len() - DEPARTURES_SINCE_2.len()]
    }
}

pub const DEPARTURES: &[Kind] = &[
    Kind {
        id: "equal-length-transfers",
        doc: "after a warm-up, every transfer must be exactly `length` bytes: commands padded with NUL, data in chunks of `length`, a download rounded up to whole chunks with zeros",
        backends: &["android-bootloader"],
        modes: &["fastboot"],
        params: &[
            p("length", T::Number, true, "the one transfer length; not a multiple of the USB packet size"),
            p("warm-up", T::Text, true, "the opening that arms it: short-command-then-dummy"),
        ],
    },
    Kind {
        id: "fresh-boot-only",
        doc: "the protocol only works in a fresh boot of the mode; a session that finds it used restarts the mode",
        backends: &["android-bootloader"],
        modes: &["fastboot"],
        params: &[],
    },
    Kind {
        id: "never-use",
        doc: "an operation of the protocol that must never be sent",
        backends: &["android-bootloader", "uefi-pc"],
        modes: &["fastboot", "android-adb", "emergency-download", "local"],
        params: &[
            p("operation", T::Operation, true, "the operation"),
            p("reason", T::Text, true, "why, in plain words"),
        ],
    },
    Kind {
        id: "single-variables-only",
        doc: "variables are read one at a time; the protocol's all-variables request is not used",
        backends: &["android-bootloader"],
        modes: &["fastboot"],
        params: &[],
    },
    // From format 2 on (DEPARTURES_SINCE_2): after format 1's.
    Kind {
        id: "check-slot-flags",
        doc: "an operation that may change the A/B slot flags: before it is sent, the active slot's flags are read, and it goes on without the person's acceptance only when they show it changes nothing",
        backends: &["android-bootloader"],
        modes: &["fastboot"],
        params: &[
            p("operation", T::Operation, true, "the operation"),
            p("reason", T::Text, true, "what it may change, and when, in plain words"),
        ],
    },
    // From format 3 on (DEPARTURES_SINCE_3): keep them last.
    Kind {
        id: SIZES_REPORTED_ONLY,
        doc: "the programmer the mode runs hangs on a read past the end of a physical partition instead of refusing it, and then takes no other request: the size of each storage area comes only from what the programmer reports and from the partition table, never from reading single sectors to find its end; an area whose size neither gives isn't read",
        backends: &["android-bootloader"],
        modes: &["emergency-download"],
        params: &[],
    },
    Kind {
        id: OEM_REBOOT_RECOVERY,
        doc: "the boot loader restarts into its recovery partition on its own `oem reboot-recovery`, not on the protocol's reboot-recovery; it is the only `oem` verb sent, and only for the operation reboot-recovery",
        backends: &["android-bootloader"],
        modes: &["fastboot"],
        params: &[],
    },
    Kind {
        id: STARTED_FROM_PARTITION,
        doc: "the boot loader can't start the environment sent over USB: a step writes it to `partition`, and the installer reaches the mode by restarting the boot loader into that partition (a mode of kind fastboot whose operation reboot-recovery it can send)",
        backends: &["android-bootloader"],
        modes: &["glassine-ram"],
        params: &[p(
            "partition",
            T::Text,
            true,
            "the partition the boot loader starts it from, and the step that writes it writes",
        )],
    },
];

/// What a route checks a supplied file against (FR-018b): for each mode kind
/// that runs a program the person supplies, the keys of a supplied file's
/// `matches`, each with the fact key the mode's boot ROM reports it as. A mode
/// kind with no entry here runs no supplied program. From format 3 on.
#[derive(Debug)]
pub struct SuppliedMatch {
    pub mode_kind: &'static str,
    pub key: &'static str,
    pub fact_key: &'static str,
    pub pattern: &'static str,
    pub doc: &'static str,
}

pub const SUPPLIED_MATCHES: &[SuppliedMatch] = &[
    SuppliedMatch {
        mode_kind: "emergency-download",
        key: "chip",
        fact_key: "emergency.chip",
        pattern: "^[0-9a-f]{8}$",
        doc: "the chip the programmer is for: the msm id, eight lower-case hex digits",
    },
    SuppliedMatch {
        mode_kind: "emergency-download",
        key: "pk_hash",
        fact_key: "emergency.pk-hash",
        pattern: "^([0-9a-f]{64}|[0-9a-f]{96})$",
        doc: "the hash of the signing key the programmer must be signed with: the whole OEM PK hash the boot ROM reports, lower-case hex",
    },
];

/// The keys a supplied file's `matches` has when a mode of `kind` needs it;
/// empty when that kind runs no supplied program.
pub fn supplied_matches(kind: &str) -> Vec<&'static SuppliedMatch> {
    SUPPLIED_MATCHES.iter().filter(|m| m.mode_kind == kind).collect()
}

/// Whether a device's boot ROM enforces the signing key a supplied program
/// must carry (FR-018b, 004 FR-004). From format 3 on.
pub const SIGNATURE_RULES: &[Entry] = &[
    since(
        3,
        "enforced",
        "the boot ROM runs only programs signed with the key it reports: a file must be made for the chip and key the description names",
    ),
    since(
        3,
        "test-keys-accepted",
        "the boot ROM runs programs signed with test keys: the chip and key a file names prove nothing, an unknown programmer is sent after the person confirms",
    ),
];

pub const NEEDS: &[Entry] = &[
    e("hands", "the person does it by hand"),
    e("usb-debugging", "a setting on the device: USB debugging on in the stock system"),
    e("cover", "the device's magnetic cover"),
    e("emergency-cable", "special hardware: a USB cable that forces the emergency download mode"),
    e("removable-media", "the installer on a USB stick or other removable media"),
    e("firmware-setup", "a setting in the PC's firmware setup"),
];

/// Needs that are special hardware (001: the plan asks for it first).
pub const SPECIAL_HARDWARE: &[&str] = &["emergency-cable"];

/// The checks a device-data file may name besides its sha256 (FR-018, boot 006
/// FR-001). Format 1 names device data only.
pub const DEVICE_DATA_CHECKS: &[Entry] = &[since(2, "wbf", "a display waveform: the WBF header's length matches the file")];

/// The partition classes: the most any job may do to a partition (FR-014).
pub const CLASSES: &[Entry] = &[
    e("never-write", "never written; steps may read it and back it up"),
    // Format 1 had two more names for never-write.
    until(1, "read", "steps may read it and back it up"),
    until(1, "back-up", "steps may read it and back it up"),
    e("replace", "steps may back it up and write it"),
    e("create", "a partition the job creates and then writes"),
    e("resize", "steps may change its size (and write it)"),
    e("remove", "steps may remove it (and anything a resize may do)"),
];

/// What a step does to a partition.
pub const ACTIONS: &[Entry] = &[
    e("reads", "reads it"),
    e("backs_up", "backs it up to the computer"),
    e("writes", "writes its content"),
    e("creates", "creates it"),
    e("resizes", "changes its size"),
    e("removes", "removes it"),
];

/// The allowed-set table: which step actions each class permits. The classes
/// are not one order: `create` permits writing what it created, never reading
/// or backing up a partition that existed before. Format 1's `read` and
/// `back-up` are `never-write`.
pub fn class_allows(class: &str, action: &str) -> bool {
    let allowed: &[&str] = match class {
        "never-write" => &["reads", "backs_up"],
        "read" => &["reads", "backs_up"],
        "back-up" => &["reads", "backs_up"],
        "replace" => &["reads", "backs_up", "writes"],
        "create" => &["creates", "writes"],
        "resize" => &["reads", "backs_up", "writes", "resizes"],
        "remove" => &["reads", "backs_up", "writes", "resizes", "removes"],
        _ => &[],
    };
    allowed.contains(&action)
}

pub const ROLES: &[Entry] = &[
    e("partition-table", "the disk's partition table, as one object"),
    e("esp", "an EFI system partition"),
    e("os", "a partition that belongs to an operating system inspecting found"),
    e("free-space", "unpartitioned space on the target disk"),
    since(5, "disk-partition", "every partition of the target disk, whatever it holds"),
    since(
        2,
        "disk",
        "a whole disk the job writes to, as one object: its partition table and every partition",
    ),
];

pub const SELECTORS: &[Entry] = &[
    e("name", "one partition by name"),
    e("names", "several partitions by name"),
    e("pattern", "names matching a pattern; `*` stands for any run of characters"),
    e("type", "a partition type (a GPT type GUID)"),
    e("role", "a role (see the roles)"),
];

pub const BACKUP_MEANS: &[Kind] = &[
    Kind {
        id: "fastboot-fetch",
        doc: "the boot loader sends a partition's content back (fastboot fetch)",
        backends: &["android-bootloader"],
        modes: &["fastboot"],
        params: &[],
    },
    Kind {
        id: "fastboot-getvar",
        doc: "values the boot loader answers (slot flags, partition sizes)",
        backends: &["android-bootloader"],
        modes: &["fastboot"],
        params: &[],
    },
    Kind {
        id: "emergency-read",
        doc: "read over the emergency download mode",
        backends: &["android-bootloader"],
        modes: &["emergency-download"],
        params: &[],
    },
    Kind {
        id: "glassine-read",
        doc: "a GlassineOS environment on the device reads partitions and sends them to the computer over USB",
        backends: &["android-bootloader"],
        modes: &["glassine-ram", "glassine-usb"],
        params: &[],
    },
    Kind {
        id: "block-read",
        doc: "read the block device on the machine itself",
        backends: &["uefi-pc"],
        modes: &["local"],
        params: &[],
    },
    Kind {
        id: "efi-variables",
        doc: "read the firmware's boot variables",
        backends: &["uefi-pc"],
        modes: &["local"],
        params: &[],
    },
];

pub const BACKUP_CHECKS: &[Entry] = &[e(
    "read-back-compare",
    "read back from the computer and compared with what was read from the machine",
)];

pub const BOOT_SETTING_KINDS: &[Kind] = &[
    Kind {
        id: "boot-loader",
        doc: "the boot loader itself",
        backends: &["android-bootloader"],
        modes: &[],
        params: &[],
    },
    Kind {
        id: "slot-flags",
        doc: "the A/B slot flags: active, priority, tries, successful, unbootable",
        backends: &["android-bootloader"],
        modes: &[],
        params: &[
            p_since(
                3,
                "entry",
                T::Text,
                false,
                "the partition whose table entry holds a slot's flags, with {slot} for the slot letter (boot_{slot}); a set-boot-slot step in a glassine-ram mode writes them there",
            ),
            p_since(
                3,
                "bits",
                T::Text,
                false,
                "the entry's attribute bits that hold the flags: a 64-bit mask in hex (0x...)",
            ),
            p_since(
                3,
                "pinned",
                T::Text,
                false,
                "the flags of a slot a step pins (active, the highest priority, its tries, successful), in hex inside bits",
            ),
            p_since(
                3,
                "fallback",
                T::Text,
                false,
                "the flags every other slot gets when one is pinned (bootable at a lower priority), in hex inside bits",
            ),
            p_since(
                3,
                "unbootable",
                T::Text,
                false,
                "the flags of a slot a step marks unbootable, in hex inside bits",
            ),
        ],
    },
    Kind {
        id: "firmware-boot-entry",
        doc: "a UEFI boot entry",
        backends: &["uefi-pc"],
        modes: &[],
        params: &[],
    },
    Kind {
        id: "firmware-boot-order",
        doc: "the UEFI boot order",
        backends: &["uefi-pc"],
        modes: &[],
        params: &[],
    },
];

pub const ARTIFACT_ROLES: &[Entry] = &[
    e("base", "the GlassineOS base"),
    e("kernel", "the kernel (with its boot image where the device needs one)"),
    e("initramfs", "the GlassineOS initramfs of a kernel set's initrd (a PC), or that whole initrd"),
    e("boot-loader", "a boot loader"),
    e("recovery", "the GlassineOS recovery"),
    e("partition-layout", "the partition layout the installation makes"),
    e(
        "ram-environment",
        "a GlassineOS environment the boot loader starts from memory; it writes only the ranges the installer arms",
    ),
    // From format 6 on (ARTIFACT_ROLES_SINCE_6): keep them last.
    e(
        "loader-partition",
        "the first contents of the raw boot partition: its region table, the GlassineOS loader and the loader record",
    ),
];

/// The artifact roles that exist from format 6 on; they stand last in [`ARTIFACT_ROLES`].
pub const ARTIFACT_ROLES_SINCE_6: &[&str] = &["loader-partition"];

/// The artifact roles of `format`.
pub fn artifact_roles(format: i64) -> &'static [Entry] {
    let n = ARTIFACT_ROLES.len();
    if format >= 6 {
        ARTIFACT_ROLES
    } else {
        &ARTIFACT_ROLES[..n - ARTIFACT_ROLES_SINCE_6.len()]
    }
}

pub const STEP_KINDS: &[Kind] = &[
    Kind {
        id: "back-up",
        doc: "reads what the step's backs_up names and the boot settings it names, stores them on the computer and checks them by reading back",
        backends: &["android-bootloader", "uefi-pc"],
        modes: &["fastboot", "android-adb", "emergency-download", "glassine-ram", "local"],
        params: &[],
    },
    Kind {
        id: "write-boot-loader",
        doc: "writes a boot loader artifact over the boot loader partition",
        backends: &["android-bootloader"],
        modes: &["fastboot", "emergency-download"],
        params: &[
            p("artifact", T::Artifact, true, "the boot loader to write"),
            p("partition", T::Partition, true, "the partition it goes to"),
        ],
    },
    Kind {
        id: "write-partition-table",
        doc: "writes a new partition table from the layout artifact: its backup copy first, then the primary; never through a boot loader verb its mode marks never-use",
        backends: &["android-bootloader"],
        modes: &["fastboot", "emergency-download", "glassine-ram"],
        params: &[
            p("artifact", T::Artifact, true, "the layout"),
            p("renames", T::Renames, false, "partitions the layout renames in place, old = new"),
            p_since(
                2,
                "partitions",
                T::NewPartitions,
                false,
                "partitions the layout creates whose size the plan checks, each with its fixed size",
            ),
        ],
    },
    Kind {
        id: "write-image",
        doc: "writes an artifact as a raw image to one partition",
        backends: &["android-bootloader", "uefi-pc"],
        modes: &["fastboot", "emergency-download", "glassine-ram", "local"],
        params: &[p("artifact", T::Artifact, true, "what is written"), p("partition", T::Partition, true, "where")],
    },
    Kind {
        id: "write-base",
        doc: "puts the base and the first deployment on the system partition",
        backends: &["android-bootloader", "uefi-pc"],
        modes: &["fastboot", "local", "glassine-ram", "glassine-usb"],
        params: &[
            p("artifact", T::Artifact, true, "the base"),
            p("partition", T::Partition, true, "the system partition"),
        ],
    },
    Kind {
        id: "set-boot-slot",
        doc: "changes the A/B slot flags (in a glassine-ram mode: the flags in the partition table's entries, backup copy first)",
        backends: &["android-bootloader"],
        modes: &["fastboot", "glassine-ram"],
        params: &[
            p("slot", T::Slot, true, "the slot"),
            p("pin", T::Bool, false, "active, highest priority, marked successful"),
            p("unbootable", T::Bool, false, "marked unbootable, so it is never fallen back to"),
        ],
    },
    Kind {
        id: "create-partitions",
        doc: "creates partitions in the target disk's free space",
        backends: &["uefi-pc"],
        modes: &["local"],
        params: &[p("partitions", T::NewPartitions, true, "the partitions, in order")],
    },
    Kind {
        id: "remove-partitions",
        doc: "removes the partitions of one operating system",
        backends: &["uefi-pc"],
        modes: &["local"],
        params: &[],
    },
    Kind {
        id: "write-boot-files",
        doc: "makes the boot partition's file system and puts on it the loader (at its own path and the removable-media path), the first kernel set, the recovery image, the default splash and both slots of the loader record (GlassineOS/boot docs/boot-partition.md)",
        backends: &["uefi-pc"],
        modes: &["local"],
        params: &[
            p("artifact", T::Artifact, true, "the kernel"),
            p("initramfs", T::Artifact, false, "the kernel set's initramfs (needed on a PC)"),
            p("loader", T::Artifact, false, "the loader the firmware starts (needed on a PC)"),
            p("partition", T::Partition, true, "the boot partition"),
        ],
    },
    Kind {
        id: "add-boot-entry",
        doc: "adds a firmware boot entry for GlassineOS and puts it first in the boot order",
        backends: &["uefi-pc"],
        modes: &["local"],
        params: &[p("partition", T::Partition, true, "the partition the entry starts from")],
    },
    // From format 3 on (STEP_KINDS_SINCE_3): keep them last.
    Kind {
        id: "copy-partition",
        doc: "copies one partition of the device to another of the same size on the device, and checks the copy by reading it back",
        backends: &["android-bootloader"],
        modes: &["glassine-ram"],
        params: &[
            p("from", T::Text, true, "the partition copied, which the step reads"),
            p("partition", T::Partition, true, "the partition it goes to"),
        ],
    },
    Kind {
        id: "patch-boot-image",
        doc: "changes the stock boot image in one partition in place so the system on it mounts its own slot's vendor partition (the vendor entry's fsmgr_flags in the kernel's appended device tree, wait to slotselect), recomputes the header's id, clears a verified-boot 1.0 signature, and checks the write by reading it back; it refuses an image it doesn't recognize and changes nothing then",
        backends: &["android-bootloader"],
        modes: &["glassine-ram"],
        params: &[p("partition", T::Partition, true, "the partition holding the boot image")],
    },
    // From format 6 on (STEP_KINDS_SINCE_6): after format 3's.
    Kind {
        id: "restore-partition",
        doc: "puts back what one partition held before the installation, from the backup, and checks the write by reading it back; the partition has the size it had; a plan without the backup has no such step",
        backends: &["android-bootloader"],
        modes: &["glassine-ram"],
        params: &[p("partition", T::Partition, true, "the partition, in the backed-up table and in the new one")],
    },
];

/// The step kinds that exist from format 3 on; in [`STEP_KINDS`] only format 6's
/// stand after them.
pub const STEP_KINDS_SINCE_3: &[&str] = &["copy-partition", "patch-boot-image"];

/// The step kinds that exist from format 6 on; they stand last in [`STEP_KINDS`].
pub const STEP_KINDS_SINCE_6: &[&str] = &["restore-partition"];

/// The step kinds of `format`.
pub fn step_kinds(format: i64) -> &'static [Kind] {
    let n = STEP_KINDS.len();
    if format >= 6 {
        STEP_KINDS
    } else if format >= 3 {
        &STEP_KINDS[..n - STEP_KINDS_SINCE_6.len()]
    } else {
        &STEP_KINDS[..n - STEP_KINDS_SINCE_6.len() - STEP_KINDS_SINCE_3.len()]
    }
}

/// The mode kinds a step kind runs in from format 3 on only, as (step kind,
/// mode kind): the RAM environment writes from format 3.
pub const STEP_MODES_SINCE_3: &[(&str, &str)] = &[
    ("write-partition-table", "glassine-ram"),
    ("write-image", "glassine-ram"),
    ("write-base", "glassine-ram"),
    ("set-boot-slot", "glassine-ram"),
];

/// The mode kinds a step of kind `k` runs in, in `format`.
pub fn step_modes(k: &Kind, format: i64) -> Vec<&'static str> {
    k.modes
        .iter()
        .copied()
        .filter(|m| format >= 3 || !STEP_MODES_SINCE_3.contains(&(k.id, *m)))
        .collect()
}

/// The operations of a mode kind that exist from format 3 on only, as (mode
/// kind, operation).
pub const OPERATIONS_SINCE_3: &[(&str, &str)] = &[
    ("fastboot", "reboot-recovery"),
    ("fastboot", "flash-partition-table"),
    ("glassine-ram", "write"),
];

/// The operations of mode kind `m` a departure may name in `format`.
pub fn operations(m: &ModeKind, format: i64) -> Vec<&'static str> {
    m.operations
        .iter()
        .copied()
        .filter(|o| format >= 3 || !OPERATIONS_SINCE_3.contains(&(m.id, *o)))
        .collect()
}

/// What an entry meant before format 3, where format 3 changed its meaning
/// (`mode:<id>` for a mode kind, `step:<id>` for a step kind): an earlier
/// format's schema keeps the earlier text.
pub const DOCS_BEFORE_3: &[(&str, &str)] = &[
    (
        "mode:glassine-ram",
        "a GlassineOS environment the boot loader starts from memory (the ram-environment artifact), over USB; it reads the device's storage and changes nothing (not built yet)",
    ),
    (
        "step:write-partition-table",
        "writes a new partition table from the layout artifact: its backup copy first, then the primary",
    ),
    ("step:set-boot-slot", "changes the A/B slot flags"),
];

/// The meaning of entry `key` (`mode:<id>` or `step:<id>`) in `format`.
pub fn doc_in(key: &str, doc: &'static str, format: i64) -> &'static str {
    match DOCS_BEFORE_3.iter().find(|(k, _)| *k == key) {
        Some((_, d)) if format < 3 => d,
        _ => doc,
    }
}

pub fn step_kind(id: &str) -> Option<&'static Kind> {
    STEP_KINDS.iter().find(|k| k.id == id)
}

/// A capability id. `safe_boot`: a device lacking it is refused (001 FR-016).
/// `artifact`: the artifact role that brings it; while the description says
/// the capability `needs` something, the release doesn't have that artifact,
/// so an installation is refused for people and a developer's plan leaves
/// out the steps that write it (001 FR-016a, 002 FR-022).
#[derive(Debug)]
pub struct Capability {
    pub id: &'static str,
    pub doc: &'static str,
    pub safe_boot: bool,
    pub artifact: Option<&'static str>,
}

pub const CAPABILITIES: &[Capability] = &[
    Capability {
        id: "start-kernel",
        doc: "starts a GlassineOS kernel of the installation's choice",
        safe_boot: true,
        artifact: None,
    },
    Capability {
        id: "fallback-boot",
        doc: "falls back to the previous boot when a new one isn't accepted",
        safe_boot: false,
        artifact: None,
    },
    Capability {
        id: "trial-boot",
        doc: "a one-shot trial boot of a new kernel or deployment",
        safe_boot: false,
        artifact: None,
    },
    Capability {
        id: "recovery",
        doc: "the GlassineOS recovery",
        safe_boot: false,
        artifact: Some("recovery"),
    },
    Capability {
        id: "keep-stock",
        doc: "keeps the stock system next to GlassineOS",
        safe_boot: false,
        artifact: None,
    },
    Capability {
        id: "secondary-recovery",
        doc: "the kept system's own recovery stays reachable",
        safe_boot: false,
        artifact: None,
    },
    Capability {
        id: "choose-at-start",
        doc: "the person picks the system at start-up",
        safe_boot: false,
        artifact: None,
    },
];

pub const CAPABILITY_STATUS: &[Entry] = &[
    e("have", "the installed device has it"),
    e("lack", "the installed device does not have it"),
    e("needs", "it has it when something else is there (say what in `with`)"),
];

pub const ESCAPE_LEAVES: &[Entry] = &[
    e("previous-system-starts", "the system the device had before starts"),
    e("glassine-starts", "GlassineOS starts"),
    e("installer-can-finish", "the installer can finish the job"),
    e("installer-can-undo", "the installer can undo the job"),
    e("special-hardware", "only special hardware helps (name it in `hardware`)"),
];

pub const JOBS: &[Entry] = &[
    e("install", "install GlassineOS"),
    e("repair", "put boot and recovery back, keep deployments and the person's storage"),
    e("reinstall", "a fresh deployment, keep the person's storage"),
    e("back-to-stock", "restore the backup"),
];

pub const CHOICE_SOURCES: &[Entry] = &[e("fixed", "options listed in the description"), e("disks", "one of the disks inspecting found")];

pub const CHOICE_TEMPLATES: &[Entry] = &[e("systems", "repeated for each operating system inspecting found")];

/// Choices that are settings of the installed system (001 FR-012d): where a
/// description has one, the uefi-pc backend writes the person's answer with
/// the boot partition's files as boot's settings record
/// (GlassineOS/boot `docs/boot-partition.md`, "The settings record"), the
/// key being the choice's id. A setting choice has fixed options.
pub const SETTING_CHOICES: &[Entry] = &[
    e("language", "the language the installed system starts in"),
    e("keyboard", "the keyboard layout the installed system starts with"),
];

/// The backends that write setting choices.
pub const SETTING_BACKENDS: &[&str] = &["uefi-pc"];

pub const SYSTEM_KINDS: &[&str] = &["windows", "linux", "macos", "android", "other"];

/// The standard state ids (FR-009); a description may add others.
pub const STANDARD_STATES: &[&str] = &["stock", "prepared", "installed"];

/// The fastboot variables a report shows with their value; any other variable
/// is shown by name only. `<name>` stands for one partition or slot.
pub const REPORT_FASTBOOT_VARS: &[&str] = &[
    "product",
    "variant",
    "hw-revision",
    "unlocked",
    "secure",
    "kernel",
    "max-download-size",
    "slot-count",
    "current-slot",
    "version-bootloader",
    "version-baseband",
    "erase-block-size",
    "logical-block-size",
    "is-userspace",
    "partition-size:<name>",
    "partition-type:<name>",
    "has-slot:<name>",
    "slot-successful:<name>",
    "slot-unbootable:<name>",
    "slot-retry-count:<name>",
];

/// The Android properties a report shows with their value.
pub const REPORT_ANDROID_PROPS: &[&str] = &[
    "ro.product.device",
    "ro.product.model",
    "ro.product.manufacturer",
    "ro.product.brand",
    "ro.board.platform",
    "ro.hardware",
    "ro.build.version.release",
    "ro.build.version.sdk",
    "ro.product.cpu.abi",
    "ro.boot.slot_suffix",
    "ro.treble.enabled",
];

/// Matches `name` against a list where `<name>` (after a `:`) stands for one segment.
pub fn in_name_list(list: &[&str], name: &str) -> bool {
    list.iter().any(|l| match l.strip_suffix("<name>") {
        Some(prefix) => name.len() > prefix.len() && name.starts_with(prefix) && !name[prefix.len()..].contains(':'),
        None => *l == name,
    })
}
