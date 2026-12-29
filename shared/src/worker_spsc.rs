use crate::{ChunkID, config::WorkerConfig, spsc, worker::Task, worker_pool::WorkerID};

pub struct WorkerSPMC {
    queues: Vec<Vec<spsc::Producer<Task>>>,
    config_queues: Vec<spsc::Producer<WorkerConfig>>,
}

impl WorkerSPMC {
    pub fn new() -> Self {
        Self {
            queues: vec![],
            config_queues: vec![],
        }
    }

    pub fn add_task_queues(&mut self, cap: usize, max_lod: usize) -> Vec<spsc::Consumer<Task>> {
        let (txs, rxs) = (0..max_lod).map(|_| rtrb::RingBuffer::new(cap)).unzip();
        self.queues.push(txs);
        rxs
    }

    pub fn add_config_queue(&mut self, cap: usize) -> spsc::Consumer<WorkerConfig> {
        let (tx, rx) = rtrb::RingBuffer::new(cap);
        self.config_queues.push(tx);
        rx
    }

    pub fn try_submit_config(&mut self, config: &WorkerConfig) -> Result<(), ()> {
        // Only this producer can consume free slots. Retry the whole broadcast
        // next tick if any worker is behind.
        if self.config_queues.iter().any(|q| q.slots() == 0) {
            return Err(());
        }
        for queue in &mut self.config_queues {
            queue.push(config.clone()).unwrap();
        }
        Ok(())
    }

    pub fn try_submit_task(&mut self, chunk: ChunkID, mut task: Task) -> bool {
        let preferred = bucket(chunk, self.queues.len());
        let (before, from_preferred) = self.queues.split_at_mut(preferred);
        // Start at the preferred worker and wrap around once, preserving LOD priority.
        for queues in from_preferred.iter_mut().chain(before) {
            match queues[chunk.lod as usize].push(task) {
                Ok(()) => return true,
                Err(rtrb::PushError::Full(rejected)) => task = rejected,
            }
        }
        false
    }

    pub fn len(&self) -> usize {
        self.queues
            .iter()
            .flat_map(|queue| queue.iter())
            .map(|b| b.buffer().capacity() - b.slots())
            .sum()
    }
}

/// Maps integer 3D coords to `0..values-1`.
/// - Cheap integer math only
/// - For any `values x values x values` region aligned to that grid,
///   each value appears exactly `values * values` times.
#[inline]
pub fn bucket(chunk: ChunkID, values: usize) -> WorkerID {
    let p = chunk.pos;

    assert!(values > 0, "values must be > 0");
    if values == 1 {
        return 0;
    }

    let n = values as i32;

    // Balanced base pattern: x + y + z mod n
    let base = (p.x + p.y + p.z).rem_euclid(n);

    // Coarse cell id (cell size = n in each axis)
    let cx = p.x.div_euclid(n);
    let cy = p.y.div_euclid(n);
    let cz = p.z.div_euclid(n);

    // Cheap per-cell hash -> offset in 0..n-1
    let mut h = (cx as usize).wrapping_mul(0x9E37_79B1)
        ^ (cy as usize).wrapping_mul(0x85EB_CA77)
        ^ (cz as usize).wrapping_mul(0xC2B2_AE3D);
    h ^= h >> 16;
    h = h.wrapping_mul(0x7FEB_352D);
    h ^= h >> 15;

    let shift = (h % values) as i32;
    ((base + shift).rem_euclid(n)) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_preferred_queue_wraps_to_another_worker_at_the_same_lod() {
        let mut workers = WorkerSPMC::new();
        let first = workers.add_task_queues(1, 2);
        let last = workers.add_task_queues(1, 2);
        let chunk = ChunkID::new(1, glam::IVec3::X);
        assert_eq!(bucket(chunk, 2), 1);
        let task = || Task::GenerateChunk {
            chunk,
            neighbors: Box::default(),
        };

        assert!(workers.try_submit_task(chunk, task()));
        assert!(!last[1].is_empty());
        assert!(workers.try_submit_task(chunk, task()));
        assert!(!first[1].is_empty());
        assert!(!workers.try_submit_task(chunk, task()));
        assert!(first[0].is_empty() && last[0].is_empty());
    }
}
