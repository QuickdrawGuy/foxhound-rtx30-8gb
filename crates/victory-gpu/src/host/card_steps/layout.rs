//! Copy layout for the GPU gathers that already passed the submission's
//! ordering and ownership checks. No D3D12 objects or wait decisions here.

/// One logical read, identified by its host copy and dependency level.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Place {
    pub(super) from: usize,
    pub(super) src: usize,
    pub(super) len: usize,
    pub(super) level: u32,
    /// A constant-buffer view requires a 256-byte-aligned destination.
    pub(super) slot: bool,
    pub(super) at: u64,
}

/// One copy from the host copy named by `first`, into the gather buffer.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Span {
    pub(super) first: usize,
    pub(super) src: usize,
    pub(super) len: usize,
    pub(super) level: u32,
    pub(super) at: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Cost {
    pub(super) copies: u64,
    pub(super) bytes: u64,
    pub(super) end: u64,
}

impl Cost {
    fn of(spans: &[Span]) -> Self {
        Self {
            copies: spans.len() as u64,
            bytes: spans.iter().map(|s| s.len as u64).sum(),
            end: spans.iter().map(|s| s.at + s.len as u64).max().unwrap_or(0),
        }
    }
}

pub(super) struct Layout {
    pub(super) spans: Vec<Span>,
    pub(super) before: Cost,
    pub(super) after: Cost,
    pub(super) packed: bool,
}

/// The previous layout: unaligned constant-buffer sources each need their
/// own aligned destination. Other reads can share a span in source order.
pub(super) fn lay_out(places: &mut [Place], gap: usize) -> Vec<Span> {
    arrange(places, gap, false)
}

/// Constant sources with the same remainder modulo 256 can share a span
/// too: all their offsets from its first source are multiples of 256.
/// Never combine different host copies or dependency levels.
fn arrange(places: &mut [Place], gap: usize, pack: bool) -> Vec<Span> {
    let phase = |p: &Place| if pack && p.slot { p.src % 256 } else { 0 };
    let mut order: Vec<usize> = (0..places.len()).collect();
    order.sort_by_key(|&i| (places[i].from, places[i].level, phase(&places[i]), places[i].src));
    let mut spans: Vec<Span> = Vec::new();
    let mut open = false;
    let mut end = 0u64;
    for i in order {
        let p = places[i];
        let mirrored = gap > 0 && (pack || !p.slot || p.src.is_multiple_of(256));
        let joins = open
            && mirrored
            && spans.last().is_some_and(|s| {
                let first = &places[s.first];
                first.from == p.from && s.level == p.level && phase(first) == phase(&p) && p.src <= s.src + s.len + gap
            });
        if joins {
            let s = spans.last_mut().unwrap_or_else(|| unreachable!());
            s.len = s.len.max(p.src + p.len - s.src);
            places[i].at = s.at + (p.src - s.src) as u64;
            end = end.max(s.at + s.len as u64);
        } else {
            let base = end.next_multiple_of(256);
            // Phase-zero reads retain the previous mirrored offsets. An
            // unaligned constant group starts on 256 bytes, so every
            // constant in it has an aligned destination despite its source.
            let at = if mirrored && phase(&p) == 0 { base + (p.src % 256) as u64 } else { base };
            places[i].at = at;
            spans.push(Span { first: i, src: p.src, len: p.len, level: p.level, at });
            end = at + p.len as u64;
            open = mirrored;
        }
    }
    spans
}

/// Use packing only when it reduces command count without increasing
/// transferred bytes or the gather-buffer footprint. Thus an accepted old
/// plan cannot exceed its 4 MiB buffer because of this layout change.
/// Rejected candidates restore every original destination as well as spans.
pub(super) fn choose(places: &mut [Place], gap: usize, enabled: bool) -> Layout {
    let original = lay_out(places, gap);
    let before = Cost::of(&original);
    if !enabled || gap == 0 || original.len() < 2 || !places.iter().any(|p| p.slot && !p.src.is_multiple_of(256)) {
        return Layout { spans: original, before, after: before, packed: false };
    }
    let original_places = places.to_vec();
    let packed = arrange(places, gap, true);
    let after = Cost::of(&packed);
    if after.copies < before.copies && after.bytes <= before.bytes && after.end <= before.end {
        Layout { spans: packed, before, after, packed: true }
    } else {
        places.copy_from_slice(&original_places);
        Layout { spans: original, before, after: before, packed: false }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(from: usize, src: usize, len: usize, level: u32, slot: bool) -> Place {
        Place { from, src, len, level, slot, at: 0 }
    }

    fn byte(from: usize, level: u32, address: usize) -> u8 {
        (from.wrapping_mul(37) ^ (level as usize).wrapping_mul(71) ^ address.wrapping_mul(13) ^ (address >> 8)) as u8
    }

    /// Execute the planned copies into a simulated gather buffer, then
    /// check every logical read against its own source's original bytes.
    fn check_reads(places: &[Place], layout: &Layout) {
        let mut buffer = vec![0xcc; layout.after.end as usize];
        let mut used = vec![false; buffer.len()];
        for s in &layout.spans {
            let first = &places[s.first];
            assert_eq!(first.level, s.level);
            let at = s.at as usize;
            for n in 0..s.len {
                assert!(!used[at + n], "gather destinations overlap");
                used[at + n] = true;
                buffer[at + n] = byte(first.from, s.level, s.src + n);
            }
        }
        for p in places {
            if p.slot { assert_eq!(p.at % 256, 0, "unaligned CBV: {p:?}"); }
            assert!(layout.spans.iter().any(|s| {
                let first = &places[s.first];
                first.from == p.from && s.level == p.level && s.src <= p.src && p.src + p.len <= s.src + s.len
                    && s.at + (p.src - s.src) as u64 == p.at
            }), "no matching source span: {p:?}");
            for n in 0..p.len {
                assert!(used[p.at as usize + n]);
                assert_eq!(buffer[p.at as usize + n], byte(p.from, p.level, p.src + n), "{p:?}");
            }
        }
        assert!(layout.after.copies <= layout.before.copies);
        assert!(layout.after.bytes <= layout.before.bytes);
        assert!(layout.after.end <= layout.before.end);
    }

    #[test]
    fn unaligned_overlapping_constants_share_one_copy() {
        let mut places: Vec<_> = (0..40).map(|i| place(7, 0x1010 + i * 256, 0x180, 0, true)).collect();
        let layout = choose(&mut places, 4096, true);
        assert!(layout.packed);
        assert_eq!((layout.before.copies, layout.after.copies), (40, 1));
        assert_eq!(layout.before.bytes, 40 * 0x180);
        assert_eq!(layout.after.bytes, 39 * 256 + 0x180);
        check_reads(&places, &layout);
    }

    #[test]
    fn different_alignment_phases_get_independent_aligned_destinations() {
        let mut places = Vec::new();
        for n in 0..8 {
            for phase in [0, 16, 128, 240] { places.push(place(7, 0x1000 + n * 256 + phase, 480, 0, true)); }
            places.push(place(7, 0x1021 + n * 256, 70, 0, false));
        }
        let layout = choose(&mut places, 4096, true);
        assert!(layout.packed);
        check_reads(&places, &layout);
    }

    #[test]
    fn mirrors_and_dependency_levels_remain_separate() {
        let mut places = Vec::new();
        for from in [7, 9] {
            for level in 0..3 {
                for n in 0..4 { places.push(place(from, 0x1010 + n * 256, 480, level, true)); }
            }
        }
        let layout = choose(&mut places, 4096, true);
        assert!(layout.packed);
        assert_eq!(layout.spans.len(), 6);
        check_reads(&places, &layout);
    }

    #[test]
    fn more_transfer_bytes_restore_the_complete_original_layout() {
        let input = vec![place(7, 0x1010, 32, 0, true), place(7, 0x1110, 32, 0, true)];
        let mut wanted = input.clone();
        let spans = lay_out(&mut wanted, 4096);
        let mut places = input;
        let layout = choose(&mut places, 4096, true);
        assert!(!layout.packed);
        assert_eq!(places, wanted);
        assert_eq!(layout.spans, spans);
        check_reads(&places, &layout);
    }

    #[test]
    fn opt_out_and_zero_gap_keep_the_previous_destinations() {
        let input: Vec<_> = (0..8).map(|n| place(7, 0x1010 + n * 256, 480, 0, true)).collect();
        for (gap, enabled) in [(4096, false), (0, true)] {
            let mut wanted = input.clone();
            let spans = lay_out(&mut wanted, gap);
            let mut places = input.clone();
            let layout = choose(&mut places, gap, enabled);
            assert!(!layout.packed);
            assert_eq!(places, wanted);
            assert_eq!(layout.spans, spans);
            check_reads(&places, &layout);
        }
    }

    #[test]
    fn generated_layouts_preserve_bytes_alignment_and_allocation_bounds() {
        let mut seed = 0x72a5_191bu32;
        let mut random = |n: u32| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            seed % n
        };
        let mut packed = 0;
        let mut fallback = 0;
        for _ in 0..2000 {
            let mut places: Vec<_> = (0..2 + random(40)).map(|_| {
                place(random(3) as usize, 0x1000 + random(128) as usize * 16, 1 + random(1024) as usize,
                    random(3), random(4) != 0)
            }).collect();
            let layout = choose(&mut places, 4096, true);
            packed += usize::from(layout.packed);
            fallback += usize::from(!layout.packed);
            check_reads(&places, &layout);
        }
        assert!(packed > 100 && fallback > 100, "packed {packed}, fallback {fallback}");
    }
}
