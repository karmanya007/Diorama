//! Values worked out by scripts, also by scripts written to do harm: they
//! stop alone, the rest goes on. Runs the sandbox (`diorama-script`); the
//! pictures need a GPU.

#![allow(clippy::unwrap_used, reason = "test")]

mod support;

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use diorama_core::Limits;
use diorama_project::{Memory, Values, compile};
use diorama_scene::Scene;
use diorama_script::{Inputs, LayerChange, ScriptHost};
use serde_json::{Value, json};

fn scene(layers: Value, values: &Values) -> Scene {
    let document = json!({"version": 1, "size": [200, 100], "layers": layers});
    let mut files = Memory::default();
    files.0.insert(
        "wallpaper.json".into(),
        serde_json::to_vec(&document).unwrap(),
    );
    compile(&files, values, &support::System, &Limits::default()).unwrap()
}

fn inputs(time: f64) -> Inputs {
    Inputs {
        clock_ms: 1_795_000_000_000.0,
        runtime: time,
        frametime: 1.0 / 30.0,
        cursor: [150.0, 25.0],
        daytime: 0.5,
        pointer_active: true,
        left_down: false,
        audio: [[0.5; 64]; 2],
    }
}

/// Runs `frames` frames; what changed and the errors.
fn run(scene: &Scene, frames: usize) -> (BTreeMap<usize, LayerChange>, Vec<String>, ScriptHost) {
    let mut host = ScriptHost::new(scene, [scene.width, scene.height], 1_795_000_000_000.0)
        .unwrap()
        .unwrap();
    // What changed over all frames: only what changes is reported.
    let mut last: BTreeMap<usize, LayerChange> = BTreeMap::new();
    for i in 0..frames {
        for (layer, c) in host.update(&inputs(1.0 + i as f64 / 30.0)) {
            let all = last.entry(layer).or_default();
            all.transform = c.transform.or(all.transform);
            all.color = c.color.or(all.color);
            all.visible = c.visible.or(all.visible);
            all.text = c.text.or(all.text.take());
            all.constants.extend(c.constants);
        }
    }
    let problems = host.take_problems();
    (last, problems, host)
}

fn colour(script: &str) -> Value {
    json!({"type": "color", "size": 10, "color": "#ffffff", "opacity": {"script": script}})
}

#[test]
fn scripts_get_the_names_they_are_promised() {
    let layers = json!([
        {"type": "color", "size": 10, "position": {"script": "[cursor.x, cursor.y]", "value": [5, 5]}},
        {"type": "color", "size": 10, "opacity": {"script": "sound.bass"}},
        {"type": "color", "size": 10, "rotation": {"script": "memory.n = (memory.n || 0) + 1; return value + memory.n;", "value": 10}},
        {"type": "text", "text": {"script": "settings.words + ' ' + clock.getUTCFullYear() + ' ' + wallpaper.width + 'x' + wallpaper.height"}},
        {"type": "color", "size": 10, "color": {"script": "time > 0 ? '#ff0000' : '#000000'"}},
        {"type": "color", "size": 10, "visible": {"script": "false"}},
    ]);
    let values: Values = [("words".to_owned(), json!("hello"))].into();
    let scene = scene(layers, &values);
    assert!(scene.skipped.is_empty(), "{:?}", scene.skipped);
    assert_eq!(scene.scripts.len(), 6);
    let (changes, problems, _) = run(&scene, 3);
    assert!(problems.is_empty(), "{problems:?}");
    // The cursor at (150, 25) in scene pixels, y up: (50, 25) from the middle, y down.
    let t = changes[&0].transform.unwrap();
    assert_eq!((t[4], t[5]), (150.0, 25.0), "where the cursor is");
    assert_eq!(changes[&1].color.unwrap()[3], 0.5, "the bass");
    // Clockwise in the document, anticlockwise in the scene: 13 degrees.
    let t = changes[&2].transform.unwrap();
    assert!((t[1] - (-13f32).to_radians().sin()).abs() < 1e-4, "{t:?}");
    assert_eq!(changes[&3].text.as_deref(), Some("hello 2026 200x100"));
    assert_eq!(changes[&4].color.unwrap()[..3], [1.0, 0.0, 0.0]);
    let (changes, _, _) = run(&scene, 1);
    assert_eq!(changes[&5].visible, Some(false));
}

#[test]
fn effect_settings_have_scripts_for_every_pass() {
    let layers = json!([
        {"type": "color", "size": 10, "effects": [
            {"type": "blur", "radius": {"script": "time * 10"}},
            {"type": "tint", "color": {"script": "'#00ff00'"}},
        ]},
    ]);
    let scene = scene(layers, &Values::new());
    assert!(scene.skipped.is_empty(), "{:?}", scene.skipped);
    // Blur: four passes with the radius and their sigma; tint: one.
    assert_eq!(
        scene.scripts.len(),
        9,
        "{:#?}",
        scene.scripts.iter().map(|s| &s.target).collect::<Vec<_>>()
    );
    let (changes, problems, _) = run(&scene, 1);
    assert!(problems.is_empty(), "{problems:?}");
    let constants = &changes[&0].constants;
    assert!(
        constants
            .iter()
            .any(|(e, _, u, v)| *e == 0 && u == "radius" && v == &[10.0])
    );
    assert!(
        constants
            .iter()
            .any(|(e, _, u, v)| *e == 1 && u == "color" && v[..3] == [0.0, 1.0, 0.0])
    );
}

#[test]
fn a_script_that_runs_for_ever_stops_alone() {
    let layers = json!([colour("while (true) {}"), colour("0.25")]);
    let scene = scene(layers, &Values::new());
    let started = Instant::now();
    let (changes, problems, mut host) = run(&scene, 5);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "{:?}",
        started.elapsed()
    );
    assert!(
        problems
            .iter()
            .any(|p| p.contains("layer 1 · opacity stopped")),
        "{problems:?}"
    );
    // The other one goes on, every frame.
    assert!(changes.is_empty() || !changes.contains_key(&0));
    let next = host.update(&inputs(9.0));
    assert!(!next.contains_key(&0));
    let first = run(&scene, 1).0;
    assert_eq!(first[&1].color.unwrap()[3], 0.25);
}

#[test]
fn hostile_scripts_stop_alone() {
    let cases = [
        // Memory.
        "const a = []; while (true) a.push(new Array(1e6).fill(1)); return 1;",
        // The stack.
        "const f = (n) => f(n + 1) + 1; return f(0);",
        // Nothing to reach outside.
        "return require('fs') || fetch || process || std || os;",
        // Errors every frame.
        "throw new Error('no')",
        // Results that are not values.
        "return {}",
        "return NaN",
    ];
    for hostile in cases {
        let layers = json!([colour(hostile), colour("0.75")]);
        let scene = scene(layers, &Values::new());
        let started = Instant::now();
        let (_, problems, mut host) = run(&scene, 4);
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{hostile}: {:?}",
            started.elapsed()
        );
        assert!(!problems.is_empty(), "{hostile} said nothing");
        let fresh = ScriptHost::new(&scene, [200, 100], 0.0)
            .unwrap()
            .unwrap()
            .update(&inputs(1.0));
        assert_eq!(
            fresh[&1].color.unwrap()[3],
            0.75,
            "{hostile}: the other one"
        );
        // The broken one does not throw for ever: three times, then it is quiet.
        let _ = host.update(&inputs(5.0));
        let _ = host.update(&inputs(6.0));
        assert!(host.take_problems().len() <= 1, "{hostile}");
    }
}

#[test]
fn text_from_scripts_is_cut_and_breaking_out_of_the_wrapper_is_contained() {
    let layers = json!([
        {"type": "text", "text": {"script": "'x'.repeat(1e6)"}},
        colour("}\nwhile (true) {}\nfunction nothing() {"),
        colour("0.5"),
    ]);
    let scene = scene(layers, &Values::new());
    let started = Instant::now();
    let host = ScriptHost::new(&scene, [200, 100], 0.0);
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "{:?}",
        started.elapsed()
    );
    let mut host = host.unwrap().unwrap();
    let changes = host.update(&inputs(1.0));
    assert_eq!(changes[&0].text.as_ref().map(String::len), Some(10_000));
}

/// What a script makes is drawn.
#[test]
fn scripted_values_are_drawn() {
    let layers = json!([
        {"type": "color", "color": "#ffffff", "size": [32, 32], "position": [-16, 0],
         "opacity": {"script": "0.5"}},
    ]);
    let scene = scene(layers.clone(), &Values::new());
    let (changes, _, _) = run(&scene, 1);
    let Some(p) = support::draw_changed(layers, &changes) else {
        return;
    };
    p.assert(16, 16, [128, 128, 128], "half");
    p.assert(48, 16, [0, 0, 0], "beside it");
}

/// The time a document's scripts get to start up.
#[test]
fn many_scripts_start_quickly() {
    let layers: Vec<Value> = (0..200)
        .map(|i| colour(&format!("Math.sin(time + {i}) * 0.5 + 0.5")))
        .collect();
    let scene = scene(Value::Array(layers), &Values::new());
    let started = Instant::now();
    let (changes, problems, _) = run(&scene, 10);
    assert!(problems.is_empty(), "{problems:?}");
    assert_eq!(changes.len(), 200);
    assert!(
        started.elapsed() < Duration::from_secs(10),
        "{:?}",
        started.elapsed()
    );
}
