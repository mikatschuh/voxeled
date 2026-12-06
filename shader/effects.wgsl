const SKY_COLOR: vec3<f32> = vec3(0.1, 0.3, 0.5);

const FOG_END: f32 = max(RENDER_DISTANCE, 1.0) * (2.0 / 3.0);
const FOG_START: f32 = FOG_END * 0.125;

fn apply_effects(pos: vec2<f32>, color: vec3<f32>, depth: f32) -> vec3<f32> {
    let anti_aliased = fxaa(pos, color);

    // Create vignette effect (darker at the edges)
    let screenCenter = vec2<f32>(0.5, 0.5); // Mittelpunkt des Bildschirms für Vignette
    let center_dst = distance(pos, screenCenter);
    let vignette = smoothstep(0.5, 0.2, center_dst - 0.25) * 0.85 + 0.15;

    // Combine all effects
    let final_color = anti_aliased * sqrt(vignette);

    let fog = smoothstep(FOG_START, FOG_END, depth);
    return mix(final_color, SKY_COLOR, fog);
}

fn image(pos: vec2<f32>) -> vec3<f32> {
    return textureSample(prev_img, prev_img_s, pos).rgb;
}

fn color(prev: f32) -> vec3<f32> {
    // Farbverlauf basierend auf Sinuswellen
    let r = 0.5 + 0.5 * cos(6.2831 * prev + 0.0);
    let g = 0.5 + 0.5 * cos(6.2831 * prev + 2.0);
    let b = 0.5 + 0.5 * cos(6.2831 * prev + 4.0);

    return vec3<f32>(r, g, b);
}
