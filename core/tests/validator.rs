// SPDX-License-Identifier: GPL-2.0-or-later
//! SC-002: for every rule of FR-002 and FR-025 (and the format's other
//! checkable rules) a description that breaks it, rejected with the key's path.

mod common;
use common::*;
use glassine_installer::validate::{Loaded, check_set, load};

/// The rule's broken description is rejected with a problem at `path`.
fn rejects(t: &str, path: &str) {
    match load(t) {
        Loaded::Invalid(ps) => assert!(ps.iter().any(|p| p.path == path), "no problem at {path:?}; got {ps:#?}"),
        Loaded::Valid(_) => panic!("accepted, but should fail at {path:?}"),
        Loaded::TooNew { .. } => panic!("read as too new"),
    }
}

fn na(old: &str, new: &str, path: &str) {
    rejects(&mutate(&noteair(), old, new), path);
}

fn pcm(old: &str, new: &str, path: &str) {
    rejects(&mutate(&pc(), old, new), path);
}

#[test]
fn the_shipped_descriptions_are_valid() {
    let a = valid(&noteair());
    let b = valid(&pc());
    assert!(check_set(&[&a, &b]).is_empty());
}

// ---- FR-002: structure --------------------------------------------------------

#[test]
fn unknown_key() {
    na(
        "backend = \"android-bootloader\"",
        "backend = \"android-bootloader\"\ncolour = \"red\"",
        "colour",
    );
}

#[test]
fn unknown_nested_key() {
    na("id = \"write-base\"\n", "id = \"write-base\"\ncolour = \"red\"\n", "steps[5].colour");
}

#[test]
fn missing_required_key() {
    na("name = \"Onyx Boox Note Air\"\nbackend", "backend", "name");
}

#[test]
fn missing_nested_key() {
    na("id = \"write-base\"\njob = \"install\"\n", "id = \"write-base\"\n", "steps[5].job");
}

#[test]
fn wrong_type() {
    pcm("generic = true", "generic = \"yes\"", "generic");
}

#[test]
fn unknown_enum_value() {
    na("kind = \"write-base\"", "kind = \"dance\"", "steps[5].kind");
}

#[test]
fn missing_kind_parameter() {
    na(
        "params = { artifact = \"kernel\", partition = \"boot_b\" }",
        "params = { artifact = \"kernel\" }",
        "steps[4].params.partition",
    );
}

#[test]
fn unknown_kind_parameter() {
    na(
        "params = { slot = \"b\", pin = true }",
        "params = { slot = \"b\", pin = true, speed = 3 }",
        "steps[10].params.speed",
    );
}

#[test]
fn one_test_per_condition() {
    na(
        "equals = \"SDM EMMC\"\nrequired = true",
        "equals = \"SDM EMMC\"\none-of = [\"x\"]\nrequired = true",
        "identity[0]",
    );
}

#[test]
fn verified_or_untried() {
    na(
        "required = false\nuntried = \"the stock boot loader answered getvar all with it in development (2026-03-17); not a recorded run\"",
        "required = false",
        "identity[2]",
    );
}

#[test]
fn every_problem_at_once() {
    let t = mutate(
        &noteair(),
        "backend = \"android-bootloader\"",
        "backend = \"android-bootloader\"\ncolour = \"red\"",
    );
    let t = mutate(&t, "kind = \"write-base\"", "kind = \"dance\"");
    let Loaded::Invalid(ps) = load(&t) else { panic!() };
    assert!(ps.iter().any(|p| p.path == "colour") && ps.iter().any(|p| p.path == "steps[5].kind"), "{ps:#?}");
}

#[test]
fn format_first() {
    let t = mutate(&noteair(), "format = 6\nid = \"onyx-noteair\"", "id = \"onyx-noteair\"\nformat = 6");
    rejects(&t, "format");
}

#[test]
fn unknown_format() {
    na("format = 6", "format = 0", "format");
}

#[test]
fn not_toml() {
    rejects("format = 1\nid = ", "(top)");
}

/// Scenario 2: a newer format is refused as too new, never as invalid, and
/// nothing of it is read.
#[test]
fn newer_format_is_too_new_not_invalid() {
    let t = mutate(&noteair(), "format = 6", "format = 7\nnew_key_of_format_7 = true");
    assert!(matches!(load(&t), Loaded::TooNew { format: 7 }));
}

/// FR-003: a reader reads every earlier format too.
#[test]
fn format_1_still_reads() {
    for f in ["onyx-noteair-format1", "uefi-pc-format1"] {
        let d = valid(&text(&format!("core/tests/fixtures/descriptions/{f}.toml")));
        assert_eq!(d.format, 1);
    }
}

/// FR-003: what format 2 added is not in format 1.
#[test]
fn format_1_has_no_disk_role() {
    let t = text("core/tests/fixtures/descriptions/onyx-noteair-format1.toml");
    let t = mutate(
        &t,
        "[[partitions]]\nselect = { name = \"userdata\" }",
        "[[partitions]]\nselect = { role = \"disk\" }\nclass = \"back-up\"\nback_up = { mode = \"ram\", means = \"glassine-read\", check = \"read-back-compare\" }\n\n[[partitions]]\nselect = { name = \"userdata\" }",
    );
    rejects(&t, "partitions[6].select.role");
}

/// FR-003: the check-slot-flags departure is format 2's.
#[test]
fn format_1_has_no_check_slot_flags_departure() {
    let t = text("core/tests/fixtures/descriptions/onyx-noteair-format1.toml");
    let t = mutate(
        &t,
        "kind = \"never-use\"\nparams = { operation = \"boot-image\"",
        "kind = \"check-slot-flags\"\nparams = { operation = \"boot-image\"",
    );
    match load(&t) {
        Loaded::Invalid(ps) => assert!(
            ps.iter().any(|p| p.path.contains(".departures[") && p.path.ends_with(".kind")),
            "no problem at the departure's kind; got {ps:#?}"
        ),
        Loaded::Valid(_) => panic!("format 1 accepted check-slot-flags"),
        Loaded::TooNew { .. } => panic!("read as too new"),
    }
    // the same departure in format 2 (the shipped description) is valid
    assert!(noteair().contains("kind = \"check-slot-flags\""));
    valid(&noteair());
}

/// FR-003: a layout's partitions with their sizes (FR-014a) are format 2's.
#[test]
fn format_1_has_no_layout_partitions() {
    let t = text("core/tests/fixtures/descriptions/onyx-noteair-format1.toml");
    let t = mutate(
        &t,
        "renames = { boot = \"boot_a\", system = \"system_a\", vendor = \"vendor_a\" } }",
        "renames = { boot = \"boot_a\", system = \"system_a\", vendor = \"vendor_a\" }, partitions = [{ name = \"system_b\", size = \"3GiB\" }] }",
    );
    rejects(&t, "steps[2].params.partitions");
}

/// FR-003: format 3 still reads, and what format 4 added isn't in it.
fn format3() -> String {
    text("core/tests/fixtures/descriptions/onyx-noteair-format3.toml")
}

#[test]
fn format_3_still_reads() {
    let d = valid(&format3());
    assert_eq!(d.format, 3);
    assert!(d.data_partition.is_none());
}

#[test]
fn format_3_has_no_data_partition() {
    let t = format3() + "\n[data_partition]\nname = \"userdata\"\n";
    rejects(&t, "data_partition");
}

/// FR-003: format 4 still reads, and what format 5 added isn't in it.
fn format4() -> String {
    text("core/tests/fixtures/descriptions/onyx-noteair-format4.toml")
}

#[test]
fn format_4_still_reads() {
    let d = valid(&format4());
    assert_eq!(d.format, 4);
    let p = d.data_partition.unwrap();
    assert_eq!(p.keep_updates, None);
    assert_eq!(p.keep_updates(), Some(1));
}

#[test]
fn format_4_has_no_keep_updates() {
    let t = mutate(&format4(), "keep_free_at_end = \"16KiB\"\n", "keep_free_at_end = \"16KiB\"\nkeep_updates = 1\n");
    rejects(&t, "data_partition.keep_updates");
}

// ---- FR-018c: the person's data partition -----------------------------------------

#[test]
fn a_data_partition_no_rule_selects() {
    na("name = \"userdata\"\nkeep_free", "name = \"nowhere\"\nkeep_free", "data_partition.name");
}

#[test]
fn the_data_partition_is_not_the_system_partition() {
    na("name = \"userdata\"\nkeep_free", "name = \"system_b\"\nkeep_free", "data_partition.name");
}

#[test]
fn a_data_partition_keeps_a_fixed_size_free() {
    na("keep_free_at_end = \"16KiB\"", "keep_free_at_end = \"16k\"", "data_partition.keep_free_at_end");
    na("keep_free_at_end = \"16KiB\"", "keep_free_at_end = 16384", "data_partition.keep_free_at_end");
    na(
        "keep_free_at_end = \"16KiB\"",
        "keep_free_at_end = \"rest-of-disk\"",
        "data_partition.keep_free_at_end",
    );
    na(
        "keep_free_at_end = \"16KiB\"",
        "keep_free_at_end = \"99999999999999999999TiB\"",
        "data_partition.keep_free_at_end",
    );
}

/// FR-018c: keep_updates is a whole number of 1 or more.
#[test]
fn a_data_partition_keeps_one_update_or_more() {
    na("keep_updates = 1", "keep_updates = 0", "data_partition.keep_updates");
    na("keep_updates = 1", "keep_updates = -2", "data_partition.keep_updates");
    na("keep_updates = 1", "keep_updates = \"1\"", "data_partition.keep_updates");
    na("keep_updates = 1", "keep_updates = 1.5", "data_partition.keep_updates");
    let d = valid(&mutate(&noteair(), "keep_updates = 1", "keep_updates = 4"));
    assert_eq!(d.data_partition.unwrap().keep_updates(), Some(4));
    let d = valid(&mutate(&noteair(), "keep_updates = 1\n", ""));
    assert_eq!(d.data_partition.unwrap().keep_updates(), Some(1));
}

#[test]
fn a_data_partition_needs_its_name() {
    na("[data_partition]\nname = \"userdata\"\n", "[data_partition]\n", "data_partition.name");
}

/// FR-003: format 2 still reads, and what format 3 added isn't in it.
fn format2() -> String {
    text("core/tests/fixtures/descriptions/onyx-noteair-format2.toml")
}

#[test]
fn format_2_still_reads() {
    assert_eq!(valid(&format2()).format, 2);
}

#[test]
fn format_2_has_no_supplied_files() {
    let t = format2() + "\n[[supplied_files]]\nid = \"p\"\nwhat = \"p\"\nusual_name = \"p\"\nmatches = { chip = \"000cc0e1\" }\n";
    rejects(&t, "supplied_files");
}

/// FR-003, FR-011: the sizes-reported-only departure is format 3's.
#[test]
fn format_2_has_no_sizes_reported_only_departure() {
    let t = mutate(
        &format2(),
        "usb = { vendor_id = \"05c6\", product_id = \"9008\" }",
        "usb = { vendor_id = \"05c6\", product_id = \"9008\" }\ndepartures = [{ kind = \"sizes-reported-only\", untried = \"x\" }]",
    );
    rejects(&t, "modes[4].departures[0].kind");
}

/// FR-011: sizes-reported-only is an emergency mode's departure only.
#[test]
fn sizes_reported_only_is_an_emergency_departure() {
    assert!(noteair().contains("kind = \"sizes-reported-only\""));
    na(
        "kind = \"single-variables-only\"",
        "kind = \"sizes-reported-only\"",
        "modes[1].departures[2].kind",
    );
}

#[test]
fn format_2_has_no_mode_needs() {
    let t = mutate(
        &format2(),
        "usb = { vendor_id = \"05c6\", product_id = \"9008\" }",
        "usb = { vendor_id = \"05c6\", product_id = \"9008\" }\nneeds = \"p\"",
    );
    rejects(&t, "modes[4].needs");
}

#[test]
fn format_2_has_no_boot_rom_facts() {
    let t = mutate(
        &format2(),
        "# ---- install states",
        "[[identity]]\nkey = \"emergency.chip\"\nequals = \"000cc0e1\"\nrequired = false\nuntried = \"x\"\n\n# ---- install states",
    );
    rejects(&t, "identity[3].key");
}

#[test]
fn format_2_never_holds_a_key_hash() {
    let t = mutate(
        &format2(),
        "# ---- install states",
        "# 7be49b72f9e4337223ccb84d6eccca4e61ce16e3602ac2008cb18b75babe6d09\n# ---- install states",
    );
    match load(&t) {
        Loaded::Invalid(ps) => assert!(ps.iter().any(|p| p.path.starts_with("line ")), "{ps:#?}"),
        _ => panic!("accepted a hash in format 2"),
    }
}

// ---- FR-010, FR-018b: supplied files (format 3) --------------------------------------

const PK: &str = "7be49b72f9e4337223ccb84d6eccca4e61ce16e3602ac2008cb18b75babe6d09";
const KNOWN: &str = "b3e409558677f9b280fed7851e8cc66f0079ad78ef0b07519a3a98d86c14d41b";

#[test]
fn a_mode_needs_a_supplied_file_that_exists() {
    na("needs = \"emergency-programmer\"", "needs = \"programmer\"", "modes[4].needs");
}

#[test]
fn only_a_route_that_runs_a_program_needs_a_file() {
    na(
        "restarts_into = [\"glassine\", \"android\", \"emergency\", \"ram\"]",
        "restarts_into = [\"glassine\", \"android\", \"emergency\", \"ram\"]\nneeds = \"emergency-programmer\"",
        "modes[1].needs",
    );
}

#[test]
fn every_supplied_file_is_needed() {
    na("needs = \"emergency-programmer\"\n", "", "supplied_files[0].id");
}

#[test]
fn a_supplied_file_has_its_texts() {
    na("what = \"emergency-programmer\"", "what = \"programmer\"", "supplied_files[0].what");
    na(
        "[texts.supplied_files.emergency-programmer]",
        "[texts.supplied_files.programmer]",
        "texts.supplied_files.programmer",
    );
    na(
        "why = \"It belongs to the chip's maker",
        "why = \"It **belongs** to the chip's maker",
        "texts.supplied_files.emergency-programmer.why",
    );
}

#[test]
fn a_supplied_file_matches_what_its_route_checks() {
    na("matches = { chip = \"000cc0e1\", ", "matches = { ", "supplied_files[0].matches.chip");
    na(
        "matches = { chip = \"000cc0e1\", ",
        "matches = { chip = \"cc0e1\", ",
        "supplied_files[0].matches.chip",
    );
    na(
        "matches = { chip = \"000cc0e1\", ",
        "matches = { chip = \"000cc0e1\", storage = \"emmc\", ",
        "supplied_files[0].matches.storage",
    );
}

#[test]
fn a_supplied_file_agrees_with_the_identity() {
    na(
        "matches = { chip = \"000cc0e1\", ",
        "matches = { chip = \"0014d0e1\", ",
        "supplied_files[0].matches.chip",
    );
}

/// "What a description never holds": a place to get a vendor file.
#[test]
fn a_supplied_file_names_no_place_to_get_it() {
    na(
        "usual_name = \"000cc0e100000000_7be49b72f9e43372_\"",
        "usual_name = \"https://example.org/000cc0e100000000_7be49b72f9e43372_\"",
        "supplied_files[0].usual_name",
    );
    na(
        "untried = \"edl tool, development",
        "untried = \"from www.example.org; edl tool, development",
        "supplied_files[0].known_bad[0].untried",
    );
    na(
        "Search for a file whose name starts",
        "Search ftp://example.org for a file whose name starts",
        "texts.supplied_files.emergency-programmer.recognise",
    );
}

/// FR-018b: a supplied file says whether the boot ROM enforces the signing key.
#[test]
fn a_supplied_file_says_whether_the_key_is_enforced() {
    na(
        "boot_rom = \"test-keys-accepted\"",
        "boot_rom = \"sometimes\"",
        "supplied_files[0].signature.boot_rom",
    );
    na(
        "signature = { boot_rom = \"test-keys-accepted\", verified = { record = \"GlassineOS/installer#18\", state = \"installed\", boot_loader = \"GlassineOS boot loader, abl tag glassine1\" } }\n",
        "",
        "supplied_files[0].signature",
    );
    na(
        "signature = { boot_rom = \"test-keys-accepted\", verified = { record = \"GlassineOS/installer#18\", state = \"installed\", boot_loader = \"GlassineOS boot loader, abl tag glassine1\" } }",
        "signature = { boot_rom = \"enforced\" }",
        "supplied_files[0].signature",
    );
    valid(&mutate(&noteair(), "boot_rom = \"test-keys-accepted\"", "boot_rom = \"enforced\""));
}

#[test]
fn a_known_file_is_a_sha256_tried_or_not() {
    na(&format!("sha256 = \"{KNOWN}\""), "sha256 = \"b3e40955\"", "supplied_files[0].known[0].sha256");
    // Neither verified nor untried.
    na(
        &format!(
            "sha256 = \"{KNOWN}\"\nverified = {{ record = \"GlassineOS/installer#18\", state = \"installed\", boot_loader = \"GlassineOS boot loader, abl tag glassine1\" }}\n"
        ),
        &format!("sha256 = \"{KNOWN}\"\n"),
        "supplied_files[0].known[0]",
    );
}

const BAD: &str = "4c2c494e92551b1d7f06f7beece875c0ef2b9b7b2ffab347f76a3dda8fa3d20c";

#[test]
fn a_file_known_not_to_work_is_a_sha256_a_reason_tried_or_not() {
    let t = valid(&noteair());
    assert_eq!(t.supplied_files[0].known_bad[0].sha256, BAD);
    na(&format!("sha256 = \"{BAD}\""), "sha256 = \"4c2c494e\"", "supplied_files[0].known_bad[0].sha256");
    na(
        "untried = \"edl tool, development, 2026-06-02; not a recorded installer run\"\n",
        "",
        "supplied_files[0].known_bad[0]",
    );
    na(
        "reason = \"It starts, then hangs while reading the partition table and never answers.\"",
        "reason = \" \"",
        "supplied_files[0].known_bad[0].reason",
    );
    na(
        "reason = \"It starts, then hangs while reading the partition table and never answers.\"",
        "reason = \"It hangs; see https://example.org\"",
        "supplied_files[0].known_bad[0].reason",
    );
    na(
        "reason = \"It starts, then hangs while reading the partition table and never answers.\"",
        "reason = \"It **hangs**.\"",
        "supplied_files[0].known_bad[0].reason",
    );
}

/// A checksum is known to work or known not to, never both.
#[test]
fn a_checksum_is_never_both_known_and_known_bad() {
    na(
        &format!("sha256 = \"{BAD}\""),
        &format!("sha256 = \"{KNOWN}\""),
        "supplied_files[0].known_bad[0].sha256",
    );
}

/// Format 3 holds a supplied file's checksums and key hash, and no other hash.
#[test]
fn only_a_supplied_files_hashes_are_held() {
    let t = valid(&noteair());
    assert!(noteair().contains(PK) && noteair().contains(KNOWN));
    assert_eq!(t.supplied_files[0].known[0].sha256, KNOWN);
    let other = "a3e409558677f9b280fed7851e8cc66f0079ad78ef0b07519a3a98d86c14d41b";
    let t = mutate(&noteair(), "# ---- install states", &format!("# {other}\n# ---- install states"));
    match load(&t) {
        Loaded::Invalid(ps) => assert!(ps.iter().any(|p| p.path.starts_with("line ")), "{ps:#?}"),
        _ => panic!("accepted another hash"),
    }
}

// ---- FR-025: names the vocabularies or the backend don't have ----------------------

#[test]
fn unknown_fact_key() {
    na("key = \"fastboot.var.variant\"", "key = \"fastboot.colour\"", "identity[0].key");
}

#[test]
fn mode_kind_the_backend_lacks() {
    na(
        "id = \"glassine\"\nkind = \"glassine-usb\"",
        "id = \"glassine\"\nkind = \"local\"",
        "modes[5].kind",
    );
}

#[test]
fn step_kind_the_backend_lacks_with_parameters() {
    // A kind of another backend, with parameters that don't fit it: both are named.
    let t = mutate(&noteair(), "kind = \"write-base\"", "kind = \"add-boot-entry\"");
    rejects(&t, "steps[5].kind");
    rejects(&t, "steps[5].params.artifact");
}

#[test]
fn step_kind_the_backend_lacks() {
    na("kind = \"back-up\"", "kind = \"remove-partitions\"", "steps[0].kind");
}

#[test]
fn boot_setting_kind_the_backend_lacks() {
    na("kind = \"slot-flags\"", "kind = \"firmware-boot-entry\"", "boot_settings[1].kind");
}

#[test]
fn departure_for_another_mode_kind() {
    na(
        "can = [\"identify\"]\nrestarts_into = [\"fastboot-stock\", \"emergency\"]",
        "can = [\"identify\"]\nrestarts_into = [\"fastboot-stock\", \"emergency\"]\ndepartures = [{ kind = \"fresh-boot-only\", untried = \"x\" }]",
        "modes[3].departures[0].kind",
    );
}

#[test]
fn unknown_operation() {
    na(
        "operation = \"boot-image\"",
        "operation = \"explode\"",
        "modes[1].departures[3].params.operation",
    );
}

#[test]
fn unknown_role() {
    na("writes = [\"role:partition-table\"]", "writes = [\"role:swap\"]", "steps[3].writes[0]");
}

#[test]
fn backup_means_of_another_mode() {
    na(
        "back_up = { mode = \"emergency\", means = \"emergency-read\", check = \"read-back-compare\", size = 9200000000 }",
        "back_up = { mode = \"emergency\", means = \"glassine-read\", check = \"read-back-compare\", size = 9200000000 }",
        "partitions[8].back_up.means",
    );
}

// ---- FR-007a, FR-008: identity -------------------------------------------------------

#[test]
fn refines_itself() {
    pcm("generic = true", "refines = \"uefi-pc\"", "refines");
}

#[test]
fn refines_an_unknown_description() {
    let d = valid(&refined_pc("example-laptop", "Example Computers", "Example 13"));
    let problems = check_set(&[&d]);
    assert!(problems.iter().any(|(id, p)| id == "example-laptop" && p.path == "refines"), "{problems:?}");
}

#[test]
fn one_required_signal_is_not_enough() {
    na("equals = 33554432\nrequired = true", "equals = 33554432\nrequired = false", "identity");
}

#[test]
fn two_signals_of_one_kind_are_not_enough() {
    na(
        "key = \"storage.partition.onyxconfig.size\"\nequals = 33554432",
        "key = \"fastboot.var.secure\"\nequals = \"no\"",
        "identity",
    );
}

#[test]
fn identity_never_reads_a_state_signal() {
    na(
        "key = \"fastboot.var.variant\"\nequals = \"SDM EMMC\"",
        "key = \"fastboot.var.product\"\nequals = \"sdm660\"",
        "identity[0].key",
    );
}

#[test]
fn identity_never_reads_a_serial() {
    na("key = \"fastboot.var.hw-revision\"", "key = \"fastboot.var.serialno\"", "identity[2].key");
}

#[test]
fn identity_never_reads_a_unit_unique_fact() {
    pcm("key = \"cpu.arch\"", "key = \"board.serial\"", "identity[1].key");
}

#[test]
fn test_fits_the_fact() {
    na("equals = 33554432", "equals = \"32 MiB\"", "identity[1].equals");
}

// ---- FR-009: states --------------------------------------------------------------------

#[test]
fn first_state_is_stock() {
    na("[[states]]\nid = \"stock\"", "[[states]]\nid = \"factory\"", "states[0].id");
}

#[test]
fn condition_mode_exists() {
    na(
        "equals = \"sdm660\"\nmode = \"fastboot-stock\"",
        "equals = \"sdm660\"\nmode = \"bootloader\"",
        "states[0].conditions[0].mode",
    );
}

#[test]
fn condition_observable_in_its_mode() {
    na(
        "equals = \"sdm660\"\nmode = \"fastboot-stock\"",
        "equals = \"sdm660\"\nmode = \"android\"",
        "states[0].conditions[0].mode",
    );
}

// ---- FR-010, FR-013: modes and transitions ------------------------------------------------

#[test]
fn restart_target_exists() {
    na(
        "restarts_into = [\"glassine\", \"android\", \"emergency\", \"ram\"]",
        "restarts_into = [\"glassine\", \"android\", \"heaven\", \"ram\"]",
        "modes[1].restarts_into[2]",
    );
}

#[test]
fn installer_transition_needs_a_restart() {
    na(
        "restarts_into = [\"glassine\", \"android\", \"emergency\", \"ram\"]",
        "restarts_into = [\"glassine\", \"emergency\", \"ram\"]",
        "transitions[12].by",
    );
}

#[test]
fn by_hand_transition_needs_its_text() {
    na(
        "cable-to-emergency = \"Let the battery",
        "cable-to-emergency-old = \"Let the battery",
        "texts.transitions.cable-to-emergency",
    );
}

// ---- FR-014, FR-014a, FR-015, FR-016a: partitions -----------------------------------------

#[test]
fn resize_says_whether_it_destroys() {
    na("class = \"resize\"\ndestroys = true", "class = \"resize\"", "partitions[7].destroys");
}

/// Format 2 has one class for "only read": never-write.
#[test]
fn format_2_has_no_back_up_class() {
    na("class = \"resize\"\ndestroys = true", "class = \"back-up\"", "partitions[7].class");
}

/// Format 1: a replace rule names its own backup.
#[test]
fn replace_names_its_backup_in_format_1() {
    rejects(
        &mutate(
            &text("core/tests/fixtures/descriptions/onyx-noteair-format1.toml"),
            "class = \"replace\"\nback_up = { mode = \"ram\", means = \"glassine-read\", check = \"read-back-compare\", size = 1048576 }",
            "class = \"replace\"",
        ),
        "partitions[1].back_up",
    );
}

/// 001 FR-009: the whole disk says how its image is read.
#[test]
fn the_whole_disk_names_how_it_is_read() {
    na(
        "back_up = { mode = \"emergency\", means = \"emergency-read\", check = \"read-back-compare\", size = 9200000000 }",
        "back_up = { with = \"role:partition-table\" }",
        "partitions[8].back_up",
    );
}

/// 001 FR-009: a job that writes images the disks first, in a step of its own.
#[test]
fn a_writing_job_backs_up_whole_disks() {
    na("backs_up = [\"role:disk\"]", "backs_up = [\"boot\"]", "steps");
}

#[test]
fn every_write_comes_after_the_disk_backup() {
    na(
        "after = [\"back-up\"]\nparams = { artifact = \"boot-loader\"",
        "after = []\nparams = { artifact = \"boot-loader\"",
        "steps[1].after",
    );
}

#[test]
fn a_description_has_a_rule_for_the_whole_disk() {
    pcm(
        "[[partitions]]\nselect = { role = \"disk\" }\nclass = \"never-write\"\nback_up = { mode = \"local\", means = \"block-read\", check = \"read-back-compare\" }\n",
        "",
        "partitions",
    );
}

#[test]
fn the_whole_disk_rule_has_no_condition() {
    na(
        "select = { role = \"disk\" }\nclass = \"never-write\"",
        "select = { role = \"disk\" }\nclass = \"never-write\"\nwhen = { choice = \"keep-stock\", equals = \"yes\" }",
        "partitions[8].when",
    );
}

/// FR-009a: the backup is the flow's choice, never a description's.
#[test]
fn the_backup_choice_is_reserved() {
    na("[[choices]]\nid = \"keep-stock\"", "[[choices]]\nid = \"backup\"", "choices[0].id");
}

#[test]
fn backup_mode_exists() {
    na(
        "back_up = { mode = \"emergency\", means = \"emergency-read\", check = \"read-back-compare\", size = 9200000000 }",
        "back_up = { mode = \"edl\", means = \"emergency-read\", check = \"read-back-compare\", size = 9200000000 }",
        "partitions[8].back_up.mode",
    );
}

#[test]
fn step_beyond_its_rule() {
    na("writes = [\"boot_b\"]", "writes = [\"persist\"]", "steps[4].writes[0]");
}

/// A full backup reads every partition: never-write forbids writing, not reading.
#[test]
fn never_write_partitions_may_be_backed_up() {
    let t = mutate(&noteair(), "backs_up = [\"role:disk\"]", "backs_up = [\"xbl\", \"modemst1\", \"role:disk\"]");
    valid(&t);
}

#[test]
fn unselected_partition_is_never_write() {
    na("writes = [\"boot_b\"]", "writes = [\"some-other\"]", "steps[4].writes[0]");
}

#[test]
fn param_partition_is_in_the_steps_writes() {
    na(
        "params = { artifact = \"kernel\", partition = \"boot_b\" }",
        "params = { artifact = \"kernel\", partition = \"system_b\" }",
        "steps[4].params.partition",
    );
}

#[test]
fn replaced_only_after_its_backup() {
    na("backs_up = [\"role:disk\"]", "backs_up = [\"boot\"]", "steps[1].writes[0]");
}

#[test]
fn boot_setting_changed_only_after_its_backup() {
    pcm(
        "backs_up = [\"role:disk\"]\nboot_settings = [\"boot-entries\", \"boot-order\"]",
        "backs_up = [\"role:disk\"]\nboot_settings = [\"boot-order\"]",
        "steps[5].boot_settings[0]",
    );
}

#[test]
fn rule_condition_names_a_real_choice() {
    pcm(
        "when = { choice = \"systems\", equals = \"replace\" }\n\n[[partitions]]",
        "when = { choice = \"systems\", equals = \"wipe\" }\n\n[[partitions]]",
        "partitions[2].when",
    );
}

// ---- FR-021: choices ------------------------------------------------------------------------

#[test]
fn replacing_a_system_is_never_the_default() {
    pcm("default = \"keep\"", "default = \"replace\"", "choices[1].default");
}

#[test]
fn choices_are_outcomes_not_partitions() {
    let t = mutate(&noteair(), "options = [{ id = \"yes\" }", "options = [{ id = \"userdata\" }");
    let t = mutate(&t, "default = \"yes\"", "default = \"userdata\"");
    rejects(&t, "choices[0].options[0].id");
}

#[test]
fn choice_needs_its_text() {
    na("keep-stock = \"Keep the stock", "keep-stock-x = \"Keep the stock", "texts.choices.keep-stock");
}

// ---- FR-022, FR-023, FR-023a: steps ------------------------------------------------------------

#[test]
fn after_names_a_step() {
    na(
        "after = [\"back-up\"]\nparams = { artifact = \"boot-loader\"",
        "after = [\"backup\"]\nparams = { artifact = \"boot-loader\"",
        "steps[1].after[0]",
    );
}

#[test]
fn order_has_no_cycle() {
    na(
        "after = [\"back-up\"]\nparams = { artifact = \"boot-loader\"",
        "after = [\"back-up\", \"set-slot\"]\nparams = { artifact = \"boot-loader\"",
        "steps[1].after",
    );
}

#[test]
fn step_job_exists() {
    na(
        "id = \"write-base\"\njob = \"install\"",
        "id = \"write-base\"\njob = \"repair\"",
        "steps[5].job",
    );
}

#[test]
fn step_mode_can_write() {
    na(
        "id = \"write-base\"\njob = \"install\"\nkind = \"write-base\"\nmode = \"ram\"",
        "id = \"write-base\"\njob = \"install\"\nkind = \"write-base\"\nmode = \"glassine\"",
        "steps[5].mode",
    );
}

#[test]
fn done_names_its_mode() {
    na(
        "done = [{ key = \"installer.step.write-base\", present = true, mode = \"installer\" }]",
        "done = [{ key = \"installer.step.write-base\", present = true }]",
        "steps[5].done[0].mode",
    );
}

#[test]
fn special_hardware_is_named() {
    na(
        "escape.failure = { leaves = \"special-hardware\", hardware = \"emergency-cable\", way_out = { transition = \"cable-to-emergency\" } }\nescape.interruption = { leaves = \"previous-system-starts\"",
        "escape.failure = { leaves = \"special-hardware\", way_out = { transition = \"cable-to-emergency\" } }\nescape.interruption = { leaves = \"previous-system-starts\"",
        "steps[1].escape.failure.hardware",
    );
}

#[test]
fn a_way_out_needing_the_cable_says_so() {
    na(
        "escape.failure = { leaves = \"installer-can-finish\", way_out = { step = \"write-kernel\" } }",
        "escape.failure = { leaves = \"installer-can-finish\", way_out = { transition = \"cable-to-emergency\" } }",
        "steps[4].escape.failure.leaves",
    );
}

#[test]
fn way_out_step_exists() {
    na(
        "way_out = { step = \"write-base\" } }\npoint_of_no_return",
        "way_out = { step = \"write-floor\" } }\npoint_of_no_return",
        "steps[4].escape.interruption.way_out.step",
    );
}

#[test]
fn verified_names_a_state() {
    na(
        "verified = { record = \"GlassineOS/abl#1\", state = \"installed\"",
        "verified = { record = \"GlassineOS/abl#1\", state = \"daily\"",
        "modes[1].departures[1].verified.state",
    );
}

#[test]
fn verified_points_to_a_record() {
    na(
        "record = \"GlassineOS/abl#1\"",
        "record = \"my notes\"",
        "modes[1].departures[1].verified.record",
    );
}

// ---- FR-026 and what a description never holds --------------------------------------------------

#[test]
fn texts_have_no_markup() {
    na(
        "write-kernel = \"Write the GlassineOS kernel to slot B.\"",
        "write-kernel = \"Write the **GlassineOS** kernel.\"",
        "texts.steps.write-kernel",
    );
    na(
        "write-kernel = \"Write the GlassineOS kernel to slot B.\"",
        "write-kernel = \"Write the <b>kernel</b>.\"",
        "texts.steps.write-kernel",
    );
}

#[test]
fn text_keys_exist() {
    na(
        "retire-stock = \"Stop Android from starting.\"",
        "retire-stock = \"Stop Android from starting.\"\nretire-nothing = \"x\"",
        "texts.steps.retire-nothing",
    );
}

#[test]
fn no_hashes_or_unit_values() {
    let t = noteair();
    let t = format!("{t}\n# 0123456789abcdef0123456789abcdef01234567\n");
    let line = t.lines().count();
    rejects(&t, &format!("line {line}"));
}

// ---- FR-014a, FR-019a: least sizes ----------------------------------------------

#[test]
fn a_release_least_names_an_artifact_of_the_description() {
    pcm(
        "at_least = \"release:base\"",
        "at_least = \"release:recovery\"",
        "steps[2].params.partitions[1].at_least",
    );
}

#[test]
fn a_least_size_has_its_form() {
    pcm(
        "at_least = \"release:base\"",
        "at_least = \"release\"",
        "steps[2].params.partitions[1].at_least",
    );
    pcm(
        "at_least = \"release:base\"",
        "at_least = \"rest-of-disk\"",
        "steps[2].params.partitions[1].at_least",
    );
}

#[test]
fn a_fixed_size_takes_only_the_release_least() {
    na(
        "size = \"3GiB\", at_least = \"release:base\"",
        "size = \"3GiB\", at_least = \"2GiB\"",
        "steps[3].params.partitions[0].at_least",
    );
}

#[test]
fn a_sized_partition_is_one_the_step_creates() {
    na(
        "{ name = \"system_b\", size",
        "{ name = \"userdata\", size",
        "steps[3].params.partitions[0].name",
    );
}

// ---- FR-011: a RAM environment started from a partition, never-send verbs ----

/// started-from-partition is a RAM environment's departure only.
#[test]
fn started_from_partition_is_a_ram_departure() {
    na(
        "kind = \"oem-reboot-recovery\"",
        "kind = \"started-from-partition\"\nparams = { partition = \"recovery\" }",
        "modes[1].departures[5].kind",
    );
}

/// oem-reboot-recovery is a boot loader's departure only.
#[test]
fn oem_reboot_recovery_is_a_fastboot_departure() {
    na(
        "kind = \"started-from-partition\"\nparams = { partition = \"recovery\" }",
        "kind = \"oem-reboot-recovery\"",
        "modes[2].departures[0].kind",
    );
}

/// The departures of a RAM environment started from a partition are format 3's.
#[test]
fn format_2_has_no_ram_environment_departures() {
    for kind in ["started-from-partition", "oem-reboot-recovery"] {
        let t = mutate(&format2(), "kind = \"single-variables-only\"", &format!("kind = \"{kind}\""));
        rejects(&t, "modes[1].departures[2].kind");
    }
}

/// The partition-table write is an operation a never-use departure can name;
/// a RAM environment's mode has none of a boot loader's operations.
#[test]
fn never_use_names_an_operation_of_its_mode_kind() {
    assert!(noteair().contains("operation = \"flash-partition-table\""));
    na(
        "kind = \"oem-reboot-recovery\"",
        "kind = \"never-use\"\nparams = { operation = \"flash-everything\", reason = \"r\" }",
        "modes[1].departures[5].params.operation",
    );
}

/// A copy from one partition to another runs only in a RAM environment.
#[test]
fn copy_partition_runs_in_a_ram_environment_only() {
    na(
        "kind = \"copy-partition\"\nmode = \"ram\"",
        "kind = \"copy-partition\"\nmode = \"fastboot\"",
        "steps[6].mode",
    );
}

/// FR-003: format 5 has neither the loader partition's role nor the step that
/// puts a partition back from the backup.
#[test]
fn format_5_has_none_of_format_6s_additions() {
    let t = text("core/tests/fixtures/descriptions/onyx-noteair-format5.toml");
    assert_eq!(valid(&t).format, 5);
    let n = index_of(&t, "artifacts", "role = \"recovery\"");
    rejects(
        &mutate(&t, "role = \"recovery\"", "role = \"loader-partition\""),
        &format!("artifacts[{n}].role"),
    );
    let n = index_of(&t, "steps", "kind = \"patch-boot-image\"");
    rejects(
        &mutate(&t, "kind = \"patch-boot-image\"", "kind = \"restore-partition\""),
        &format!("steps[{n}].kind"),
    );
}

/// The index of the `[[<table>]]` entry whose text holds `marker`.
fn index_of(t: &str, table: &str, marker: &str) -> usize {
    t[..t.find(marker).unwrap_or_else(|| panic!("{marker}"))]
        .matches(&format!("[[{table}]]\n"))
        .count()
        - 1
}

/// FR-003: the RAM environment's writes are format 3's. A format 1 or 2
/// description has no copy-partition step, no step in a glassine-ram mode
/// besides the backup, and no departure about the operations format 3 added.
#[test]
fn formats_1_and_2_have_none_of_the_ram_environments_writes() {
    for (f, t) in [(1, text("core/tests/fixtures/descriptions/onyx-noteair-format1.toml")), (2, format2())] {
        assert_eq!(valid(&t).format, f);
        // copy-partition
        let n = t.matches("[[steps]]\n").count();
        let copy = "\n[[steps]]\nid = \"copy\"\njob = \"install\"\nkind = \"copy-partition\"\nmode = \"fastboot\"\nparams = { from = \"vendor\", partition = \"vendor_b\" }\nwrites = [\"vendor_b\"]\ndone = [{ key = \"installer.step.copy\", present = true, mode = \"installer\" }]\nescape.failure = { leaves = \"installer-can-finish\", way_out = { step = \"copy\" } }\nescape.interruption = { leaves = \"installer-can-finish\", way_out = { step = \"copy\" } }\npoint_of_no_return = false\nsafe_stop = true\nuntried = \"x\"\n";
        let at = t.find("\n[texts]").unwrap();
        rejects(&format!("{}{copy}{}", &t[..at], &t[at..]), &format!("steps[{n}].kind"));
        // a write in a glassine-ram mode
        if t.contains("kind = \"glassine-ram\"") {
            let i = index_of(&t, "steps", "id = \"write-kernel\"");
            let w = t.replacen(
                "mode = \"fastboot\"\nafter = [\"partition-table\"]\nparams = { artifact = \"kernel\"",
                "mode = \"ram\"\nafter = [\"partition-table\"]\nparams = { artifact = \"kernel\"",
                1,
            );
            assert_ne!(w, t, "format {f}");
            rejects(&w, &format!("steps[{i}].mode"));
        }
        // never-use of an operation format 3 added
        let m = index_of(&t, "modes", "id = \"fastboot\"\nkind = \"fastboot\"");
        let marker = "id = \"fastboot\"\nkind = \"fastboot\"";
        let j = t[t.find(marker).unwrap()..]
            .split("\n[[modes]]")
            .next()
            .unwrap()
            .matches("[[modes.departures]]")
            .count();
        let at = t.find(marker).unwrap();
        let end = at + t[at..].find("\n[[modes]]").unwrap();
        let w = format!(
            "{}\n[[modes.departures]]\nkind = \"never-use\"\nparams = {{ operation = \"flash-partition-table\", reason = \"x\" }}\nuntried = \"x\"\n{}",
            &t[..end],
            &t[end..]
        );
        rejects(&w, &format!("modes[{m}].departures[{j}].params.operation"));
    }
}

/// 001 FR-012d: a setting of the installed system has fixed options, and
/// only a backend that writes the settings record offers one.
#[test]
fn a_setting_choice_has_fixed_options() {
    pcm("id = \"language\"\nsource = \"fixed\"", "id = \"language\"\nsource = \"disks\"", "choices[2]");
}

#[test]
fn a_setting_choice_the_backend_doesnt_write() {
    let t = noteair() + "\n[[choices]]\nid = \"keyboard\"\nsource = \"fixed\"\noptions = [{ id = \"us\" }, { id = \"de\" }]\ndefault = \"us\"\n";
    rejects(&t, "choices[1].id");
}
