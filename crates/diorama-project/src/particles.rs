//! Particle layers: a preset (snow, rain, …) and a few settings, made into
//! a [`ParticleSystem`] the renderer simulates and draws. The presets and
//! their sprites are Diorama's own, drawn here in code.

use std::collections::BTreeMap;
use std::f32::consts::TAU;
use std::sync::Arc;

use diorama_scene::particles::{
    ControlPoint, Emitter, Initializer, InstanceOverride, Operator, ParticleRenderer,
    ParticleSystem, Range,
};
use diorama_scene::{Attribute, Blend, Pass, ProgramId, ShaderLanguage, ShaderProgram};
use diorama_scene::{Texture, TextureBinding, TextureId};
use serde::Serialize;

use crate::compile::Compiler;
use crate::fields::Fields;

/// Most particles a layer holds.
const MAX_COUNT: f32 = 20_000.0;
/// Sprites drawn here are this many pixels a side.
const SPRITE: u32 = 64;
const SHADER: &str = include_str!("shaders/particles.wgsl");

/// How a preset's particles go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Flow {
    /// Appear at the top of the area and fall through it.
    Down,
    /// Appear at the bottom and rise.
    Up,
    /// Appear anywhere in the area and wander.
    Float,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sprite {
    Dot,
    Glow,
    Flake,
    Streak,
    Ring,
    Star,
    Petal,
}

/// A kind of particles.
#[derive(Debug, Clone, Copy)]
struct Preset {
    name: &'static str,
    label: &'static str,
    about: &'static str,
    sprite: Sprite,
    additive: bool,
    flow: Flow,
    /// Particles a second per 1000 pixels of width (falling, rising) or per
    /// million pixels of area (floating).
    rate: f32,
    size: [f32; 2],
    /// Pixels a second along the flow (floating: in any direction).
    speed: [f32; 2],
    /// Floating particles only: seconds.
    lifetime: [f32; 2],
    color: [[f32; 3]; 2],
    alpha: [f32; 2],
    /// Sideways swaying: pixels and times a second.
    sway: [f32; 2],
    /// How much they wander (pixels a second, squared).
    wander: f32,
    /// Blinking or twinkling: how low alpha goes, and how fast.
    blink: Option<(f32, [f32; 2])>,
    /// Turns a second (radians); also turned at random to start with.
    spin: f32,
    /// Size at the end of life, relative to the start.
    shrink: f32,
    /// Stretched along their way (rain): seconds of travel shown.
    trail: f32,
}

const PRESETS: [Preset; 8] = [
    Preset {
        name: "snow",
        label: "Snow",
        about: "Flakes that drift down and sway.",
        sprite: Sprite::Flake,
        additive: false,
        flow: Flow::Down,
        rate: 22.0,
        size: [7.0, 20.0],
        speed: [50.0, 120.0],
        lifetime: [0.0, 0.0],
        color: [[1.0, 1.0, 1.0], [0.88, 0.93, 1.0]],
        alpha: [0.55, 1.0],
        sway: [28.0, 0.35],
        wander: 0.0,
        blink: None,
        spin: 0.6,
        shrink: 1.0,
        trail: 0.0,
    },
    Preset {
        name: "rain",
        label: "Rain",
        about: "Streaks of rain.",
        sprite: Sprite::Streak,
        additive: false,
        flow: Flow::Down,
        rate: 180.0,
        size: [2.0, 3.5],
        speed: [1100.0, 1500.0],
        lifetime: [0.0, 0.0],
        color: [[0.78, 0.85, 1.0], [0.62, 0.72, 0.9]],
        alpha: [0.22, 0.5],
        sway: [0.0, 0.0],
        wander: 0.0,
        blink: None,
        spin: 0.0,
        shrink: 1.0,
        trail: 0.045,
    },
    Preset {
        name: "fireflies",
        label: "Fireflies",
        about: "Small lights that wander and blink.",
        sprite: Sprite::Glow,
        additive: true,
        flow: Flow::Float,
        rate: 14.0,
        size: [14.0, 34.0],
        speed: [8.0, 30.0],
        lifetime: [5.0, 10.0],
        color: [[0.85, 1.0, 0.45], [1.0, 0.85, 0.35]],
        alpha: [0.6, 1.0],
        sway: [0.0, 0.0],
        wander: 24.0,
        blink: Some((0.15, [0.15, 0.5])),
        spin: 0.0,
        shrink: 1.0,
        trail: 0.0,
    },
    Preset {
        name: "embers",
        label: "Embers",
        about: "Sparks that rise, flicker and fade.",
        sprite: Sprite::Glow,
        additive: true,
        flow: Flow::Up,
        rate: 40.0,
        size: [6.0, 16.0],
        speed: [70.0, 190.0],
        lifetime: [0.0, 0.0],
        color: [[1.0, 0.62, 0.22], [1.0, 0.32, 0.08]],
        alpha: [0.8, 1.0],
        sway: [0.0, 0.0],
        wander: 90.0,
        blink: Some((0.55, [2.0, 6.0])),
        spin: 0.0,
        shrink: 0.3,
        trail: 0.0,
    },
    Preset {
        name: "dust",
        label: "Dust",
        about: "Specks floating in the light.",
        sprite: Sprite::Dot,
        additive: false,
        flow: Flow::Float,
        rate: 18.0,
        size: [2.5, 7.0],
        speed: [3.0, 14.0],
        lifetime: [8.0, 16.0],
        color: [[1.0, 0.96, 0.86], [0.9, 0.88, 0.8]],
        alpha: [0.3, 0.7],
        sway: [0.0, 0.0],
        wander: 6.0,
        blink: None,
        spin: 0.0,
        shrink: 1.0,
        trail: 0.0,
    },
    Preset {
        name: "bubbles",
        label: "Bubbles",
        about: "Bubbles that rise and wobble.",
        sprite: Sprite::Ring,
        additive: false,
        flow: Flow::Up,
        rate: 5.0,
        size: [10.0, 44.0],
        speed: [40.0, 110.0],
        lifetime: [0.0, 0.0],
        color: [[0.85, 0.95, 1.0], [1.0, 1.0, 1.0]],
        alpha: [0.45, 0.9],
        sway: [14.0, 0.8],
        wander: 0.0,
        blink: None,
        spin: 0.0,
        shrink: 1.0,
        trail: 0.0,
    },
    Preset {
        name: "sparkles",
        label: "Sparkles",
        about: "Stars that twinkle where they are.",
        sprite: Sprite::Star,
        additive: true,
        flow: Flow::Float,
        rate: 40.0,
        size: [12.0, 34.0],
        speed: [0.0, 4.0],
        lifetime: [1.5, 3.5],
        color: [[1.0, 1.0, 1.0], [0.85, 0.9, 1.0]],
        alpha: [0.7, 1.0],
        sway: [0.0, 0.0],
        wander: 0.0,
        blink: Some((0.15, [0.4, 0.9])),
        spin: 0.4,
        shrink: 0.5,
        trail: 0.0,
    },
    Preset {
        name: "petals",
        label: "Petals",
        about: "Petals that tumble down.",
        sprite: Sprite::Petal,
        additive: false,
        flow: Flow::Down,
        rate: 7.0,
        size: [12.0, 26.0],
        speed: [45.0, 100.0],
        lifetime: [0.0, 0.0],
        color: [[1.0, 0.78, 0.86], [1.0, 0.9, 0.93]],
        alpha: [0.8, 1.0],
        sway: [60.0, 0.25],
        wander: 0.0,
        blink: None,
        spin: 1.8,
        shrink: 1.0,
        trail: 0.0,
    },
];

/// A preset, for the editor.
#[derive(Debug, Clone, Serialize)]
pub struct ParticlePreset {
    pub name: &'static str,
    pub label: &'static str,
    pub about: &'static str,
}

/// Every particle preset, in the order to list them.
pub fn particle_presets() -> Vec<ParticlePreset> {
    PRESETS
        .iter()
        .map(|p| ParticlePreset {
            name: p.name,
            label: p.label,
            about: p.about,
        })
        .collect()
}

const CURSOR: [(&str, f32); 3] = [("none", 0.0), ("follow", 1.0), ("avoid", -1.0)];

/// A particle layer as read from the document.
pub(crate) struct Built {
    pub system: ParticleSystem,
    /// Where they appear, in pixels.
    pub area: [f32; 2],
    /// The colour they are tinted with.
    pub color_key: &'static str,
}

impl Compiler<'_> {
    /// The particles of layer `f`, `[w, h]` the wallpaper's size.
    pub(crate) fn particles(&mut self, f: &Fields<'_>, [w, h]: [f32; 2]) -> Result<Built, String> {
        let name = f.text("preset").unwrap_or_else(|| "snow".to_owned());
        let p = *PRESETS
            .iter()
            .find(|p| p.name == name)
            .ok_or_else(|| format!("no particles called {name}"))?;
        let amount = f.number("amount", 1.0, [0.0, 10.0]);
        let size = f.number("size", 1.0, [0.05, 20.0]);
        let speed = f.number("speed", 1.0, [0.0, 20.0]);
        let [aw, ah] = f.pair("area", [w, h], [1.0, 100_000.0]);
        let music = f.flag("music", false);
        let cursor = f.choice("cursor", &CURSOR, 0.0);
        let sprite = match f.text("image") {
            Some(path) => self.image(&path, true)?,
            None => self.sprite(p.sprite),
        };

        let mean = |r: [f32; 2]| (r[0] + r[1]) / 2.0;
        let moving = mean(p.speed) * speed;
        // Falling and rising particles live until they have crossed the area.
        let (lifetime, rate) = match p.flow {
            Flow::Float => (p.lifetime, p.rate * aw * ah / 1e6),
            Flow::Down | Flow::Up => {
                let slowest = (p.speed[0] * speed).max(1.0);
                // At least a few frames.
                let cross = (ah / slowest).clamp(0.2, 600.0);
                ([cross * 0.8, cross * 1.05], p.rate * aw / 1000.0)
            }
        };
        let rate = rate * amount;
        let max_count = (rate * lifetime[1] * 1.25).clamp(1.0, MAX_COUNT).ceil() as u32;
        let up = match p.flow {
            Flow::Down => -1.0,
            Flow::Up => 1.0,
            Flow::Float => 0.0,
        };
        let range = |r: [f32; 2]| Range {
            min: r[0],
            max: r[1],
            exponent: 1.0,
        };
        let edge = -up * ah / 2.0;
        let emitter = |rate: f32, audio: bool| match p.flow {
            Flow::Float => Emitter::Box {
                origin: [0.0; 3],
                min: [0.0; 3],
                max: [aw / 2.0, ah / 2.0, 0.0],
                directions: [1.0, 1.0, 0.0],
                speed: [p.speed[0] * speed, p.speed[1] * speed],
                rate,
                instantaneous: 0,
                duration: 0.0,
                audio,
            },
            Flow::Down | Flow::Up => Emitter::Box {
                origin: [0.0, edge, 0.0],
                min: [0.0; 3],
                max: [aw / 2.0, 0.0, 0.0],
                directions: [0.0; 3],
                speed: [0.0, 0.0],
                rate,
                instantaneous: 0,
                duration: 0.0,
                audio,
            },
        };
        // With music, most of them come with the sound.
        let emitters = if music {
            vec![emitter(rate * 0.3, false), emitter(rate * 1.4, true)]
        } else {
            vec![emitter(rate, false)]
        };
        let mut initializers = vec![
            Initializer::Lifetime(range(lifetime)),
            Initializer::Size(range([p.size[0] * size, p.size[1] * size])),
            Initializer::Color(Range {
                min: p.color[0],
                max: p.color[1],
                exponent: 1.0,
            }),
            Initializer::Alpha(range(p.alpha)),
        ];
        if p.flow != Flow::Float {
            let along = [p.speed[0] * speed * up, p.speed[1] * speed * up];
            initializers.push(Initializer::Velocity(Range {
                min: [-moving * 0.03, along[0], 0.0],
                max: [moving * 0.03, along[1], 0.0],
                exponent: 1.0,
            }));
        }
        if p.spin > 0.0 {
            initializers.push(Initializer::Rotation(Range {
                min: [0.0; 3],
                max: [0.0, 0.0, TAU],
                exponent: 1.0,
            }));
            initializers.push(Initializer::AngularVelocity(Range {
                min: [0.0, 0.0, -p.spin],
                max: [0.0, 0.0, p.spin],
                exponent: 1.0,
            }));
        }
        let fade = if p.flow == Flow::Float { 0.2 } else { 0.06 };
        let mut operators = vec![
            Operator::Movement {
                gravity: [0.0; 3],
                drag: 0.0,
            },
            Operator::AlphaFade {
                fade_in: fade,
                fade_out: 1.0 - fade,
            },
        ];
        if p.spin > 0.0 {
            operators.push(Operator::AngularMovement {
                force: [0.0; 3],
                drag: 0.0,
            });
        }
        if p.sway[0] > 0.0 {
            let [amount, often] = p.sway;
            operators.push(Operator::OscillatePosition {
                frequency: [often * 0.6, often * 1.4],
                scale: [amount * size * 0.5, amount * size],
                phase: [0.0, 1.0],
                mask: [1.0, 0.0, 0.0],
            });
        }
        if p.wander > 0.0 {
            operators.push(Operator::Turbulence {
                scale: 0.004,
                timescale: 0.25,
                speed: [p.wander * speed * 0.5, p.wander * speed],
                mask: [1.0, 1.0, 0.0],
                phase: 0.0,
            });
            // Wandering does not run away.
            operators[0] = Operator::Movement {
                gravity: [0.0; 3],
                drag: 1.0,
            };
        }
        if let Some((low, often)) = p.blink {
            operators.push(Operator::OscillateAlpha {
                frequency: often,
                scale: [low, 1.0],
                phase: [0.0, 1.0],
            });
        }
        if p.shrink != 1.0 {
            operators.push(Operator::SizeChange {
                start_time: 0.0,
                end_time: 1.0,
                start_value: 1.0,
                end_value: p.shrink,
            });
        }
        let mut control_points = Vec::new();
        if cursor != 0.0 {
            control_points.push(ControlPoint {
                offset: [0.0; 3],
                follows_pointer: true,
            });
            operators.push(Operator::ControlPointAttract {
                control_point: 0,
                origin: [0.0; 3],
                scale: cursor * 400.0 * speed.max(0.2),
                threshold: 350.0 * size.max(0.5),
            });
        }
        let renderer = if p.trail > 0.0 {
            ParticleRenderer::SpriteTrail {
                length: p.trail,
                max_length: 200.0 * size,
            }
        } else {
            ParticleRenderer::Sprite
        };
        let draw = Pass {
            program: self.particle_program(),
            textures: BTreeMap::from([(0, TextureBinding::Asset(sprite))]),
            target: None,
            constants: BTreeMap::new(),
            blend: if p.additive {
                Blend::Additive
            } else {
                Blend::Translucent
            },
        };
        let system = ParticleSystem {
            draw,
            max_count,
            // As if they had been there for a while.
            start_time: lifetime[1],
            emitters,
            initializers,
            operators,
            renderer,
            control_points,
            children: Vec::new(),
            sprite_sheet: None,
            instance: InstanceOverride::default(),
            perspective: false,
            world_space: false,
        };
        Ok(Built {
            system,
            color_key: "color",
            area: [aw, ah],
        })
    }

    fn particle_program(&mut self) -> ProgramId {
        let key = ("particles", "vs", false);
        if let Some(id) = self.effect_programs.get(&key) {
            return *id;
        }
        let attribute = |name: &str, location| Attribute {
            name: name.to_owned(),
            location,
            components: 4,
        };
        let (vertex, fragment) = SHADER
            .split_once(
                "// ----
",
            )
            .unwrap_or((SHADER, SHADER));
        let id = ProgramId(self.scene.programs.len());
        self.scene.programs.push(ShaderProgram {
            name: "particles".to_owned(),
            language: ShaderLanguage::Wgsl,
            vertex_source: vertex.to_owned(),
            fragment_source: fragment.to_owned(),
            vertex_entry: "vs".to_owned(),
            fragment_entry: "fs".to_owned(),
            attributes: vec![
                attribute("a_Position", 0),
                attribute("a_TexCoordVec4", 1),
                attribute("a_Color", 2),
                attribute("a_TexCoordVec4C1", 3),
            ],
            texture_bindings: BTreeMap::from([(0, 0)]),
            material_keys: BTreeMap::new(),
        });
        self.effect_programs.insert(key, id);
        id
    }

    fn sprite(&mut self, sprite: Sprite) -> TextureId {
        let name = format!("{sprite:?}");
        self.texture_made(&name, || Arc::new(draw_sprite(sprite)))
    }
}

/// A sprite, white with alpha.
fn draw_sprite(sprite: Sprite) -> Texture {
    let n = SPRITE;
    let (w, h) = match sprite {
        Sprite::Streak => (8, n),
        _ => (n, n),
    };
    let mut rgba = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let u = (x as f32 + 0.5) / w as f32 * 2.0 - 1.0;
            let v = (y as f32 + 0.5) / h as f32 * 2.0 - 1.0;
            let r = (u * u + v * v).sqrt();
            let angle = v.atan2(u);
            let soft = |r: f32, edge: f32| ((1.0 - r) / edge).clamp(0.0, 1.0);
            let alpha = match sprite {
                Sprite::Dot => soft(r, 0.35),
                Sprite::Glow => (1.0 - r).max(0.0).powf(1.6) * 0.8 + soft(r * 3.5, 0.5),
                Sprite::Flake => {
                    let arms = (angle * 3.0).cos().abs().powf(8.0);
                    let core = soft(r * 2.2, 0.5);
                    core.max(arms * soft(r, 0.25) * 0.85)
                }
                Sprite::Streak => soft(u.abs(), 0.8) * (1.0 - v.abs()).max(0.0).sqrt(),
                Sprite::Ring => {
                    let rim = (1.0 - ((r - 0.82) / 0.12).abs()).clamp(0.0, 1.0);
                    let shine = soft(((u + 0.35).powi(2) + (v + 0.35).powi(2)).sqrt() * 5.0, 0.6);
                    (rim * 0.9 + 0.12 * soft(r, 0.1) + shine * 0.9).min(1.0)
                }
                Sprite::Star => {
                    let rays = (angle * 2.0).cos().abs().powf(24.0) * (1.0 - r).max(0.0);
                    rays.max((1.0 - r).max(0.0).powf(6.0) * 1.4).min(1.0)
                }
                Sprite::Petal => {
                    let e = (u / 0.55).powi(2) + (v / 0.95).powi(2);
                    soft(e, 0.15) * (0.75 + 0.25 * v.abs())
                }
            };
            rgba.extend([255, 255, 255, (alpha.clamp(0.0, 1.0) * 255.0).round() as u8]);
        }
    }
    Texture {
        name: format!("{sprite:?}"),
        width: w,
        height: h,
        image_width: w,
        image_height: h,
        rgba,
        mips: Vec::new(),
        clamp: true,
        nearest: false,
        frames: Vec::new(),
        video: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sprites_are_brightest_in_the_middle_and_clear_at_the_edge() {
        for sprite in [
            Sprite::Dot,
            Sprite::Glow,
            Sprite::Flake,
            Sprite::Ring,
            Sprite::Star,
            Sprite::Petal,
        ] {
            let t = draw_sprite(sprite);
            let alpha = |x: u32, y: u32| t.rgba[((y * t.width + x) * 4 + 3) as usize];
            assert_eq!(alpha(0, 0), 0, "{sprite:?} corner");
            assert!(
                alpha(32, 32) > 60 || sprite == Sprite::Ring,
                "{sprite:?} middle"
            );
        }
        let streak = draw_sprite(Sprite::Streak);
        assert_eq!((streak.width, streak.height), (8, SPRITE));
    }

    #[test]
    fn presets_have_unique_names_and_sane_ranges() {
        let mut names: Vec<_> = PRESETS.iter().map(|p| p.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), PRESETS.len());
        for p in PRESETS {
            assert!(
                p.size[0] <= p.size[1] && p.speed[0] <= p.speed[1],
                "{}",
                p.name
            );
            assert!(p.rate > 0.0 && p.alpha[1] <= 1.0, "{}", p.name);
            assert!(p.flow != Flow::Float || p.lifetime[0] > 0.0, "{}", p.name);
        }
    }
}
