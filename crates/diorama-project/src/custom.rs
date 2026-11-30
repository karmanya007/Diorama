//! Effects of a wallpaper's own: a WGSL file with `fn effect(uv: vec2<f32>)
//! -> vec4<f32>`, the helpers every effect has (`pixel`, `layer_size`, …) and
//! values the document gives (`s.<name>`). Checked here, so that what is wrong
//! is named; its loops are bounded when it is drawn (`diorama_gpu::guard`).

use std::collections::BTreeMap;
use std::fmt::Write;

use diorama_scene::{
    Blend, Effect as SceneEffect, MotionTarget, Pass, ProgramId, TextureBinding, Track,
};
use serde_json::Value;

use crate::compile::{Compiler, VERTEX, program};
use crate::effects::{Frame, PRELUDE};
use crate::fields::{Fields, color};

/// Largest shader file.
pub(crate) const MAX_SOURCE: u64 = 64 << 10;
/// Longest array a shader may have.
const MAX_ARRAY: u32 = 1024;
/// Values per effect.
const MAX_VALUES: usize = 32;
/// Most room an effect may ask for around its layer.
pub(crate) const MAX_ROOM: f32 = 1000.0;
/// What the file may not say: it gets its resources from the prelude.
const FORBIDDEN: [&str; 6] = [
    "@group",
    "@binding",
    "enable ",
    "requires ",
    "@compute",
    "@vertex",
];

const ENTRY: &str = "
@fragment
fn fs(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
    return effect(uv);
}
";

/// A value of the document's `values`: one number or a colour.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Number,
    Color,
}

impl Compiler<'_> {
    /// The effect `f` (`"type": "shader"`), effect `index` of its layer;
    /// values that move go to `tracks`.
    pub(crate) fn custom_effect(
        &mut self,
        f: &Fields<'_>,
        frame: Frame,
        index: usize,
        tracks: &mut Vec<(MotionTarget, Track)>,
    ) -> Result<SceneEffect, String> {
        let path = f.text("file").ok_or("no file")?;
        let data = self.read_asset(&path, MAX_SOURCE)?;
        let source = String::from_utf8(data).map_err(|_| format!("{path} is not text"))?;
        if let Some(word) = FORBIDDEN.iter().find(|w| source.contains(**w)) {
            return Err(format!("{path}: “{}” is not allowed", word.trim()));
        }
        let values = values(f)?;
        let mut constants = frame.constants();
        let mut settings = String::new();
        for (name, kind) in &values {
            let _ = writeln!(
                settings,
                "    {name}: {},",
                match kind {
                    Kind::Number => "f32",
                    Kind::Color => "vec4<f32>",
                }
            );
        }
        let moves = source.contains("g_Time");
        let head = format!(
            "struct Settings {{
    g_Texture0Resolution: vec4<f32>,
    g_Texture1Resolution: vec4<f32>,
    u_Inner: vec4<f32>,
    u_Size: vec2<f32>,
    u_Layer: f32,
    u_Divisor: f32,
    u_Sigma: f32,
    g_Time: f32,
{settings}}}
{PRELUDE}"
        );
        let module = format!("{head}{source}\n{ENTRY}");
        let module = if moves {
            module
        } else {
            module.replace("g_Time", "u_Still")
        };
        check(&module, head.lines().count(), &path)?;

        let map = f.map.get("values").and_then(Value::as_object);
        let empty = serde_json::Map::new();
        let v = Fields {
            map: map.unwrap_or(&empty),
            at: format!("{}, values", f.at),
            ..*f
        };
        for (name, kind) in &values {
            let target = |numbers| MotionTarget::Setting {
                effect: index,
                uniform: name.clone(),
                numbers,
            };
            match kind {
                Kind::Number => {
                    let read = |f: &Fields<'_>, key: &str| {
                        [f.number(key, 0.0, [-1e9, 1e9]), 0.0, 0.0, 0.0]
                    };
                    constants.insert(name.clone(), vec![read(&v, name)[0]]);
                    tracks.extend(v.motion(name, read).map(|t| (target(1), t)));
                }
                Kind::Color => {
                    let read = |f: &Fields<'_>, key: &str| f.color(key, [1.0; 4]);
                    constants.insert(name.clone(), read(&v, name).to_vec());
                    tracks.extend(v.motion(name, read).map(|t| (target(4), t)));
                }
            }
        }
        let image = match f.text("image") {
            Some(path) => Some(self.image(&path, true)?),
            None => None,
        };
        let mut textures = BTreeMap::from([(0, TextureBinding::Previous)]);
        if let Some(id) = image {
            textures.insert(1, TextureBinding::Asset(id));
        }
        let pass = Pass {
            program: self.custom_program(&path, module),
            textures,
            target: None,
            constants,
            blend: Blend::Opaque,
        };
        Ok(SceneEffect {
            name: format!("shader {path}"),
            visible: true,
            fbos: Vec::new(),
            passes: vec![pass],
        })
    }

    fn custom_program(&mut self, path: &str, module: String) -> ProgramId {
        if let Some(i) = self
            .scene
            .programs
            .iter()
            .position(|p| p.fragment_source == module)
        {
            return ProgramId(i);
        }
        let id = ProgramId(self.scene.programs.len());
        self.scene.programs.push(program(
            &format!("shader {path}"),
            VERTEX,
            module,
            &[(0, 0), (1, 1)],
        ));
        id
    }
}

/// The document's values: names and whether each is a number or a colour.
fn values(f: &Fields<'_>) -> Result<Vec<(String, Kind)>, String> {
    let Some(map) = f.map.get("values") else {
        return Ok(Vec::new());
    };
    let map = map.as_object().ok_or("values is not an object")?;
    if map.len() > MAX_VALUES {
        return Err(format!("more than {MAX_VALUES} values"));
    }
    let mut out = Vec::new();
    for (name, value) in map {
        let ok = name.len() <= 32
            && name.starts_with(|c: char| c.is_ascii_lowercase())
            && name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
            && !name.starts_with("u_")
            && !name.starts_with("g_");
        if !ok {
            return Err(format!(
                "the value name “{name}”: small letters, digits and _, starting with a letter"
            ));
        }
        out.push((name.clone(), kind_of(value)));
    }
    Ok(out)
}

/// A colour, or (for anything else) a number; values that move are what
/// they move between.
fn kind_of(value: &Value) -> Kind {
    let start = match value {
        Value::Object(o) => o
            .get("keys")
            .and_then(|k| k.get(0))
            .and_then(|k| k.get("v"))
            .or_else(|| o.get("from"))
            .unwrap_or(value),
        v => v,
    };
    match start {
        Value::String(s) if s.trim().starts_with('#') => Kind::Color,
        Value::Array(a) if a.len() >= 3 => Kind::Color,
        v if color(v).is_some() && !v.is_number() && !v.is_string() => Kind::Color,
        _ => Kind::Number,
    }
}

/// Parses and validates the effect; errors point at the file's own lines.
fn check(module: &str, head: usize, path: &str) -> Result<(), String> {
    if !module.contains("fn effect(") {
        return Err(format!(
            "{path} has no fn effect(uv: vec2<f32>) -> vec4<f32>"
        ));
    }
    let near = |message: String| {
        // naga names places as `wgsl:LINE:COLUMN` in the whole module.
        let mut out = String::new();
        let mut rest = message.as_str();
        while let Some(at) = rest.find("wgsl:") {
            out.push_str(&rest[..at]);
            let after = &rest[at + 5..];
            let digits: String = after.chars().take_while(char::is_ascii_digit).collect();
            match digits.parse::<usize>() {
                Ok(line) if line > head => {
                    let _ = write!(out, "{path}:{}", line - head);
                }
                _ => out.push_str("wgsl:"),
            }
            rest = &after[digits.len()..];
        }
        out.push_str(rest);
        out
    };
    let parsed = naga::front::wgsl::parse_str(module)
        .map_err(|e| near(e.emit_to_string(module).trim().to_owned()))?;
    // Large arrays per pixel can take a driver down.
    for (_, ty) in parsed.types.iter() {
        if let naga::TypeInner::Array {
            size: naga::ArraySize::Constant(n),
            ..
        } = ty.inner
            && n.get() > MAX_ARRAY
        {
            return Err(format!(
                "{path}: arrays of more than {MAX_ARRAY} are not allowed"
            ));
        }
    }
    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::default(),
    );
    validator
        .validate(&parsed)
        .map(|_| ())
        .map_err(|e| near(e.emit_to_string(module).trim().to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checked(source: &str) -> Result<(), String> {
        let head = "struct Settings { g_Time: f32, amount: f32 }\n@group(0) @binding(1) var<uniform> s: Settings;\n";
        let module = format!("{head}{source}\n{ENTRY}");
        check(&module, head.lines().count(), "assets/a.wgsl")
    }

    #[test]
    fn errors_name_the_files_own_lines() {
        assert!(
            checked("fn effect(uv: vec2<f32>) -> vec4<f32> { return vec4(uv, s.amount, 1.0); }")
                .is_ok()
        );
        let e =
            checked("\n\nfn effect(uv: vec2<f32>) -> vec4<f32> { return nothing; }").unwrap_err();
        assert!(e.contains("assets/a.wgsl:3"), "{e}");
        let e = checked("fn other() {}").unwrap_err();
        assert!(e.contains("no fn effect"), "{e}");
        let e = checked("fn effect(uv: vec2<f32>) -> vec4<f32> { var a: array<f32, 100000>; return vec4(a[0]); }").unwrap_err();
        assert!(e.contains("arrays of more than"), "{e}");
        let e = checked("fn effect(uv: vec2<f32>) -> vec4<f32> { return 1.0; }").unwrap_err();
        assert!(e.contains("assets/a.wgsl:1"), "{e}");
    }

    #[test]
    fn values_are_numbers_or_colours_with_plain_names() {
        let document = serde_json::json!({"values": {
            "amount": 0.5, "tint": "#ff0000", "edge": [1, 0, 0], "wave": {"keys": [{"t": 0, "v": "#fff"}]},
            "speed": {"audio": "bass", "from": 0, "to": 2}, "label": "x",
        }});
        let problems = std::cell::RefCell::new(Vec::new());
        let f = Fields {
            map: document.as_object().unwrap(),
            values: &crate::Values::new(),
            at: "effect".into(),
            problems: &problems,
        };
        let kinds: BTreeMap<String, Kind> = values(&f).unwrap().into_iter().collect();
        assert_eq!(kinds["amount"], Kind::Number);
        assert_eq!(kinds["tint"], Kind::Color);
        assert_eq!(kinds["edge"], Kind::Color);
        assert_eq!(kinds["wave"], Kind::Color);
        assert_eq!(kinds["speed"], Kind::Number);
        assert_eq!(kinds["label"], Kind::Number);
        for bad in ["Big", "u_size", "g_Time", "a-b", "9a", ""] {
            let document = serde_json::json!({"values": {bad: 1}});
            let f = Fields {
                map: document.as_object().unwrap(),
                at: f.at.clone(),
                ..f
            };
            assert!(values(&f).is_err(), "{bad}");
        }
    }
}
