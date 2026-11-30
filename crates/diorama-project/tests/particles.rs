//! Particle layers: each preset draws, inside its area, in its colour.
//! Skipped without any GPU adapter; needs no DXC.

#![allow(clippy::unwrap_used, reason = "test")]

mod support;

use diorama_project::particle_presets;
use serde_json::{Value, json};
use support::{MIDDLE, Picture, SIZE, draw_at, idle};

/// Pixels brighter than black, and where they are.
fn lit(p: &Picture) -> Vec<(usize, usize, [u8; 3])> {
    let mut found = Vec::new();
    for y in 0..SIZE[1] {
        for x in 0..SIZE[0] {
            let c = p.at(x, y);
            if c.iter().any(|v| *v > 12) {
                found.push((x, y, c));
            }
        }
    }
    found
}

fn layer(preset: &str, extra: Value) -> Value {
    let mut layer = json!({"type": "particles", "preset": preset, "amount": 10, "size": 1});
    for (k, v) in extra.as_object().unwrap() {
        layer[k] = v.clone();
    }
    json!([layer])
}

#[test]
fn every_preset_draws() {
    for preset in particle_presets() {
        // Rain crosses so small a picture too quickly to be seen.
        // Rain crosses so small a picture too quickly to be seen; few of
        // the floating ones are in so small a picture, so they are large.
        let extra = match preset.name {
            "rain" => json!({"speed": 0.05}),
            "fireflies" | "dust" | "sparkles" => json!({"size": 3}),
            _ => json!({}),
        };
        let Some(p) = draw_at("#000", layer(preset.name, extra.clone()), MIDDLE, 3.0) else {
            return;
        };
        let lit = lit(&p);
        assert!(lit.len() > 6, "{}: {} pixels", preset.name, lit.len());
        let later = draw_at("#000", layer(preset.name, extra), MIDDLE, 5.0).unwrap();
        assert!(later.difference(&p) > 20, "{} moves", preset.name);
    }
}

#[test]
fn particles_stay_in_their_area_and_take_its_colour() {
    // A quarter of the width at the left: they appear there (and sway or
    // twinkle a little).
    for (preset, most) in [("sparkles", 34), ("snow", 40)] {
        let extra = json!({"area": [16, 32], "position": [-20, 0], "color": "#f00", "size": 0.6});
        let Some(p) = draw_at("#000", layer(preset, extra), MIDDLE, 4.0) else {
            return;
        };
        let lit = lit(&p);
        assert!(!lit.is_empty(), "{preset}");
        for (x, y, [_, g, b]) in lit {
            assert!(x < most, "{preset} at ({x}, {y})");
            assert!(g < 30 && b < 30, "{preset} red: {g} {b} at ({x}, {y})");
        }
    }
}

#[test]
fn falling_ones_go_down_and_rising_ones_up() {
    // A few, large, in a column: their middle of brightness moves.
    let height = |preset: &str, t: f32| {
        let extra = json!({"area": [16, 32], "size": 0.6, "speed": 0.05});
        let p = draw_at("#000", layer(preset, extra), MIDDLE, t)?;
        let lit = lit(&p);
        Some(lit.iter().map(|(_, y, _)| *y as f32).sum::<f32>() / lit.len().max(1) as f32)
    };
    let Some(_) = height("snow", 1.0) else {
        return;
    };
    // Many frames apart; at random the middle moves either way a little.
    let falls = (0..4)
        .filter(|i| height("snow", 2.0 + *i as f32) < height("snow", 4.0 + *i as f32))
        .count();
    let rises = (0..4)
        .filter(|i| height("bubbles", 2.0 + *i as f32) > height("bubbles", 4.0 + *i as f32))
        .count();
    assert!(falls >= 3 && rises >= 3, "{falls} {rises}");
}

#[test]
fn unknown_presets_and_effects_are_named() {
    let files = |layers: Value| {
        let document = json!({"version": 1, "size": [64, 32], "layers": layers});
        let mut files = diorama_project::Memory::default();
        files.0.insert(
            "wallpaper.json".into(),
            serde_json::to_vec(&document).unwrap(),
        );
        diorama_project::compile(
            &files,
            &Default::default(),
            &diorama_project::NoHost,
            &diorama_core::Limits::default(),
        )
        .unwrap()
    };
    let scene = files(json!([{"type": "particles", "preset": "lava"}]));
    assert!(scene.layers.is_empty());
    assert!(
        scene.skipped[0].contains("no particles called lava"),
        "{:?}",
        scene.skipped
    );
    let scene = files(json!([{"type": "particles", "effects": [{"type": "blur"}], "amount": 1e9}]));
    assert_eq!(scene.layers.len(), 1);
    let system = scene.layers[0].particles.as_ref().unwrap();
    assert!(system.max_count <= 20_000);
    assert!(
        scene.skipped[0].contains("take no effects"),
        "{:?}",
        scene.skipped
    );
}

#[test]
fn particles_are_never_still() {
    let Some(idle) = idle(&layer("dust", json!({})), (1.0, MIDDLE), (1.1, MIDDLE)) else {
        return;
    };
    assert!(!idle);
}

#[test]
fn zz_debug() {
    let document = json!({"version": 1, "size": [64, 32], "layers": [{"type": "particles", "preset": "snow", "color": "#f00"}]});
    let mut files = diorama_project::Memory::default();
    files.0.insert(
        "wallpaper.json".into(),
        serde_json::to_vec(&document).unwrap(),
    );
    let scene = diorama_project::compile(
        &files,
        &Default::default(),
        &diorama_project::NoHost,
        &diorama_core::Limits::default(),
    )
    .unwrap();
    let l = &scene.layers[0];
    let p = l.particles.as_ref().unwrap();
    eprintln!(
        "color {:?} prog {:?} lang {:?}",
        l.color, p.draw.program, scene.programs[p.draw.program.0].language
    );
}
