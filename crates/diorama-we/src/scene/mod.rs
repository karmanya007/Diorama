//! `scene.json` → [`diorama_scene::Scene`] (Phase 2: image layers + effects).
//!
//! Everything WE-specific is resolved here: file lookup order, material and
//! effect JSON, combo selection, uniform defaults from shader annotations,
//! shader translation to HLSL and texture decoding. See
//! `docs/re-notes/renderdoc-captures.md` for the pass structure this mirrors.

mod factory;
mod particles;
pub mod properties;
mod text;
pub mod values;
pub mod vfs;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

use diorama_core::Limits;
use diorama_scene::{
    Attribute, Blend, Effect, Fbo, ImageLayer, LayerKind, Node, Pass, ProgramId, Scene, Script,
    ScriptLibrary, ScriptTarget, ShaderProgram, Texture, TextureBinding, TextureId,
};
use serde_json::Value;

use crate::error::{Error, Result};
use crate::shader::{self, Decl, Qualifier};
use crate::tex::{Tex, TexFlags};
use crate::tex_decode::mip_to_rgba8;
pub use factory::{CreatedLayer, LayerFactory};
pub use properties::Properties;
use values::{boolean, floats, integer, unwrap_value, vec_n};
pub use vfs::Vfs;

/// Imports `<project_dir>/scene.json` (from `scene.pkg` or loose files).
/// `assets_dir` is `<WE install>/assets`, needed for built-in shaders/effects.
pub fn import(project_dir: &Path, assets_dir: Option<&Path>, limits: &Limits) -> Result<Scene> {
    import_with_choices(project_dir, assets_dir, limits, &BTreeMap::new())
}

/// Whether the scene in `project_dir` uses camera parallax (its layers
/// follow the cursor), before anyone's choices; `None` if it cannot be read.
pub fn uses_parallax(project_dir: &Path) -> Option<bool> {
    let vfs = Vfs::open(project_dir, None, &Limits::default()).ok()?;
    let json = read_scene_json(&vfs).ok()?;
    Some(boolean(json["general"].get("cameraparallax"), false))
}

/// [`import`] with the user's own choices (e.g. from WE's config,
/// [`crate::config::user_properties_from_file`]) over the project defaults.
pub fn import_with_choices(
    project_dir: &Path,
    assets_dir: Option<&Path>,
    limits: &Limits,
    choices: &BTreeMap<String, Value>,
) -> Result<Scene> {
    let vfs = Vfs::open(project_dir, assets_dir, limits)?;
    let properties = vfs
        .read_json("project.json")
        .map(|p| Properties::from_project(&p))
        .unwrap_or_default()
        .with_overrides(choices);
    import_with(&vfs, limits, &properties)
}

pub fn import_from(vfs: &Vfs, limits: &Limits) -> Result<Scene> {
    let properties = vfs
        .read_json("project.json")
        .map(|p| Properties::from_project(&p))
        .unwrap_or_default();
    import_with(vfs, limits, &properties)
}

/// The scene description: the `.json` file `project.json` names (some of
/// WE's own projects use `<name>.json`), else `scene.json`.
pub fn read_scene_json(vfs: &Vfs) -> Result<Value> {
    let named = vfs
        .read_json("project.json")
        .ok()
        .and_then(|p| p.get("file")?.as_str().map(str::to_owned))
        .filter(|f| f.to_ascii_lowercase().ends_with(".json"));
    match named {
        Some(file) => vfs
            .read_json(&file)
            .or_else(|_| vfs.read_json("scene.json")),
        None => vfs.read_json("scene.json"),
    }
}

/// Imports with explicit user-property values (see [`Properties`]).
pub fn import_with(vfs: &Vfs, limits: &Limits, properties: &Properties) -> Result<Scene> {
    let mut json = read_scene_json(vfs)?;
    properties.resolve(&mut json);
    // WE's per-wallpaper parallax switch: on enables the scene's parallax;
    // off only stops it following the cursor. Layers keep their depth spread
    // (capture 287 of 1537391845, switched off with the cursor far right:
    // the torch sits 0.6 × its distance from the centre further out, the
    // scene's amount, and has no cursor term).
    if let Some(on) = properties.0.get("cameraparallax").and_then(Value::as_bool)
        && let Some(general) = json.get_mut("general").and_then(Value::as_object_mut)
    {
        if on {
            general.insert("cameraparallax".into(), Value::Bool(true));
        } else {
            general.insert("cameraparallaxmouseinfluence".into(), Value::from(0.0));
        }
    }
    let mut importer = Importer::new(vfs, limits);
    importer.properties = properties.clone();
    importer.scene_header(&json);
    importer.scene.user_properties = user_properties_json(vfs, properties);
    importer.scene.scheme_color = properties
        .0
        .get("schemecolor")
        .map_or([0.0; 3], |v| vec_n(Some(v), [0.0; 3]));
    let objects: Vec<&Value> = json["objects"].as_array().into_iter().flatten().collect();
    let graph = SceneGraph::new(&objects);
    importer.scene.nodes = nodes(&objects);
    importer.camera_object(&objects);
    // Lights first: lit shaders are generated for the scene's light count.
    for (node, object) in objects.iter().enumerate() {
        importer.light(object, node, &graph);
    }
    importer.engine.point_lights = importer.scene.point_lights.len();
    importer.engine.tube_lights = importer.scene.tube_lights.len();
    for (node, object) in objects.into_iter().enumerate() {
        importer.object(object, node, &graph);
    }
    for (key, value) in json["general"].as_object().into_iter().flatten() {
        importer.script(value, None, ScriptTarget::Other(format!("general.{key}")));
    }
    if !importer.scene.scripts.is_empty() || !importer.scene.animations.is_empty() {
        importer.scene.script_library = Some(script_library(vfs));
    }
    if let Err(e) = importer.bloom(&json["general"]) {
        importer.skip(format!("bloom: {e}"));
    }
    // Perspective scenes place every layer in 3D.
    if importer.scene.camera.is_some() {
        let scene = &mut importer.scene;
        for layer in &mut scene.layers {
            if let Some(node) = layer.node {
                layer.world = Some(diorama_scene::mat4_mul(
                    diorama_scene::affine_mat4(layer.local),
                    diorama_scene::node_world_mat4(&scene.nodes, node),
                ));
            }
        }
    }
    Ok(importer.scene)
}

/// Object hierarchy: children store origin/scale/angles relative to `parent`.
struct SceneGraph {
    /// id → (local transform, own visibility, parent id).
    nodes: HashMap<i64, ([f32; 6], bool, Option<i64>)>,
}

impl SceneGraph {
    fn new(objects: &[&Value]) -> Self {
        let nodes = objects
            .iter()
            .filter_map(|o| {
                let id = integer(o.get("id"))?;
                Some((
                    id,
                    (
                        local_transform(o),
                        boolean(o.get("visible"), true),
                        integer(o.get("parent")),
                    ),
                ))
            })
            .collect();
        Self { nodes }
    }

    /// Parent ids from the nearest up (bounded against cycles).
    fn ancestors(&self, object: &Value) -> Vec<i64> {
        let mut out = Vec::new();
        let mut parent = integer(object.get("parent"));
        while let Some(id) = parent {
            if out.len() >= 64 || out.contains(&id) {
                break;
            }
            out.push(id);
            parent = self.nodes.get(&id).and_then(|n| n.2);
        }
        out
    }

    /// World transform and effective visibility (hidden parents hide children).
    fn world(&self, object: &Value) -> ([f32; 6], bool) {
        let mut transform = local_transform(object);
        let mut visible = boolean(object.get("visible"), true);
        let mut parent = integer(object.get("parent"));
        // Depth cap guards against cycles in malformed content.
        for _ in 0..64 {
            let Some((local, vis, next)) = parent.and_then(|p| self.nodes.get(&p)) else {
                break;
            };
            transform = diorama_scene::compose(*local, transform);
            visible &= vis;
            parent = *next;
        }
        (transform, visible)
    }
}

/// Origin · rotation(z) · scale. Rotations of π about x/y (mirroring in an
/// orthographic view) fold into the scale; angles are radians.
fn local_transform(object: &Value) -> [f32; 6] {
    let origin = vec_n(object.get("origin"), [0.0; 3]);
    let scale = vec_n(object.get("scale"), [1.0; 3]);
    let angles = vec_n(object.get("angles"), [0.0; 3]);
    diorama_scene::affine(
        [origin[0], origin[1]],
        angles[2],
        [scale[0] * angles[1].cos(), scale[1] * angles[0].cos()],
    )
}

/// One node per object, in object order; parents resolved by id.
fn nodes(objects: &[&Value]) -> Vec<Node> {
    let index: HashMap<i64, usize> = objects
        .iter()
        .enumerate()
        .filter_map(|(i, o)| Some((integer(o.get("id"))?, i)))
        .collect();
    objects
        .iter()
        .map(|o| Node {
            name: o["name"].as_str().unwrap_or("").to_owned(),
            id: integer(o.get("id")).unwrap_or(-1),
            parent: integer(o.get("parent")).and_then(|p| index.get(&p).copied()),
            origin: vec_n(o.get("origin"), [0.0; 3]),
            scale: vec_n(o.get("scale"), [1.0; 3]),
            angles: vec_n(o.get("angles"), [0.0; 3]),
            visible: boolean(o.get("visible"), true),
        })
        .collect()
}

/// WE's helper JavaScript from the install (`assets/scripts`): global classes
/// and the modules scripts import by name.
fn script_library(vfs: &Vfs) -> ScriptLibrary {
    ScriptLibrary {
        classes: vfs
            .read_string("scripts/jsclasses/baseclasses.js")
            .unwrap_or_default(),
        modules: [
            ("WEMath", "wemath"),
            ("WEVector", "wevector"),
            ("WEColor", "wecolor"),
        ]
        .into_iter()
        .filter_map(|(name, file)| {
            let source = vfs.read_string(&format!("scripts/jsmodules/{file}.js"))?;
            Some((name.to_owned(), source))
        })
        .collect(),
    }
}

/// `{"name": {"type", "value"}}` for `engine.userProperties`: the project's
/// property types with the values in effect (defaults or the user's choices).
fn user_properties_json(vfs: &Vfs, properties: &Properties) -> String {
    let project = vfs.read_json("project.json").unwrap_or(Value::Null);
    let declared = project["general"]["properties"].as_object();
    let mut out = serde_json::Map::new();
    for (name, value) in &properties.0 {
        let kind = declared
            .and_then(|d| d.get(name))
            .and_then(|p| p["type"].as_str())
            .unwrap_or("");
        out.insert(
            name.clone(),
            serde_json::json!({"type": kind, "value": value}),
        );
    }
    Value::Object(out).to_string()
}

struct Importer<'a> {
    vfs: &'a Vfs,
    limits: &'a Limits,
    scene: Scene,
    /// Texture name → id (failed loads cached as `None`).
    textures: HashMap<String, Option<TextureId>>,
    /// (shader, combos) → program.
    programs: HashMap<(String, BTreeMap<String, i64>), ProgramId>,
    /// Uniform declarations (with annotations) of each program, both stages.
    program_uniforms: HashMap<ProgramId, Vec<Decl>>,
    engine: shader::EngineContext,
    /// `general.zoom`.
    zoom: f32,
    /// Object id → layer index of composition layers (groups for children).
    groups: HashMap<i64, usize>,
    /// Fonts by scene name (`None` = not loadable).
    fonts: HashMap<String, Option<usize>>,
    /// WE format id (`FORMAT_*` in common_fragment.h) of loaded textures
    /// that shaders must convert (`TEX<n>FORMAT` combos).
    texture_formats: HashMap<TextureId, i64>,
    /// Textures whose mip chain Diorama generated (the TEX stores one level).
    generated_mips: HashSet<TextureId>,
    /// Values of the user properties (materials bind some through `usershadervalues`).
    properties: Properties,
}

/// A synthetic pass of an engine post-processing chain (bloom).
struct PostStep<'a> {
    shader: &'a str,
    blend: Blend,
    combos: &'a [(&'a str, i64)],
    /// Texture slots in order: `previous` or an FBO name.
    inputs: &'a [&'a str],
    /// FBO to write, or `None` for the layer's next ping-pong target.
    target: Option<&'a str>,
    /// Material constants, looked up by annotation key.
    constants: &'a serde_json::Map<String, Value>,
    /// Engine uniforms set directly by name.
    engine: Vec<(&'a str, Vec<f32>)>,
}

fn fbo(name: &str, scale_div: u32) -> Fbo {
    Fbo {
        name: name.to_owned(),
        scale_div,
    }
}

/// One material pass after applying scene-level overrides.
struct PassSpec<'v> {
    shader: String,
    blend: Blend,
    combos: BTreeMap<String, i64>,
    /// Slot → texture name (asset or `_rt_*`).
    textures: BTreeMap<u32, String>,
    /// Constant lookups in priority order.
    constants: Vec<&'v serde_json::Map<String, Value>>,
}

impl<'a> Importer<'a> {
    fn new(vfs: &'a Vfs, limits: &'a Limits) -> Self {
        Self {
            vfs,
            limits,
            scene: Scene::default(),
            textures: HashMap::new(),
            programs: HashMap::new(),
            program_uniforms: HashMap::new(),
            engine: shader::EngineContext::default(),
            zoom: 1.0,
            groups: HashMap::new(),
            fonts: HashMap::new(),
            texture_formats: HashMap::new(),
            generated_mips: HashSet::new(),
            properties: Properties::default(),
        }
    }

    /// A material, with the values of user properties its passes bind
    /// through `usershadervalues` (`{"schemecolor": "color1"}`: property →
    /// shader alias) written into their `constantshadervalues`.
    fn read_material(&self, path: &str) -> Result<Value> {
        let mut material = self.vfs.read_json(path)?;
        bind_user_shader_values(&mut material, &self.properties);
        Ok(material)
    }
}

/// See [`Importer::read_material`].
fn bind_user_shader_values(material: &mut Value, properties: &Properties) {
    for pass in material["passes"].as_array_mut().into_iter().flatten() {
        let Some(bindings) = pass["usershadervalues"].as_object().cloned() else {
            continue;
        };
        for (property, alias) in bindings {
            let (Some(alias), Some(value)) = (alias.as_str(), properties.0.get(&property)) else {
                continue;
            };
            if !pass["constantshadervalues"].is_object() {
                pass["constantshadervalues"] = Value::Object(serde_json::Map::new());
            }
            pass["constantshadervalues"][alias] = value.clone();
        }
    }
}

impl Importer<'_> {
    fn scene_header(&mut self, json: &Value) {
        let general = &json["general"];
        let ortho = &general["orthogonalprojection"];
        self.scene.width = integer(ortho.get("width"))
            .and_then(|w| u32::try_from(w).ok())
            .unwrap_or(1920);
        self.scene.height = integer(ortho.get("height"))
            .and_then(|h| u32::try_from(h).ok())
            .unwrap_or(1080);
        let [r, g, b] = vec_n(general.get("clearcolor"), [0.0, 0.0, 0.0]);
        self.scene.clear_color = [r, g, b, 1.0];
        self.scene.ambient_color = vec_n(general.get("ambientcolor"), [0.2; 3]);
        self.scene.skylight_color = vec_n(general.get("skylightcolor"), [0.3; 3]);
        self.zoom = general
            .get("zoom")
            .and_then(floats)
            .and_then(|z| z.first().copied())
            .filter(|z| *z > 0.01)
            .unwrap_or(1.0);
        self.scene.zoom = Some(self.zoom).filter(|z| (*z - 1.0).abs() > 1e-6);
        // Without an orthographic projection the scene is 3D: a perspective
        // camera (WE's `camera` block, or a camera object; see camera_object).
        if ortho.is_null() {
            let num = |k: &str, d: f32| {
                general
                    .get(k)
                    .and_then(floats)
                    .and_then(|v| v.first().copied())
                    .unwrap_or(d)
            };
            let camera = &json["camera"];
            self.scene.camera = Some(diorama_scene::Camera {
                node: None,
                eye: vec_n(camera.get("eye"), [0.0, 0.0, 1.0]),
                center: vec_n(camera.get("center"), [0.0; 3]),
                up: vec_n(camera.get("up"), [0.0, 1.0, 0.0]),
                fov: num("fov", 50.0),
                near: num("nearz", 0.01),
                far: num("farz", 10000.0),
            });
            // `camera.paths`: files of shots the camera flies through.
            for file in camera["paths"].as_array().into_iter().flatten() {
                let Some(path) = file.as_str() else { continue };
                let Ok(json) = self.vfs.read_json(path) else {
                    self.skip(format!("camera path {path}"));
                    continue;
                };
                for shot in json["paths"].as_array().into_iter().flatten() {
                    let keys = shot["transforms"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|k| diorama_scene::CameraKey {
                            time: k
                                .get("timestamp")
                                .and_then(floats)
                                .and_then(|v| v.first().copied())
                                .unwrap_or(0.0),
                            eye: vec_n(k.get("eye"), [0.0, 0.0, 1.0]),
                            center: vec_n(k.get("center"), [0.0; 3]),
                            up: vec_n(k.get("up"), [0.0, 1.0, 0.0]),
                        })
                        .collect::<Vec<_>>();
                    let duration = shot
                        .get("duration")
                        .and_then(floats)
                        .and_then(|v| v.first().copied())
                        .unwrap_or(0.0);
                    if !keys.is_empty() && duration > 0.0 {
                        self.scene
                            .camera_paths
                            .push(diorama_scene::CameraShot { duration, keys });
                    }
                }
            }
        }
        if boolean(general.get("cameraparallax"), false) {
            let num = |k: &str, d: f32| {
                general
                    .get(k)
                    .and_then(floats)
                    .and_then(|v| v.first().copied())
                    .unwrap_or(d)
            };
            let amount = num("cameraparallaxamount", 0.5);
            self.scene.parallax = Some(diorama_scene::Parallax {
                amount,
                spread: amount,
                mouse_influence: num("cameraparallaxmouseinfluence", 0.5),
                delay: num("cameraparallaxdelay", 0.1).max(0.0),
            });
        }
        // Shake only showed up in captures of scenes that also enable camera
        // parallax (2176097362 has shake on, parallax off, and no motion).
        if boolean(general.get("camerashake"), false) && self.scene.parallax.is_some() {
            let num = |k: &str, d: f32| {
                general
                    .get(k)
                    .and_then(floats)
                    .and_then(|v| v.first().copied())
                    .unwrap_or(d)
            };
            self.scene.shake = Some(diorama_scene::Shake {
                amplitude: num("camerashakeamplitude", 0.5),
                speed: num("camerashakespeed", 3.0),
                roughness: num("camerashakeroughness", 1.0),
            });
        }
    }

    /// A camera object (`"camera": "default"`) views a perspective scene
    /// from its own placement (capture of 3509243656: eye = its origin).
    fn camera_object(&mut self, objects: &[&Value]) {
        let Some(camera) = &mut self.scene.camera else {
            return;
        };
        let found = objects.iter().enumerate().find(|(_, o)| {
            o.get("camera").is_some_and(|c| !c.is_null()) && boolean(o.get("visible"), true)
        });
        if let Some((node, object)) = found {
            camera.node = Some(node);
            if let Some(fov) = object
                .get("fov")
                .and_then(floats)
                .and_then(|v| v.first().copied())
            {
                camera.fov = fov;
            }
        }
    }

    /// A static 3D model object: its mesh drawn with its material.
    fn model_layer(
        &mut self,
        object: &Value,
        name: &str,
        node: usize,
        graph: &SceneGraph,
    ) -> Result<()> {
        let path = object["model"]
            .as_str()
            .ok_or_else(|| unsupported("model without a file", name))?;
        if self.scene.camera.is_none() {
            return Err(unsupported("model in an orthographic scene", path));
        }
        let bytes = self
            .vfs
            .read(path)
            .ok_or_else(|| unsupported("missing model", path))?;
        let mesh = crate::mdl::MdlMesh::parse(&bytes)?;
        // Older objects pick one of several materials per submesh.
        let skin = integer(object.get("skin"))
            .and_then(|s| usize::try_from(s).ok())
            .unwrap_or(0);
        let (transform, visible) = graph.world(object);
        let [r, g, b] = vec_n(object.get("color"), [1.0; 3]);
        let alpha = object
            .get("alpha")
            .and_then(floats)
            .and_then(|a| a.first().copied())
            .unwrap_or(1.0);
        let many = mesh.submeshes.len() > 1;
        for (i, sub) in mesh.submeshes.into_iter().enumerate() {
            let material = self.read_material(sub.material(skin))?;
            let raster = &material["passes"][0];
            let mut object_constants = serde_json::Map::new();
            if let Some(v) = object.get("brightness") {
                object_constants.insert("brightness".to_owned(), unwrap_value(v).clone());
            }
            // An instanced model's object carries its material instance
            // (textures, combos, constants), e.g. 3415190399's dock icons.
            let instance = object.get("instance").filter(|i| i.is_object());
            let mut spec = self.pass_spec(&material, instance)?;
            spec.constants.push(&object_constants);
            let blend = spec.blend;
            let albedo = self.pass(&spec, None)?;
            let model = diorama_scene::Model {
                vertices: sub
                    .vertices
                    .iter()
                    .map(|v| diorama_scene::ModelVertex {
                        position: v.position,
                        normal: v.normal,
                        tangent: v.tangent,
                        uv: v.uv,
                        uv2: v.uv2,
                    })
                    .collect(),
                indices: sub.indices,
                cull: match raster["cullmode"].as_str() {
                    Some("nocull") => diorama_scene::Cull::None,
                    _ => diorama_scene::Cull::Back,
                },
                depth_test: raster["depthtest"].as_str() != Some("disabled"),
                // Blended passes never write depth, whatever the material
                // says (captures of Neon Sunset and Audiophile: only opaque
                // draws write; the translucent sun would hide the mountains).
                depth_write: raster["depthwrite"].as_str() != Some("disabled")
                    && blend == diorama_scene::Blend::Opaque,
                reflected: object["reflected"].as_bool() == Some(true),
            };
            self.scene.layers.push(ImageLayer {
                name: if many {
                    format!("{name}/{i}")
                } else {
                    name.to_owned()
                },
                size: [1, 1],
                node: Some(node),
                local: diorama_scene::IDENTITY_AFFINE,
                text: None,
                particles: None,
                puppet: None,
                model: Some(std::sync::Arc::new(model)),
                world: None,
                transform,
                visible,
                kind: LayerKind::Image,
                group: None,
                parallax_depth: [0.0, 0.0],
                color: [r, g, b, alpha],
                blend,
                albedo,
                mesh: None,
                copy_background: false,
                composite: None,
                effects: Vec::new(),
            });
        }
        Ok(())
    }

    fn skip(&mut self, what: String) {
        if !self.scene.skipped.contains(&what) {
            self.scene.skipped.push(what);
        }
    }

    /// `general.bloom`: WE's bloom after all layers, built as a fullscreen
    /// layer whose effect passes run WE's own `assets/shaders` programs.
    fn bloom(&mut self, general: &Value) -> Result<()> {
        if !boolean(general.get("bloom"), false) {
            return Ok(());
        }
        let (fbos, passes) = if boolean(general.get("hdr"), false) {
            self.scene.hdr = true;
            self.hdr_bloom_passes(general)?
        } else {
            self.ldr_bloom_passes(general)?
        };
        self.push_post_layer("bloom", fbos, passes)
    }

    /// LDR bloom (captures 285/597): frame → ¼ thresholded downsample → ⅛
    /// vertical blur → ⅛ horizontal blur → combine (frame + bloom).
    fn ldr_bloom_passes(&mut self, general: &Value) -> Result<(Vec<Fbo>, Vec<Pass>)> {
        let mut constants = serde_json::Map::new();
        for key in ["bloomstrength", "bloomthreshold", "bloomtint"] {
            if let Some(v) = general.get(key).filter(|v| !v.is_null()) {
                constants.insert(key.to_owned(), unwrap_value(v).clone());
            }
        }
        // Every pass samples with frame-buffer texel offsets.
        let texel = self.texel();
        let fbos = vec![
            fbo("_rt_Bloom4", 4),
            fbo("_rt_Bloom8a", 8),
            fbo("_rt_Bloom8b", 8),
        ];
        let steps: [(&str, &[&str], Option<&str>); 4] = [
            (
                "downsample_quarter_bloom",
                &["previous"],
                Some("_rt_Bloom4"),
            ),
            (
                "downsample_eighth_blur_v",
                &["_rt_Bloom4"],
                Some("_rt_Bloom8a"),
            ),
            ("blur_h_bloom", &["_rt_Bloom8a"], Some("_rt_Bloom8b")),
            ("combine", &["previous", "_rt_Bloom8b"], None),
        ];
        let mut passes = Vec::new();
        for (shader, inputs, target) in steps {
            let step = PostStep {
                shader,
                blend: Blend::Opaque,
                combos: &[],
                inputs,
                target,
                constants: &constants,
                engine: vec![("g_TexelSize", texel.to_vec())],
            };
            passes.push(self.post_pass(&step, &fbos)?);
        }
        Ok((fbos, passes))
    }

    /// HDR bloom (capture of 2468489223, all targets RGBA16F): soft-knee
    /// threshold into ½ size, `bloomhdriterations` halvings, additive
    /// upsampling scaled by `bloomhdrscatter`, then `combine_hdr`.
    fn hdr_bloom_passes(&mut self, general: &Value) -> Result<(Vec<Fbo>, Vec<Pass>)> {
        let num = |k: &str, d: f32| {
            general
                .get(k)
                .and_then(floats)
                .and_then(|v| v.first().copied())
                .unwrap_or(d)
        };
        let levels = (num("bloomhdriterations", 8.0).round() as u32).clamp(1, 8);
        let threshold = num("bloomhdrthreshold", 1.0);
        let knee = threshold * num("bloomhdrfeather", 0.1);
        // Measured: strength 1 / scatter φ / 8 iterations → 0.052608 in the
        // shader. The engine's normalisation is not known; keep the ratio.
        const STRENGTH_SCALE: f32 = 0.052_608;
        let mut constants = serde_json::Map::new();
        constants.insert(
            "bloomstrength".into(),
            serde_json::json!(num("bloomhdrstrength", 2.0) * STRENGTH_SCALE),
        );
        constants.insert(
            "blend".into(),
            serde_json::json!([
                threshold,
                threshold - knee,
                2.0 * knee,
                0.25 / (knee + 0.00001)
            ]),
        );
        constants.insert(
            "scatter".into(),
            serde_json::json!(num("bloomhdrscatter", 1.0)),
        );
        if let Some(v) = general.get("bloomtint").filter(|v| !v.is_null()) {
            constants.insert("bloomtint".into(), unwrap_value(v).clone());
        }

        let names: Vec<String> = (1..=levels).map(|k| format!("_rt_Bloom{k}")).collect();
        let fbos: Vec<Fbo> = (1..=levels)
            .map(|k| fbo(&names[k as usize - 1], 1 << k))
            .collect();
        // g_RenderVar0 = ±texel of the level a pass reads (down) or writes (up).
        let texel = self.texel();
        let render_var = |level: u32| {
            let s = (1u32 << level) as f32;
            vec![texel[0] * s, texel[1] * s, -texel[0] * s, -texel[1] * s]
        };
        let mut passes = Vec::new();
        for k in 1..=levels {
            let input = if k == 1 {
                "previous"
            } else {
                names[k as usize - 2].as_str()
            };
            let bloom: &[(&str, i64)] = if k == 1 { &[("BLOOM", 1)] } else { &[] };
            passes.push(self.post_pass(
                &PostStep {
                    shader: "hdr_downsample",
                    blend: Blend::Opaque,
                    combos: bloom,
                    inputs: &[input],
                    target: Some(&names[k as usize - 1]),
                    constants: &constants,
                    engine: vec![("g_RenderVar0", render_var(k - 1))],
                },
                &fbos,
            )?);
        }
        for k in (1..levels).rev() {
            passes.push(self.post_pass(
                &PostStep {
                    shader: "hdr_downsample",
                    blend: Blend::Additive,
                    combos: &[("UPSAMPLE", 1)],
                    inputs: &[&names[k as usize]],
                    target: Some(&names[k as usize - 1]),
                    constants: &constants,
                    engine: vec![("g_RenderVar0", render_var(k))],
                },
                &fbos,
            )?);
        }
        // LINEAR keeps the result in gamma space: Diorama presents gamma-encoded
        // RGBA8 rather than WE's linear FP16 HDR swapchain.
        passes.push(self.post_pass(
            &PostStep {
                shader: "combine_hdr",
                blend: Blend::Opaque,
                combos: &[("LINEAR", 1)],
                inputs: &["previous", &names[0]],
                target: None,
                constants: &constants,
                engine: vec![
                    ("g_TexelSize", texel.to_vec()),
                    ("g_RenderVar0", vec![1.0, 1.0, 0.0, 0.0]),
                ],
            },
            &fbos,
        )?);
        Ok((fbos, passes))
    }

    fn texel(&self) -> [f32; 2] {
        [
            1.0 / self.scene.width.max(1) as f32,
            1.0 / self.scene.height.max(1) as f32,
        ]
    }

    /// One synthetic pass of a post-processing chain.
    fn post_pass(&mut self, step: &PostStep<'_>, fbos: &[Fbo]) -> Result<Pass> {
        let spec = PassSpec {
            shader: step.shader.to_owned(),
            blend: step.blend,
            combos: step
                .combos
                .iter()
                .map(|(k, v)| ((*k).to_owned(), *v))
                .collect(),
            textures: BTreeMap::new(),
            constants: vec![step.constants],
        };
        let mut pass = self.pass(&spec, Some(fbos))?;
        for (slot, input) in (0u32..).zip(step.inputs.iter()) {
            pass.textures.insert(slot, self.rt_binding(input, fbos));
        }
        for (name, value) in &step.engine {
            pass.constants.insert((*name).to_owned(), value.clone());
        }
        pass.target = step.target.map(str::to_owned);
        Ok(pass)
    }

    /// Appends a fullscreen layer that copies the frame and runs `passes`.
    fn push_post_layer(&mut self, name: &str, fbos: Vec<Fbo>, passes: Vec<Pass>) -> Result<()> {
        let passthrough = PassSpec {
            shader: "passthrough".into(),
            blend: Blend::Opaque,
            combos: BTreeMap::new(),
            textures: BTreeMap::from([(0, "_rt_FullFrameBuffer".to_owned())]),
            constants: Vec::new(),
        };
        let albedo = self.pass(&passthrough, None)?;
        let centre = [
            self.scene.width as f32 / 2.0,
            self.scene.height as f32 / 2.0,
        ];
        self.scene.layers.push(ImageLayer {
            name: name.into(),
            size: [self.scene.width, self.scene.height],
            node: None,
            local: diorama_scene::affine(centre, 0.0, [1.0, 1.0]),
            text: None,
            particles: None,
            puppet: None,
            model: None,
            world: None,
            transform: diorama_scene::affine(centre, 0.0, [1.0, 1.0]),
            visible: true,
            parallax_depth: [0.0, 0.0],
            group: None,
            kind: LayerKind::Fullscreen,
            color: [1.0; 4],
            blend: Blend::Opaque,
            albedo,
            mesh: None,
            copy_background: false,
            composite: None,
            effects: vec![Effect {
                name: name.into(),
                visible: true,
                fbos,
                passes,
            }],
        });
        Ok(())
    }

    /// Nearest ancestor that is a composition layer: WE renders children of
    /// a composition layer into it (capture of 3343525585).
    fn group_of(&self, object: &Value, graph: &SceneGraph) -> Option<usize> {
        graph
            .ancestors(object)
            .into_iter()
            .find_map(|id| self.groups.get(&id).copied())
    }

    fn light(&mut self, object: &Value, node: usize, graph: &SceneGraph) {
        let Some(kind) = object.get("light").and_then(Value::as_str) else {
            return;
        };
        let (transform, visible) = graph.world(object);
        if !visible {
            return;
        }
        let number = |key: &str, default: f32| {
            object
                .get(key)
                .and_then(floats)
                .and_then(|v| v.first().copied())
                .unwrap_or(default)
        };
        let z = vec_n(object.get("origin"), [0.0; 3])[2];
        let color = vec_n(object.get("color"), [1.0; 3]);
        // A scripted intensity starts at the script's stored value.
        let intensity = object
            .get("intensity")
            .map(unwrap_value)
            .and_then(floats)
            .and_then(|v| v.first().copied())
            .unwrap_or(1.0);
        let origin = [transform[4], transform[5], z];
        let (radius, exponent) = (number("radius", 1000.0), number("exponent", 1.0));
        match kind {
            // `point`: the same light in older scenes (WE's own Arsenal, Demon Core).
            "lpoint" | "point" => {
                let index = self.scene.point_lights.len();
                self.scene.point_lights.push(diorama_scene::PointLight {
                    origin,
                    color,
                    intensity,
                    radius,
                    exponent,
                });
                // Audio-driven lights (3195058405: bass → intensity 1–2).
                if let Some(value) = object
                    .get("intensity")
                    .filter(|v| v.get("script").is_some())
                {
                    self.script(value, Some(node), ScriptTarget::LightIntensity(index));
                }
            }
            // The segment runs from the origin to `controlpoint` in the
            // light's own frame (turned by its angles): capture of
            // 3323674297, B − A = R(0.02433)·(2098.68, 148.25) = (2094.46,
            // 199.27) exactly.
            "ltube" => {
                let [cx, cy, cz] = vec_n(object.get("controlpoint"), [0.0; 3]);
                let t = transform;
                self.scene.tube_lights.push(diorama_scene::TubeLight {
                    a: origin,
                    b: [
                        t[0] * cx + t[2] * cy + t[4],
                        t[1] * cx + t[3] * cy + t[5],
                        z + cz,
                    ],
                    color: color.map(|c| c * intensity),
                    radius,
                    exponent,
                });
            }
            other => self.skip(format!("{other} lights")),
        }
    }

    fn object(&mut self, object: &Value, node: usize, graph: &SceneGraph) {
        let name = object["name"].as_str().unwrap_or("").to_owned();
        let layers_before = self.scene.layers.len();
        let kind = ["particle", "text", "model", "sound"]
            .into_iter()
            .find(|k| object.get(*k).is_some_and(|v| !v.is_null()));
        match (object.get("image").and_then(Value::as_str), kind) {
            (Some(model), _) => {
                if let Err(e) = self.image_layer(object, model, &name, node, graph) {
                    self.skip(format!("image layer {name:?}: {e}"));
                }
            }
            (None, Some("text")) => {
                if let Err(e) = self.text_layer(object, &name, node, graph) {
                    self.skip(format!("text layer {name:?}: {e}"));
                }
            }
            (None, Some("particle")) => {
                if let Err(e) = self.particle_layer(object, &name, node, graph) {
                    self.skip(format!("particle system {name:?}: {e}"));
                }
            }
            (None, Some("sound")) => self.sound(object, &name, node, graph),
            (None, Some("model")) => {
                if let Err(e) = self.model_layer(object, &name, node, graph) {
                    self.skip(format!("model {name:?}: {e}"));
                }
            }
            (None, Some(kind)) => self.skip(format!("{kind} objects")),
            (None, None) => {}
        }
        // The object's own layer, if it made one (fullscreen layers have no
        // node but still own their effects' scripted constants).
        let layer = (self.scene.layers.len() > layers_before).then(|| self.scene.layers.len() - 1);
        for (key, value) in object.as_object().into_iter().flatten() {
            let target = match (key.as_str(), layer) {
                ("origin", _) => ScriptTarget::Origin(node),
                ("scale", _) => ScriptTarget::Scale(node),
                ("angles", _) => ScriptTarget::Angles(node),
                ("visible", _) => ScriptTarget::Visible(node),
                ("alpha", Some(l)) => ScriptTarget::Alpha(l),
                ("color", Some(l)) => ScriptTarget::Color(l),
                ("text", Some(l)) => ScriptTarget::Text(l),
                _ => ScriptTarget::Other(key.clone()),
            };
            self.script(value, Some(node), target);
        }
        if let Some(l) = layer {
            self.effect_scripts(object, node, l);
        }
    }

    fn sound(&mut self, object: &Value, name: &str, node: usize, graph: &SceneGraph) {
        let mut tracks: Vec<(String, std::sync::Arc<[u8]>)> = Vec::new();
        for path in object["sound"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            match self.vfs.read(path) {
                Some(bytes) if bytes.len() as u64 <= self.limits.max_decompressed_bytes => {
                    let file = path.rsplit('/').next().unwrap_or(path).to_owned();
                    tracks.push((file, bytes.into()));
                }
                _ => self.skip(format!("sound file {path:?}")),
            }
        }
        if tracks.is_empty() {
            return;
        }
        let number = |key: &str, default: f32| {
            object
                .get(key)
                .and_then(floats)
                .and_then(|v| v.first().copied())
                .unwrap_or(default)
        };
        let mode = match object["playbackmode"].as_str() {
            Some("random") => diorama_scene::SoundMode::Random {
                min_gap: number("mintime", 1.0),
                max_gap: number("maxtime", 5.0),
            },
            Some("single") => diorama_scene::SoundMode::Once,
            _ => diorama_scene::SoundMode::Loop,
        };
        let (_, visible) = graph.world(object);
        self.scene.sounds.push(diorama_scene::Sound {
            name: name.to_owned(),
            node: Some(node),
            tracks,
            volume: number("volume", 1.0).clamp(0.0, 1.0),
            mode,
            start_silent: boolean(object.get("startsilent"), false) || !visible,
        });
    }

    /// Records `value` if it is scripted (`{"script": …, "value": …}`) or
    /// keyframe-animated (`{"animation": …, "value": …}`).
    fn script(&mut self, value: &Value, node: Option<usize>, target: ScriptTarget) {
        if let Some(animation) = value.get("animation").filter(|a| a.is_object()) {
            self.scene.animations.push(diorama_scene::Animation {
                node,
                target: target.clone(),
                keyframes: animation.to_string(),
                initial: unwrap_value(value).to_string(),
            });
        }
        let Some(source) = value.get("script").and_then(Value::as_str) else {
            return;
        };
        if source.len() > self.limits.max_script_len as usize {
            self.skip("script larger than the script limit".into());
            return;
        }
        let properties: serde_json::Map<String, Value> = value["scriptproperties"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, v)| (k.clone(), unwrap_value(v).clone()))
            .collect();
        self.scene.scripts.push(Script {
            source: source.to_owned(),
            node,
            target,
            initial: unwrap_value(value).to_string(),
            properties: Value::Object(properties).to_string(),
            name: String::new(),
        });
    }

    /// Scripted effect visibility and effect constants of `layer`'s effects
    /// (imported in object order, so effect `i` of the JSON is effect `i`).
    fn effect_scripts(&mut self, object: &Value, node: usize, layer: usize) {
        let effects = object["effects"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        for (e, effect) in effects.iter().enumerate() {
            let Some(imported) = self.scene.layers[layer].effects.get(e) else {
                break;
            };
            let programs: Vec<ProgramId> = imported.passes.iter().map(|p| p.program).collect();
            if let Some(v) = effect.get("visible") {
                self.script(
                    v,
                    Some(node),
                    ScriptTarget::EffectVisible { layer, effect: e },
                );
            }
            for (p, pass) in effect["passes"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                for (key, value) in pass["constantshadervalues"]
                    .as_object()
                    .into_iter()
                    .flatten()
                {
                    if value.get("script").is_none() && value.get("animation").is_none() {
                        continue;
                    }
                    let target = match programs.get(p).and_then(|&id| self.uniform_for(id, key)) {
                        Some(uniform) => ScriptTarget::Constant {
                            layer,
                            effect: e,
                            pass: p,
                            uniform,
                        },
                        None => ScriptTarget::Other(format!("constant {key}")),
                    };
                    self.script(value, Some(node), target);
                }
            }
        }
    }

    /// The uniform a material constant key (`constantshadervalues`) sets.
    fn uniform_for(&self, program: ProgramId, key: &str) -> Option<String> {
        self.program_uniforms.get(&program)?.iter().find_map(|d| {
            let k = d.annotation.as_ref()?["material"].as_str()?;
            k.eq_ignore_ascii_case(key).then(|| d.name.clone())
        })
    }

    /// Imports the object's effects in order; a failed effect becomes an
    /// empty hidden one so indices keep matching the scene JSON.
    fn attach_effects(&mut self, object: &Value, layer: &mut ImageLayer) {
        for effect in object["effects"].as_array().into_iter().flatten() {
            let file = effect["file"].as_str().unwrap_or("");
            let visible = boolean(effect.get("visible"), true);
            match self.effect(file, effect) {
                Ok(mut e) => {
                    e.visible = visible;
                    layer.effects.push(e);
                }
                Err(e) => {
                    self.skip(format!("effect {file}: {e}"));
                    layer.effects.push(Effect {
                        name: file.to_owned(),
                        visible: false,
                        fbos: Vec::new(),
                        passes: Vec::new(),
                    });
                }
            }
        }
    }

    fn image_layer(
        &mut self,
        object: &Value,
        model_path: &str,
        name: &str,
        node: usize,
        graph: &SceneGraph,
    ) -> Result<()> {
        let model = self.vfs.read_json(model_path)?;
        // Fullscreen (post-processing) layers cover the scene and start from what is below.
        let fullscreen = boolean(model.get("fullscreen"), false);
        let passthrough = boolean(model.get("passthrough"), false);
        let material_path = model["material"]
            .as_str()
            .ok_or_else(|| unsupported("model without material", model_path))?;
        let material = self.read_material(material_path)?;

        // Object-level values the albedo material reads by key.
        let mut object_constants = serde_json::Map::new();
        if let Some(v) = object.get("brightness") {
            object_constants.insert("brightness".to_owned(), unwrap_value(v).clone());
        }
        // An instanced model's object carries its material instance
        // (textures, combos, constants), e.g. 3415190399's dock icons.
        let instance = object.get("instance").filter(|i| i.is_object());
        let mut spec = self.pass_spec(&material, instance)?;
        spec.constants.push(&object_constants);
        // Lit layers rendered into their own target light themselves with
        // the scene placement (g_AltModelMatrix) instead of the target MVP.
        let has_effects = object["effects"]
            .as_array()
            .is_some_and(|e| e.iter().any(|e| boolean(e.get("visible"), true)));
        if has_effects && !fullscreen {
            spec.combos.insert("PRELIGHTING".to_owned(), 1);
        }
        // colorBlendMode N = BLENDMODE combo N: the albedo shader blends with
        // _rt_FullFrameBuffer at its screen position, which is only the scene
        // position when the layer draws straight into the scene.
        let blend_mode = integer(object.get("colorBlendMode")).unwrap_or(0);
        if blend_mode != 0 && !has_effects {
            spec.combos.insert("BLENDMODE".to_owned(), blend_mode);
        }
        let composite_blend = spec.blend;
        let albedo = self.pass(&spec, None)?;

        // The model's own size (Deep Space's flow layer is 1920×1080 while
        // its first texture, a flow mask, is 480×270).
        let model_size = integer(model.get("width")).zip(integer(model.get("height")));
        let size = match (object.get("size").and_then(floats), model_size) {
            _ if fullscreen => [self.scene.width, self.scene.height],
            (Some(s), _) if s.len() >= 2 => [s[0].max(1.0) as u32, s[1].max(1.0) as u32],
            (_, Some((w, h))) => [w.max(1) as u32, h.max(1) as u32],
            _ => match albedo.textures.get(&0) {
                Some(TextureBinding::Asset(id)) => {
                    let t = &self.scene.textures[id.0];
                    // A sprite sheet's layer is one frame big (Dino Run's
                    // coin: 16×16 frames on a 256×64 sheet).
                    match t.frames.first() {
                        Some(f) => {
                            let len = |a: [f32; 2], w: u32, h: u32| {
                                (a[0] * w as f32).hypot(a[1] * h as f32).round().max(1.0) as u32
                            };
                            [
                                len(f.x_axis, t.width, t.height),
                                len(f.y_axis, t.width, t.height),
                            ]
                        }
                        None => [t.image_width, t.image_height],
                    }
                }
                _ => return Err(unsupported("layer without size", name)),
            },
        };
        let dim = self.limits.max_texture_dim;
        if size[0] > dim || size[1] > dim {
            return Err(Error::LimitExceeded {
                what: "layer size",
                value: u64::from(size[0].max(size[1])),
                limit: u64::from(dim),
            });
        }

        let (transform, visible, layer_node, local) = if fullscreen {
            let centre = [
                self.scene.width as f32 / 2.0,
                self.scene.height as f32 / 2.0,
            ];
            let t = diorama_scene::affine(centre, 0.0, [1.0, 1.0]);
            (t, graph.world(object).1, None, t)
        } else {
            let (world, visible) = graph.world(object);
            // `origin` is the anchor named by `alignment`; children hang off
            // the anchor too, so only the layer's own quad moves.
            let anchor = alignment_offset(object["alignment"].as_str(), size);
            // (`general.zoom` is the camera's: `Scene::zoom`.)
            let local = diorama_scene::affine(anchor, 0.0, [1.0, 1.0]);
            (
                diorama_scene::compose(world, local),
                visible,
                Some(node),
                local,
            )
        };
        let [r, g, b] = vec_n(object.get("color"), [1.0; 3]);
        let alpha = object
            .get("alpha")
            .and_then(floats)
            .and_then(|a| a.first().copied())
            .unwrap_or(1.0);
        let mut layer = ImageLayer {
            name: name.to_owned(),
            size,
            node: layer_node,
            local,
            text: None,
            particles: None,
            puppet: None,
            model: None,
            world: None,
            transform,
            visible,
            parallax_depth: vec_n(object.get("parallaxDepth"), [1.0, 1.0]),
            group: self.group_of(object, graph),
            kind: if fullscreen {
                LayerKind::Fullscreen
            } else if passthrough {
                LayerKind::Compose
            } else {
                LayerKind::Image
            },
            color: [r, g, b, alpha],
            blend: composite_blend,
            albedo,
            mesh: None,
            copy_background: false,
            effects: Vec::new(),
            composite: None,
        };
        if let Some(path) = model["puppet"].as_str() {
            match self.puppet(path, object) {
                Ok(p) => layer.puppet = Some(Box::new(p)),
                Err(e) => self.skip(format!("puppet {path:?}: {e}")),
            }
        }
        if blend_mode != 0 && has_effects {
            // WE composites layers through a genericimage material; give it
            // the blend mode and the finished layer image.
            let spec = PassSpec {
                shader: "genericimage2".into(),
                blend: layer.blend,
                combos: BTreeMap::from([("BLENDMODE".to_owned(), blend_mode)]),
                textures: BTreeMap::new(),
                constants: Vec::new(),
            };
            match self.pass(&spec, None) {
                Ok(mut pass) => {
                    pass.textures.insert(0, TextureBinding::Previous);
                    layer.composite = Some(pass);
                }
                Err(e) => self.skip(format!("colorBlendMode composite: {e}")),
            }
        }
        self.attach_effects(object, &mut layer);
        // A passthrough layer without effects redraws what is already there.
        if !(passthrough && !layer.effects.iter().any(|e| e.visible)) {
            if layer.kind == LayerKind::Compose
                && let Some(id) = integer(object.get("id"))
            {
                self.groups.insert(id, self.scene.layers.len());
            }
            self.scene.layers.push(layer);
        }
        Ok(())
    }

    /// A puppet mesh and the animations the object's `animationlayers` play.
    fn puppet(&mut self, path: &str, object: &Value) -> Result<diorama_scene::puppet::Puppet> {
        use diorama_scene::puppet as ir;
        let bytes = self
            .vfs
            .read(path)
            .ok_or_else(|| unsupported("missing puppet", path))?;
        let mdl = crate::mdl::Mdl::parse(&bytes)?;
        let mut animations = Vec::new();
        for l in object["animationlayers"].as_array().into_iter().flatten() {
            if !boolean(l.get("visible"), true) {
                continue;
            }
            if boolean(l.get("additive"), false) {
                self.skip("additive puppet animation layers".into());
                continue;
            }
            let id = integer(l.get("animation")).unwrap_or(-1);
            let Some(a) = mdl.animations.iter().find(|a| i64::from(a.id) == id) else {
                continue;
            };
            let number = |key: &str| {
                l.get(key)
                    .and_then(floats)
                    .and_then(|v| v.first().copied())
                    .unwrap_or(1.0)
            };
            animations.push(ir::PlayingAnimation {
                animation: ir::PuppetAnimation {
                    name: a.name.clone(),
                    fps: a.fps,
                    frames: a.frames,
                    mode: match a.mode.as_str() {
                        "mirror" => ir::AnimationMode::Mirror,
                        "single" => ir::AnimationMode::Single,
                        _ => ir::AnimationMode::Loop,
                    },
                    tracks: a
                        .tracks
                        .iter()
                        .map(|t| {
                            t.iter()
                                .map(|s| ir::BonePose {
                                    position: [s[0], s[1]],
                                    angle: s[5],
                                    scale: [s[6], s[7]],
                                })
                                .collect()
                        })
                        .collect(),
                },
                rate: number("rate"),
                weight: number("blend"),
            });
        }
        Ok(ir::Puppet {
            vertices: mdl
                .vertices
                .iter()
                .map(|v| ir::PuppetVertex {
                    position: [v.position[0], v.position[1]],
                    uv: v.uv,
                    bones: v.bones,
                    weights: v.weights,
                })
                .collect(),
            indices: mdl.indices.iter().map(|&i| u32::from(i)).collect(),
            bones: mdl
                .bones
                .iter()
                .map(|b| {
                    let m = b.matrix;
                    ir::PuppetBone {
                        parent: b.parent,
                        bind: [m[0], m[1], m[4], m[5], m[12], m[13]],
                    }
                })
                .collect(),
            animations,
        })
    }

    fn effect(&mut self, file: &str, instance: &Value) -> Result<Effect> {
        let json = self.vfs.read_json(file)?;
        let fbos: Vec<Fbo> = json["fbos"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|f| {
                Some(Fbo {
                    name: f["name"].as_str()?.to_owned(),
                    scale_div: integer(f.get("scale"))
                        .and_then(|s| u32::try_from(s).ok())
                        .unwrap_or(1)
                        .clamp(1, 256),
                })
            })
            .collect();
        let overrides = instance["passes"].as_array();
        let mut passes = Vec::new();
        for (i, p) in json["passes"].as_array().into_iter().flatten().enumerate() {
            let material_path = p["material"]
                .as_str()
                .ok_or_else(|| unsupported("effect pass without material", file))?;
            let material = self.read_material(material_path)?;
            let scene_pass = overrides.and_then(|o| o.get(i));
            let spec = self.pass_spec(&material, scene_pass)?;
            let mut pass = self.pass(&spec, Some(&fbos))?;
            for b in p["bind"].as_array().into_iter().flatten() {
                let (Some(name), Some(index)) = (b["name"].as_str(), integer(b.get("index")))
                else {
                    continue;
                };
                let slot = u32::try_from(index).unwrap_or(0);
                pass.textures.insert(slot, self.rt_binding(name, &fbos));
            }
            // An unset slot 0 in an effect pass is the layer's current image.
            pass.textures.entry(0).or_insert(TextureBinding::Previous);
            pass.target = p["target"].as_str().map(str::to_owned);
            passes.push(pass);
        }
        Ok(Effect {
            name: json["name"].as_str().unwrap_or(file).to_owned(),
            visible: true,
            fbos,
            passes,
        })
    }

    /// Material pass 0 merged with the scene's per-pass overrides.
    fn pass_spec<'v>(
        &mut self,
        material: &'v Value,
        scene_pass: Option<&'v Value>,
    ) -> Result<PassSpec<'v>> {
        let m = &material["passes"][0];
        let shader = m["shader"]
            .as_str()
            .ok_or_else(|| unsupported("material pass without shader", ""))?
            .to_owned();
        let blend = match m["blending"].as_str().unwrap_or("normal") {
            "translucent" => Blend::Translucent,
            "additive" => Blend::Additive,
            "normal" | "disabled" => Blend::Opaque,
            other => {
                self.skip(format!("blending {other}"));
                Blend::Opaque
            }
        };
        let mut combos = BTreeMap::new();
        let mut textures = BTreeMap::new();
        let mut constants = Vec::new();
        for source in scene_pass.into_iter().chain([m]).rev() {
            // Material first, scene overrides after (later wins).
            if let Some(map) = source["combos"].as_object() {
                for (k, v) in map {
                    if let Some(v) = integer(Some(v)) {
                        combos.insert(k.to_ascii_uppercase(), v);
                    }
                }
            }
            for (i, t) in source["textures"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                if let (Some(name), Ok(slot)) = (t.as_str(), u32::try_from(i)) {
                    textures.insert(slot, name.to_owned());
                }
            }
            // System user textures (`{"name": "$mediaThumbnail", "type":
            // "system"}`) take their slot; user-chosen images are not
            // supported and keep the material's texture.
            for (i, u) in source["usertextures"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                if let (Some("system"), Some(name), Ok(slot)) =
                    (u["type"].as_str(), u["name"].as_str(), u32::try_from(i))
                    && name.starts_with('$')
                {
                    textures.insert(slot, name.to_owned());
                }
            }
        }
        for source in scene_pass.into_iter().chain([m]) {
            if let Some(map) = source["constantshadervalues"].as_object() {
                constants.push(map);
            }
        }
        Ok(PassSpec {
            shader,
            blend,
            combos,
            textures,
            constants,
        })
    }

    fn pass(&mut self, spec: &PassSpec<'_>, fbos: Option<&[Fbo]>) -> Result<Pass> {
        let vertex = self
            .vfs
            .read_string(&format!("shaders/{}.vert", spec.shader))
            .ok_or_else(|| unsupported("missing vertex shader", &spec.shader))?;
        let fragment = self
            .vfs
            .read_string(&format!("shaders/{}.frag", spec.shader))
            .ok_or_else(|| unsupported("missing fragment shader", &spec.shader))?;
        let vfs = self.vfs;
        let resolve = |name: &str| vfs.read_string(&format!("shaders/{name}"));

        // Sampler annotations (all branches) decide default textures and texture combos.
        let mut textures = spec.textures.clone();
        let mut combos = spec.combos.clone();
        let raw = format!(
            "{}\n{}",
            shader::preprocess::expand_includes(&vertex, &resolve)?,
            shader::preprocess::expand_includes(&fragment, &resolve)?
        );
        let samplers: Vec<(u32, Decl)> = raw_decls(&raw)
            .into_iter()
            .filter(Decl::is_texture)
            .filter_map(|d| Some((texture_slot(&d.name)?, d)))
            .collect();
        // A texture the material/scene sets turns on its sampler's combo (e.g. MASK).
        for (slot, d) in &samplers {
            if let Some(combo) = d.annotation.as_ref().and_then(|a| a["combo"].as_str())
                && textures.contains_key(slot)
            {
                combos.entry(combo.to_owned()).or_insert(1);
                // Packed component maps (generic4's PBR mask: metallic,
                // roughness, reflection, emissive channels) switch on each
                // component; 3509243656's stars glow only through the
                // emissive alpha.
                let components = d
                    .annotation
                    .as_ref()
                    .and_then(|a| a["components"].as_array());
                for c in components.into_iter().flatten() {
                    if let Some(combo) = c["combo"].as_str() {
                        combos.entry(combo.to_owned()).or_insert(1);
                    }
                }
            }
        }

        // One- and two-channel textures: the engine tells shaders their format.
        for (slot, name) in &textures {
            if name.starts_with("_rt_") || name.starts_with('$') {
                continue;
            }
            let id = self.texture(name);
            if let Some(format) = id.and_then(|id| self.texture_formats.get(&id).copied()) {
                combos.insert(format!("TEX{slot}FORMAT"), format);
            }
            // Animated textures: shaders read the frame from g_Texture0Translation/Rotation.
            if *slot == 0 && id.is_some_and(|id| !self.scene.textures[id.0].frames.is_empty()) {
                combos.insert("SPRITESHEET".to_owned(), 1);
            }
        }
        let program = self.program(&spec.shader, &vertex, &fragment, &combos)?;

        // Defaults only for samplers the selected variant actually uses.
        for slot in self.scene.programs[program.0].texture_bindings.keys() {
            let default = samplers
                .iter()
                .find(|(s, _)| s == slot)
                .and_then(|(_, d)| d.annotation.as_ref()?["default"].as_str());
            if let Some(default) = default {
                textures.entry(*slot).or_insert_with(|| default.to_owned());
            }
        }

        let mut bindings = BTreeMap::new();
        for (slot, name) in &textures {
            let binding = if name.starts_with("_rt_") {
                self.rt_binding(name, fbos.unwrap_or_default())
            } else if let Some(system) = name.strip_prefix('$') {
                TextureBinding::System(system.to_owned())
            } else {
                match self.texture(name) {
                    Some(id) => TextureBinding::Asset(id),
                    None => continue,
                }
            };
            bindings.insert(*slot, binding);
        }

        let mut constants = BTreeMap::new();
        let uniforms = self
            .program_uniforms
            .get(&program)
            .map(Vec::as_slice)
            .unwrap_or_default();
        for d in uniforms {
            let Some(ann) = d.annotation.as_ref() else {
                continue;
            };
            let Some(key) = ann["material"].as_str() else {
                continue;
            };
            let value = spec
                .constants
                .iter()
                .find_map(|m| lookup(m, key))
                .and_then(floats)
                .or_else(|| ann.get("default").and_then(floats));
            if let Some(v) = value {
                constants.insert(d.name.clone(), v);
            }
        }

        Ok(Pass {
            program,
            textures: bindings,
            target: None,
            constants,
            blend: spec.blend,
        })
    }

    /// `_rt_*` names and bind names: effect FBOs, else the layer's own image.
    fn rt_binding(&mut self, name: &str, fbos: &[Fbo]) -> TextureBinding {
        if fbos.iter().any(|f| f.name == name) {
            return TextureBinding::Fbo(name.to_owned());
        }
        if name == "_rt_FullFrameBuffer" {
            return TextureBinding::FrameBuffer;
        }
        if name == "_rt_Reflection" {
            return TextureBinding::Reflection;
        }
        if name == "_rt_MipMappedFrameBuffer" {
            // Same image; WE samples its mips for blur (we have none yet).
            self.skip("render target _rt_MipMappedFrameBuffer (no mips)".into());
            return TextureBinding::FrameBuffer;
        }
        if name != "previous" && !name.starts_with("_rt_imageLayerComposite_") {
            self.skip(format!("render target {name}"));
        }
        TextureBinding::Previous
    }

    fn program(
        &mut self,
        name: &str,
        vertex: &str,
        fragment: &str,
        combos: &BTreeMap<String, i64>,
    ) -> Result<ProgramId> {
        let key = (name.to_owned(), combos.clone());
        if let Some(id) = self.programs.get(&key) {
            return Ok(*id);
        }
        let vfs = self.vfs;
        let resolve = |inc: &str| vfs.read_string(&format!("shaders/{inc}"));
        let prepared = shader::prepare_pair(
            vertex,
            fragment,
            &resolve,
            &shader::engine_defines(),
            combos,
            &self.engine,
        )?;
        for r in &prepared.requires {
            match r.as_str() {
                // Generated with the scene's lights (none: ambient only, as WE).
                "LightingV1" => {}
                other => self.skip(format!("#require {other}")),
            }
        }
        let hlsl = prepared.hlsl()?;

        let mut attributes = Vec::new();
        let mut location = 0;
        for a in &hlsl.attributes {
            let components = match a.ty.as_str() {
                "float" => 1,
                "vec2" => 2,
                "vec3" => 3,
                _ => 4,
            };
            attributes.push(Attribute {
                name: a.name.clone(),
                location,
                components,
            });
            location += if a.ty.starts_with("mat") { 4 } else { 1 };
        }
        let texture_bindings = hlsl
            .textures
            .iter()
            .enumerate()
            .filter_map(|(i, t)| Some((texture_slot(&t.name)?, u32::try_from(i).ok()?)))
            .collect();
        let mut uniforms = hlsl.vertex_uniforms.clone();
        for u in &hlsl.fragment_uniforms {
            if !uniforms.iter().any(|v| v.name == u.name) {
                uniforms.push(u.clone());
            }
        }

        let material_keys = uniforms
            .iter()
            .filter_map(|d| {
                let key = d.annotation.as_ref()?["material"].as_str()?;
                Some((key.to_ascii_lowercase(), d.name.clone()))
            })
            .collect();
        let id = ProgramId(self.scene.programs.len());
        self.scene.programs.push(ShaderProgram {
            name: name.to_owned(),
            language: diorama_scene::ShaderLanguage::Hlsl,
            vertex_source: hlsl.vertex,
            fragment_source: hlsl.fragment,
            vertex_entry: hlsl.vertex_entry.to_owned(),
            fragment_entry: hlsl.fragment_entry.to_owned(),
            attributes,
            texture_bindings,
            material_keys,
        });
        self.program_uniforms.insert(id, uniforms);
        self.programs.insert(key, id);
        Ok(id)
    }

    fn texture(&mut self, name: &str) -> Option<TextureId> {
        if let Some(cached) = self.textures.get(name) {
            return *cached;
        }
        let result = self.load_texture(name);
        let id = match result {
            Ok((t, format, generated)) => {
                let id = TextureId(self.scene.textures.len());
                self.scene.textures.push(Arc::new(t));
                if generated {
                    self.generated_mips.insert(id);
                }
                if let Some(f) = format {
                    self.texture_formats.insert(id, f);
                }
                Some(id)
            }
            Err(e) => {
                self.skip(format!("texture {name}: {e}"));
                None
            }
        };
        self.textures.insert(name.to_owned(), id);
        id
    }

    /// The decoded texture and, for one- and two-channel formats, the WE
    /// format id shaders convert with (`ConvertTexture0Format`).
    /// Also whether the mip chain was generated here rather than stored.
    fn load_texture(&self, name: &str) -> Result<(Texture, Option<i64>, bool)> {
        let stem = name.strip_suffix(".tex").unwrap_or(name);
        let path = format!("materials/{stem}.tex");
        let bytes = self
            .vfs
            .read(&path)
            .ok_or_else(|| unsupported("missing texture", &path))?;
        let tex = Tex::parse(&bytes, self.limits)?;
        if tex.is_video {
            return video_texture(&tex, stem, self.limits.max_texture_dim)
                .map(|t| (t, None, false));
        }
        let mip = tex
            .first_mip()
            .ok_or_else(|| unsupported("texture without mips", name))?;
        let image = mip_to_rgba8(&tex, mip)?;
        let (mips, generated) = mip_chain(&tex, image.width, image.height, &image.pixels);
        let h = &tex.header;
        // FORMAT_RG88 = 8, FORMAT_R8 = 9 (common_fragment.h).
        let format = match h.format {
            crate::tex::TexFormat::Rg88 => Some(8),
            crate::tex::TexFormat::R8 => Some(9),
            _ => None,
        };
        let texture = Texture {
            name: stem.to_owned(),
            width: image.width,
            height: image.height,
            image_width: h.image_width.min(image.width).max(1),
            image_height: h.image_height.min(image.height).max(1),
            rgba: image.pixels,
            mips,
            clamp: h.flags.contains(TexFlags::CLAMP_UVS),
            nearest: h.flags.contains(TexFlags::NO_INTERPOLATION),
            frames: sprite_frames(&tex),
            video: None,
        };
        Ok((texture, format, generated))
    }
}

/// A TEX holding an MP4: black until the player's first frame arrives.
fn video_texture(tex: &Tex, stem: &str, max_dim: u32) -> Result<Texture> {
    let h = &tex.header;
    let mp4 = tex
        .first_mip()
        .map(|m| m.data.as_slice())
        .filter(|d| !d.is_empty())
        .ok_or_else(|| unsupported("video texture without data", stem))?;
    let (width, height) = (h.texture_width.max(1), h.texture_height.max(1));
    if width > max_dim || height > max_dim {
        return Err(unsupported("video texture too large", stem));
    }
    let rgba = [0, 0, 0, 255].repeat(width as usize * height as usize);
    Ok(Texture {
        name: stem.to_owned(),
        width,
        height,
        image_width: h.image_width.clamp(1, width),
        image_height: h.image_height.clamp(1, height),
        rgba,
        mips: Vec::new(),
        clamp: h.flags.contains(TexFlags::CLAMP_UVS),
        nearest: h.flags.contains(TexFlags::NO_INTERPOLATION),
        frames: Vec::new(),
        video: Some(diorama_scene::VideoData::Memory(mp4.into())),
    })
}

/// TEX sprite-sheet frames in UV of the allocated texture.
fn sprite_frames(tex: &Tex) -> Vec<diorama_scene::TextureFrame> {
    let Some(sheet) = &tex.sprite_sheet else {
        return Vec::new();
    };
    let (w, h) = (
        tex.header.texture_width.max(1) as f32,
        tex.header.texture_height.max(1) as f32,
    );
    sheet
        .frames
        .iter()
        .map(|f| diorama_scene::TextureFrame {
            origin: [f.x / w, f.y / h],
            x_axis: [f.width / w, f.width_y / h],
            y_axis: [f.height_x / w, f.height / h],
            duration: f.frametime.max(0.0),
        })
        .collect()
}

/// Mip levels below 0: WE's own when the TEX carries a full chain, else a
/// 2×2 box-filtered chain (encoded PNG/JPEG textures have one level).
/// The stored mip chain, or a generated one when the TEX stores only level 0
/// (`true`). WE itself never generates mips; Diorama does because it renders
/// layer targets at display size, where WE minifies only at the composite.
fn mip_chain(tex: &Tex, width: u32, height: u32, level0: &[u8]) -> (Vec<Vec<u8>>, bool) {
    let stored = tex
        .images
        .first()
        .map(|i| i.mips.as_slice())
        .unwrap_or_default();
    let mut out = Vec::new();
    let (mut w, mut h) = (width, height);
    for mip in stored.iter().skip(1) {
        let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
        match mip_to_rgba8(tex, mip) {
            Ok(img) if (img.width, img.height) == (nw, nh) => out.push(img.pixels),
            _ => break,
        }
        (w, h) = (nw, nh);
    }
    if out.is_empty() && stored.len() <= 1 {
        let mut prev = level0.to_vec();
        while w > 1 || h > 1 {
            let next = box_halve(&prev, w, h);
            (w, h) = ((w / 2).max(1), (h / 2).max(1));
            out.push(next.clone());
            prev = next;
        }
        return (out, true);
    }
    (out, false)
}

/// One 2×2 box-filter mip step of tightly packed RGBA8.
fn box_halve(src: &[u8], w: u32, h: u32) -> Vec<u8> {
    let (nw, nh) = ((w / 2).max(1), (h / 2).max(1));
    let (w, h) = (w as usize, h as usize);
    let mut out = Vec::with_capacity(nw as usize * nh as usize * 4);
    for y in 0..nh as usize {
        for x in 0..nw as usize {
            for c in 0..4 {
                let mut sum = 0u32;
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let sx = (2 * x + dx).min(w - 1);
                    let sy = (2 * y + dy).min(h - 1);
                    sum += u32::from(src.get((sy * w + sx) * 4 + c).copied().unwrap_or(0));
                }
                out.push(((sum + 2) / 4) as u8);
            }
        }
    }
    out
}

fn unsupported(what: &'static str, value: &str) -> Error {
    Error::Unsupported {
        what,
        value: value.to_owned(),
    }
}

/// Offset from the anchor point to the quad centre (layer pixels, y up).
fn alignment_offset(alignment: Option<&str>, size: [u32; 2]) -> [f32; 2] {
    let (hw, hh) = (size[0] as f32 / 2.0, size[1] as f32 / 2.0);
    let a = alignment.unwrap_or("center");
    let x = if a.contains("left") {
        hw
    } else if a.contains("right") {
        -hw
    } else {
        0.0
    };
    let y = if a.contains("top") {
        -hh
    } else if a.contains("bottom") {
        hh
    } else {
        0.0
    };
    [x, y]
}

/// `g_Texture7` → 7.
fn texture_slot(name: &str) -> Option<u32> {
    name.strip_prefix("g_Texture")?.parse().ok()
}

/// Every declaration in `source`, including inactive `#if` branches.
fn raw_decls(source: &str) -> Vec<Decl> {
    source
        .lines()
        .filter_map(|l| shader::decl::parse_decl_line(l).ok().flatten())
        .flatten()
        .filter(|d| d.qualifier == Qualifier::Uniform)
        .collect()
}

/// Exact key first, then case-insensitive (WE keys vary in case).
fn lookup<'v>(map: &'v serde_json::Map<String, Value>, key: &str) -> Option<&'v Value> {
    map.get(key).or_else(|| {
        map.iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_shader_values_become_material_constants() {
        let mut material = serde_json::json!({"passes": [{
            "shader": "particle",
            "usershadervalues": {"schemecolor": "color1", "color2": "color2", "unset": "x"},
            "constantshadervalues": {"color1": "1 1 1"}
        }]});
        let properties = Properties(
            [
                ("schemecolor".to_owned(), Value::from("0.8 0.4 0.05")),
                ("color2".to_owned(), Value::from("0.5 0.45 0.1")),
            ]
            .into(),
        );
        bind_user_shader_values(&mut material, &properties);
        let c = &material["passes"][0]["constantshadervalues"];
        assert_eq!(c["color1"], "0.8 0.4 0.05", "the user's value wins");
        assert_eq!(c["color2"], "0.5 0.45 0.1");
        assert!(
            c.get("x").is_none(),
            "properties without a value add nothing"
        );
    }

    #[test]
    fn box_halving_averages_and_handles_odd_sizes() {
        let src = [0, 0, 0, 255, 100, 100, 100, 255, 200, 200, 200, 255];
        // 3×1 → 1×1 averages the first 2×2 block (clamped at the edges).
        assert_eq!(box_halve(&src, 3, 1), vec![50, 50, 50, 255]);
    }

    #[test]
    fn alignment_moves_the_quad_off_its_anchor() {
        assert_eq!(alignment_offset(None, [100, 40]), [0.0, 0.0]);
        assert_eq!(alignment_offset(Some("topleft"), [100, 40]), [50.0, -20.0]);
        assert_eq!(
            alignment_offset(Some("bottomright"), [100, 40]),
            [-50.0, 20.0]
        );
        assert_eq!(alignment_offset(Some("left"), [100, 40]), [50.0, 0.0]);
    }
}
