struct SpriteVertex {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex fn sprite_vs(
    @builtin(vertex_index) index: u32,
    @location(0) pos: vec3<f32>,
    @location(1) body_right: vec3<f32>,
    @location(2) head_right: vec3<f32>,
    @location(3) head_up: vec3<f32>,
    @location(4) neck_and_feet_y: vec2<f32>,
) -> SpriteVertex {
    // Each strip runs top left, bottom left, top right, bottom right.
    let split = 16.0 / 46.0;
    let u = f32((index >> 1u) & 1u);
    let side = 2.0 * u - 1.0;
    let bottom = (index & 1u) != 0u;
    var position: vec3<f32>;
    var v: f32;
    if index < 4u {
        let y = select(neck_and_feet_y.x, neck_and_feet_y.y, bottom);
        position = vec3(pos.x, y, pos.z) + side * body_right;
        v = select(split, 1.0, bottom);
    } else {
        position = pos + select(head_up, -head_up, bottom) + side * head_right;
        v = select(0.0, split, bottom);
    }
    return SpriteVertex(camera.view_proj * vec4(position, 1.0), vec2(u, v));
}

@fragment fn sprite_fs(in: SpriteVertex) -> @location(0) vec4<f32> {
    let color = textureSample(tex_array, smp, in.uv, 0);
    if color.a == 0.0 {
        discard;
    }
    return color;
}
