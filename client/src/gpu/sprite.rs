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
pub(super) struct Instance {
    pos: [f32; 3],
    body_right: [f32; 3],
    head_right: [f32; 3],
    head_up: [f32; 3],
    neck_and_feet_y: [f32; 2],
}

impl Instance {
    pub fn layout() -> wgpu::VertexBufferLayout<'static> {
        const ATTRIBUTES: [wgpu::VertexAttribute; 5] = wgpu::vertex_attr_array![
            0 => Float32x3, 1 => Float32x3, 2 => Float32x3, 3 => Float32x3, 4 => Float32x2
        ];
        wgpu::VertexBufferLayout {
            array_stride: size_of::<Self>() as u64,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &ATTRIBUTES,
        }
    }

    pub fn buffer(device: &wgpu::Device, capacity: u64) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Player sprite instances"),
            size: capacity * size_of::<Self>() as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    pub fn upload(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        buffer: &mut wgpu::Buffer,
        sprites: &[PlayerSprite],
    ) {
        let stride = size_of::<Self>() as u64;
        let count = sprites.len() as u64;
        if count * stride > buffer.size() {
            let limit = device.limits().max_buffer_size / stride;
            assert!(count <= limit, "player sprites exceed GPU buffer limit");
            *buffer = Self::buffer(device, count.next_power_of_two().min(limit));
        }
        let size = wgpu::BufferSize::new(count * stride).unwrap();
        let mut upload = queue.write_buffer_with(buffer, 0, size).unwrap();
        let (instances, _) = upload.as_chunks_mut::<{ size_of::<Self>() }>();
        for (dst, sprite) in instances.iter_mut().zip(sprites) {
            dst.copy_from_slice(bytemuck::bytes_of(&sprite.instance()));
        }
    }
}

impl PlayerSprite {
    fn instance(&self) -> Instance {
        let bounds = Aabb::player(self.pos);
        let half_width = (bounds.max.x - bounds.min.x) * 0.5;
        let body_right = Vec3::Y.cross(self.facing) * half_width;
        // Yaw keeps the tilt axis defined even when looking straight up.
        let head_right = self.up.cross(self.facing) * half_width;
        Instance {
            pos: self.pos.to_array(),
            body_right: body_right.to_array(),
            head_right: head_right.to_array(),
            head_up: self.look.cross(head_right).to_array(),
            neck_and_feet_y: [self.pos.y - half_width, bounds.min.y],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_heads_meet_their_own_bodies() {
        for (i, facing) in [Vec3::X, -Vec3::X, Vec3::Z, -Vec3::Z]
            .into_iter()
            .enumerate()
        {
            let pos = Vec3::new(-1.25, 4.125, 3.75) * (i + 1) as f32;
            let bounds = Aabb::player(pos);
            let instance = PlayerSprite {
                pos,
                facing,
                look: facing,
                up: Vec3::Y,
            }
            .instance();
            assert_eq!(instance.pos, pos.to_array());
            assert_eq!(instance.head_right, instance.body_right);
            assert_eq!(
                Vec3::from(instance.body_right).cross(Vec3::Y) * 2.,
                facing * (bounds.max.x - bounds.min.x)
            );
            let [neck, feet] = instance.neck_and_feet_y;
            assert_eq!(feet, bounds.min.y);
            assert_eq!(pos.y - instance.head_up[1], neck);
            assert_eq!(pos.y + instance.head_up[1], bounds.max.y);
        }
    }

    #[test]
    fn pitch_and_inversion_rotate_only_the_head_about_the_eye_position() {
        let pos = Vec3::new(1.25, 2., -0.5);
        let instance = |look, up| {
            PlayerSprite {
                pos,
                facing: Vec3::X,
                look,
                up,
            }
            .instance()
        };
        let level = instance(Vec3::X, Vec3::Y);
        for (look, up, expected_top) in [
            (Vec3::Y, Vec3::Y, -Vec3::X),
            (-Vec3::Y, Vec3::Y, Vec3::X),
            (Vec3::X, -Vec3::Y, -Vec3::Y),
        ] {
            let tilted = instance(look, up);
            assert_eq!(tilted.pos, level.pos);
            assert_eq!(tilted.body_right, level.body_right);
            assert_eq!(tilted.neck_and_feet_y, level.neck_and_feet_y);
            let head_up = Vec3::from(tilted.head_up) * 2.;
            assert_eq!(head_up, expected_top);
            assert_eq!((Vec3::from(tilted.head_right) * 2.).cross(head_up), look);
        }
    }
}
