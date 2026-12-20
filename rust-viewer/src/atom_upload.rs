//! The ordinary atom renderer keeps one shared vertex/storage arena.
//! Upload blocks are transport ranges, not distinct drawing or bond domains.
use std::ops::Range;

pub(crate) const RECORD_BYTES: usize = 16;
pub(crate) const UPLOAD_RECORDS: usize = 4096;
// Phase one supports a single shared arena. The Worker preview limit stays
// unchanged; this ceiling is not a query of free GPU/device memory.
const MAX_ARENA_BYTES: u64 = 4 * 1024 * 1024;
const GROW_QUANTUM: u64 = (UPLOAD_RECORDS * RECORD_BYTES) as u64;

pub(crate) struct AtomUpload {
    count: usize,
    pub capacity: u64,
}

impl AtomUpload {
    pub fn plan(count: usize, current: u64, device_limit: u64) -> Option<Self> {
        let bytes = u64::try_from(count.checked_mul(RECORD_BYTES)?).ok()?;
        let limit = device_limit.min(MAX_ARENA_BYTES);
        let limit = limit - limit % RECORD_BYTES as u64;
        if bytes > limit {
            return None;
        }
        let capacity = if bytes <= current && current <= limit {
            current
        } else if bytes <= GROW_QUANTUM {
            bytes.next_power_of_two().min(limit)
        } else {
            bytes.next_multiple_of(GROW_QUANTUM).min(limit)
        };
        Some(Self { count, capacity })
    }

    pub fn blocks(&self) -> impl Iterator<Item = Range<usize>> + '_ {
        (0..self.count)
            .step_by(UPLOAD_RECORDS)
            .map(|start| start..(start + UPLOAD_RECORDS).min(self.count))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contiguous_blocks_preserve_slots_and_exact_tail() {
        for count in [0, 1, 4095, 4096, 4097, 8193, 24576, 100000] {
            let plan = AtomUpload::plan(count, 0, u64::MAX).unwrap();
            let ranges: Vec<_> = plan.blocks().collect();
            assert!(ranges.iter().all(|b| b.len() <= UPLOAD_RECORDS));
            assert_eq!(
                ranges.into_iter().flatten().collect::<Vec<_>>(),
                (0..count).collect::<Vec<_>>(),
            );
            assert!(plan.capacity >= (count * RECORD_BYTES) as u64);
        }
    }

    #[test]
    fn normal_preview_avoids_power_of_two_overallocation_and_reuses_on_shrink() {
        let plan = AtomUpload::plan(24576, 0, u64::MAX).unwrap();
        assert_eq!(plan.capacity, 384 * 1024);
        let shrink = AtomUpload::plan(129, plan.capacity, u64::MAX).unwrap();
        assert_eq!(shrink.capacity, plan.capacity);
        assert_eq!(shrink.blocks().collect::<Vec<_>>(), [0..129]);
        assert_eq!(AtomUpload::plan(0, 0, u64::MAX).unwrap().capacity, 0);
    }

    #[test]
    fn refuses_out_of_budget_records_instead_of_cutting_off_bonds() {
        assert!(AtomUpload::plan(4097, 0, 65536).is_none());
        assert!(AtomUpload::plan(MAX_ARENA_BYTES as usize / RECORD_BYTES + 1, 0, u64::MAX).is_none());
        assert!(AtomUpload::plan(usize::MAX, 0, u64::MAX).is_none());
        let exact = AtomUpload::plan(4097, 0, 65553).unwrap();
        assert_eq!(exact.capacity, 65552);
    }
}
