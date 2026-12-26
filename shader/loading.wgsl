@fragment fn loading_screen(in: PostProcessingOutput) -> @location(0) vec4<f32> {
    let pixel = vec2<u32>(in.position.xy) / GUI_SCALE;
    let texel = pixel % textureDimensions(tex_array, 0);
    return textureLoad(tex_array, vec2<i32>(texel), DIRT1_LAYER, 0);
}
