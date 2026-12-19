struct SpriteVertex {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex fn sprite_vs(
    @location(0) position: vec3<f32>,
    @location(1) uv: vec2<f32>,
) -> SpriteVertex {
    return SpriteVertex(camera.view_proj * vec4(position, 1.0), uv);
}

@fragment fn sprite_fs(in: SpriteVertex) -> @location(0) vec4<f32> {
    let color = textureSample(tex_array, smp, in.uv, 0);
    if color.a == 0.0 {
        discard;
    }
    return color;
}
