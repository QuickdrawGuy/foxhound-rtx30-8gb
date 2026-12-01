//! Portable pieces of the existing split-memory synchronisation path.
//! Submission ordering and byte-wise readback are checked independently of
//! D3D12; Windows tests still cover the mappings and actual buffer copies.
#![cfg_attr(not(windows), allow(dead_code))]

/// Outstanding submissions that may write each range. A range stays
/// protected until every submission that declared it has completed.
#[derive(Default)]
pub(crate) struct Flights(std::collections::HashMap<(usize, usize), (u32, u64)>);

impl Flights {
    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(crate) fn declare(&mut self, range: (usize, usize), number: u64) {
        let f = self.0.entry(range).or_insert((0, number));
        if f.0 == 0 || f.1 != number {
            *f = (f.0 + 1, number);
        }
    }

    pub(crate) fn done(&mut self, ranges: &[(usize, usize)]) -> Vec<(usize, usize)> {
        let mut free = Vec::new();
        for range in ranges {
            match self.0.get_mut(range) {
                Some(f) if f.0 > 1 => f.0 -= 1,
                Some(_) => {
                    self.0.remove(range);
                    free.push(*range);
                }
                None => free.push(*range),
            }
        }
        free.sort_unstable();
        free
    }
}

/// Merge a completed GPU readback against the bytes last observed there.
/// GPU-changed bytes update both the CPU reference and title memory;
/// unchanged GPU bytes preserve newer CPU writes, even in the same dword.
/// The readback itself stays immutable: a later flight may still use it.
pub(crate) fn merge_piece(now: &[u8], held: &mut [u8], title: &mut [u8]) -> bool {
    let mut differs = 0u8;
    for ((n, h), t) in now.iter().zip(held.iter_mut()).zip(title.iter_mut()) {
        let wrote = if *n != *h { 0xffu8 } else { 0 };
        let merged = (*t & !wrote) | (*n & wrote);
        differs |= merged ^ *t;
        *t = merged;
        *h = (*h & !wrote) | (*n & wrote);
    }
    differs != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_readback_preserves_a_cpu_write_in_the_same_dword() {
        let gpu = [10, 2, 3, 4];
        let mut held = [1, 2, 3, 4];
        let mut title = [1, 20, 3, 4];
        assert!(merge_piece(&gpu, &mut held, &mut title));
        assert_eq!(title, [10, 20, 3, 4]);
        assert_eq!(
            held,
            [10, 2, 3, 4],
            "a CPU-only change still needs an upload"
        );
        assert_eq!(gpu, [10, 2, 3, 4], "never write into an in-flight GPU side");
    }

    #[test]
    fn unchanged_gpu_data_does_not_undo_later_cpu_data() {
        let gpu = [1, 2, 3, 4];
        let mut held = gpu;
        let mut title = [9, 8, 7, 6];
        assert!(!merge_piece(&gpu, &mut held, &mut title));
        assert_eq!(title, [9, 8, 7, 6]);
    }

    #[test]
    fn only_gpu_changed_bytes_are_merged_across_a_whole_page() {
        let mut held = vec![0u8; 1 << 16];
        let mut gpu = held.clone();
        let mut title = held.clone();
        for i in (0..gpu.len()).step_by(4) {
            gpu[i] = 11;
            title[i + 1] = 22;
        }
        assert!(merge_piece(&gpu, &mut held, &mut title));
        assert!(title.chunks_exact(4).all(|w| w == [11, 22, 0, 0]));
        assert_eq!(held, gpu);
    }

    #[test]
    fn one_completed_flight_cannot_expose_another_flights_pending_writes() {
        let range = (0, 1 << 16);
        let mut flights = Flights::default();
        flights.declare(range, 1);
        flights.declare(range, 2);
        assert!(flights.done(&[range]).is_empty());
        assert_eq!(flights.done(&[range]), vec![range]);
        assert!(flights.is_empty());
    }

    #[test]
    fn repeated_views_in_one_submission_are_counted_once() {
        let range = (32, 96);
        let mut flights = Flights::default();
        flights.declare(range, 1);
        flights.declare(range, 1);
        assert_eq!(flights.done(&[range]), vec![range]);
    }
}
