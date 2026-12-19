use glam::Vec3;
use voxine::physics::Aabb;

pub struct PlayerSprite {
    pub pos: Vec3,
    pub facing: Vec3,
}

#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(super) struct Vertex {
    position: [f32; 3],
    uv: [f32; 2],
}

impl Vertex {
    pub fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: [wgpu::VertexAttribute; 2] =
            wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x2];
        wgpu::VertexBufferLayout {
            array_stride: size_of::<Self>() as u64,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &ATTRIBUTES,
        }
    }
}

impl PlayerSprite {
    pub(super) fn vertices(&self) -> [Vertex; 4] {
        let bounds = Aabb::player(self.pos);
        // Right as seen from in front of the player.
        let half_right = Vec3::Y.cross(self.facing) * ((bounds.max.x - bounds.min.x) * 0.5);
        let top = Vec3::new(self.pos.x, bounds.max.y, self.pos.z);
        let bottom = Vec3::new(self.pos.x, bounds.min.y, self.pos.z);
        [
            (top - half_right, [0., 0.]),
            (bottom - half_right, [0., 1.]),
            (top + half_right, [1., 0.]),
            (bottom + half_right, [1., 1.]),
        ]
        .map(|(position, uv)| Vertex {
            position: position.to_array(),
            uv,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upright_quad_turns_about_the_fractional_player_position() {
        let pos = Vec3::new(-1.25, 4.125, 3.75);
        let bounds = Aabb::player(pos);
        for facing in [Vec3::X, -Vec3::X, Vec3::Z, -Vec3::Z] {
            let [tl, bl, tr, br] = PlayerSprite { pos, facing }
                .vertices()
                .map(|v| Vec3::from(v.position));
            assert_eq!((tl + tr) * 0.5, Vec3::new(pos.x, bounds.max.y, pos.z));
            assert_eq!((bl + br) * 0.5, Vec3::new(pos.x, bounds.min.y, pos.z));
            assert_eq!(tr - tl, br - bl);
            assert_eq!(
                (tr - tl).cross(Vec3::Y),
                facing * (bounds.max.x - bounds.min.x)
            );
        }
    }
}
