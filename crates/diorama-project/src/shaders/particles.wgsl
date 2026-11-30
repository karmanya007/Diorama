// Particles: six vertices a particle, each with its place and its corner of
// the quad (crates/diorama-render/src/particles.rs fills them). Sprites are
// white with alpha; the particle's colour and the layer's (its tint and
// opacity) are multiplied in. `vector * matrix`: see
// `diorama_scene::ShaderLanguage::Wgsl`.

struct Engine {
    g_ModelViewProjectionMatrix: mat4x4<f32>,
    // Trails: seconds of travel shown, and their longest length.
    g_RenderVar0: vec4<f32>,
}
@group(0) @binding(0) var<uniform> engine: Engine;

struct Vertex {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
}

@vertex
fn vs(
    // Where it is; the corner (u, v down), its turn and size; its colour;
    // its velocity.
    @location(0) place: vec4<f32>,
    @location(1) corner: vec4<f32>,
    @location(2) color: vec4<f32>,
    @location(3) velocity: vec4<f32>,
) -> Vertex {
    let size = corner.w;
    // Scenes count y up, sprites down.
    let quad = vec2(corner.x - 0.5, 0.5 - corner.y);
    var offset: vec2<f32>;
    let speed = length(velocity.xy);
    if engine.g_RenderVar0.x > 0.0 && speed > 0.001 {
        // Along its way: as long as its travel in the time shown.
        let along = velocity.xy / speed;
        let long = clamp(speed * engine.g_RenderVar0.x, size, max(engine.g_RenderVar0.y, size));
        offset = vec2(-along.y, along.x) * quad.x * size + along * quad.y * long;
    } else {
        let turn = vec2(cos(corner.z), sin(corner.z));
        let at = quad * size;
        offset = vec2(at.x * turn.x - at.y * turn.y, at.x * turn.y + at.y * turn.x);
    }
    let position = vec4(place.xy + offset, place.z, 1.0) * engine.g_ModelViewProjectionMatrix;
    return Vertex(position, corner.xy, color);
}

// ----
// The fragment stage, a module of its own.

struct Vertex {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
    @location(1) color: vec4<f32>,
}

struct Layer {
    g_Color4: vec4<f32>,
}
@group(0) @binding(1) var<uniform> layer: Layer;
@group(1) @binding(0) var image: texture_2d<f32>;
@group(1) @binding(1) var image_sampler: sampler;

@fragment
fn fs(in: Vertex) -> @location(0) vec4<f32> {
    return textureSample(image, image_sampler, in.uv) * in.color * layer.g_Color4;
}
