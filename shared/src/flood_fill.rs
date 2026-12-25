use std::collections::{HashSet, VecDeque};

use glam::{IVec3, Vec3};

use crate::{ChunkID, chunk::lod_at_dst};

pub struct SphereFiller {
    pub touched: HashSet<ChunkID>,
    pub candidates: VecDeque<ChunkID>,
    pub next_lod_candidates: VecDeque<ChunkID>,
}

impl SphereFiller {
    pub fn new(center: Vec3, capacity: usize) -> Self {
        let mut sphere_filler = Self {
            touched: HashSet::with_capacity(capacity),
            candidates: VecDeque::with_capacity(capacity),
            next_lod_candidates: VecDeque::with_capacity(capacity),
        };
        sphere_filler.restart(center);
        sphere_filler
    }

    pub fn flood_fill(
        &mut self,
        center: Vec3,
        lowest_lod_dst: f32,
        radius: f32,
        mut out: impl FnMut(ChunkID),
    ) {
        self.restart(center);
        while !self.candidates.is_empty() {
            if let Some(chunk) = self.advance(center, lowest_lod_dst, radius) {
                out(chunk);
            }
        }
    }

    pub(crate) fn restart(&mut self, center: Vec3) {
        self.touched.clear();
        self.candidates.clear();
        self.next_lod_candidates.clear();

        let chunk = ChunkID::from_pos(center, 0);
        self.candidates.push_back(chunk);
    }

    /// Examine exactly one candidate, including candidates outside the radius.
    pub(crate) fn advance(
        &mut self,
        center: Vec3,
        lowest_lod_dst: f32,
        radius: f32,
    ) -> Option<ChunkID> {
        let chunk = self.candidates.pop_front()?;
        let result = if (chunk.total_pos().as_vec3() + 0.5 * (1 << chunk.lod) as f32)
            .distance(center)
            < radius
        {
            for neighbor in chunk_neighbors(chunk) {
                if self.touched.insert(neighbor) {
                    let parent = neighbor.parent();
                    let lod = lod_at_dst(lowest_lod_dst, center, parent.center());
                    if lod == chunk.lod {
                        self.candidates.push_back(neighbor);
                    } else if lod > chunk.lod && self.touched.insert(parent) {
                        self.next_lod_candidates.push_back(parent);
                    }
                }
            }
            Some(chunk)
        } else {
            None
        };

        if self.candidates.is_empty() {
            std::mem::swap(&mut self.candidates, &mut self.next_lod_candidates);
        }
        result
    }
}

pub fn chunk_neighbors(c: ChunkID) -> [ChunkID; 6] {
    let pos = c.pos;
    [
        pos + IVec3::NEG_X,
        pos + IVec3::X,
        pos + IVec3::NEG_Y,
        pos + IVec3::Y,
        pos + IVec3::NEG_Z,
        pos + IVec3::Z,
    ]
    .map(|p| ChunkID::new(c.lod, p))
}
