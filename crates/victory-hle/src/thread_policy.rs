//! Title job priorities may be capped below the renderer's helpers. Adapted
//! from Darner f1fa7900355b82ae89c3f1ed92cfc2a83571dd9c's TITLE_PRIORITY_MAX.
//! Preserve time-critical audio and Win32 background-mode control requests.
#![cfg_attr(not(windows), allow(dead_code))]

pub(crate) fn maximum(value: Option<&str>) -> Option<i32> {
    value.and_then(|v| v.trim().parse::<i32>().ok()).map(|n| n.clamp(-1, 2))
}

pub(crate) fn capped(priority: i32, maximum: Option<i32>) -> i32 {
    match maximum {
        Some(maximum) if matches!(priority, -15 | -2 | -1 | 0 | 1 | 2) => priority.min(maximum),
        _ => priority,
    }
}

#[cfg(test)]
mod tests {
    use super::{capped, maximum};

    #[test]
    fn normal_cap_preserves_audio_and_low_priority_work() {
        let asked = [-15, -2, -1, 0, 1, 2, 15];
        assert_eq!(asked.map(|p| capped(p, Some(0))), [-15, -2, -1, 0, 0, 0, 15]);
        assert_eq!(asked.map(|p| capped(p, None)), asked);
        assert_eq!(asked.map(|p| capped(p, Some(1))), [-15, -2, -1, 0, 1, 1, 15]);
    }

    #[test]
    fn background_mode_controls_and_invalid_priorities_reach_windows_unchanged() {
        for priority in [0x10000, 0x20000, i32::MIN, i32::MAX, -3, 3, 14, 16] {
            for maximum in [None, Some(-1), Some(0), Some(1), Some(2)] {
                assert_eq!(capped(priority, maximum), priority);
            }
        }
    }

    #[test]
    fn explicit_cap_is_bounded_and_missing_or_invalid_values_disable_it() {
        assert_eq!(maximum(None), None);
        assert_eq!(maximum(Some("invalid")), None);
        assert_eq!(maximum(Some(" 0 ")), Some(0));
        assert_eq!(maximum(Some("-15")), Some(-1));
        assert_eq!(maximum(Some("15")), Some(2));
    }
}
