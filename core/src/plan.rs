// SPDX-License-Identifier: GPL-2.0-or-later
//! The dry-run plan (001 FR-003, FR-005; 002 FR-014a, FR-016a, FR-023): what a
//! job would do, derived from the steps the choices select, checked against
//! the partition rules, with its space, capabilities and escapes. Planning
//! writes nothing; this module has no way to.

use crate::facts::{Snapshot, Truth, test};
use crate::format1::{Description, Scalar, Step, When};
use crate::recognize::{Outcome, Recognition, StateResult};
use crate::validate::glob;
use crate::vocab;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub const PLAN_FORMAT: i64 = 1;
const ESP_TYPE: &str = "c12a7328-f81f-11d2-ba4b-00a0c93ec93b";

/// The flow's own choices, the same on every machine (001 FR-009, FR-009a;
/// 002 FR-024a): whether the plan makes the full backup, and where it goes.
/// No description has a choice with these ids.
pub const BACKUP_CHOICE: &str = "backup";
pub const BACKUP_TO_CHOICE: &str = "backup-to";
pub const RESERVED_CHOICES: &[&str] = &[BACKUP_CHOICE, BACKUP_TO_CHOICE];
/// What switching the backup off costs, as the plan states it (FR-009a).
pub const BACKUP_OFF_CONSEQUENCE: &str =
    "Without the backup there is no way back to the maker's system and no repair from the backup. The values unique to the device are still kept.";
/// What each image holds and how it is stored (001 FR-009).
pub const IMAGE_HOLDS: &str = "the partition table and every partition";
pub const IMAGE_STORED: &str = "compressed; only the used blocks where the file system tells them, every block elsewhere";

#[derive(Debug, Clone, Default)]
pub struct Input {
    /// `choice=option`, and for a template `choice.N=option` (N = the system's number).
    pub choices: BTreeMap<String, String>,
    /// Answers to the special-hardware questions: `emergency-cable=yes|no`.
    pub hardware: BTreeMap<String, bool>,
    /// A developer who asked to run untried write steps (Scenario 4).
    pub developer: bool,
    pub job: Option<String>,
    /// Free space on the computer for the backup, when known.
    pub free_bytes: Option<u64>,
    /// The installer release's manifest (002 FR-019a), when there is one: the
    /// least sizes a new partition's `at_least = "release:<role>"` reads.
    pub release: Option<crate::release::Release>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    Ready,
    /// Needs an answer first (special hardware).
    NeedsAnswers,
    /// Only for a developer who asked: untried write steps.
    DeveloperOnly,
    Refused,
}

#[derive(Debug, Clone, Serialize)]
pub struct Plan {
    pub plan_format: i64,
    pub description: String,
    pub device: String,
    pub mode: String,
    pub state: Option<String>,
    pub job: Option<String>,
    pub status: Status,
    pub reasons: Vec<String>,
    /// Refused only because the release doesn't have an artifact yet: a
    /// developer who asks may run it without (001 FR-016a).
    pub developer_may: bool,
    pub questions: Vec<Question>,
    pub choices: Vec<ChoiceMade>,
    pub systems: Vec<SystemOutcome>,
    pub partitions: Vec<PartitionPlan>,
    /// Partitions no step names and no backup image holds.
    pub untouched_partitions: usize,
    /// Partitions no step names that a backup image holds (read, never written).
    pub imaged_partitions: usize,
    pub boot_settings: Vec<BootSettingPlan>,
    pub backup: BackupPlan,
    pub keeps: Keeps,
    pub space: Space,
    pub capabilities: Vec<CapabilityPlan>,
    pub steps: Vec<StepPlan>,
    pub untried_steps: Vec<String>,
    /// Steps a developer's plan leaves out (001 FR-016a, 002 FR-022).
    pub left_out: Vec<LeftOut>,
    /// What the person should know that doesn't refuse the plan (an unknown
    /// Secure Boot state, for example).
    pub notes: Vec<String>,
    /// What the choice to erase the whole target disk takes with it; only
    /// where that choice is made.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub erase: Option<ErasePlan>,
    /// Set when the disk GlassineOS goes on lacks room: the ways the person can
    /// make it, each a choice of the plan (001 FR-012g).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub make_room: Option<MakeRoom>,
}

/// The ways to make room on a disk that is too small, as choices the person
/// makes: replacing the systems on it, or erasing it whole. Never preselected.
#[derive(Debug, Clone, Serialize)]
pub struct MakeRoom {
    pub disk: u32,
    pub free: u64,
    pub needs: u64,
    pub lacks: u64,
    /// The systems on the disk not yet chosen to be replaced.
    pub replace: Vec<RoomSystem>,
    /// Erasing the whole disk is offered (and not chosen yet).
    pub erase: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct RoomSystem {
    /// The choice that replaces it (`systems.N`) and its value.
    pub choice: String,
    pub value: String,
    /// `system N (kind)`, as in the plan's systems.
    pub system: String,
    pub name: Option<String>,
}

/// Everything an erased disk loses, as inspecting knows it (001 FR-012a).
#[derive(Debug, Clone, Serialize)]
pub struct ErasePlan {
    pub disk: u32,
    /// The disk's size and, where known, what it is.
    pub disk_size: u64,
    pub model: Option<String>,
    pub partitions: Vec<LostPartition>,
    /// Firmware boot entries that start from this disk: they stay in the
    /// firmware's list, but what they start is gone.
    pub boot_entries: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct LostPartition {
    pub index: u32,
    pub size: u64,
    /// What the installer knows of it, in words: the system it holds, an
    /// encrypted volume whose contents it can't know, its file system, or
    /// that it has nothing it can tell.
    pub what: String,
    /// The partition's name in the table, where it has one.
    pub name: Option<String>,
}

/// Said of a partition the installer can tell nothing about.
pub const UNKNOWN_DATA: &str = "unknown data";

/// What the installer knows of a partition, in words.
pub fn describe_partition(p: &crate::facts::Partition) -> String {
    let t = p.type_guid.as_deref().unwrap_or_default().to_ascii_lowercase();
    let kind = p.fs.as_ref().map(|f| f.kind.as_str());
    if let Some(os) = p.fs.as_ref().and_then(|f| f.os.as_ref()) {
        return format!("{os} ({})", kind.unwrap_or("file system"));
    }
    if t == crate::table::ESP_TYPE || t == "0xef" {
        return "EFI system partition (the boot files of the systems on this disk)".into();
    }
    match kind {
        Some("crypto_LUKS") => match p.boots.first() {
            Some(b) => format!("{b}, on an encrypted volume (LUKS)"),
            None => format!("{} (LUKS)", crate::pcfacts::ENCRYPTED),
        },
        Some("swap") => "swap space".into(),
        Some(k) => match p.boots.first() {
            Some(b) => format!("{b} ({k} file system)"),
            None => format!("{k} file system"),
        },
        None => UNKNOWN_DATA.into(),
    }
}

/// Why a plan that makes the firmware start GlassineOS is refused while
/// Secure Boot is on, and the way out (boot 010 FR-036).
/// A system's kind as a person reads it.
fn kind_name(kind: &str) -> &str {
    match kind {
        "linux" => "Linux",
        "windows" => "Windows",
        "macos" => "macOS",
        k => k,
    }
}

/// The choice that erases the whole target disk, and its value.
pub const ERASE_CHOICE: &str = "erase-disk";
pub const ERASE_VALUE: &str = "erase";

pub const SECURE_BOOT_ON: &str = "Secure Boot is on: the firmware would refuse to start GlassineOS, \
     whose loader isn't signed for it. Switch it off in the firmware's set-up: restart the PC and \
     open the set-up with the key it names while it starts (often F2, F10, Del or Esc; from \
     Windows: Settings, System, Recovery, Advanced startup, Restart now, then Troubleshoot, \
     Advanced options, UEFI Firmware Settings), set Secure Boot to Disabled (often under Boot \
     or Security), save, and run the check again. Nothing else in the set-up needs changing. If \
     Windows on this PC encrypts its disk (BitLocker or device encryption), have its recovery \
     key at hand: Windows may ask for it after the change";

/// Said when the firmware's variables can't tell Secure Boot's state.
/// How to leave Windows shut down fully, and why it matters: said with a
/// Windows volume that was hibernated or left by Fast Startup (001 FR-016c).
pub const WINDOWS_SHUT_DOWN: &str = "Start Windows and shut it down fully: hold Shift while you \
     choose Shut down, or turn off Fast Startup (Control Panel, Power Options, Choose what the \
     power buttons do, Change settings that are currently unavailable, untick Turn on fast \
     startup) and then shut down. A hibernated Windows comes back to the state it saved, not to \
     what is on the disk: writing next to it, or backing it up and restoring it, can lose data \
     on that volume.";

pub const SECURE_BOOT_UNKNOWN: &str = "Secure Boot's state is unknown here (the firmware's \
     variables can't be read). GlassineOS starts only with Secure Boot off: check it in the \
     firmware's set-up. With it on, the firmware won't start GlassineOS, and the other systems \
     still start.";

/// Said when the firmware has no platform key yet (set-up mode).
pub const SECURE_BOOT_SETUP: &str = "Secure Boot is in set-up mode (no keys enrolled): the \
     firmware starts GlassineOS. If keys are enrolled later, Secure Boot comes on and the \
     firmware no longer starts GlassineOS until it is switched off.";

/// A step a developer's plan leaves out: it writes an artifact the release
/// doesn't have yet, one a capability `needs` (001 FR-016a, 002 FR-022).
#[derive(Debug, Clone, Serialize)]
pub struct LeftOut {
    pub step: String,
    pub artifact: String,
    /// The capability the device ends without.
    pub capability: String,
    /// What is missing, in the description's words (its `with`).
    pub missing: Option<String>,
    /// What each partition the step would write holds instead.
    pub holds_instead: Vec<HoldsInstead>,
}

/// What a partition holds instead: what the last kept step that writes it
/// writes (its artifact, when it has one), or, with no such step, what it
/// holds now.
#[derive(Debug, Clone, Serialize)]
pub struct HoldsInstead {
    pub partition: String,
    pub step: Option<String>,
    pub artifact: Option<String>,
}

impl HoldsInstead {
    /// In words, for the text plan.
    pub fn text(&self) -> String {
        match (&self.step, &self.artifact) {
            (Some(st), Some(a)) => format!("the {a}, which step {st} writes"),
            (Some(st), None) => format!("what step {st} writes"),
            _ => "what it holds now".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Question {
    pub hardware: String,
    pub steps: Vec<String>,
    pub answer: Option<bool>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ChoiceMade {
    pub choice: String,
    pub value: String,
    pub default: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SystemOutcome {
    pub system: String,
    pub outcome: String,
    /// What the system is called, where inspecting could read it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PartitionPlan {
    pub partition: String,
    /// Where inspecting found it: its disk and its number in that disk's
    /// table (a PC's partitions; a step that removes one names it so).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub at: Option<PartAt>,
    pub class: String,
    pub actions: Vec<String>,
    pub size: Option<u64>,
    /// A destroying change: the person's files on it are lost (FR-015).
    pub loses_files: bool,
    pub steps: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PartAt {
    pub disk: u32,
    pub index: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct BootSettingPlan {
    pub id: String,
    pub kind: String,
    pub actions: Vec<String>,
    pub steps: Vec<String>,
}

/// The full backup (001 FR-009, FR-009a): one image per disk the plan writes
/// to, or the person's choice to go without.
#[derive(Debug, Clone, Serialize)]
pub struct BackupPlan {
    /// `full` (the default) or `off`.
    pub choice: String,
    pub default: bool,
    pub images: Vec<DiskImage>,
    pub target: BackupTarget,
    /// What switching the backup off costs, stated whether or not it is off,
    /// so the choice is shown with it (FR-009a).
    pub consequence: String,
    /// With the backup off, the steps whose escape needed it.
    pub escapes_lost: Vec<String>,
}

impl Default for BackupPlan {
    fn default() -> Self {
        BackupPlan {
            choice: "full".into(),
            default: true,
            images: vec![],
            target: BackupTarget {
                kind: "computer".into(),
                disk: None,
            },
            consequence: BACKUP_OFF_CONSEQUENCE.into(),
            escapes_lost: vec![],
        }
    }
}

/// One whole-disk image.
#[derive(Debug, Clone, Serialize)]
pub struct DiskImage {
    pub disk: String,
    pub index: u32,
    /// The disk's kind (nvme, emmc, ...) and size, when inspecting saw them.
    pub kind: Option<String>,
    pub disk_size: Option<u64>,
    pub holds: String,
    pub stored: String,
    /// The image's size as stored: `about` (the description's estimate),
    /// `at-most` (the disk's size, less what its file systems report free
    /// where inspecting could read that) or `unknown`.
    pub estimate: String,
    pub estimate_bytes: Option<u64>,
    pub mode: String,
    pub means: String,
    pub check: String,
    pub step: String,
}

/// Where the backup goes: never a disk the plan writes to. `kind` is
/// `computer`, `installer-media` or `disk` (with its index); never a path.
#[derive(Debug, Clone, Serialize)]
pub struct BackupTarget {
    pub kind: String,
    pub disk: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct Keeps {
    pub unit_values: Vec<String>,
    pub device_files: Vec<String>,
    pub device_data: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct Space {
    pub backup_bytes: u64,
    /// Images known only as at most this much (the disks' sizes): not part of
    /// `total_at_least`, never a reason to refuse.
    pub backup_at_most: u64,
    /// Backed-up items whose size isn't known yet.
    pub backup_unknown: Vec<String>,
    pub artifact_bytes: u64,
    pub artifacts_unknown: Vec<String>,
    /// At least this much; exact only when both unknown lists are empty.
    pub total_at_least: u64,
    pub exact: bool,
    /// Room on the disk GlassineOS goes on, where the plan makes partitions.
    pub disk: Option<DiskSpace>,
    /// The new partitions whose least size the release states (002 FR-019a).
    pub minimums: Vec<Minimum>,
}

/// What the new partitions need on their disk and what it has (001: not
/// enough space is refused at the plan, with the space it lacks).
#[derive(Debug, Clone, Serialize)]
pub struct DiskSpace {
    pub disk: u32,
    /// The largest unpartitioned region, plus what the plan removes there.
    pub free: u64,
    /// The fixed sizes and the least each relative size may be.
    pub needs: u64,
    /// How much more the disk would need: 0 when it fits.
    pub lacks: u64,
    /// False while a least size the release states isn't known yet: then
    /// `needs` counts it as nothing, and only what is known can refuse.
    pub exact: bool,
}

/// A new partition whose least size comes from the release (`at_least =
/// "release:<role>"`): what the release asks and, for a fixed size, what the
/// partition is.
#[derive(Debug, Clone, Serialize)]
pub struct Minimum {
    pub partition: String,
    /// The artifact role whose least size it is (`base`: the system partition).
    pub role: String,
    /// What the release states; None while it isn't known yet (no release,
    /// or one that doesn't state it).
    pub at_least: Option<u64>,
    /// A fixed partition's size (what inspecting saw, where it saw the partition, else
    /// the description's); None for a relative size, which `disk` checks.
    pub size: Option<u64>,
    /// How much more a fixed partition would need: 0 when it fits or isn't known.
    pub lacks: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct CapabilityPlan {
    pub id: String,
    pub status: String,
    pub with: Option<String>,
    pub tried: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct EscapePlan {
    pub leaves: String,
    pub hardware: Option<String>,
    pub way_out: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct StepPlan {
    pub id: String,
    pub kind: String,
    pub mode: String,
    pub done: Truth,
    pub writes: bool,
    pub tried: bool,
    pub point_of_no_return: bool,
    pub safe_stop: bool,
    pub on_failure: EscapePlan,
    pub on_interruption: EscapePlan,
}

/// One partition (or the partition table) as the plan sees it.
#[derive(Debug, Clone)]
struct Part {
    display: String,
    /// The disk it is on.
    disk: Option<u32>,
    /// Its number in that disk's table, where inspecting found it there.
    index: Option<u32>,
    name: Option<String>,
    size: Option<u64>,
    type_guid: Option<String>,
    roles: BTreeSet<String>,
}

fn refused(d: Option<&Description>, facts: &Snapshot, state: Option<String>, reasons: Vec<String>) -> Plan {
    Plan {
        plan_format: PLAN_FORMAT,
        description: d.map(|d| d.id.clone()).unwrap_or_default(),
        device: d.map(|d| d.texts.name.clone()).unwrap_or_default(),
        mode: facts.mode.clone(),
        state,
        job: None,
        status: Status::Refused,
        reasons,
        developer_may: false,
        questions: vec![],
        choices: vec![],
        systems: vec![],
        partitions: vec![],
        untouched_partitions: 0,
        imaged_partitions: 0,
        boot_settings: vec![],
        backup: BackupPlan::default(),
        keeps: Keeps::default(),
        space: Space::default(),
        capabilities: vec![],
        steps: vec![],
        untried_steps: vec![],
        left_out: vec![],
        notes: vec![],
        erase: None,
        make_room: None,
    }
}

/// An instance of a step: `for_each` steps run once per item.
struct Inst<'a> {
    id: String,
    step: &'a Step,
    item: Option<usize>,
}

pub fn plan(ds: &[&Description], facts: &Snapshot, rec: &Recognition, input: &Input) -> Plan {
    let (d, state) = match (&rec.outcome, rec.matched(ds)) {
        (
            Outcome::Match {
                state: StateResult::Decided { state },
                ..
            },
            Some(d),
        ) => (d, state.clone()),
        (
            Outcome::Match {
                state: StateResult::Undetermined { needs_modes, .. },
                ..
            },
            Some(d),
        ) => {
            return refused(
                Some(d),
                facts,
                None,
                vec![format!(
                    "the install state can't be told in this mode; restart the device into {}, or say which state it is in",
                    needs_modes.join(" or ")
                )],
            );
        }
        (Outcome::Match { state, .. }, Some(d)) => {
            return refused(
                Some(d),
                facts,
                None,
                vec![format!("the install state is unclear ({state:?}): treated as unsupported")],
            );
        }
        (Outcome::Undetermined { needs_modes, .. }, _) => {
            return refused(
                None,
                facts,
                None,
                vec![format!("not recognised in this mode; restart the device into {}", needs_modes.join(" or "))],
            );
        }
        (Outcome::Conflict { ids }, _) => {
            return refused(
                None,
                facts,
                None,
                vec![format!("signals contradict each other (descriptions {}): unsupported", ids.join(", "))],
            );
        }
        (Outcome::Ambiguous { ids }, _) => {
            return refused(
                None,
                facts,
                None,
                vec![format!("matches {} and none refines the other: unsupported", ids.join(" and "))],
            );
        }
        _ => return refused(None, facts, None, vec!["matches no description: unsupported".into()]),
    };
    let mut reasons = Vec::new();

    // The job for this state.
    let job = match &input.job {
        Some(j) => d.jobs.iter().find(|x| x.id == *j && x.states.contains(&state)),
        None => d
            .jobs
            .iter()
            .find(|x| x.id == "install" && x.states.contains(&state))
            .or_else(|| d.jobs.iter().find(|x| x.states.contains(&state))),
    };
    let Some(job) = job else {
        return refused(Some(d), facts, Some(state.clone()), vec![format!("no job is offered in state {state:?}")]);
    };

    // Choices, with their defaults.
    let mut made = Vec::new();
    let mut values: BTreeMap<String, String> = BTreeMap::new();
    for c in &d.choices {
        let keys: Vec<String> = match &c.for_each {
            Some(_) => (0..facts.systems.len()).map(|i| format!("{}.{}", c.id, i + 1)).collect(),
            None => vec![c.id.clone()],
        };
        for k in keys {
            let (v, default) = match input.choices.get(&k) {
                Some(v) => (v.clone(), false),
                None => (c.default.clone(), true),
            };
            let ok = match c.source.as_str() {
                "fixed" => c.options.iter().any(|o| o.id == v),
                _ => v == "first" || disk_index(&v).is_some_and(|n| facts.storage.as_ref().is_some_and(|s| s.disks.iter().any(|d| d.index == n))),
            };
            if !ok {
                reasons.push(format!("{v:?} is not an option of {k:?}"));
            }
            values.insert(k.clone(), v.clone());
            made.push(ChoiceMade { choice: k, value: v, default });
        }
    }
    // The flow's own choices (FR-009, FR-009a).
    let backup_to_default = if facts.mode == "local" { "installer-media" } else { "computer" };
    for (k, default) in [(BACKUP_CHOICE, "full"), (BACKUP_TO_CHOICE, backup_to_default)] {
        let (v, is_default) = match input.choices.get(k) {
            Some(v) => (v.clone(), false),
            None => (default.to_string(), true),
        };
        let ok = match k {
            BACKUP_CHOICE => v == "full" || v == "off",
            _ => v == backup_to_default || disk_index(&v).is_some_and(|n| facts.storage.as_ref().is_some_and(|s| s.disks.iter().any(|d| d.index == n))),
        };
        if !ok {
            reasons.push(format!("{v:?} is not an option of {k:?}"));
        }
        values.insert(k.to_string(), v.clone());
        made.push(ChoiceMade {
            choice: k.to_string(),
            value: v,
            default: is_default,
        });
    }
    for k in input.choices.keys() {
        if !values.contains_key(k) {
            reasons.push(format!("no choice {k:?}"));
        }
    }
    let backup_on = values.get(BACKUP_CHOICE).map(String::as_str) != Some("off");
    let holds = |w: &When, item: Option<usize>| -> bool {
        let key = match (d.choice(&w.choice).and_then(|c| c.for_each.as_ref()), item) {
            (Some(_), Some(i)) => format!("{}.{}", w.choice, i + 1),
            _ => w.choice.clone(),
        };
        values.get(&key) == Some(&w.equals)
    };

    // The target disk, for PCs: never the installer's own (by default the
    // first fixed disk besides it).
    let installer_disk = facts.storage.as_ref().and_then(|s| s.installer_disk.as_ref()).map(|i| i.index);
    let disks_choice = d.choices.iter().find(|c| c.source == "disks");
    let target_disk: Option<u32> = disks_choice.and_then(|c| {
        let v = values.get(&c.id)?;
        disk_index(v).or_else(|| {
            let disks = &facts.storage.as_ref()?.disks;
            let others = || disks.iter().filter(|d| Some(d.index) != installer_disk);
            others().find(|d| !d.removable).or_else(|| others().next()).map(|d| d.index)
        })
    });
    if let Some(c) = disks_choice {
        match (target_disk, installer_disk) {
            (Some(t), Some(i)) if t == i => reasons.push(format!(
                "disk {t} is the disk the installer runs from: GlassineOS can't go on it; choose another disk ({})",
                c.id
            )),
            (None, _) if facts.storage.as_ref().is_some_and(|s| !s.disks.is_empty()) => {
                reasons.push("there is no disk to put GlassineOS on besides the one the installer runs from".into())
            }
            _ => {}
        }
    }

    // The artifacts the release doesn't have: those a capability the choices
    // select still `needs`, and those of a capability the release at hand
    // doesn't carry (001 FR-016a, 002 FR-022).
    let lacks = |role: &str| input.release.as_ref().is_some_and(|r| !r.artifacts.contains_key(role));
    let missing: BTreeMap<&str, &crate::format1::CapabilityEntry> = d
        .capabilities
        .iter()
        .filter(|c| c.when.as_ref().is_none_or(|w| holds(w, None)))
        .filter_map(|c| Some((vocab::CAPABILITIES.iter().find(|v| v.id == c.id)?.artifact?, c)))
        .filter(|(a, c)| c.status == "needs" || (c.status == "have" && lacks(a)))
        .collect();
    let artifact_of = |s: &Step| s.params.get("artifact").and_then(|v| v.as_str()).map(str::to_string);

    // The steps the choices select, in their order.
    let mut insts: Vec<Inst> = Vec::new();
    // Without the backup there is nothing to put back.
    let selected = |s: &&Step| s.job == job.id && (backup_on || s.kind != "restore-partition");
    for s in d.steps.iter().filter(selected) {
        if s.for_each.is_some() {
            for i in 0..facts.systems.len() {
                if s.when.iter().all(|w| holds(w, Some(i))) {
                    insts.push(Inst {
                        id: format!("{}.{}", s.id, i + 1),
                        step: s,
                        item: Some(i),
                    });
                }
            }
        } else if s.when.iter().all(|w| holds(w, None)) {
            insts.push(Inst {
                id: s.id.clone(),
                step: s,
                item: None,
            });
        }
    }
    // A developer's plan leaves out the steps that write a missing artifact;
    // for people the installation is refused while one is missing.
    let mut dropped: Vec<Inst> = Vec::new();
    let mut needed_by: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut kept = Vec::new();
    for i in insts {
        match artifact_of(i.step).filter(|a| missing.contains_key(a.as_str())) {
            Some(a) => {
                needed_by.entry(a).or_default().push(i.id.clone());
                if input.developer {
                    dropped.push(i);
                } else {
                    kept.push(i);
                }
            }
            None => kept.push(i),
        }
    }
    let mut people_reasons = Vec::new();
    if !input.developer {
        for (a, ids) in &needed_by {
            let c = missing[a.as_str()];
            people_reasons.push(format!(
                "the installation needs {}: it is refused until that is there (step {} writes it); a developer may install without it",
                c.with.clone().unwrap_or_else(|| format!("the {a}")),
                ids.join(", ")
            ));
        }
    }
    let insts = order(kept);
    let left: BTreeSet<&str> = dropped.iter().map(|i| i.step.id.as_str()).collect();

    // Partitions the table step renames (002 FR-014b): a step or a rule may
    // name one by either name, whichever table inspecting finds.
    let mut alias: BTreeMap<String, String> = BTreeMap::new();
    for s in d.steps.iter().filter(|s| s.job == job.id && s.kind == "write-partition-table") {
        if let Some(toml::Value::Table(r)) = s.params.get("renames") {
            for (old, new) in r {
                if let Some(new) = new.as_str() {
                    alias.insert(old.clone(), new.to_string());
                    alias.insert(new.to_string(), old.clone());
                }
            }
        }
    }

    // Partitions as the facts show them.
    let parts = parts_of(d, facts, target_disk);
    // The disk a partition-table write or a new partition lands on: the
    // system's for a template step, else the target disk, else the first.
    let first_disk = facts.storage.as_ref().and_then(|s| s.disks.first().map(|d| d.index)).unwrap_or(0);
    let disk_for = |item: Option<usize>| -> Option<u32> { item.and_then(|i| facts.systems.get(i)).map(|s| s.disk).or(target_disk).or(Some(first_disk)) };
    let resolve = |r: &str, item: Option<usize>, creating: bool| -> Vec<Part> {
        if let Some(role) = r.strip_prefix("role:") {
            return match role {
                "partition-table" => vec![Part {
                    display: "partition table".into(),
                    disk: disk_for(item),
                    index: None,
                    name: None,
                    size: None,
                    type_guid: None,
                    roles: ["partition-table".to_string()].into(),
                }],
                "os" => match item.and_then(|i| facts.systems.get(i)) {
                    Some(sys) => parts
                        .iter()
                        .filter(|p| sys.partitions.iter().any(|i| p.roles.contains(&format!("part:{}:{i}", sys.disk))))
                        .cloned()
                        .collect(),
                    None => vec![],
                },
                _ => parts.iter().filter(|p| p.roles.contains(role)).cloned().collect(),
            };
        }
        let found = parts
            .iter()
            .find(|p| p.name.as_deref() == Some(r))
            .or_else(|| alias.get(r).and_then(|a| parts.iter().find(|p| p.name.as_deref() == Some(a.as_str()))));
        match found {
            Some(p) => vec![p.clone()],
            None if creating => vec![Part {
                display: r.to_string(),
                disk: disk_for(item),
                index: None,
                name: Some(r.to_string()),
                size: None,
                type_guid: None,
                roles: BTreeSet::new(),
            }],
            None => vec![Part {
                display: format!("{r} (not found)"),
                disk: disk_for(item),
                index: None,
                name: Some(r.to_string()),
                size: None,
                type_guid: None,
                roles: ["missing".to_string()].into(),
            }],
        }
    };
    let deciding = |p: &Part, item: Option<usize>| -> (String, Option<bool>, Option<&crate::format1::PartitionRule>) {
        for rule in &d.partitions {
            if let Some(w) = &rule.when
                && !holds(w, item)
            {
                continue;
            }
            let sel = &rule.select;
            let hit = match (&p.name, sel) {
                (_, s) if s.role.is_some() => p.roles.contains(s.role.as_deref().unwrap_or_default()),
                (_, s) if s.type_guid.is_some() => p
                    .type_guid
                    .as_deref()
                    .is_some_and(|t| t.eq_ignore_ascii_case(s.type_guid.as_deref().unwrap_or_default())),
                (Some(n), s) => std::iter::once(n).chain(alias.get(n)).any(|n| {
                    s.name.as_deref() == Some(n) || s.names.as_ref().is_some_and(|x| x.contains(n)) || s.pattern.as_deref().is_some_and(|pat| glob(pat, n))
                }),
                (None, _) => false,
            };
            if hit {
                return (rule.class.clone(), rule.destroys, Some(rule));
            }
        }
        ("never-write".into(), None, None)
    };

    let mut pplans: BTreeMap<String, PartitionPlan> = BTreeMap::new();
    let mut porder: Vec<String> = Vec::new();
    let mut bplans: BTreeMap<String, BootSettingPlan> = BTreeMap::new();
    let mut steps = Vec::new();
    let mut untried = Vec::new();
    let mut hw: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut backup_bytes = 0u64;
    let mut backup_unknown = BTreeSet::new();
    let mut artifacts_used = BTreeSet::new();
    let mut created: BTreeSet<String> = BTreeSet::new();
    // The disks the plan writes to, and the step that images them.
    let mut touched_disks: BTreeSet<u32> = BTreeSet::new();
    let mut backup_at_most = 0u64;
    let mut disk_step: Option<String> = None;
    for inst in &insts {
        let s = inst.step;
        created.extend(s.creates.iter().cloned());
        let done = all_true(s.done.iter().map(|c| {
            let kind = if c.mode.as_deref() == Some(vocab::INSTALLER_MODE) {
                vocab::INSTALLER_MODE.to_string()
            } else {
                d.mode(c.mode.as_deref().unwrap_or_default()).map(|m| m.kind.clone()).unwrap_or_default()
            };
            test(c, &facts.observe(&c.key, &kind))
        }));
        for (action, list) in s.actions() {
            for r in list {
                if r == "role:disk" {
                    // Whole disks: which ones is known once every step is seen.
                    if action == "backs_up" {
                        disk_step.get_or_insert(inst.id.clone());
                    } else {
                        reasons.push(format!("step {:?} {} a whole disk, which no step may", inst.id, action.replace('_', " ")));
                    }
                    continue;
                }
                for p in resolve(r, inst.item, action == "creates" || s.creates.contains(r) || created.contains(r)) {
                    if p.roles.contains("missing") && action != "creates" {
                        reasons.push(format!(
                            "step {:?} {} {}, which inspecting didn't find",
                            inst.id,
                            action.replace('_', " "),
                            p.display
                        ));
                    }
                    let (class, destroys, rule) = deciding(&p, inst.item);
                    if !vocab::class_allows(&class, action) {
                        reasons.push(format!(
                            "step {:?} goes beyond the rule for {}: it is {class}, which doesn't allow {}",
                            inst.id,
                            p.display,
                            action.replace('_', " ")
                        ));
                    }
                    if action == "backs_up" {
                        match p.size.or_else(|| {
                            rule.and_then(|r| r.back_up.as_ref()).and_then(|b| match &b.size {
                                Some(Scalar::Int(n)) => Some(*n as u64),
                                _ => None,
                            })
                        }) {
                            Some(n) => backup_bytes += n,
                            None => {
                                backup_unknown.insert(p.display.clone());
                            }
                        }
                    }
                    let e = pplans.entry(p.display.clone()).or_insert_with(|| {
                        porder.push(p.display.clone());
                        PartitionPlan {
                            partition: p.display.clone(),
                            at: p.disk.zip(p.index).map(|(disk, index)| PartAt { disk, index }),
                            class: class.clone(),
                            actions: vec![],
                            size: p.size,
                            loses_files: false,
                            steps: vec![],
                        }
                    });
                    if matches!(action, "writes" | "creates" | "resizes" | "removes")
                        && let Some(n) = p.disk
                    {
                        touched_disks.insert(n);
                    }
                    let a = action.replace('_', "-");
                    if !e.actions.contains(&a) {
                        e.actions.push(a);
                    }
                    if !e.steps.contains(&inst.id) {
                        e.steps.push(inst.id.clone());
                    }
                    if matches!(action, "resizes" | "removes") && destroys == Some(true) {
                        e.loses_files = true;
                    }
                }
            }
        }
        for b in &s.boot_settings {
            if let Some(bs) = d.boot_settings.iter().find(|x| x.id == *b) {
                let e = bplans.entry(b.clone()).or_insert_with(|| BootSettingPlan {
                    id: b.clone(),
                    kind: bs.kind.clone(),
                    actions: vec![],
                    steps: vec![],
                });
                // A setting kept in the disk image isn't backed up without it.
                if s.kind == "back-up" && !backup_on && bs.back_up.with.as_deref() == Some("role:disk") {
                    continue;
                }
                let a = if s.kind == "back-up" { "back-up" } else { "change" }.to_string();
                if !e.actions.contains(&a) {
                    e.actions.push(a);
                }
                e.steps.push(inst.id.clone());
                if s.kind == "back-up" && bs.back_up.with.is_none() {
                    match &bs.back_up.size {
                        Some(Scalar::Int(n)) => backup_bytes += *n as u64,
                        _ => {
                            backup_unknown.insert(format!("boot setting {b}"));
                        }
                    }
                }
            }
        }
        if let Some(toml::Value::String(role)) = s.params.get("artifact") {
            artifacts_used.insert(role.clone());
        }
        let tried = s.verified.is_some();
        if !tried && s.writes_anything() && done != Truth::True {
            untried.push(inst.id.clone());
        }
        for e in [&s.escape.failure, &s.escape.interruption] {
            if let Some(h) = &e.hardware {
                let v = hw.entry(h.clone()).or_default();
                if !v.contains(&inst.id) {
                    v.push(inst.id.clone());
                }
            }
        }
        let esc = |e: &crate::format1::EscapeCase| EscapePlan {
            leaves: e.leaves.clone(),
            hardware: e.hardware.clone(),
            way_out: way_out(d, &e.way_out, &left),
        };
        steps.push(StepPlan {
            id: inst.id.clone(),
            kind: s.kind.clone(),
            mode: s.mode.clone(),
            done,
            writes: s.writes_anything(),
            tried,
            point_of_no_return: s.point_of_no_return,
            safe_stop: s.safe_stop,
            on_failure: esc(&s.escape.failure),
            on_interruption: esc(&s.escape.interruption),
        });
    }

    // Secure Boot (boot 010 FR-036): a job that makes the firmware start
    // GlassineOS through a boot entry is refused while the firmware enforces
    // Secure Boot, since it would refuse GlassineOS's loader. Unknown is said,
    // and never refuses by itself.
    let mut notes = Vec::new();
    let enters_firmware = bplans
        .values()
        .any(|b| b.kind == "firmware-boot-entry" && b.actions.iter().any(|a| a == "change"));
    if let Some(fw) = facts.firmware.as_ref().filter(|f| f.kind == "uefi" && enters_firmware) {
        match fw.secure_boot.as_deref() {
            Some("on") => reasons.push(SECURE_BOOT_ON.into()),
            Some("setup") => notes.push(SECURE_BOOT_SETUP.into()),
            Some(_) => {}
            None => notes.push(SECURE_BOOT_UNKNOWN.into()),
        }
    }

    // step makes with `at_least = "release:<role>"`.
    let release_least = |v: Option<&toml::Value>| -> Option<(String, Option<u64>)> {
        let role = v?.as_str()?.strip_prefix("release:")?;
        Some((role.to_string(), input.release.as_ref().and_then(|r| r.min_partition_bytes(role))))
    };
    let mut minimums = Vec::new();
    for inst in &insts {
        let Some(toml::Value::Array(news)) = inst.step.params.get("partitions") else {
            continue;
        };
        for p in news.iter().filter_map(|p| p.as_table()) {
            let Some((role, at_least)) = release_least(p.get("at_least")) else {
                continue;
            };
            let name = p.get("name").and_then(|x| x.as_str()).unwrap_or_default().to_string();
            let fixed = p.get("size").and_then(fixed_size);
            let size = fixed.map(|f| {
                parts
                    .iter()
                    .find(|x| x.name.as_deref() == Some(name.as_str()))
                    .and_then(|x| x.size)
                    .unwrap_or(f)
            });
            let lacks = match (size, at_least) {
                (Some(s), Some(a)) => a.saturating_sub(s),
                _ => 0,
            };
            if lacks > 0 {
                reasons.push(format!(
                    "{name} is too small for this release: its {role} needs at least {} there and it is {}; it lacks {} ({lacks} bytes)",
                    human(at_least.unwrap_or_default()),
                    human(size.unwrap_or_default()),
                    human(lacks)
                ));
            }
            if !minimums.iter().any(|m: &Minimum| m.partition == name) {
                minimums.push(Minimum {
                    partition: name,
                    role,
                    at_least,
                    size,
                    lacks,
                });
            }
        }
    }

    // Room for the new partitions on their disk.
    let mut disk_space = None;
    let mut make_room = None;
    for inst in insts.iter().filter(|i| i.step.kind == "create-partitions") {
        let Some(toml::Value::Array(news)) = inst.step.params.get("partitions") else {
            continue;
        };
        let Some(n) = disk_for(inst.item) else { continue };
        let Some(disk) = facts.storage.as_ref().and_then(|s| s.disks.iter().find(|x| x.index == n)) else {
            continue;
        };
        // A fixed size, else the least a relative size may be; a least the
        // release doesn't state yet counts as nothing and makes it inexact.
        let mut exact = true;
        let needs: u64 = news
            .iter()
            .filter_map(|p| p.as_table())
            .map(|p| {
                if let Some(f) = p.get("size").and_then(fixed_size) {
                    return f;
                }
                match release_least(p.get("at_least")) {
                    Some((_, Some(a))) => a,
                    Some((_, None)) => {
                        exact = false;
                        0
                    }
                    None => p.get("at_least").and_then(fixed_size).unwrap_or(0),
                }
            })
            .sum();
        // What the plan removes on that disk may join the free space; counted
        // whole, so a disk is only refused when even that can't make room.
        let removed: u64 = pplans
            .values()
            .filter(|x| x.actions.iter().any(|a| a == "removes"))
            .filter(|x| parts.iter().any(|p| p.display == x.partition && p.disk == Some(n)))
            .filter_map(|x| x.size)
            .sum();
        let free = disk.free.iter().copied().max().unwrap_or(0) + removed;
        let lacks = needs.saturating_sub(free);
        if lacks > 0 {
            let held: Vec<String> = facts
                .systems
                .iter()
                .filter(|s| s.disk == n)
                .map(|s| s.name.clone().unwrap_or_else(|| format!("a {} system", kind_name(&s.kind))))
                .collect();
            // The ways to make room are choices of the plan; the person makes them.
            let replace_opt = d
                .choices
                .iter()
                .find(|c| c.for_each.as_deref() == Some("systems") && c.options.iter().any(|o| o.replaces_system))
                .and_then(|c| c.options.iter().find(|o| o.replaces_system).map(|o| (c.id.clone(), o.id.clone())));
            let replace: Vec<RoomSystem> = match &replace_opt {
                Some((cid, val)) => facts
                    .systems
                    .iter()
                    .enumerate()
                    .filter(|(i, s)| s.disk == n && values.get(&format!("{cid}.{}", i + 1)) != Some(val))
                    .map(|(i, s)| RoomSystem {
                        choice: format!("{cid}.{}", i + 1),
                        value: val.clone(),
                        system: format!("system {} ({})", i + 1, s.kind),
                        name: s.name.clone(),
                    })
                    .collect(),
                None => vec![],
            };
            let erase_offered = d.choice(ERASE_CHOICE).is_some() && values.get(ERASE_CHOICE).map(String::as_str) != Some(ERASE_VALUE);
            let hint = match (held.is_empty(), erase_offered) {
                (false, true) => format!(
                    ". The disk holds {}: GlassineOS can replace {} to make room, or erase the whole disk, if you choose so",
                    held.join(" and "),
                    if held.len() == 1 { "it" } else { "them" }
                ),
                (false, false) => format!(
                    ". The disk holds {}: GlassineOS can replace {} to make room, if you choose so",
                    held.join(" and "),
                    if held.len() == 1 { "it" } else { "them" }
                ),
                (true, true) => ". GlassineOS can erase the whole disk to make room, if you choose so".to_string(),
                (true, false) => String::new(),
            };
            reasons.push(format!(
                "disk {n} is too small: GlassineOS needs {}{} there and it has {} free; it lacks {} ({lacks} bytes){hint}",
                if exact { "" } else { "at least " },
                human(needs),
                human(free),
                human(lacks)
            ));
            if !replace.is_empty() || erase_offered {
                make_room = Some(MakeRoom {
                    disk: n,
                    free,
                    needs,
                    lacks,
                    replace,
                    erase: erase_offered,
                });
            }
        }
        disk_space = Some(DiskSpace {
            disk: n,
            free,
            needs,
            lacks,
            exact,
        });
    }
    for n in &touched_disks {
        if facts
            .storage
            .as_ref()
            .and_then(|s| s.disks.iter().find(|x| x.index == *n))
            .is_some_and(|x| x.table.as_deref() == Some("unreadable"))
        {
            reasons.push(format!("disk {n}'s partition table can't be read, so nothing on it is written"));
        }
    }
    // A Windows volume not shut down fully (001 FR-016c): nothing is written
    // to its disk while it is so, for a developer too; the plan that replaces
    // it, or writes to other disks only, says so.
    for disk in facts.storage.iter().flat_map(|s| &s.disks) {
        for p in &disk.partitions {
            let Some(state) = p.fs.as_ref().and_then(|f| f.unclean.as_deref()) else {
                continue;
            };
            let label = p.fs.as_ref().and_then(|f| f.label.as_deref()).map(|l| format!(" ({l})")).unwrap_or_default();
            let vol = format!("the Windows volume on disk {} partition {}{label}, {}", disk.index, p.index, human(p.size));
            let said = crate::used::ntfs_state_said(state);
            let removed = pplans
                .values()
                .any(|x| x.at.as_ref().is_some_and(|a| a.disk == disk.index && a.index == p.index) && x.actions.iter().any(|a| a == "removes"));
            if !touched_disks.contains(&disk.index) {
                notes.push(format!("{vol}: {said}. The plan doesn't write to disk {}. {WINDOWS_SHUT_DOWN}", disk.index));
            } else if removed {
                notes.push(format!(
                    "{vol}: {said}. The plan replaces it, so what Windows saved there (its open programs and files) is lost; the backup holds the volume whole. {WINDOWS_SHUT_DOWN}"
                ));
            } else {
                reasons.push(format!(
                    "{vol}: {said}. Nothing is written to disk {} while it is so. {WINDOWS_SHUT_DOWN}",
                    disk.index
                ));
            }
        }
    }
    if let Some(i) = installer_disk
        && touched_disks.contains(&i)
        && target_disk != Some(i)
    {
        reasons.push(format!("the plan writes to disk {i}, the disk the installer runs from: it never may"));
    }

    // The full backup (001 FR-009): one image per disk the plan writes to.
    let mut backup = BackupPlan {
        choice: values.get(BACKUP_CHOICE).cloned().unwrap_or_else(|| "full".into()),
        default: !input.choices.contains_key(BACKUP_CHOICE),
        ..BackupPlan::default()
    };
    let to = values.get(BACKUP_TO_CHOICE).cloned().unwrap_or_default();
    backup.target = match disk_index(&to) {
        Some(n) => BackupTarget {
            kind: "disk".into(),
            disk: Some(n),
        },
        None => BackupTarget { kind: to, disk: None },
    };
    let disk_rule = d.partitions.iter().find(|r| r.select.role.as_deref() == Some("disk"));
    let disk_means = disk_rule.and_then(|r| r.back_up.as_ref()).filter(|b| b.means.is_some());
    if backup_on && !touched_disks.is_empty() {
        match (disk_means, &disk_step) {
            (Some(b), Some(step)) => {
                for n in &touched_disks {
                    let disk = facts.storage.as_ref().and_then(|s| s.disks.iter().find(|x| x.index == *n));
                    let (estimate, bytes) = match (&b.size, disk) {
                        (Some(Scalar::Int(x)), _) => ("about", Some(*x as u64)),
                        (_, Some(disk)) => ("at-most", Some(at_most(disk))),
                        _ => ("unknown", None),
                    };
                    match (estimate, bytes) {
                        ("about", Some(x)) => backup_bytes += x,
                        // An upper bound proves nothing about room: kept apart.
                        (_, Some(x)) => backup_at_most += x,
                        _ => {
                            backup_unknown.insert(format!("disk {n} image"));
                        }
                    }
                    backup.images.push(DiskImage {
                        disk: format!("disk {n}"),
                        index: *n,
                        kind: disk.map(|x| x.kind.clone()),
                        disk_size: disk.map(|x| x.size),
                        holds: IMAGE_HOLDS.into(),
                        stored: IMAGE_STORED.into(),
                        estimate: estimate.into(),
                        estimate_bytes: bytes,
                        mode: b.mode.clone().unwrap_or_default(),
                        means: b.means.clone().unwrap_or_default(),
                        check: b.check.clone().unwrap_or_default(),
                        step: step.clone(),
                    });
                }
                let installer_media = backup.target.kind == "installer-media";
                match (installer_media, installer_disk) {
                    (true, Some(i)) if touched_disks.contains(&i) => reasons.push(format!(
                        "the backup can't go to the installer's own disk {i}: the plan writes to it; choose another place or switch the backup off"
                    )),
                    (true, None) if facts.mode == "local" => {
                        if let Some(r) = touched_disks
                            .iter()
                            .find(|n| facts.storage.as_ref().is_some_and(|s| s.disks.iter().any(|d| d.index == **n && d.removable)))
                        {
                            reasons.push(format!(
                                "the plan writes to removable disk {r} and inspecting couldn't tell which disk the installer runs from, so the backup to the installer's media could land on the disk it images; choose another place for it"
                            ));
                        }
                    }
                    _ => {}
                }
                if let Some(n) = backup.target.disk
                    && touched_disks.contains(&n)
                {
                    reasons.push(format!(
                        "the backup can't go to disk {n}: the plan writes to it; choose another place or switch the backup off"
                    ));
                }
            }
            _ => reasons.push(
                "the description doesn't say how to back up a whole disk, so the full backup can't be made; switch the backup off to install without one"
                    .into(),
            ),
        }
    }
    if !backup_on {
        backup.escapes_lost = steps
            .iter()
            .filter(|s| s.on_failure.leaves == "installer-can-undo" || s.on_interruption.leaves == "installer-can-undo")
            .map(|s| s.id.clone())
            .collect();
    }

    // Space (FR-016a: the backup counts, as well as the artifacts).
    let mut artifact_bytes = 0;
    let mut artifacts_unknown = Vec::new();
    for role in &artifacts_used {
        match d.artifacts.iter().find(|a| a.role == *role).map(|a| &a.size) {
            Some(Scalar::Int(n)) => artifact_bytes += *n as u64,
            _ => artifacts_unknown.push(role.clone()),
        }
    }
    let backup_unknown: Vec<String> = backup_unknown.into_iter().collect();
    let space = Space {
        backup_bytes,
        backup_at_most,
        // An image's size is an estimate until it is made.
        exact: backup_unknown.is_empty() && artifacts_unknown.is_empty() && backup.images.is_empty(),
        backup_unknown,
        artifact_bytes,
        artifacts_unknown,
        total_at_least: backup_bytes + artifact_bytes,
        disk: disk_space,
        minimums,
    };
    if let Some(free) = input.free_bytes
        && space.total_at_least > free
    {
        reasons.push(format!(
            "not enough space on the computer: needs at least {} bytes, has {free}",
            space.total_at_least
        ));
    }

    // Capabilities (001 FR-016).
    let mut caps = Vec::new();
    for c in &d.capabilities {
        if c.when.as_ref().is_some_and(|w| !holds(w, None)) {
            continue;
        }
        if c.status != "have" && vocab::CAPABILITIES.iter().any(|v| v.id == c.id && v.safe_boot) {
            reasons.push(format!("lacks {}, which GlassineOS needs to boot safely", c.id));
        }
        caps.push(CapabilityPlan {
            id: c.id.clone(),
            status: c.status.clone(),
            with: c.with.clone(),
            tried: c.verified.is_some(),
        });
    }

    // The choice to erase the whole target disk.
    let erasing = d.choice(ERASE_CHOICE).is_some() && values.get(ERASE_CHOICE).map(String::as_str) == Some(ERASE_VALUE);
    let erase = target_disk
        .filter(|_| erasing)
        .and_then(|n| facts.storage.as_ref().and_then(|s| s.disks.iter().find(|x| x.index == n)))
        .map(|disk| ErasePlan {
            disk: disk.index,
            disk_size: disk.size,
            model: disk.model.clone(),
            partitions: disk
                .partitions
                .iter()
                .map(|p| LostPartition {
                    index: p.index,
                    size: p.size,
                    what: describe_partition(p),
                    name: p.name.clone(),
                })
                .collect(),
            boot_entries: facts
                .firmware
                .as_ref()
                .map(|f| {
                    f.boot_entries
                        .iter()
                        .filter(|e| e.disk == Some(disk.index))
                        .map(|e| format!("Boot{} {}", e.number, e.label.clone().unwrap_or_default()).trim_end().to_string())
                        .collect()
                })
                .unwrap_or_default(),
        });

    // What happens to each system.
    let mut systems = Vec::new();
    if let Some(c) = caps.iter().find(|c| c.id == "keep-stock") {
        systems.push(SystemOutcome {
            system: "stock system".into(),
            outcome: match c.status.as_str() {
                "have" => "kept and still startable".into(),
                // Kept on the device, but it doesn't start until what it needs is there.
                "needs" => "kept, not startable".into(),
                _ => "not kept".into(),
            },
            name: None,
        });
    }
    for (i, sys) in facts.systems.iter().enumerate() {
        let replaced = erasing && Some(sys.disk) == target_disk
            || d.choices.iter().filter(|c| c.for_each.as_deref() == Some("systems")).any(|c| {
                values
                    .get(&format!("{}.{}", c.id, i + 1))
                    .is_some_and(|v| c.options.iter().any(|o| o.id == *v && o.replaces_system))
            });
        systems.push(SystemOutcome {
            system: format!("system {} ({})", i + 1, sys.kind),
            outcome: if replaced { "replaced".into() } else { "kept and still startable".into() },
            name: sys.name.clone(),
        });
    }

    // Questions, and who may run it.
    let mut questions = Vec::new();
    for (h, st) in hw {
        let answer = input.hardware.get(&h).copied();
        if answer == Some(false) {
            reasons.push(format!("steps {} can only be escaped with the {h}, which you don't have", st.join(", ")));
        }
        questions.push(Question {
            hardware: h,
            steps: st,
            answer,
        });
    }
    // Refused for people only: a developer who asks may run it (001 FR-016a).
    let developer_may = reasons.is_empty() && !people_reasons.is_empty();
    reasons.extend(people_reasons);
    let status = if !reasons.is_empty() {
        Status::Refused
    } else if questions.iter().any(|q| q.answer.is_none()) {
        Status::NeedsAnswers
    } else if !untried.is_empty() && !input.developer {
        Status::DeveloperOnly
    } else {
        Status::Ready
    };
    if status == Status::DeveloperOnly {
        reasons.push(format!(
            "steps {} write and haven't been tried on real hardware: only a developer who asks for them may run them",
            untried.join(", ")
        ));
    }

    // What a left-out step's partitions hold instead: what the last kept
    // step that writes them writes, else what they hold now.
    let left_out = dropped
        .iter()
        .map(|i| {
            let artifact = artifact_of(i.step).unwrap_or_default();
            let c = missing[artifact.as_str()];
            let holds_instead = i
                .step
                .writes
                .iter()
                .map(|w| {
                    let same = |x: &String| x == w || alias.get(x) == Some(w);
                    let by = insts.iter().rev().find(|k| k.step.writes.iter().any(same));
                    HoldsInstead {
                        partition: w.clone(),
                        step: by.map(|k| k.id.clone()),
                        artifact: by.and_then(|k| artifact_of(k.step)),
                    }
                })
                .collect();
            LeftOut {
                step: i.id.clone(),
                artifact,
                capability: c.id.clone(),
                missing: c.with.clone(),
                holds_instead,
            }
        })
        .collect();

    let touched: BTreeSet<&str> = pplans.keys().map(String::as_str).collect();
    let imaged: BTreeSet<u32> = backup.images.iter().map(|i| i.index).collect();
    let (mut untouched, mut imaged_parts) = (0, 0);
    for p in parts.iter().filter(|p| !touched.contains(p.display.as_str())) {
        match p.disk {
            Some(n) if imaged.contains(&n) => {
                if !p.roles.contains("free-space") {
                    imaged_parts += 1;
                }
            }
            _ => untouched += 1,
        }
    }
    Plan {
        plan_format: PLAN_FORMAT,
        description: d.id.clone(),
        device: d.texts.name.clone(),
        mode: facts.mode.clone(),
        state: Some(state),
        job: Some(job.id.clone()),
        status,
        reasons,
        developer_may,
        questions,
        choices: made,
        systems,
        partitions: porder.iter().filter_map(|k| pplans.remove(k)).collect(),
        untouched_partitions: untouched,
        imaged_partitions: imaged_parts,
        boot_settings: bplans.into_values().collect(),
        backup,
        keeps: Keeps {
            unit_values: d.unit_values.iter().map(|u| u.what.clone()).collect(),
            device_files: d.device_files.iter().map(|f| f.what.clone()).collect(),
            device_data: device_data_shown(d),
        },
        space,
        capabilities: caps,
        steps,
        untried_steps: untried,
        left_out,
        notes,
        erase,
        make_room,
    }
}

/// A way out as the plan shows it. A way out through a step the plan leaves
/// out goes on where that step's own interruption would.
fn way_out(d: &Description, w: &crate::format1::WayOut, left: &BTreeSet<&str>) -> String {
    let mut w = w;
    for _ in 0..d.steps.len() {
        match (&w.step, &w.transition) {
            (Some(st), _) if left.contains(st.as_str()) => match d.step(st) {
                Some(s) => w = &s.escape.interruption.way_out,
                None => break,
            },
            _ => break,
        }
    }
    match (&w.step, &w.transition) {
        (Some(st), _) => format!("step {st}"),
        (_, Some(t)) => format!("transition {t}"),
        _ => String::new(),
    }
}

/// A fixed size in bytes: an integer, or a number with a binary unit.
fn fixed_size(v: &toml::Value) -> Option<u64> {
    match v {
        toml::Value::Integer(n) => u64::try_from(*n).ok(),
        toml::Value::String(t) => {
            let (n, shift) = [("KiB", 10), ("MiB", 20), ("GiB", 30), ("TiB", 40)]
                .iter()
                .find_map(|(u, sh)| t.strip_suffix(u).map(|n| (n, *sh)))?;
            n.parse::<u64>().ok()?.checked_mul(1 << shift)
        }
        _ => None,
    }
}

/// The most a whole-disk image holds: the disk, less what each file system
/// that tells its used bytes reports free.
fn at_most(disk: &crate::facts::Disk) -> u64 {
    let unused: u64 = disk
        .partitions
        .iter()
        .filter_map(|p| p.fs.as_ref()?.used.map(|u| p.size.saturating_sub(u)))
        .sum();
    disk.size.saturating_sub(unused)
}

fn disk_index(v: &str) -> Option<u32> {
    v.strip_prefix("disk").and_then(|n| n.parse().ok())
}

fn all_true(it: impl Iterator<Item = Truth>) -> Truth {
    let mut r = Truth::True;
    for t in it {
        match t {
            Truth::False => return Truth::False,
            Truth::Undetermined => r = Truth::Undetermined,
            Truth::True => {}
        }
    }
    r
}

/// Orders step instances by `after` (the list's own order only breaks ties).
fn order(insts: Vec<Inst>) -> Vec<Inst> {
    let mut left = insts;
    let mut out: Vec<Inst> = Vec::new();
    while !left.is_empty() {
        let ready = left.iter().position(|i| {
            i.step
                .after
                .iter()
                .all(|a| out.iter().any(|o| o.step.id == *a) || !left.iter().any(|l| l.step.id == *a))
        });
        let at = ready.unwrap_or(0);
        out.push(left.remove(at));
    }
    out
}

/// The partitions inspecting found, with the roles the plan resolves.
fn parts_of(d: &Description, facts: &Snapshot, target: Option<u32>) -> Vec<Part> {
    let mut out = Vec::new();
    let vendor_names = facts.storage.as_ref().map(|s| s.names == "vendor").unwrap_or(true);
    if let Some(st) = &facts.storage {
        for disk in &st.disks {
            for p in &disk.partitions {
                let mut roles = BTreeSet::new();
                roles.insert(format!("part:{}:{}", disk.index, p.index));
                let on_target = target.is_none_or(|t| t == disk.index);
                if p.type_guid
                    .as_deref()
                    .is_some_and(|t| t.eq_ignore_ascii_case(ESP_TYPE) || t.eq_ignore_ascii_case("0xef"))
                    && on_target
                {
                    roles.insert("esp".into());
                }
                if facts.systems.iter().any(|s| s.disk == disk.index && s.partitions.contains(&p.index)) {
                    roles.insert("os".into());
                }
                if target == Some(disk.index) {
                    roles.insert("disk-partition".into());
                }
                let display = if vendor_names {
                    p.name.clone().unwrap_or_else(|| format!("disk {} partition {}", disk.index, p.index))
                } else {
                    format!("disk {} partition {}", disk.index, p.index)
                };
                out.push(Part {
                    display,
                    disk: Some(disk.index),
                    index: Some(p.index),
                    name: p.name.clone(),
                    size: Some(p.size),
                    type_guid: p.type_guid.clone(),
                    roles,
                });
            }
            if target == Some(disk.index) {
                let free: u64 = disk.free.iter().sum();
                out.push(Part {
                    display: format!("disk {} free space", disk.index),
                    disk: Some(disk.index),
                    index: None,
                    name: None,
                    size: Some(free),
                    type_guid: None,
                    roles: ["free-space".to_string()].into(),
                });
            }
        }
    } else if let Some(fb) = &facts.fastboot {
        for (k, v) in &fb.variables {
            if let (Some(name), Some(v)) = (k.strip_prefix("partition-size:"), v) {
                // Fixed partitions a boot loader names are on its one disk.
                out.push(Part {
                    display: name.into(),
                    disk: Some(0),
                    index: None,
                    name: Some(name.into()),
                    size: crate::facts::parse_number(v).map(|n| n as u64),
                    type_guid: None,
                    roles: BTreeSet::new(),
                });
            }
        }
    }
    let _ = d;
    out
}

fn human(n: u64) -> String {
    const U: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut x = n as f64;
    let mut u = 0;
    while x >= 1024.0 && u < U.len() - 1 {
        x /= 1024.0;
        u += 1;
    }
    if u == 0 { format!("{n} B") } else { format!("{x:.1} {}", U[u]) }
}

/// The plan as plain text, for a terminal or a log.
pub fn render(p: &Plan, d: Option<&Description>) -> String {
    let mut o = String::new();
    let line = |o: &mut String, s: String| {
        o.push_str(&s);
        o.push('\n');
    };
    let text = |k: &str| d.and_then(|d| d.texts.steps.get(k).cloned());
    line(
        &mut o,
        format!("Plan (dry run) for {}", if p.device.is_empty() { "an unrecognised machine" } else { &p.device }),
    );
    if let Some(s) = &p.state {
        line(&mut o, format!("State: {s}. Job: {}.", p.job.clone().unwrap_or_default()));
    }
    line(
        &mut o,
        format!(
            "Status: {}",
            match p.status {
                Status::Ready => "ready",
                Status::NeedsAnswers => "needs answers",
                Status::DeveloperOnly => "developers only",
                Status::Refused => "refused",
            }
        ),
    );
    for r in &p.reasons {
        line(&mut o, format!("  - {r}"));
    }
    if !p.notes.is_empty() {
        line(&mut o, "\nNotes:".into());
        for n in &p.notes {
            line(&mut o, format!("  - {n}"));
        }
    }
    if !p.questions.is_empty() {
        line(&mut o, "\nQuestions:".into());
        for q in &p.questions {
            let a = match q.answer {
                None => "not answered",
                Some(true) => "yes",
                Some(false) => "no",
            };
            line(
                &mut o,
                format!(
                    "  Do you have the {}? Only it gets the device out if step {} goes wrong. Answer: {a}",
                    q.hardware,
                    q.steps.join(", ")
                ),
            );
        }
    }
    if !p.choices.is_empty() {
        line(&mut o, "\nChoices:".into());
        for c in &p.choices {
            line(&mut o, format!("  {} = {}{}", c.choice, c.value, if c.default { " (default)" } else { "" }));
        }
    }
    if !p.systems.is_empty() {
        line(&mut o, "\nSystems:".into());
        for s in &p.systems {
            let name = s.name.as_ref().map(|n| format!(" \"{n}\"")).unwrap_or_default();
            line(&mut o, format!("  {}{name}: {}", s.system, s.outcome));
        }
    }
    if let Some(e) = &p.erase {
        line(
            &mut o,
            format!(
                "\nTHE WHOLE DISK {} IS ERASED. Everything on it is deleted and cannot be recovered from the disk:",
                e.disk
            ),
        );
        for x in &e.partitions {
            let name = x.name.as_ref().map(|n| format!(" \"{n}\"")).unwrap_or_default();
            line(&mut o, format!("  partition {}{name}, {}: {}", x.index, human(x.size), x.what));
        }
        if e.partitions.is_empty() {
            line(&mut o, "  (it has no partitions)".into());
        }
        for b in &e.boot_entries {
            line(
                &mut o,
                format!("  firmware boot entry {b}: it stays in the firmware's list but no longer starts anything"),
            );
        }
    }
    if !p.partitions.is_empty() {
        line(&mut o, "\nPartitions:".into());
        for x in &p.partitions {
            let size = x.size.map(human).map(|s| format!(", {s}")).unwrap_or_default();
            line(&mut o, format!("  {} ({}{size}): {}", x.partition, x.class, x.actions.join(", ")));
            if x.loses_files {
                line(&mut o, "    Everything on it is deleted: files on it are lost.".into());
            }
        }
        if p.imaged_partitions > 0 {
            line(
                &mut o,
                format!(
                    "  {} other partitions are only read, into the backup; {} are not touched.",
                    p.imaged_partitions, p.untouched_partitions
                ),
            );
        } else {
            line(&mut o, format!("  {} other partitions are not touched.", p.untouched_partitions));
        }
    }
    if p.job.is_some() {
        let b = &p.backup;
        let target = match (b.target.kind.as_str(), b.target.disk) {
            ("disk", Some(n)) => format!("disk {n}"),
            ("installer-media", _) => "the installer's USB stick".into(),
            ("computer", _) => "this computer".into(),
            (k, _) => k.to_string(),
        };
        if b.choice == "off" {
            line(&mut o, "\nBackup: off (your choice).".into());
            line(&mut o, format!("  {}", b.consequence));
            if !b.escapes_lost.is_empty() {
                line(&mut o, format!("  Steps whose way out needed it: {}.", b.escapes_lost.join(", ")));
            }
        } else if !b.images.is_empty() {
            line(
                &mut o,
                format!(
                    "\nBackup{}, to {target}, checked by reading it back before the first write:",
                    if b.default { " (default)" } else { "" }
                ),
            );
            for i in &b.images {
                let what = match (&i.kind, i.disk_size) {
                    (Some(k), Some(n)) => format!(" ({k}, {})", human(n)),
                    _ => String::new(),
                };
                let size = match (i.estimate.as_str(), i.estimate_bytes) {
                    ("about", Some(n)) => format!("about {}", human(n)),
                    ("at-most", Some(n)) => format!("at most {}", human(n)),
                    _ => "size unknown".into(),
                };
                line(&mut o, format!("  {}{what}, whole: {}; {size}, stored {}", i.disk, i.holds, i.stored));
            }
            line(&mut o, format!("  You can switch it off (choice backup = off). {}", b.consequence));
        }
    }
    if !p.boot_settings.is_empty() {
        line(&mut o, "\nHow the machine starts:".into());
        for b in &p.boot_settings {
            line(&mut o, format!("  {} ({}): {}", b.id, b.kind, b.actions.join(", ")));
        }
    }
    let k = &p.keeps;
    if !(k.unit_values.is_empty() && k.device_files.is_empty() && k.device_data.is_empty()) {
        line(&mut o, "\nKept from the device:".into());
        for v in &k.unit_values {
            line(&mut o, format!("  value: {v}"));
        }
        for v in &k.device_files {
            line(&mut o, format!("  vendor file (used, then deleted from the computer): {v}"));
        }
        for v in &k.device_data {
            line(&mut o, format!("  device data: {v}"));
        }
    }
    let s = &p.space;
    if p.job.is_some() {
        line(&mut o, "\nSpace on the computer:".into());
        line(
            &mut o,
            format!(
                "  backup {}{}{}",
                human(s.backup_bytes),
                if s.backup_at_most > 0 {
                    format!(" plus images of at most {}", human(s.backup_at_most))
                } else {
                    String::new()
                },
                if s.backup_unknown.is_empty() {
                    String::new()
                } else {
                    format!(" plus {} of unknown size", s.backup_unknown.join(", "))
                }
            ),
        );
        line(
            &mut o,
            format!(
                "  artifacts {}{}",
                human(s.artifact_bytes),
                if s.artifacts_unknown.is_empty() {
                    String::new()
                } else {
                    format!(" plus {} of unknown size", s.artifacts_unknown.join(", "))
                }
            ),
        );
        line(&mut o, format!("  {} {}", if s.exact { "total" } else { "at least" }, human(s.total_at_least)));
        if let Some(d) = &s.disk {
            let unknown: Vec<String> = s
                .minimums
                .iter()
                .filter(|m| m.size.is_none() && m.at_least.is_none())
                .map(|m| format!("{}'s least size", m.partition))
                .collect();
            let needs = if unknown.is_empty() {
                human(d.needs)
            } else {
                format!("{} plus {} (not known yet)", human(d.needs), unknown.join(" and "))
            };
            let lacks = if d.lacks > 0 {
                format!("; it lacks {}", human(d.lacks))
            } else {
                String::new()
            };
            line(
                &mut o,
                format!("\nSpace on disk {}: GlassineOS needs {needs}, it has {} free{lacks}", d.disk, human(d.free)),
            );
        }
        if !s.minimums.is_empty() {
            line(&mut o, "\nLeast sizes from the release:".into());
            for m in &s.minimums {
                let text = match (m.size, m.at_least) {
                    (None, Some(a)) => format!("at least {}", human(a)),
                    (None, None) => "not known yet".into(),
                    (Some(n), Some(a)) => format!(
                        "{}, the release asks at least {}{}",
                        human(n),
                        human(a),
                        if m.lacks > 0 {
                            format!("; it lacks {}", human(m.lacks))
                        } else {
                            String::new()
                        }
                    ),
                    (Some(n), None) => format!("{}; what the release asks is not known yet", human(n)),
                };
                line(&mut o, format!("  {} (for the {}): {text}", m.partition, m.role));
            }
        }
    }
    if !p.capabilities.is_empty() {
        line(&mut o, "\nAfterwards the device:".into());
        for c in &p.capabilities {
            let w = c.with.as_ref().map(|w| format!(" ({w})")).unwrap_or_default();
            line(&mut o, format!("  {} {}{w}{}", c.status, c.id, if c.tried { "" } else { " [untried]" }));
        }
    }
    if !p.left_out.is_empty() {
        line(&mut o, "\nLeft out (a developer's run; the release doesn't have what they write):".into());
        for l in &p.left_out {
            let doc = crate::vocab::CAPABILITIES
                .iter()
                .find(|c| c.id == l.capability)
                .map_or(l.capability.as_str(), |c| c.doc);
            line(
                &mut o,
                format!(
                    "  {}: writes the {}, which the release doesn't have{}. The device ends without {doc}.",
                    l.step,
                    l.artifact,
                    l.missing.as_ref().map(|m| format!(" ({m})")).unwrap_or_default()
                ),
            );
            for h in &l.holds_instead {
                line(&mut o, format!("    {} holds {} instead.", h.partition, h.text()));
            }
        }
    }
    if !p.steps.is_empty() {
        line(&mut o, "\nSteps:".into());
        for (n, st) in p.steps.iter().enumerate() {
            let flags = [
                (!st.tried && st.writes, "untried"),
                (st.point_of_no_return, "point of no return"),
                (st.safe_stop, "safe stop"),
                (st.done == Truth::True, "already done"),
            ]
            .iter()
            .filter(|(b, _)| *b)
            .map(|(_, s)| *s)
            .collect::<Vec<_>>();
            let flags = if flags.is_empty() {
                String::new()
            } else {
                format!(" [{}]", flags.join(", "))
            };
            line(&mut o, format!("  {}. {} ({}, in {}){flags}", n + 1, st.id, st.kind, st.mode));
            let base = st.id.split('.').next().unwrap_or_default();
            if p.backup.choice == "off" && st.kind == "back-up" {
                line(
                    &mut o,
                    "     The backup is off: no disk is imaged. Only what is kept outside the disks (firmware boot settings, values unique to the device) is read.".into(),
                );
            } else if let Some(t) = text(base) {
                line(&mut o, format!("     {t}"));
            }
            let esc = |e: &EscapePlan| {
                format!(
                    "{}{} via {}",
                    e.leaves,
                    e.hardware.as_ref().map(|h| format!(" ({h})")).unwrap_or_default(),
                    e.way_out
                )
            };
            let lost = |e: &EscapePlan| {
                if p.backup.choice == "off" && e.leaves == "installer-can-undo" {
                    " (not possible: the backup is off)"
                } else {
                    ""
                }
            };
            line(&mut o, format!("     if it fails: {}{}", esc(&st.on_failure), lost(&st.on_failure)));
            line(
                &mut o,
                format!("     if cut off after it: {}{}", esc(&st.on_interruption), lost(&st.on_interruption)),
            );
        }
    }
    o
}

/// What the plan shows of the device data: format 1's names, or each group of
/// format 2's files (consecutive files with one `what`) once.
fn device_data_shown(d: &Description) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for x in &d.device_data {
        if out.last().map(String::as_str) != Some(x.what()) {
            out.push(x.what().to_string());
        }
    }
    out
}
