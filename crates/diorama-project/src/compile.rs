//! Documents → scene IR.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use diorama_core::Limits;
use diorama_scene::{
    Attribute, Blend, FontData, IDENTITY_AFFINE, ImageLayer, LayerKind, LayerMotion, MeshQuad,
    MotionTarget, Node, Parallax, Pass, ProgramId, Scene, ScriptTarget, ShaderLanguage,
    ShaderProgram, TextAlign, TextSpec, Texture, TextureBinding, TextureId, VideoData,
};
use serde_json::Value;

use crate::effects::{Frame, List};
use crate::fields::Fields;
use crate::scripts::Kind;
use crate::{Assets, Error, Host, Result, Values, picture};

/// The newest document version read here.
pub const VERSION: u64 = 1;

const MAX_LAYERS: usize = 1000;
pub(crate) const MAX_IMAGE: u64 = 256 << 20;
pub(crate) const MAX_FONT: u64 = 64 << 20;
/// Before the family name of an installed font.
const SYSTEM: &str = "system:";
/// Longest text of a layer, in characters.
const MAX_TEXT: usize = 10_000;
/// Positions and sizes stay sane for 32-bit floats.
const FAR: f32 = 100_000.0;

pub(crate) const VERTEX: &str = include_str!("shaders/vertex.wgsl");
const PLAIN: &str = include_str!("shaders/plain.wgsl");
const BLENDED: &str = include_str!("shaders/blend.wgsl");
const IMAGE: &str = include_str!("shaders/image.wgsl");
const TEXT: &str = include_str!("shaders/text.wgsl");
const FINISHED: &str = include_str!("shaders/finished.wgsl");

/// How a layer mixes with what is below it.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Mix {
    /// Blended by the GPU.
    Gpu(Blend),
    /// Computed in the shader (`mode` in blend.wgsl).
    Shader(f32),
}

const MIXES: [(&str, Mix); 10] = [
    ("normal", Mix::Gpu(Blend::Translucent)),
    ("add", Mix::Gpu(Blend::Additive)),
    ("multiply", Mix::Shader(1.0)),
    ("screen", Mix::Shader(2.0)),
    ("overlay", Mix::Shader(3.0)),
    ("darken", Mix::Shader(4.0)),
    ("lighten", Mix::Shader(5.0)),
    ("hard-light", Mix::Shader(6.0)),
    ("soft-light", Mix::Shader(7.0)),
    ("difference", Mix::Shader(8.0)),
];

const HALIGN: [(&str, TextAlign); 3] = [
    ("left", TextAlign::Start),
    ("center", TextAlign::Center),
    ("right", TextAlign::End),
];
const VALIGN: [(&str, TextAlign); 3] = [
    ("top", TextAlign::Start),
    ("middle", TextAlign::Center),
    ("bottom", TextAlign::End),
];

pub(crate) fn compile(
    document: &Value,
    assets: &dyn Assets,
    values: &Values,
    host: &dyn Host,
    limits: &Limits,
    cache: &mut Cache,
) -> Result<Compiled> {
    let root = document
        .as_object()
        .ok_or_else(|| Error::Document("not an object".into()))?;
    let version = root
        .get("version")
        .and_then(Value::as_u64)
        .ok_or_else(|| Error::Document("no version".into()))?;
    if version > VERSION {
        return Err(Error::Newer(version));
    }
    let problems = RefCell::new(Vec::new());
    let fields = Fields {
        map: root,
        values,
        at: "wallpaper".into(),
        problems: &problems,
    };
    let side = limits.max_texture_dim as f32;
    let [width, height] = fields
        .optional_pair("size", [1.0, side])
        .ok_or_else(|| Error::Document("no size".into()))?
        .map(|s| s.round() as u32);
    let background = fields.color("background", [0.0, 0.0, 0.0, 1.0]);
    let [r, g, b, _] = background;
    let mut compiler = Compiler {
        assets,
        values,
        host,
        limits,
        problems: &problems,
        scene: Scene {
            width,
            height,
            clear_color: [r, g, b, 1.0],
            scheme_color: [r, g, b],
            parallax: parallax(&fields),
            ..Scene::default()
        },
        textures: HashMap::new(),
        fonts: HashMap::new(),
        programs: HashMap::new(),
        effect_programs: HashMap::new(),
        bytes: 0,
        cache,
        infos: Vec::new(),
    };
    match root.get("layers") {
        Some(Value::Array(layers)) => compiler.layers(layers),
        Some(_) => fields.problem("layers is not a list"),
        None => {}
    }
    let Compiler {
        mut scene,
        infos: layers,
        ..
    } = compiler;
    cache.forget_unused(&scene);
    // What scripts see as `settings`.
    let settings: serde_json::Map<String, Value> = values
        .iter()
        .map(|(k, v)| (k.clone(), serde_json::json!({ "value": v })))
        .collect();
    scene.user_properties = Value::Object(settings).to_string();
    scene.skipped = problems.into_inner();
    Ok(Compiled { scene, layers })
}

/// A compiled document.
#[derive(Debug)]
pub struct Compiled {
    pub scene: Scene,
    /// One for each of the scene's layers.
    pub layers: Vec<LayerInfo>,
}

/// What an editor wants to know of a scene's layer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayerInfo {
    /// Which of the document's layers it is.
    pub document: usize,
    /// Its size before scaling, without the room its effects need. A text's
    /// is only known when it is laid out: then `None`.
    pub size: Option<[f32; 2]>,
    /// The room around a text on each side.
    pub padding: [f32; 2],
}

/// What was read and decoded for a document, for the next time it is compiled.
#[derive(Debug, Default)]
pub struct Cache {
    /// Images and videos by path and whether they are smooth.
    textures: HashMap<(String, bool), (u64, Arc<Texture>)>,
    fonts: HashMap<FontKey, (u64, Arc<[u8]>, u32)>,
    white: Option<Arc<Texture>>,
    /// Textures made here, by name.
    made: HashMap<String, Arc<Texture>>,
}

impl Cache {
    fn forget_unused(&mut self, scene: &Scene) {
        self.textures
            .retain(|_, (_, t)| scene.textures.iter().any(|s| Arc::ptr_eq(s, t)));
        self.fonts
            .retain(|_, (_, f, _)| scene.fonts.iter().any(|s| Arc::ptr_eq(&s.data, f)));
        self.made
            .retain(|_, t| scene.textures.iter().any(|s| Arc::ptr_eq(s, t)));
    }

    fn texture(&self, key: &(String, bool), stamp: Option<u64>) -> Option<Arc<Texture>> {
        let (at, texture) = self.textures.get(key)?;
        (stamp == Some(*at)).then(|| Arc::clone(texture))
    }
}

/// `{"amount", "smoothing"}`: a layer of depth 1 moves by `amount` of the
/// wallpaper's size while the cursor crosses the screen.
fn parallax(fields: &Fields<'_>) -> Option<Parallax> {
    let map = fields.map.get("parallax")?.as_object()?;
    let f = Fields {
        map,
        at: "parallax".into(),
        ..*fields
    };
    let amount = f.number("amount", 0.05, [0.0, 1.0]);
    (amount > 0.0).then(|| Parallax {
        amount,
        mouse_influence: 1.0,
        delay: f.number("smoothing", 0.15, [0.0, 5.0]),
        spread: 0.0,
    })
}

/// Which font a text wants: an asset, `system:` and a family, or (empty) the
/// host's.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
struct FontKey {
    name: String,
    bold: bool,
    italic: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Source {
    Image,
    Text,
    /// A layer after its effects.
    Finished,
}

pub(crate) struct Compiler<'a> {
    assets: &'a dyn Assets,
    values: &'a Values,
    host: &'a dyn Host,
    limits: &'a Limits,
    problems: &'a RefCell<Vec<String>>,
    pub(crate) scene: Scene,
    /// By path and whether it is smooth; the empty path is plain white.
    textures: HashMap<(String, bool), TextureId>,
    fonts: HashMap<FontKey, usize>,
    programs: HashMap<(Source, bool), ProgramId>,
    /// By effect, entry point and whether it moves.
    pub(crate) effect_programs: HashMap<(&'static str, &'static str, bool), ProgramId>,
    /// Decoded pixels so far.
    bytes: u64,
    cache: &'a mut Cache,
    infos: Vec<LayerInfo>,
}

impl<'a> Compiler<'a> {
    fn layers(&mut self, layers: &'a [Value]) {
        if layers.len() > MAX_LAYERS {
            self.problems.borrow_mut().push(format!(
                "more than {MAX_LAYERS} layers: the rest is left out"
            ));
        }
        let mut ids = HashSet::new();
        for (i, layer) in layers.iter().take(MAX_LAYERS).enumerate() {
            let Some(map) = layer.as_object() else {
                self.problems
                    .borrow_mut()
                    .push(format!("layer {} is not an object", i + 1));
                continue;
            };
            let mut fields = Fields {
                map,
                values: self.values,
                at: format!("layer {}", i + 1),
                problems: self.problems,
            };
            let id = fields.text("id");
            let name = fields
                .text("name")
                .or_else(|| id.clone())
                .unwrap_or_else(|| fields.at.clone());
            if name != fields.at {
                fields.at = format!("layer {name}");
            }
            if let Some(id) = id
                && !ids.insert(id)
            {
                fields.problem("another layer has its id");
            }
            if let Err(message) = self.layer(&fields, name, i) {
                fields.problem(&format!("{message}; left out"));
            }
        }
    }

    fn layer(&mut self, f: &Fields<'_>, name: String, document: usize) -> Result<(), String> {
        let kind = f.text("type").ok_or("no type")?;
        let mix = f.choice("blend", &MIXES, MIXES[0].1);
        let [w, h] = [self.scene.width as f32, self.scene.height as f32];
        let far = [-FAR, FAR];
        let side = [1.0, self.limits.max_texture_dim as f32];
        let mut tint = [1.0; 4];
        let mut color_key = "tint";
        let mut text = None;
        let mut size = [1, 1];
        let mut layer_kind = LayerKind::Image;
        let mut particles = None;
        let mut list = List::read(f);
        if kind == "particles" && !list.is_empty() {
            f.problem("particles take no effects; they are left out");
            list = List::none();
        }
        let (source, binding) = match kind.as_str() {
            "image" | "video" => {
                let path = f.text("source").ok_or("no source")?;
                let id = if kind == "image" {
                    self.image(&path, f.flag("smooth", true))?
                } else {
                    self.video(&path)?
                };
                tint = f.color("tint", tint);
                let t = &self.scene.textures[id.0];
                size = [t.image_width, t.image_height];
                if let Some(s) = f.optional_pair("size", side) {
                    size = s.map(|v| v.round() as u32);
                }
                (Source::Image, TextureBinding::Asset(id))
            }
            "color" => {
                color_key = "color";
                tint = f.color("color", tint);
                let full = f.pair("size", [w, h], side);
                size = full.map(|v| v.round() as u32);
                (Source::Image, TextureBinding::Asset(self.white()))
            }
            "text" => {
                color_key = "color";
                tint = f.color("color", tint);
                let mut content = f.text("text").unwrap_or_default();
                if let Some((end, _)) = content.char_indices().nth(MAX_TEXT) {
                    content.truncate(end);
                    f.problem("text is too long: the rest is left out");
                }
                let pixel_size = f.number("font-size", 64.0, [1.0, 2000.0]);
                text = Some(TextSpec {
                    font: self.font(f)?,
                    text: content,
                    pixel_size,
                    halign: f.choice("align", &HALIGN, TextAlign::Center),
                    valign: f.choice("vertical-align", &VALIGN, TextAlign::Center),
                    max_width: f.optional_number("max-width", [1.0, FAR]),
                    max_rows: f
                        .optional_number("max-lines", [1.0, 1000.0])
                        .map(|n| n as usize),
                    ellipsis: f.flag("ellipsis", true),
                    padding: [pixel_size / 4.0; 2],
                });
                (Source::Text, TextureBinding::TextAtlas)
            }
            "particles" => {
                let built = self.particles(f, [w, h])?;
                color_key = built.color_key;
                tint = f.color(color_key, tint);
                size = built.area.map(|v| v.round().max(1.0) as u32);
                particles = Some(Box::new(built.system));
                (Source::Image, TextureBinding::Asset(self.white()))
            }
            "adjustment" => {
                if list.is_empty() {
                    return Err("no effects".into());
                }
                size = [self.scene.width, self.scene.height];
                layer_kind = LayerKind::Fullscreen;
                (Source::Image, TextureBinding::FrameBuffer)
            }
            other => return Err(format!("unknown type {other}")),
        };
        let own_size = text.is_none().then(|| size.map(|s| s as f32));
        let fade = |f: &Fields<'_>, key: &str| [f.number(key, 1.0, [0.0, 1.0]), 0.0, 0.0, 0.0];
        let opacity = fade(f, "opacity")[0];
        let color = tint;
        let mut tracks = Vec::new();
        if layer_kind == LayerKind::Image {
            let all = |f: &Fields<'_>, key: &str| f.color(key, [1.0; 4]);
            tracks.extend(f.motion(color_key, all).map(|t| (MotionTarget::Color, t)));
        }
        tracks.extend(
            f.motion("opacity", fade)
                .map(|t| (MotionTarget::Opacity, t)),
        );
        let mut effects = Vec::new();
        let mut mesh = None;
        if !list.is_empty() {
            let spread = if layer_kind == LayerKind::Fullscreen {
                0.0
            } else {
                list.spread
            };
            let mut frame = Frame {
                size: [0.0, 0.0],
                spread,
            };
            if let Some(spec) = &mut text {
                let TextSpec { padding, .. } = spec;
                *padding = padding.map(|p| p + spread);
            } else {
                let [w, h] = size.map(|s| s as f32);
                let room = side[1];
                frame.spread = spread.min((room - w) / 2.0).min((room - h) / 2.0).floor();
                let grown = [w + 2.0 * frame.spread, h + 2.0 * frame.spread];
                frame.size = grown;
                size = grown.map(|s| s as u32);
                if layer_kind == LayerKind::Image {
                    // Drawn as a mesh, so that blending over nothing leaves
                    // what effects expect: colours premultiplied by alpha.
                    mesh = Some(vec![MeshQuad {
                        rect: [-w / 2.0, -h / 2.0, w / 2.0, h / 2.0],
                        uv: [0.0, 0.0, 1.0, 1.0],
                    }]);
                }
            }
            effects = self.effects(&list, frame, &mut tracks, self.scene.nodes.len());
        }
        // Effects come before opacity and blending, which the composite does.
        let (albedo, composite) = if effects.is_empty() {
            tint[3] *= opacity;
            (self.albedo(source, binding, mix), None)
        } else {
            let mut composite = self.albedo(Source::Finished, TextureBinding::Previous, mix);
            composite
                .constants
                .insert("opacity".to_owned(), vec![opacity]);
            let plain = Mix::Gpu(Blend::Translucent);
            (self.albedo(source, binding, plain), Some(composite))
        };

        let placed = layer_kind == LayerKind::Image;
        let pair = |key: &str, default, range: [f32; 2]| {
            let read = move |f: &Fields<'_>, key: &str| {
                let [x, y] = f.pair(key, default, range);
                [x, y, 0.0, 0.0]
            };
            let [x, y, ..] = read(f, key);
            ([x, y], f.motion(key, read))
        };
        let ([x, y], moves) = pair("position", [0.0, 0.0], far);
        let ([sx, sy], grows) = pair("scale", [1.0, 1.0], [-1000.0, 1000.0]);
        let turns = f.motion("rotation", |f, key| {
            [f.number(key, 0.0, far), 0.0, 0.0, 0.0]
        });
        // Documents count y down from the middle and turn clockwise; scenes
        // count it up from the bottom left and turn the other way.
        let rotation = f.number("rotation", 0.0, far).rem_euclid(360.0);
        let (x, y, sx, sy, rotation) = if placed {
            (x, y, sx, sy, rotation)
        } else {
            (0.0, 0.0, 1.0, 1.0, 0.0)
        };
        if placed {
            let moves = moves.map(|t| t.map(|[x, y, ..]| [w / 2.0 + x, h / 2.0 - y, 0.0, 0.0]));
            let turns = turns.map(|t| t.map(|[r, ..]| [-r.to_radians(), 0.0, 0.0, 0.0]));
            tracks.extend(moves.map(|t| (MotionTarget::Position, t)));
            tracks.extend(grows.map(|t| (MotionTarget::Scale, t)));
            tracks.extend(turns.map(|t| (MotionTarget::Rotation, t)));
        }
        if !tracks.is_empty() {
            self.scene.motions.push(LayerMotion {
                layer: self.scene.layers.len(),
                color,
                opacity,
                tracks,
            });
        }
        let node = Node {
            name: name.clone(),
            id: self.scene.nodes.len() as i64,
            parent: None,
            origin: [w / 2.0 + x, h / 2.0 - y, 0.0],
            scale: [sx, sy, 1.0],
            angles: [0.0, 0.0, -rotation.to_radians()],
            visible: f.flag("visible", true),
        };
        let transform = node.local();
        let visible = node.visible;
        let depth = if placed {
            f.number("depth", 0.0, [-10.0, 10.0])
        } else {
            0.0
        };
        self.infos.push(LayerInfo {
            document,
            size: own_size,
            padding: text.as_ref().map_or([0.0; 2], |t| t.padding),
        });
        let at = self.scene.nodes.len();
        if placed {
            let pair = |[x, y]: [f32; 2]| serde_json::json!([x, y]);
            let shown = [
                ("position", Kind::Position, pair([x, y])),
                ("scale", Kind::Scale, pair([sx, sy])),
                ("rotation", Kind::Rotation, rotation.into()),
            ];
            for (key, kind, now) in shown {
                self.add_script(f, key, kind, at, ScriptTarget::Other(key.into()), now);
            }
        }
        let hex = |c: [f32; 4]| {
            let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
            Value::from(format!(
                "#{:02x}{:02x}{:02x}",
                byte(c[0]),
                byte(c[1]),
                byte(c[2])
            ))
        };
        let text_now = text.as_ref().map(|t| Value::from(t.text.clone()));
        let others = [
            ("opacity", Kind::Opacity, Value::from(opacity)),
            (color_key, Kind::Color, hex(color)),
            ("visible", Kind::Visible, Value::from(node.visible)),
        ];
        for (key, kind, now) in others {
            self.add_script(f, key, kind, at, ScriptTarget::Other(key.into()), now);
        }
        if let Some(now) = text_now {
            self.add_script(
                f,
                "text",
                Kind::Text,
                at,
                ScriptTarget::Other("text".into()),
                now,
            );
        }
        self.scene.nodes.push(node);
        self.scene.layers.push(ImageLayer {
            name,
            size,
            node: Some(self.scene.nodes.len() - 1),
            local: IDENTITY_AFFINE,
            text,
            particles,
            puppet: None,
            model: None,
            world: None,
            transform,
            visible,
            kind: layer_kind,
            group: None,
            parallax_depth: [depth, depth],
            color: tint,
            blend: match mix {
                Mix::Gpu(blend) => blend,
                Mix::Shader(_) => Blend::Translucent,
            },
            albedo,
            mesh,
            copy_background: false,
            composite,
            effects,
        });
        Ok(())
    }

    fn albedo(&mut self, source: Source, binding: TextureBinding, mix: Mix) -> Pass {
        let mut textures = BTreeMap::from([(0, binding)]);
        let mut constants = BTreeMap::new();
        if let Mix::Shader(mode) = mix {
            textures.insert(1, TextureBinding::FrameBuffer);
            constants.insert("mode".to_owned(), vec![mode]);
        }
        Pass {
            program: self.program(source, matches!(mix, Mix::Shader(_))),
            textures,
            target: None,
            constants,
            blend: Blend::Opaque,
        }
    }

    fn program(&mut self, source: Source, blended: bool) -> ProgramId {
        if let Some(id) = self.programs.get(&(source, blended)) {
            return *id;
        }
        let (name, color) = match source {
            Source::Image => ("image", IMAGE),
            Source::Text => ("text", TEXT),
            Source::Finished => ("finished", FINISHED),
        };
        let stage = if blended { BLENDED } else { PLAIN };
        let bindings: &[(u32, u32)] = if blended {
            &[(0, 0), (1, 1)]
        } else {
            &[(0, 0)]
        };
        let id = ProgramId(self.scene.programs.len());
        self.scene.programs.push(program(
            &format!("{name}{}", if blended { " blended" } else { "" }),
            VERTEX,
            format!("{stage}{color}"),
            bindings,
        ));
        self.programs.insert((source, blended), id);
        id
    }

    fn push_texture(&mut self, key: (String, bool), texture: Arc<Texture>) -> TextureId {
        let id = TextureId(self.scene.textures.len());
        self.scene.textures.push(texture);
        self.textures.insert(key, id);
        id
    }

    /// Counts the pixels of a texture about to be held.
    fn hold(&mut self, width: u32, height: u32) -> Result<(), String> {
        let bytes = self.bytes + u64::from(width) * u64::from(height) * 4;
        if bytes > self.limits.max_decompressed_bytes {
            return Err("the wallpaper's images are too large together".into());
        }
        self.bytes = bytes;
        Ok(())
    }

    fn white(&mut self) -> TextureId {
        let key = (String::new(), true);
        if let Some(id) = self.textures.get(&key) {
            return *id;
        }
        let white = self
            .cache
            .white
            .get_or_insert_with(|| Arc::new(solid("white", [1, 1], [255; 4])));
        let white = Arc::clone(white);
        self.push_texture(key, white)
    }

    /// A texture made here, once per document (and kept for the next time).
    pub(crate) fn texture_made(
        &mut self,
        name: &str,
        make: impl FnOnce() -> Arc<Texture>,
    ) -> TextureId {
        let key = (format!("\0{name}"), true);
        if let Some(id) = self.textures.get(&key) {
            return *id;
        }
        let texture = Arc::clone(self.cache.made.entry(name.to_owned()).or_insert_with(make));
        self.push_texture(key, texture)
    }

    /// An asset's bytes, at most `max`.
    pub(crate) fn read_asset(&self, path: &str, max: u64) -> Result<Vec<u8>, String> {
        self.assets.read(path, max).map_err(|e| e.to_string())
    }

    pub(crate) fn image(&mut self, path: &str, smooth: bool) -> Result<TextureId, String> {
        let key = (path.to_owned(), smooth);
        if let Some(id) = self.textures.get(&key) {
            return Ok(*id);
        }
        let stamp = self.assets.stamp(path);
        let texture = match self.cache.texture(&key, stamp) {
            Some(texture) => texture,
            None => {
                let data = self
                    .assets
                    .read(path, MAX_IMAGE)
                    .map_err(|e| e.to_string())?;
                let texture = picture::decode(path, &data, smooth, self.limits)
                    .map_err(|e| format!("{path}: {e}"))?;
                Arc::new(texture)
            }
        };
        self.hold(texture.width, texture.height)?;
        Ok(self.keep(key, stamp, texture))
    }

    /// Adds a texture that has just been read or found in the cache.
    fn keep(
        &mut self,
        key: (String, bool),
        stamp: Option<u64>,
        texture: Arc<Texture>,
    ) -> TextureId {
        if let Some(stamp) = stamp {
            let kept = (stamp, Arc::clone(&texture));
            self.cache.textures.insert(key.clone(), kept);
        }
        self.push_texture(key, texture)
    }

    fn video(&mut self, path: &str) -> Result<TextureId, String> {
        let key = (path.to_owned(), true);
        if let Some(id) = self.textures.get(&key) {
            return Ok(*id);
        }
        let stamp = self.assets.stamp(path);
        if let Some(texture) = self.cache.texture(&key, stamp) {
            self.hold(texture.width, texture.height)?;
            return Ok(self.keep(key, stamp, texture));
        }
        let video = self.assets.video(path).map_err(|e| e.to_string())?;
        let size = match &video {
            VideoData::File(file) => self.host.video_size(file),
            VideoData::Memory(_) => None,
        };
        let [width, height] = size.ok_or_else(|| format!("{path}: cannot play this video"))?;
        let max = self.limits.max_texture_dim;
        if width == 0 || height == 0 || width > max || height > max {
            return Err(format!("{path}: {width}×{height} is not a usable size"));
        }
        self.hold(width, height)?;
        let mut texture = solid(path, [width, height], [0, 0, 0, 255]);
        texture.video = Some(video);
        Ok(self.keep(key, stamp, Arc::new(texture)))
    }

    /// The font of the text layer `f`; one that cannot be had is named, and
    /// the host's stands in.
    fn font(&mut self, f: &Fields<'_>) -> Result<usize, String> {
        let name = f.text("font").unwrap_or_default();
        let key = FontKey {
            bold: f.flag("bold", false) && name.starts_with(SYSTEM),
            italic: f.flag("italic", false) && name.starts_with(SYSTEM),
            name,
        };
        match self.font_by(&key) {
            Err(message) if !key.name.is_empty() => {
                f.problem(&format!("{message}; another font stands in"));
                self.font_by(&FontKey::default())
            }
            font => font,
        }
    }

    fn font_by(&mut self, key: &FontKey) -> Result<usize, String> {
        if let Some(index) = self.fonts.get(key) {
            return Ok(*index);
        }
        let system = key.name.strip_prefix(SYSTEM);
        // What is installed does not change while this runs.
        let stamp = if key.name.is_empty() || system.is_some() {
            Some(0)
        } else {
            self.assets.stamp(&key.name)
        };
        let known = self.cache.fonts.get(key);
        let (data, face) = match known.filter(|(at, _, _)| stamp == Some(*at)) {
            Some((_, data, face)) => (Arc::clone(data), *face),
            None => {
                let (data, face): (Arc<[u8]>, u32) = match system {
                    _ if key.name.is_empty() => (self.host.default_font().ok_or("no font")?, 0),
                    Some(family) => self
                        .host
                        .system_font(family, key.bold, key.italic)
                        .ok_or_else(|| format!("the font {family} is not installed here"))?,
                    None => {
                        let data = self
                            .assets
                            .read(&key.name, MAX_FONT)
                            .map_err(|e| e.to_string())?;
                        (data.into(), 0)
                    }
                };
                diorama_text::Font::new(Arc::clone(&data), face)
                    .map_err(|e| format!("{}: {e}", key.name))?;
                if let Some(stamp) = stamp {
                    let kept = (stamp, Arc::clone(&data), face);
                    self.cache.fonts.insert(key.clone(), kept);
                }
                (data, face)
            }
        };
        let index = self.scene.fonts.len();
        self.scene.fonts.push(FontData {
            name: key.name.clone(),
            data,
            index: face,
        });
        self.fonts.insert(key.clone(), index);
        Ok(index)
    }
}

fn solid(name: &str, [width, height]: [u32; 2], rgba: [u8; 4]) -> Texture {
    Texture {
        name: name.to_owned(),
        width,
        height,
        image_width: width,
        image_height: height,
        rgba: rgba.repeat(width as usize * height as usize),
        mips: Vec::new(),
        clamp: true,
        nearest: false,
        frames: Vec::new(),
        video: None,
    }
}

/// A WGSL program over quads; `bindings`: texture slots and where they are bound.
pub(crate) fn program(
    name: &str,
    vertex: &str,
    fragment: String,
    bindings: &[(u32, u32)],
) -> ShaderProgram {
    let attribute = |name: &str, location, components| Attribute {
        name: name.to_owned(),
        location,
        components,
    };
    ShaderProgram {
        name: name.to_owned(),
        language: ShaderLanguage::Wgsl,
        vertex_source: vertex.to_owned(),
        fragment_source: fragment,
        vertex_entry: "vs".to_owned(),
        fragment_entry: "fs".to_owned(),
        attributes: vec![attribute("a_Position", 0, 3), attribute("a_TexCoord", 1, 2)],
        texture_bindings: bindings.iter().copied().collect(),
        material_keys: BTreeMap::new(),
    }
}
