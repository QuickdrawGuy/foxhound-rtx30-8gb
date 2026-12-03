//! Allocation decisions shared by the discrete-memory paths. Kept free of
//! Windows APIs so budget boundaries and concurrent cache admission can be
//! checked without a GPU.
#![cfg_attr(not(windows), allow(dead_code))]

use std::sync::atomic::{AtomicU64, Ordering};

pub(crate) const MIB: u64 = 1 << 20;
pub(crate) const GIB: u64 = 1 << 30;
pub(crate) const LOCAL_HEADROOM: u64 = 256 * MIB;

#[derive(Clone, Copy, Debug)]
pub(crate) struct LocalBudget {
    pub(crate) budget: u64,
    pub(crate) used: u64,
}

impl LocalBudget {
    /// New committed bytes, including a whole pool block when one is made.
    /// Pool holes already reside on the GPU and do not call this check.
    pub(crate) fn permits_growth(self, bytes: u64) -> bool {
        self.used
            .checked_add(bytes)
            .and_then(|n| n.checked_add(LOCAL_HEADROOM))
            .is_some_and(|n| n <= self.budget)
    }
}

pub(crate) struct TextureAdmission {
    pub(crate) filled: u64,
    pub(crate) limit: Option<u64>,
    pub(crate) floor: u64,
    pub(crate) local: Option<LocalBudget>,
    pub(crate) free_in_pool: u64,
    pub(crate) reserved: u64,
    pub(crate) line: u64,
    pub(crate) real_margin: bool,
}

impl TextureAdmission {
    /// A texture-byte cap is an additional limit, never permission to
    /// ignore the adapter's current budget. Likewise the startup floor must
    /// leave room for the required render targets and buffer mirrors.
    pub(crate) fn permits(&self) -> bool {
        if self.limit.is_some_and(|limit| self.filled >= limit) {
            return false;
        }
        let Some(local) = self.local else {
            return self.filled < self.limit.unwrap_or(4 * GIB);
        };
        if self.real_margin && !local.permits_growth(0) {
            return false;
        }
        let credited = local
            .used
            .saturating_sub(self.free_in_pool)
            .saturating_add(self.reserved);
        if self.filled < self.floor {
            return credited <= local.budget.saturating_sub(LOCAL_HEADROOM);
        }
        credited < self.line
    }
}

pub(crate) fn ampere_8gb(vendor: u32, name: &str, dedicated: u64) -> bool {
    vendor == 0x10de
        && name.to_ascii_uppercase().contains("GEFORCE RTX 30")
        && dedicated > 6 * GIB
        && dedicated <= 8 * GIB
}

pub(crate) fn profile_enabled(detected: bool, requested: Option<&str>) -> bool {
    // Keep the experimental fallback opt-in after a reported gameplay regression.
    // Its individual changes have not yet been isolated on the affected hardware.
    match requested.map(str::trim) {
        Some("1") => true,
        Some("auto") => detected,
        _ => false,
    }
}

/// Opt-in allocation and ordering experiment for a detected 8 GiB Ampere adapter.
/// Independent of the experimental split-memory profile: this neither changes
/// the mirrors nor suppresses GPU writeback. Unknown/nonmatching cards keep
/// their existing defaults, even if the switch is set to `1`.
pub(crate) fn fps_defaults(detected: bool, requested: Option<&str>) -> bool {
    // The first measured run was slower and never used the ordered fast
    // path. Keep the existing defaults until an isolated test establishes
    // a benefit; `1` remains available for controlled comparisons.
    detected && requested.map(str::trim) == Some("1")
}

/// Gather packing changes only copies within one already-approved GPU
/// dependency level. Keep it independent of the earlier FPS experiment.
pub(crate) fn gather_packing(_detected: bool, requested: Option<&str>) -> bool {
    // Every submitted A/B gameplay log selected the original layout. Avoid
    // calculating a second layout on the submitting thread without savings.
    requested.map(str::trim) == Some("1")
}

pub(crate) fn texture_block_mb(compact: bool, requested: Option<&str>) -> u64 {
    requested
        .and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|mb| mb.is_power_of_two() && (8..=256).contains(mb))
        .unwrap_or(if compact { 16 } else { 64 })
}

/// Preserve explicit per-switch overrides. Automatic packing applies only to
/// GPU texture blocks; staging and shared-RAM pools retain their old policy.
pub(crate) fn pool_packing(compact: bool, gpu_textures: bool, requested: Option<bool>) -> bool {
    requested.unwrap_or(compact && gpu_textures)
}

/// WDDM normally gives an 8 GiB board less than 8 GiB. Give its frequently
/// sampled windows a small VRAM cache instead of excluding that board at
/// an 8 GiB *budget* threshold. The live allocation check still applies.
pub(crate) fn compact_window_mb(budget: Option<u64>) -> u64 {
    budget.map_or(0, |b| ((b / MIB).saturating_mul(7) / 100).min(512))
}

/// Reserve cache bytes atomically: failed or overflowing requests leave
/// the counter untouched, so another recording thread cannot observe a
/// temporary over-budget count and reject its own otherwise valid request.
pub(crate) fn try_reserve(counter: &AtomicU64, bytes: u64, limit: u64) -> bool {
    counter
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
            used.checked_add(bytes).filter(|&next| next <= limit)
        })
        .is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gather_packing_has_an_independent_override() {
        assert!(!gather_packing(true, None));
        assert!(!gather_packing(false, None));
        assert!(!gather_packing(true, Some("0")));
        assert!(!gather_packing(true, Some("invalid")));
        assert!(gather_packing(false, Some(" 1 ")));
        assert!(!fps_defaults(true, None));
    }

    #[test]
    fn fps_defaults_are_scoped_and_independent_of_experimental_mirrors() {
        assert!(!fps_defaults(true, None));
        assert!(fps_defaults(true, Some("1")));
        assert!(!fps_defaults(true, Some("invalid")));
        assert!(!fps_defaults(true, Some(" 0 ")));
        assert!(!fps_defaults(false, None));
        assert!(!fps_defaults(false, Some("1")));
        assert!(!profile_enabled(true, None));
    }

    #[test]
    fn texture_block_defaults_and_overrides_stay_bounded() {
        assert_eq!(texture_block_mb(true, None), 16);
        assert_eq!(texture_block_mb(false, None), 64);
        for mb in [8, 16, 32, 64, 128, 256] {
            let requested = mb.to_string();
            assert_eq!(texture_block_mb(true, Some(&requested)), mb);
            assert_eq!(texture_block_mb(false, Some(&requested)), mb);
        }
        for invalid in ["0", "7", "24", "512", "-16", "invalid"] {
            assert_eq!(texture_block_mb(true, Some(invalid)), 16);
            assert_eq!(texture_block_mb(false, Some(invalid)), 64);
        }
    }

    #[test]
    fn automatic_packing_does_not_change_staging_or_shared_memory_pools() {
        assert!(pool_packing(true, true, None));
        assert!(!pool_packing(true, false, None));
        assert!(!pool_packing(false, true, None));
        assert!(!pool_packing(true, true, Some(false)));
        assert!(pool_packing(false, false, Some(true)));
    }

    fn textures(budget: u64, used: u64) -> TextureAdmission {
        TextureAdmission {
            filled: 2 * GIB,
            limit: None,
            floor: GIB,
            local: Some(LocalBudget { budget, used }),
            free_in_pool: 0,
            reserved: 0,
            line: budget / 10 * 9,
            real_margin: true,
        }
    }

    #[test]
    fn texture_cap_does_not_bypass_live_budget_or_reservations() {
        let mut a = textures(7 * GIB, 7 * GIB);
        a.limit = Some(3 * GIB);
        assert!(!a.permits(), "a configured cap must not overcommit VRAM");
        let mut a = textures(7 * GIB, 5 * GIB);
        a.limit = Some(3 * GIB);
        a.reserved = 2 * GIB;
        assert!(!a.permits(), "leave room for targets and coherent mirrors");
        let mut a = textures(7 * GIB, 4 * GIB);
        a.limit = Some(3 * GIB);
        assert!(a.permits());
        a.filled = 3 * GIB;
        assert!(!a.permits(), "the byte cap still applies with VRAM free");
    }

    #[test]
    fn startup_floor_cannot_overcommit_a_full_or_shrunken_budget() {
        let mut a = textures(6 * GIB, 6 * GIB);
        a.filled = 0;
        assert!(!a.permits());
        let mut a = textures(6 * GIB, 5 * GIB);
        a.filled = 0;
        a.reserved = 2 * GIB;
        assert!(!a.permits());
        let mut a = textures(6 * GIB, GIB);
        a.filled = 0;
        a.reserved = 2 * GIB;
        assert!(a.permits());
        assert!(!textures(0, 0).permits());
    }

    #[test]
    fn free_pool_space_never_justifies_growing_past_the_budget() {
        let mut a = textures(7 * GIB, 7 * GIB);
        a.free_in_pool = 3 * GIB;
        assert!(!a.permits());
        assert!(
            !LocalBudget {
                budget: 7 * GIB,
                used: 7 * GIB - LOCAL_HEADROOM
            }
            .permits_growth(64 * MIB)
        );
        assert!(
            LocalBudget {
                budget: 7 * GIB,
                used: 6 * GIB
            }
            .permits_growth(64 * MIB)
        );
    }

    #[test]
    fn growth_counts_the_requested_bytes_and_headroom_without_overflow() {
        let b = LocalBudget {
            budget: 7 * GIB,
            used: 7 * GIB - LOCAL_HEADROOM - 64 * MIB,
        };
        assert!(b.permits_growth(64 * MIB));
        assert!(!b.permits_growth(64 * MIB + 1));
        assert!(
            !LocalBudget {
                budget: u64::MAX,
                used: u64::MAX
            }
            .permits_growth(1)
        );
        assert!(
            !LocalBudget {
                budget: u64::MAX,
                used: 1
            }
            .permits_growth(u64::MAX)
        );
        let mut a = textures(u64::MAX, u64::MAX - LOCAL_HEADROOM);
        a.reserved = u64::MAX;
        assert!(!a.permits());
    }

    #[test]
    fn unknown_budget_keeps_a_bounded_fallback_and_zero_means_no_textures() {
        let mut a = textures(0, 0);
        a.local = None;
        assert!(a.permits());
        let mut a = textures(0, 0);
        a.local = None;
        a.limit = Some(0);
        assert!(!a.permits());
    }

    #[test]
    fn profile_selects_8gb_geforce_ampere_without_matching_ada_or_larger_cards() {
        for name in [
            "NVIDIA GeForce RTX 3070",
            "NVIDIA GeForce RTX 3060 Ti",
            "NVIDIA GeForce RTX 3080 Laptop GPU",
        ] {
            assert!(ampere_8gb(0x10de, name, 8 * GIB));
        }
        assert!(!ampere_8gb(0x10de, "NVIDIA GeForce RTX 3060", 12 * GIB));
        assert!(!ampere_8gb(0x10de, "NVIDIA GeForce RTX 3050", 6 * GIB));
        assert!(!ampere_8gb(
            0x10de,
            "NVIDIA RTX 3000 Ada Generation",
            8 * GIB
        ));
        assert!(!ampere_8gb(0x1002, "GeForce RTX 3070", 8 * GIB));
        assert!(!ampere_8gb(0x10de, "NVIDIA GeForce RTX 4070", 8 * GIB));
        assert!(!profile_enabled(true, None));
        assert!(!profile_enabled(true, Some("0")));
        assert!(profile_enabled(false, Some("1")));
        assert!(profile_enabled(true, Some("auto")));
        assert!(!profile_enabled(false, Some("auto")));
        assert!(!profile_enabled(true, Some("invalid")));
    }

    #[test]
    fn window_cache_works_with_an_8gb_boards_smaller_wddm_budget() {
        assert_eq!(compact_window_mb(Some(7 * GIB)), 501);
        assert_eq!(compact_window_mb(Some(8 * GIB)), 512);
        assert_eq!(compact_window_mb(Some(5 * GIB)), 358);
        assert_eq!(compact_window_mb(Some(0)), 0);
        assert_eq!(compact_window_mb(None), 0);
    }

    #[test]
    fn failed_and_overflowing_cache_reservations_do_not_consume_room() {
        let used = AtomicU64::new(48);
        assert!(!try_reserve(&used, 32, 64));
        assert_eq!(used.load(Ordering::Relaxed), 48);
        assert!(try_reserve(&used, 16, 64));
        assert!(!try_reserve(&used, 1, 64));
        let overflow = AtomicU64::new(u64::MAX - 1);
        assert!(!try_reserve(&overflow, 2, u64::MAX));
        assert_eq!(overflow.load(Ordering::Relaxed), u64::MAX - 1);
    }

    #[test]
    fn concurrent_recorders_cannot_oversubscribe_the_cache() {
        let used = AtomicU64::new(0);
        let successes = AtomicU64::new(0);
        std::thread::scope(|scope| {
            for _ in 0..32 {
                scope.spawn(|| {
                    if try_reserve(&used, 32, 128) {
                        successes.fetch_add(1, Ordering::Relaxed);
                    }
                });
            }
        });
        assert_eq!(used.load(Ordering::Relaxed), 128);
        assert_eq!(successes.load(Ordering::Relaxed), 4);
    }
}
