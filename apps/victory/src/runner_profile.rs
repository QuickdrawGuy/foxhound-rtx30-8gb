//! Defaults shared by this fork's launcher and XSEmu source runners.
#![cfg_attr(not(windows), allow(dead_code))]

// Keep the runtime/shader switches in sync with Settings.Base in Launcher.cs.
// Generic XSEmu Series S display defaults are handled by source_dlss at run time.
const DEFAULTS: &[(&str, &str)] = &[
    ("VICTORY_THIN", "1"),
    ("VICTORY_JOIN_PARTS", "8"),
    ("VICTORY_RELAY", "2"),
    ("VICTORY_RELAY_COPY", "1"),
    ("VICTORY_WIDE_BACK", "1"),
    ("VICTORY_CARD_REHASH_RUNS", "1"),
    ("VICTORY_JOIN_COPIES", "1"),
    ("VICTORY_CARD_STEPS", "2"),
    // Darner's play profile leaves the artificial GPU workload off after
    // measured slowdowns. It is not needed for correct rendering.
    ("VICTORY_CARD_AWAKE", "0"),
    ("VICTORY_CARD_BUFFERS_MIN_KB", "64"),
    ("VICTORY_INDIRECT_WINDOW", "1"),
    ("VICTORY_INDIRECT_BATCH", "2"),
    ("VICTORY_UPLOAD_AHEAD", "1"),
    ("VICTORY_SHOW_AFTER", "1"),
    ("VICTORY_MAP_THREADS", "1"),
    ("VICTORY_WC_NO_BACK", "1"),
    ("VICTORY_WC_NO_BACK_MIN_KB", "1024"),
    ("VICTORY_SOFT_VIEWS", "copies"),
    ("VICTORY_TEXTURE_POOL", "1"),
    ("VICTORY_RIPE_BLOCKS", "0"),
    ("VICTORY_TEXTURE_NO_WAIT", "1"),
    ("VICTORY_TEXTURE_CATCHUP", "0"),
    ("VICTORY_TEXTURE_STAGE_MS", "16"),
    ("VICTORY_LEVELS_ON_DEMAND", "0"),
    ("VICTORY_PRELUDE_UPLOADS", "1"),
    ("VICTORY_SHOW_NEW_LATER", "1"),
    ("VICTORY_POOL_SMALL", "0"),
    ("VICTORY_TABLED_REREAD", "1"),
    ("VICTORY_QUEUE_HOST_TEXTURES", "0"),
    ("VICTORY_TEXSPK_PASS_MS", "8"),
    ("VICTORY_PASSES_HOT", "1"),
    ("VICTORY_SUBMIT_SPLIT", "1"),
    ("VICTORY_ASK_FIRST", "1"),
    ("VICTORY_OFF_LINE", "1"),
    ("VICTORY_FAULT_UNLOCKED", "1"),
    ("VICTORY_STORE_BESIDE", "1"),
    ("VICTORY_GUARD_HOT", "50"),
    ("VICTORY_HEAP_SYNC_FIRST", "1"),
    ("VICTORY_SYNC_IN_PLACE", "1"),
    ("VICTORY_SPANS_QUICK", "1"),
    ("VICTORY_SYNC_FINE", "1"),
    ("VICTORY_HEAP_SYNC_AT_SUBMIT", "1"),
    ("VICTORY_HELPER_PRIORITY", "1"),
    ("VICTORY_TITLE_PRIORITY_MAX", "0"),
    ("VICTORY_FRAMEGEN", "0"),
    ("VICTORY_AMBIENT", "0.8"),
    ("VICTORY_AMBIENT_AIR", "1.5"),
    ("VICTORY_AMBIENT_SPECULAR", "1"),
    ("VICTORY_EARLY_DEPTH", "1"),
    ("VICTORY_LEAVE_OUT", "02384a60fda6f2d0,731a39171b568298"),
    ("VICTORY_PIPELINE_BOOK", "1"),
    ("VICTORY_HOST_WAVE", "32"),
];

fn missing_defaults(
    enabled: Option<&str>,
    mut is_set: impl FnMut(&str) -> bool,
) -> Vec<(&'static str, &'static str)> {
    if enabled == Some("0") {
        return Vec::new();
    }
    DEFAULTS
        .iter()
        .copied()
        .filter(|(key, _)| !is_set(key))
        .collect()
}

#[cfg(windows)]
pub(crate) fn apply() {
    let enabled = std::env::var("VICTORY_RUNNER_PROFILE").ok();
    let defaults = missing_defaults(enabled.as_deref(), |key| std::env::var_os(key).is_some());
    for &(key, value) in &defaults {
        // This runs at program startup, before the runtime starts any threads.
        // Windows also serializes process environment access.
        unsafe { std::env::set_var(key, value) };
    }
    eprintln!(
        "Foxhound source runner: {} upstream launcher defaults applied; explicit environment settings preserved",
        defaults.len()
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn source_runner_matches_the_fork_launcher_profile() {
        let launcher = include_str!("../../../launcher/Launcher.cs");
        let base = launcher
            .split("static readonly string[] Base = {")
            .nth(1)
            .expect("the launcher profile exists")
            .split("};")
            .next()
            .unwrap();
        let entries: Vec<(&str, &str)> = base
            .split('"')
            .filter(|part| part.starts_with("VICTORY_"))
            .map(|part| part.split_once('=').expect("launcher setting has a value"))
            .collect();
        assert!(!entries.is_empty());
        for (key, value) in &entries {
            assert!(
                DEFAULTS.contains(&(*key, *value)),
                "missing upstream setting: {key}"
            );
        }
        assert_eq!(DEFAULTS.len(), entries.len() + 1);
        assert!(DEFAULTS.contains(&("VICTORY_HOST_WAVE", "32")));
    }

    #[test]
    fn explicit_overrides_are_never_replaced() {
        let defaults = missing_defaults(None, |key| {
            [
                "VICTORY_RELAY",
                "VICTORY_PIPELINE_BOOK",
                "VICTORY_HOST_WAVE",
            ]
            .contains(&key)
        });
        assert!(defaults.iter().all(|(key, _)| {
            ![
                "VICTORY_RELAY",
                "VICTORY_PIPELINE_BOOK",
                "VICTORY_HOST_WAVE",
            ]
            .contains(key)
        }));
        assert!(defaults.contains(&("VICTORY_RELAY_COPY", "1")));
    }

    #[test]
    fn a_clean_custom_runner_records_pipelines_and_uses_the_nvidia_wave_size() {
        let defaults = missing_defaults(None, |_| false);
        assert!(defaults.contains(&("VICTORY_PIPELINE_BOOK", "1")));
        assert!(defaults.contains(&("VICTORY_HOST_WAVE", "32")));
        assert!(defaults.contains(&("VICTORY_CARD_AWAKE", "0")));
        assert!(defaults.contains(&("VICTORY_TITLE_PRIORITY_MAX", "0")));
        assert!(defaults.contains(&("VICTORY_FRAMEGEN", "0")));
        assert!(!defaults.iter().any(|(key, _)| *key == "VICTORY_RTX30_8GB"));
    }

    #[test]
    fn the_profile_can_be_disabled_for_comparison() {
        assert!(missing_defaults(Some("0"), |_| false).is_empty());
        assert_eq!(missing_defaults(None, |_| true), Vec::new());
    }
}
