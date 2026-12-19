use glam::Vec3;
use voxine::physics::Aabb;

pub struct PlayerSprite {
    pub pos: Vec3,
    pub facing: Vec3,
    pub look: Vec3,
    pub up: Vec3,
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

const HEAD_V: f32 = 16.0 / 46.0;

impl PlayerSprite {
    pub(super) fn vertices(&self) -> [Vertex; 8] {
        let bounds = Aabb::player(self.pos);
        let half_width = (bounds.max.x - bounds.min.x) * 0.5;
        let body_right = Vec3::Y.cross(self.facing) * half_width;
        let neck = self.pos - Vec3::Y * half_width;
        let feet = Vec3::new(self.pos.x, bounds.min.y, self.pos.z);

        // Use yaw for the tilt axis so it stays defined even when looking straight up.
        let head_right = self.up.cross(self.facing) * half_width;
        let head_up = self.look.cross(head_right);
        let top = self.pos + head_up;
        let chin = self.pos - head_up;
        [
            (neck - body_right, [0., HEAD_V]),
            (feet - body_right, [0., 1.]),
            (neck + body_right, [1., HEAD_V]),
            (feet + body_right, [1., 1.]),
            (top - head_right, [0., 0.]),
            (chin - head_right, [0., HEAD_V]),
            (top + head_right, [1., 0.]),
            (chin + head_right, [1., HEAD_V]),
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
    fn level_head_meets_body_at_the_texture_split() {
        let pos = Vec3::new(-1.25, 4.125, 3.75);
        let bounds = Aabb::player(pos);
        for facing in [Vec3::X, -Vec3::X, Vec3::Z, -Vec3::Z] {
            let vertices = PlayerSprite {
                pos,
                facing,
                look: facing,
                up: Vec3::Y,
            }
            .vertices();
            for (neck, chin) in [(0, 5), (2, 7)] {
                assert_eq!(vertices[neck].position, vertices[chin].position);
                assert_eq!(vertices[neck].uv, vertices[chin].uv);
                assert_eq!(vertices[neck].uv[1], 16. / 46.);
            }
            let [_, bl, _, br, tl, _, tr, _] = vertices.map(|v| Vec3::from(v.position));
            assert_eq!((tl + tr) * 0.5, Vec3::new(pos.x, bounds.max.y, pos.z));
            assert_eq!((bl + br) * 0.5, Vec3::new(pos.x, bounds.min.y, pos.z));
            assert_eq!(tr - tl, br - bl);
            assert_eq!(
                (tr - tl).cross(Vec3::Y),
                facing * (bounds.max.x - bounds.min.x)
            );
        }
    }

    #[test]
    fn pitch_and_inversion_rotate_only_the_head_about_the_eye_position() {
        let pos = Vec3::new(1.25, 2., -0.5);
        let positions = |look, up| {
            PlayerSprite {
                pos,
                facing: Vec3::X,
                look,
                up,
            }
            .vertices()
            .map(|v| Vec3::from(v.position))
        };
        let level = positions(Vec3::X, Vec3::Y);
        for (look, up, expected_top) in [
            (Vec3::Y, Vec3::Y, -Vec3::X),
            (-Vec3::Y, Vec3::Y, Vec3::X),
            (Vec3::X, -Vec3::Y, -Vec3::Y),
        ] {
            let tilted = positions(look, up);
            assert_eq!(tilted[..4], level[..4]);
            let [_, _, _, _, tl, bl, tr, br] = tilted;
            assert_eq!((tl + br) * 0.5, pos);
            assert_eq!(tl - bl, expected_top);
            assert_eq!((tr - tl).cross(tl - bl), look);
        }
    }
}
