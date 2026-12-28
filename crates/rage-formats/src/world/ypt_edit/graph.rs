//! The graph of pointers in the file: the region and the block of every object.

use super::*;

impl Ypt {
    /// Recomputes pointers and regions after the bytes changed.
    pub fn refresh(&mut self) {
        self.ptrs.clear();
        for i in (0..self.v.len().saturating_sub(7)).step_by(8) {
            if let Some(t) = self.target(self.u64(i)) {
                self.ptrs.insert(i, t);
            }
        }
    }

    /// Adds one pointer just written, instead of looking for all of them again.
    pub(super) fn track_ptr(&mut self, at: usize, target: usize) {
        self.ptrs.insert(at, target);
    }

    pub(super) fn slots_in(&self, a: usize, b: usize) -> Vec<(usize, usize)> {
        self.ptrs.range(a..b).map(|(&s, &t)| (s, t)).collect()
    }
}
