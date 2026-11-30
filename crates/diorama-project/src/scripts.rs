//! Values that a script works out every frame: `{"script": "…"}`, a
//! JavaScript function body that returns the value (or an expression). It
//! runs in the same sandbox as Wallpaper Engine's SceneScript (memory limit,
//! a time budget per frame, no files or network), with names of Diorama's own:
//!
//! - `value`: the value as the document has it (`"value"` beside the script,
//!   else the default);
//! - `time`: seconds since the wallpaper started;
//! - `cursor`: `{x, y}` in the wallpaper's pixels from its middle, y down;
//! - `sound`: `{bass, middle, treble, all}`, 0 to 1;
//! - `clock`: the date and time now (a `Date`);
//! - `settings`: the viewers' settings by name;
//! - `wallpaper`: `{width, height}`;
//! - `memory`: an object kept from frame to frame.

use std::fmt::Write;

use diorama_scene::{Script, ScriptLibrary, ScriptTarget};
use serde_json::Value;

use crate::compile::Compiler;
use crate::fields::Fields;

/// Longest script.
pub(crate) const MAX_SCRIPT: usize = 64 << 10;
/// Scripts per wallpaper.
const MAX_SCRIPTS: usize = 512;

/// The classes the sandbox's prelude builds on (ours, not WE's).
const CLASSES: &str = include_str!("scripts/classes.js");

/// What a script's result is written to, in document units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Kind {
    Position,
    Scale,
    Rotation,
    Opacity,
    Color,
    Text,
    Visible,
    /// A number of an effect (`times`: what the uniform is, per unit).
    Number {
        times: f32,
    },
    /// A colour of an effect.
    Rgba,
}

impl Kind {
    /// Writes `out` (the user's result) where it belongs.
    fn set(self) -> &'static str {
        match self {
            Self::Position => {
                "{ const o = thisLayer.origin; const p = __pair(out); thisLayer.origin = new Vec3(W / 2 + p[0], H / 2 - p[1], o.z); }"
            }
            Self::Scale => "{ const p = __pair(out); thisLayer.scale = new Vec3(p[0], p[1], 1); }",
            Self::Rotation => {
                "{ const a = thisLayer.angles; thisLayer.angles = new Vec3(a.x, a.y, -__num(out)); }"
            }
            Self::Opacity => "thisLayer.alpha = Math.min(1, Math.max(0, __num(out)));",
            Self::Color => {
                "{ const c = __rgba(out); thisLayer.color = new Vec3(c[0], c[1], c[2]); }"
            }
            Self::Text => "thisLayer.text = String(out).slice(0, 10000);",
            Self::Visible => "thisLayer.visible = !!out;",
            Self::Number { .. } | Self::Rgba => "",
        }
    }

    /// What `update` hands back to the host.
    fn result(self) -> String {
        match self {
            Self::Number { times } => format!("__num(out) * {times}"),
            Self::Rgba => {
                "(() => { const c = __rgba(out); return new Vec4(c[0], c[1], c[2], c[3]); })()"
                    .into()
            }
            _ => "undefined".into(),
        }
    }
}

/// The module a script becomes.
pub(crate) fn module(kind: Kind, label: &str, body: &str, value: &Value, size: [f32; 2]) -> String {
    let body = if has_return(body) {
        body.to_owned()
    } else {
        format!("return (\n{body}\n);")
    };
    let label = serde_json::to_string(label).unwrap_or_else(|_| "\"script\"".into());
    let mut out = String::new();
    let _ = write!(
        out,
        "const W = {w}, H = {h};
export const label = {label};
const __label = label;
const __start = {value};
const __memory = {{}};
let __errors = 0;
function __user(value, time, cursor, sound, clock, settings, wallpaper, memory) {{
{body}
}}
export function update(__v) {{
    if (__errors >= 3) return undefined;
    let out;
    try {{
        const c = input.cursorWorldPosition;
        out = __user(__copy(__start), engine.runtime, {{ x: c.x - W / 2, y: H / 2 - c.y }}, __sound(),
            new Date(), engine.userProperties, {{ width: W, height: H }}, __memory);
        if (out === undefined || out === null) return undefined;
        {set}
        return {result};
    }} catch (e) {{
        __errors++;
        console.error(__label + ': ' + e + (__errors >= 3 ? ' (stopped)' : ''));
        return undefined;
    }}
}}
",
        w = size[0],
        h = size[1],
        value = serde_json::to_string(value).unwrap_or_else(|_| "null".into()),
        set = kind.set(),
        result = kind.result(),
    );
    out
}

/// Whether `body` has a `return` of its own (else it is an expression).
fn has_return(body: &str) -> bool {
    // Statements of their own.
    let first = body.trim_start();
    let statement = [
        "throw", "if", "for", "while", "const", "let", "var", "switch", "try", "do",
    ];
    if statement.iter().any(|k| {
        first
            .strip_prefix(k)
            .is_some_and(|r| r.starts_with([' ', '(', '{', '\n']))
    }) {
        return true;
    }
    let bytes = body.as_bytes();
    body.match_indices("return").any(|(at, _)| {
        let before = at.checked_sub(1).map(|i| bytes[i]);
        let after = bytes.get(at + 6).copied();
        let word =
            |c: Option<u8>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'$');
        !word(before) && !word(after)
    })
}

impl Fields<'_> {
    /// The script of `key`, if it has one.
    pub(crate) fn script(&self, key: &str) -> Option<String> {
        let source = self.map.get(key)?.as_object()?.get("script")?;
        let Some(source) = source.as_str() else {
            self.problem(&format!("{key}: the script is not text"));
            return None;
        };
        if source.len() > MAX_SCRIPT {
            self.problem(&format!(
                "{key}: the script is longer than {MAX_SCRIPT} bytes"
            ));
            return None;
        }
        Some(source.to_owned())
    }

    /// The value a script starts from: `"value"` beside it.
    pub(crate) fn script_start(&self, key: &str) -> Value {
        let start = self.map.get(key).and_then(|v| v.get("value"));
        start.cloned().unwrap_or(Value::Null)
    }
}

impl Compiler<'_> {
    /// Adds a script for `key` of `f` (one of the layer's values) if it has
    /// one. `node`: the layer's node; `target` as for SceneScript.
    pub(crate) fn add_script(
        &mut self,
        f: &Fields<'_>,
        key: &str,
        kind: Kind,
        node: usize,
        target: ScriptTarget,
        now: Value,
    ) {
        let Some(body) = f.script(key) else {
            return;
        };
        if self.scene.scripts.len() >= MAX_SCRIPTS {
            f.problem(&format!(
                "more than {MAX_SCRIPTS} scripts: {key} is left out"
            ));
            return;
        }
        let size = [self.scene.width as f32, self.scene.height as f32];
        let start = match f.script_start(key) {
            Value::Null => now,
            v => v,
        };
        let label = format!("{} · {key}", f.at);
        self.scene.scripts.push(Script {
            source: module(kind, &label, &body, &start, size),
            node: Some(node),
            target,
            initial: "null".into(),
            properties: "{}".into(),
            name: label,
        });
        if self.scene.script_library.is_none() {
            self.scene.script_library = Some(ScriptLibrary {
                classes: CLASSES.to_owned(),
                modules: Vec::new(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bodies_without_return_are_expressions() {
        assert!(has_return("return 1"));
        assert!(has_return("if (x) { return 2; }\nreturn 3;"));
        assert!(!has_return("time * 2"));
        assert!(!has_return("returned + noreturn + return_"));
        let m = module(
            Kind::Opacity,
            "a · opacity",
            "time",
            &Value::from(1),
            [10.0, 20.0],
        );
        assert!(m.contains("return (\ntime\n);"), "{m}");
        assert!(m.contains("const W = 10, H = 20;"));
        assert!(m.contains("const __start = 1;"));
    }
}
