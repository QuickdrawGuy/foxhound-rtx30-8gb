//! Fence-ordered reclamation without retaining ready objects behind an
//! out-of-order arrival. Adapted from Darner f1fa7900355b82ae89c3f1ed92cfc2a83571dd9c
//! (host.rs, RetirementQueue); the caller retains its existing safety lag.
#![cfg_attr(not(windows), allow(dead_code))]

use std::collections::VecDeque;
use std::sync::Mutex;

pub(crate) fn take_ready<T>(shards: &[Mutex<RetirementQueue<T>>], finished: u64, lag: u64) -> Vec<(u64, T)> {
    // Saturating subtraction would make fence zero eligible before the
    // safety lag had elapsed. Keep even those objects until it has.
    let Some(finished) = finished.checked_sub(lag) else { return Vec::new() };
    let mut done = Vec::new();
    for shard in shards {
        shard.lock().unwrap_or_else(|e| e.into_inner()).select_ready(finished, &mut done);
    }
    done
}

pub(crate) struct RetirementQueue<T> {
    entries: VecDeque<(u64, T)>,
    ordered: bool,
}

impl<T> RetirementQueue<T> {
    pub(crate) const fn new() -> Self {
        Self { entries: VecDeque::new(), ordered: true }
    }

    pub(crate) fn reserve(&mut self, additional: usize) {
        self.entries.reserve(additional);
    }

    pub(crate) fn push_back(&mut self, entry: (u64, T)) {
        if self.entries.back().is_some_and(|(at, _)| *at > entry.0) {
            self.ordered = false;
        }
        self.entries.push_back(entry);
    }

    /// Move every eligible entry out, preserving arrival order in both
    /// groups. Objects are dropped by the caller after releasing its lock.
    pub(crate) fn select_ready(&mut self, finished: u64, done: &mut Vec<(u64, T)>) {
        if self.ordered {
            let count = self.entries.iter().take_while(|(at, _)| *at <= finished).count();
            done.extend(self.entries.drain(..count));
            return;
        }
        self.ordered = true;
        let mut last_kept = None;
        for _ in 0..self.entries.len() {
            let Some(entry) = self.entries.pop_front() else { break };
            if entry.0 <= finished {
                done.push(entry);
            } else {
                if last_kept.is_some_and(|at| at > entry.0) {
                    self.ordered = false;
                }
                last_kept = Some(entry.0);
                self.entries.push_back(entry);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{RetirementQueue, take_ready};

    #[test]
    fn ready_objects_are_not_hidden_by_a_later_fence() {
        let mut queue = RetirementQueue::new();
        queue.reserve(4);
        for entry in [(30, 'a'), (10, 'b'), (20, 'c'), (10, 'd')] {
            queue.push_back(entry);
        }
        let mut done = Vec::new();
        queue.select_ready(10, &mut done);
        assert_eq!(done, [(10, 'b'), (10, 'd')]);
        assert_eq!(queue.entries, [(30, 'a'), (20, 'c')]);
        done.clear();
        queue.select_ready(20, &mut done);
        assert_eq!(done, [(20, 'c')]);
        assert!(queue.ordered);
        done.clear();
        queue.select_ready(30, &mut done);
        assert_eq!(done, [(30, 'a')]);
        assert!(queue.entries.is_empty());
    }

    #[test]
    fn selection_does_not_drop_objects_under_the_queue_lock() {
        use std::cell::Cell;
        use std::rc::Rc;
        struct Probe(Rc<Cell<usize>>);
        impl Drop for Probe {
            fn drop(&mut self) { self.0.set(self.0.get() + 1); }
        }
        let drops = Rc::new(Cell::new(0));
        let mut queue = RetirementQueue::new();
        queue.push_back((20, Probe(drops.clone())));
        queue.push_back((10, Probe(drops.clone())));
        let mut done = Vec::new();
        queue.select_ready(10, &mut done);
        assert_eq!(drops.get(), 0);
        drop(done);
        assert_eq!(drops.get(), 1);
        drop(queue);
        assert_eq!(drops.get(), 2);
    }

    #[test]
    fn zero_equal_and_maximum_fences_keep_the_completion_boundary() {
        let mut queue = RetirementQueue::new();
        for entry in [(u64::MAX, 0), (0, 1), (u64::MAX, 2), (0, 3)] {
            queue.push_back(entry);
        }
        let mut done = Vec::new();
        queue.select_ready(0, &mut done);
        assert_eq!(done, [(0, 1), (0, 3)]);
        done.clear();
        queue.select_ready(u64::MAX - 1, &mut done);
        assert!(done.is_empty());
        queue.select_ready(u64::MAX, &mut done);
        assert_eq!(done, [(u64::MAX, 0), (u64::MAX, 2)]);
    }

    #[test]
    fn mixed_concurrent_arrival_orders_match_stable_partition() {
        for seed in 0..2_000u64 {
            let mut random = seed + 1;
            let mut queue = RetirementQueue::new();
            let mut expected = Vec::new();
            for round in 0..12u64 {
                for id in 0..9u64 {
                    random = random.wrapping_mul(6364136223846793005).wrapping_add(1);
                    let entry = ((random >> 32) % 80, round * 9 + id);
                    queue.push_back(entry);
                    expected.push(entry);
                }
                let finished = round * 7;
                let (ready, pending): (Vec<_>, Vec<_>) = expected.into_iter().partition(|(at, _)| *at <= finished);
                let mut actual = Vec::new();
                queue.select_ready(finished, &mut actual);
                assert_eq!(actual, ready, "seed={seed} round={round}");
                assert_eq!(queue.entries.iter().copied().collect::<Vec<_>>(), pending);
                expected = pending;
            }
            let mut actual = Vec::new();
            queue.select_ready(u64::MAX, &mut actual);
            assert_eq!(actual, expected);
            assert!(queue.entries.is_empty());
        }
    }

    #[test]
    fn sharded_producers_and_reclamation_preserve_every_completion_boundary() {
        use std::sync::{Arc, Mutex};
        let queues: Arc<Vec<_>> = Arc::new((0..16).map(|_| Mutex::new(RetirementQueue::new())).collect());
        let threads: Vec<_> = (0..8usize).map(|producer| {
            let queues = queues.clone();
            std::thread::spawn(move || {
                for step in 0..512usize {
                    let id = producer * 512 + step;
                    let fence = (id as u64 * 37) % 257;
                    queues[producer % 16].lock().unwrap().push_back((fence, id));
                }
            })
        }).collect();
        let mut ready = Vec::new();
        while threads.iter().any(|thread| !thread.is_finished()) {
            ready.extend(take_ready(&queues, 128, 0));
            std::thread::yield_now();
        }
        for thread in threads { thread.join().unwrap(); }
        ready.extend(take_ready(&queues, 128, 0));
        assert!(ready.iter().all(|(fence, _)| *fence <= 128));
        let later = take_ready(&queues, u64::MAX, 0);
        assert!(later.iter().all(|(fence, _)| *fence > 128));
        let mut ids: Vec<_> = ready.into_iter().chain(later).map(|(_, id)| id).collect();
        ids.sort_unstable();
        assert_eq!(ids, (0..4096usize).collect::<Vec<_>>());
        assert!(take_ready(&queues, u64::MAX, 0).is_empty());
    }

    #[test]
    fn fence_zero_also_waits_for_the_full_safety_lag() {
        use std::sync::Mutex;
        let queues = [Mutex::new(RetirementQueue::new())];
        queues[0].lock().unwrap().push_back((0, 'a'));
        queues[0].lock().unwrap().push_back((1, 'b'));
        for finished in 0..16 {
            assert!(take_ready(&queues, finished, 16).is_empty());
        }
        assert_eq!(take_ready(&queues, 16, 16), [(0, 'a')]);
        assert_eq!(take_ready(&queues, 17, 16), [(1, 'b')]);
    }
}
