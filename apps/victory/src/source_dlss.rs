//! Display defaults for XSEmu's generic source runner.
//!
//! The submitted Darner runs use DLSS, while the generic importer does not
//! supply the C# launcher's display settings or NVIDIA SDK directory. Reuse
//! an installed SDK for this custom runner only; Streamline still verifies
//! the interposer's signature before loading it. No SDK is downloaded here.

#![cfg_attr(not(windows), allow(dead_code))]

use std::ffi::OsString;
use std::path::{Path, PathBuf};

const SDK_FILES: &[&str] = &[
    "sl.interposer.dll",
    "sl.common.dll",
    "sl.dlss.dll",
    "nvngx_dlss.dll",
];

struct Selection {
    sdk: PathBuf,
    values: Vec<(&'static str, OsString)>,
}

fn custom_runner_root(exe: &Path) -> Option<&Path> {
    let bin = exe.parent()?;
    let root = bin.parent()?;
    let name = root.file_name()?.to_str()?;
    (bin.file_name()?.to_str()?.eq_ignore_ascii_case("bin")
        && name.to_ascii_lowercase().starts_with("custom-")
        && name.len() > "custom-".len()
        && root
            .parent()?
            .file_name()?
            .to_str()?
            .eq_ignore_ascii_case("runners"))
    .then_some(root)
}

fn selection(
    exe: &Path,
    series_s: bool,
    mut read: impl FnMut(&str) -> Option<OsString>,
    is_file: impl Fn(&Path) -> bool,
) -> Option<Selection> {
    if !series_s || read("VICTORY_RUNNER_PROFILE").is_some_and(|v| v == "0") {
        return None;
    }
    let root = custom_runner_root(exe)?;
    let dlss = read("VICTORY_DLSS");
    if dlss.as_ref().is_some_and(|v| v != "1")
        || (dlss.is_none() && read("VICTORY_FSR_PATH").is_some_and(|v| v == "1"))
    {
        return None;
    }
    let explicit_sdk = read("VICTORY_STREAMLINE_DIR");
    let complete = |dir: &Path| SDK_FILES.iter().all(|name| is_file(&dir.join(name)));
    let sdk = if let Some(dir) = &explicit_sdk {
        let dir = PathBuf::from(dir);
        complete(&dir).then_some(dir)?
    } else {
        let relative = Path::new("nvidia-sdk")
            .join("Streamline")
            .join("bin")
            .join("x64");
        [
            root.join(&relative),
            root.parent()?.join("darner").join(&relative),
        ]
        .into_iter()
        .find(|dir| complete(dir))?
    };
    let mut values = Vec::new();
    if dlss.is_none() {
        values.push(("VICTORY_DLSS", OsString::from("1")));
        if read("VICTORY_DLSS_MODE").is_none() {
            values.push(("VICTORY_DLSS_MODE", OsString::from("performance")));
        }
    }
    if explicit_sdk.is_none() {
        values.push(("VICTORY_STREAMLINE_DIR", sdk.as_os_str().to_owned()));
    }
    // DLSS's common plugin needs every Present for bookkeeping and retiring
    // resources. The existing proxy path leaves frame generation's swap
    // chain alone and falls back with a warning if upgrading it fails.
    if read("VICTORY_STREAMLINE_PRESENT").is_none() {
        values.push(("VICTORY_STREAMLINE_PRESENT", OsString::from("1")));
    }
    Some(Selection { sdk, values })
}

#[cfg(windows)]
pub(crate) fn apply(series_s: bool) {
    let Ok(exe) = std::env::current_exe() else {
        return;
    };
    let Some(selected) = selection(&exe, series_s, |key| std::env::var_os(key), Path::is_file) else {
        return;
    };
    for (key, value) in &selected.values {
        // SAFETY: Windows serializes process environment access. This runs
        // before Asked::from_env and before loading Streamline or the title.
        unsafe { std::env::set_var(key, value) };
    }
    victory_core::logging::record(format_args!(
        "XSEmu custom runner: installed NVIDIA SDK selected; sdk={} defaults={}; explicit display settings preserved",
        selected.sdk.display(),
        selected.values.len()
    ));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exe() -> PathBuf {
        Path::new("app").join("XSEmu/runners/custom-abc123/bin/victory.exe")
    }

    fn own_sdk() -> PathBuf {
        custom_runner_root(&exe())
            .unwrap()
            .join("nvidia-sdk/Streamline/bin/x64")
    }

    fn darner_sdk() -> PathBuf {
        custom_runner_root(&exe())
            .unwrap()
            .parent()
            .unwrap()
            .join("darner/nvidia-sdk/Streamline/bin/x64")
    }

    fn choose(
        path: &Path,
        series_s: bool,
        env: &[(&str, &str)],
        sdks: &[PathBuf],
    ) -> Option<Selection> {
        selection(
            path,
            series_s,
            |key| {
                env.iter()
                    .find(|(name, _)| *name == key)
                    .map(|(_, value)| OsString::from(value))
            },
            |file| sdks.iter().any(|sdk| file.parent() == Some(sdk.as_path())),
        )
    }

    fn value<'a>(selected: &'a Selection, key: &str) -> Option<&'a std::ffi::OsStr> {
        selected
            .values
            .iter()
            .find(|(name, _)| *name == key)
            .map(|(_, value)| value.as_os_str())
    }

    #[test]
    fn a_series_s_custom_runner_requests_performance_with_present_bookkeeping() {
        let selected = choose(&exe(), true, &[], &[own_sdk()]).unwrap();
        assert_eq!(selected.sdk, own_sdk());
        assert_eq!(value(&selected, "VICTORY_DLSS"), Some("1".as_ref()));
        assert_eq!(
            value(&selected, "VICTORY_DLSS_MODE"),
            Some("performance".as_ref())
        );
        assert_eq!(
            value(&selected, "VICTORY_STREAMLINE_PRESENT"),
            Some("1".as_ref())
        );
        assert_eq!(
            value(&selected, "VICTORY_STREAMLINE_DIR"),
            Some(own_sdk().as_os_str())
        );
        assert_eq!(selected.values.len(), 4);
    }

    #[test]
    fn the_already_installed_darner_sdk_can_supply_the_custom_runner() {
        let selected = choose(&exe(), true, &[], &[darner_sdk()]).unwrap();
        assert_eq!(selected.sdk, darner_sdk());
    }

    #[test]
    fn the_custom_runners_own_sdk_takes_precedence() {
        let selected = choose(&exe(), true, &[], &[darner_sdk(), own_sdk()]).unwrap();
        assert_eq!(selected.sdk, own_sdk());
    }

    #[test]
    fn official_runners_desktop_launches_and_other_directories_are_unchanged() {
        for path in [
            "victory.exe",
            "app/bin/victory.exe",
            "app/runners/darner/app/darner.exe",
            "app/runners/foxhound/bin/victory.exe",
            "app/other/custom-abc123/bin/victory.exe",
            "app/runners/custom-/bin/victory.exe",
        ] {
            assert!(
                choose(Path::new(path), true, &[], &[own_sdk()]).is_none(),
                "{path}"
            );
        }
    }

    #[test]
    fn series_x_is_an_explicit_display_choice() {
        assert!(choose(&exe(), false, &[], &[own_sdk()]).is_none());
    }

    #[test]
    fn explicit_opt_outs_and_the_titles_fidelityfx_choice_are_preserved() {
        for pair in [
            ("VICTORY_RUNNER_PROFILE", "0"),
            ("VICTORY_DLSS", "0"),
            ("VICTORY_DLSS", ""),
            ("VICTORY_FSR_PATH", "1"),
        ] {
            assert!(
                choose(&exe(), true, &[pair], &[own_sdk()]).is_none(),
                "{pair:?}"
            );
        }
    }

    #[test]
    fn explicit_quality_and_present_settings_are_not_overwritten() {
        let selected = choose(
            &exe(),
            true,
            &[
                ("VICTORY_DLSS_MODE", "quality"),
                ("VICTORY_STREAMLINE_PRESENT", "0"),
            ],
            &[own_sdk()],
        )
        .unwrap();
        assert!(value(&selected, "VICTORY_DLSS_MODE").is_none());
        assert!(value(&selected, "VICTORY_STREAMLINE_PRESENT").is_none());
        assert_eq!(value(&selected, "VICTORY_DLSS"), Some("1".as_ref()));
    }

    #[test]
    fn an_explicit_sdk_directory_takes_precedence_and_is_never_replaced() {
        let selected = choose(
            &exe(),
            true,
            &[("VICTORY_STREAMLINE_DIR", "chosen-sdk")],
            &[own_sdk(), PathBuf::from("chosen-sdk")],
        )
        .unwrap();
        assert_eq!(selected.sdk, PathBuf::from("chosen-sdk"));
        assert!(value(&selected, "VICTORY_STREAMLINE_DIR").is_none());
    }

    #[test]
    fn an_incomplete_explicit_sdk_does_not_silently_select_another_installation() {
        assert!(
            choose(
                &exe(),
                true,
                &[("VICTORY_STREAMLINE_DIR", "missing-sdk")],
                &[own_sdk(), darner_sdk()]
            )
            .is_none()
        );
    }

    #[test]
    fn explicit_dlss_keeps_its_existing_default_mode() {
        let selected = choose(&exe(), true, &[("VICTORY_DLSS", "1")], &[own_sdk()]).unwrap();
        assert!(value(&selected, "VICTORY_DLSS").is_none());
        assert!(value(&selected, "VICTORY_DLSS_MODE").is_none());
        assert_eq!(
            value(&selected, "VICTORY_STREAMLINE_PRESENT"),
            Some("1".as_ref())
        );
    }

    #[test]
    fn every_required_sdk_file_must_exist_before_automatic_dlss_is_requested() {
        assert!(choose(&exe(), true, &[], &[]).is_none());
        for missing in SDK_FILES {
            assert!(
                selection(
                    &exe(),
                    true,
                    |_| None,
                    |file| file.parent() == Some(own_sdk().as_path())
                        && file.file_name().unwrap() != *missing
                )
                .is_none(),
                "{missing}"
            );
        }
    }
}
