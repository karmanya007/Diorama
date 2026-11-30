//! Effects of a wallpaper's own (WGSL), also ones written to do harm: they
//! are named and left out, or bounded. Skipped without any GPU adapter.

#![allow(clippy::unwrap_used, reason = "test")]

mod support;

use std::time::{Duration, Instant};

use serde_json::{Value, json};
use support::draw_files;

fn layer(values: Value) -> Value {
    json!([{"type": "color", "color": "#808080", "size": [64, 32],
            "effects": [{"type": "shader", "file": "assets/fx.wgsl", "values": values}]}])
}

#[test]
fn own_effects_draw_with_their_values() {
    let fx = "fn effect(uv: vec2<f32>) -> vec4<f32> {
        let c = pixel(uv);
        return vec4(c.rgb * s.tint.rgb * s.amount, c.a);
    }";
    let Some((p, skipped)) = draw_files(
        layer(json!({"tint": "#ff0000", "amount": 2})),
        &[("assets/fx.wgsl", fx)],
        0.0,
    ) else {
        return;
    };
    assert!(skipped.is_empty(), "{skipped:?}");
    p.assert(32, 16, [255, 0, 0], "grey, red only, twice as bright");
    // Values move like any other.
    let moving = json!({"tint": "#ffffff", "amount": {"keys": [{"t": 0, "v": 0, "ease": "linear"}, {"t": 2, "v": 1}], "repeat": "once"}});
    let (p, _) = draw_files(layer(moving), &[("assets/fx.wgsl", fx)], 1.0).unwrap();
    p.assert(32, 16, [64, 64, 64], "half of grey");
}

#[test]
fn what_is_wrong_is_named_and_left_out() {
    let cases = [
        (
            "fn effect(uv: vec2<f32>) -> vec4<f32> { return nothing; }",
            "assets/fx.wgsl:1",
        ),
        ("fn other() {}", "no fn effect"),
        (
            "@group(0) @binding(9) var<uniform> x: f32;\nfn effect(uv: vec2<f32>) -> vec4<f32> { return vec4(x); }",
            "not allowed",
        ),
        (
            "fn effect(uv: vec2<f32>) -> vec4<f32> { var a: array<vec4<f32>, 99999>; return a[0]; }",
            "arrays",
        ),
    ];
    for (fx, says) in cases {
        let Some((p, skipped)) = draw_files(layer(json!({})), &[("assets/fx.wgsl", fx)], 0.0)
        else {
            return;
        };
        assert!(
            skipped.iter().any(|s| s.contains(says)),
            "{says}: {skipped:?}"
        );
        p.assert(32, 16, [128, 128, 128], "the layer without it");
    }
    let (_, skipped) = draw_files(
        layer(json!({"Bad-name": 1})),
        &[(
            "assets/fx.wgsl",
            "fn effect(uv: vec2<f32>) -> vec4<f32> { return pixel(uv); }",
        )],
        0.0,
    )
    .unwrap();
    assert!(skipped[0].contains("value name"), "{skipped:?}");
    let (_, skipped) = draw_files(layer(json!({})), &[], 0.0).unwrap();
    assert!(skipped[0].contains("fx.wgsl"), "{skipped:?}");
}

/// Loops that would never end stop after their steps: the frame comes.
#[test]
fn loops_without_end_are_bounded() {
    let fx = "fn effect(uv: vec2<f32>) -> vec4<f32> {
        var n = 0.0;
        loop { n += 1.0; }
        while true { for (var i = 0; i < 1000000000; i++) { n += 0.5; } }
        return vec4(pixel(uv).rgb, 1.0) + vec4(0.0 * n);
    }";
    let started = Instant::now();
    let Some((p, skipped)) = draw_files(layer(json!({})), &[("assets/fx.wgsl", fx)], 0.0) else {
        return;
    };
    assert!(skipped.is_empty(), "{skipped:?}");
    p.assert(32, 16, [128, 128, 128], "drawn");
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "{:?}",
        started.elapsed()
    );
}
