use anyhow::{Context, Result, ensure};
use openrage_app::models::{LoadedModel, TextureOrigin};
use rage_formats::{math, shaders, texture::Texture, ytd::TextureDictionary};
use rmcp::schemars;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    files,
    texture_library::{self, Resolution},
    vehicle,
};

#[derive(Clone, Copy, Deserialize, Serialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Category {
    Parts,
    Bones,
    Meshes,
    Materials,
    Textures,
    TextureReferences,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct Request {
    /// Relative .yft or .ydr model path, or a .ytd when listing textures. Supports nested RPF paths.
    path: String,
    /// Which part of the model or texture dictionary to inventory.
    category: Category,
    /// Optional case-insensitive substring in names, material labels, or mesh drawable names.
    name_contains: Option<String>,
    /// Optional relative YTD paths for material resolution. Defaults to neighboring dictionaries.
    #[serde(default)]
    texture_paths: Vec<String>,
    /// Requested model LOD (0 to 3). Defaults to 0.
    #[serde(default)]
    lod: u8,
    /// Offset among matching rows. Use next_offset to read the next page.
    #[serde(default)]
    offset: usize,
    /// Page size, from 1 to 100. Defaults to 30.
    limit: Option<usize>,
}

pub fn list(root: &vehicle::Roots, request: Request) -> Result<Value> {
    let limit = request.limit.unwrap_or(30);
    ensure!((1..=100).contains(&limit), "Page size must be between 1 and 100");
    let filter = request.name_contains.as_deref().unwrap_or("").to_ascii_lowercase();
    let page = Page { filter: &filter, offset: request.offset, limit };
    let mut resolution = Resolution::default();
    let (entries, total, lod) = if files::extension(&request.path).as_deref() == Some("ytd") {
        ensure!(matches!(request.category, Category::Textures), "A .ytd can only be listed as textures");
        let dictionary = vehicle::read_dictionary(root, &request.path)?;
        let (entries, total) = texture_rows([(&*request.path, None, &dictionary)], page);
        (entries, total, None)
    } else {
        let (mut model, lod) = vehicle::load(&root.mods, &request.path, request.lod)?;
        if matches!(request.category, Category::Materials | Category::Textures | Category::TextureReferences) {
            resolution = vehicle::attach_dictionaries(root, &request.path, &request.texture_paths, &mut model)?;
        }
        let (entries, total) = model_rows(&model, &request.path, request.category, page, &resolution);
        (entries, total, Some(lod))
    };
    let end = request.offset.saturating_add(entries.len());
    Ok(json!({
        "path": request.path,
        "category": request.category,
        "lod_selected": lod,
        "coordinate_space": "Vehicle model space, [x, y, z], +Y forward and +Z up. Bone local positions are relative to the parent.",
        "texture_warnings": resolution.warnings,
        "texture_metadata": resolution.dependencies.metadata,
        "declared_texture_dictionaries": resolution.dependencies.dictionaries,
        "entries": entries,
        "total": total,
        "next_offset": (end < total).then_some(end),
    }))
}

struct Page<'a> {
    filter: &'a str,
    offset: usize,
    limit: usize,
}

impl Page<'_> {
    fn select<'a, T>(
        self,
        rows: impl IntoIterator<Item = (&'a str, T)>,
        output: impl Fn(T) -> Value,
    ) -> (Vec<Value>, usize) {
        let mut total = 0;
        let mut entries = Vec::new();
        for (name, data) in rows {
            if self.filter.is_empty() || name.to_ascii_lowercase().contains(self.filter) {
                if total >= self.offset && entries.len() < self.limit {
                    entries.push(output(data));
                }
                total += 1;
            }
        }
        (entries, total)
    }
}

fn model_rows(
    model: &LoadedModel,
    path: &str,
    category: Category,
    page: Page<'_>,
    resolution: &Resolution,
) -> (Vec<Value>, usize) {
    match category {
        Category::Parts => page.select(
            model.parts.iter().enumerate().map(|(index, part)| (part.name.as_str(), (index, part))),
            |(index, part)| {
                let (drawable, data) = &model.drawables[part.drawable];
                json!({
                    "index": index,
                    "name": part.name,
                    "group": part.group,
                    "drawable": drawable,
                    "drawable_index": part.drawable,
                    "bone_index": part.bone,
                    "visible_by_default": part.visible,
                    "position": math::transform_point(&part.transform, [0.0; 3]),
                    "transform_column_major": part.transform,
                    "bounds": bounds(data.meshes.iter().flat_map(|mesh| mesh.positions.iter())
                        .map(|&point| math::transform_point(&part.transform, point))),
                    "mesh_count": data.meshes.len(),
                })
            },
        ),
        Category::Bones => {
            let Some(skeleton) = &model.skeleton else { return (Vec::new(), 0) };
            let transforms = skeleton.world_transforms();
            page.select(
                skeleton.bones.iter().enumerate().map(|(index, bone)| (bone.name.as_str(), (index, bone))),
                |(index, bone)| {
                    json!({
                        "index": index,
                        "name": bone.name,
                        "tag": bone.tag,
                        "parent_index": usize::try_from(bone.parent).ok(),
                        "local_position": bone.translation,
                        "local_rotation_xyzw": bone.rotation,
                        "local_scale": bone.scale,
                        "position": math::transform_point(&transforms[index], [0.0; 3]),
                        "transform_column_major": transforms[index],
                    })
                },
            )
        }
        Category::Meshes => page.select(
            model.drawables.iter().enumerate().flat_map(|(id, (name, data))| {
                data.meshes
                    .iter()
                    .enumerate()
                    .map(move |(mesh_index, mesh)| (name.as_str(), (id, name, mesh_index, mesh)))
            }),
            |(id, name, mesh_index, mesh)| {
                json!({
                    "drawable": name,
                    "drawable_index": id,
                    "mesh_index": mesh_index,
                    "shader_index": mesh.shader,
                    "material_index": model.material_index(id, mesh.shader),
                    "vertex_count": mesh.positions.len(),
                    "triangle_count": mesh.indices.len() / 3,
                    "drawable_space_bounds": bounds(mesh.positions.iter().copied()),
                    "has_uv": !mesh.uvs.is_empty(),
                    "has_uv1": !mesh.uvs1.is_empty(),
                })
            },
        ),
        Category::Materials => material_rows(model, path, page),
        Category::Textures => {
            let embedded = model
                .drawables
                .iter()
                .enumerate()
                .filter_map(|(index, (_, data))| Some((path, Some(index), data.textures.as_ref()?)));
            let external = model.external.iter().map(|(path, dictionary)| (path.as_str(), None, dictionary));
            texture_rows(embedded.chain(external), page)
        }
        Category::TextureReferences => {
            let used = model.used_textures();
            page.select(used.iter().map(|reference| (reference.name.as_str(), reference)), |reference| {
                let name = reference.name.to_ascii_lowercase();
                let candidates = resolution.ambiguous.get(&name);
                let runtime = name.starts_with("script_rt_");
                let generated = matches!(&reference.origin, Some(TextureOrigin::Dictionary(path))
                    if path.starts_with(texture_library::GENERATED_PREFIX));
                let status = if generated {
                    "generated"
                } else if reference.origin.is_some() {
                    "resolved"
                } else if candidates.is_some() {
                    "ambiguous"
                } else if runtime {
                    "runtime"
                } else {
                    "missing"
                };
                json!({
                    "name": reference.name,
                    "drawable_index": reference.drawable,
                    "resolved": status == "resolved",
                    "status": status,
                    "runtime_render_target": runtime,
                    "source": texture_source(reference.origin.as_ref(), path, reference.drawable),
                    "candidates": candidates,
                })
            })
        }
    }
}

fn material_rows(model: &LoadedModel, path: &str, page: Page<'_>) -> (Vec<Value>, usize) {
    let slots = model.drawables.iter().enumerate().flat_map(|(id, (name, drawable))| {
        drawable.shaders.iter().enumerate().map(move |(index, shader)| {
            let material = u16::try_from(index).ok().and_then(|index| model.material_index(id, index));
            let label = material.map_or("", |index| model.materials[index].label.as_str());
            (label, (id, name, index, shader, material, label))
        })
    });
    page.select(slots, |(id, name, index, shader, material, label)| {
        json!({
            "drawable": name,
            "drawable_index": id,
            "shader_index": index,
            "material_index": material,
            "label": label,
            "shader_name": shaders::name(shader.name_hash),
            "shader_hash": format!("0x{:08x}", shader.name_hash),
                        "alpha_mode": if model.drawables[id].1.is_vehicle_glass_material(shader) {
                "blend"
            } else if shaders::alpha_is_not_opacity(shader.name_hash) {
                "opaque"
            } else {
                "cutout"
            },
            "base_texture": shader.base_texture(),
            "base_texture_source": material_source(model, path, id, shader.base_texture()),
            "normal_texture": shader.normal_texture(),
            "normal_texture_source": material_source(model, path, id, shader.normal_texture()),
            "specular_texture": shader.specular_texture(),
            "specular_texture_source": material_source(model, path, id, shader.specular_texture()),
            "overlay_texture": shader.overlay_texture(),
            "sampler_count": shader.samplers.len(),
            "samplers": shader.samplers.iter().take(32).map(|(hash, name)| {
                json!({"parameter_hash": format!("0x{hash:08x}"), "texture": name})
            }).collect::<Vec<_>>(),
            "texture_reference_count": shader.textures.len(),
            "textures": shader.textures.iter().take(32).collect::<Vec<_>>(),
        })
    })
}

fn material_source(model: &LoadedModel, path: &str, drawable_index: usize, texture: Option<&str>) -> Option<Value> {
    let (_, found) = model.find_texture(&model.drawables[drawable_index].1, texture?)?;
    Some(texture_source(Some(&model.origin(found)), path, drawable_index))
}

fn texture_source(origin: Option<&TextureOrigin>, path: &str, drawable_index: usize) -> Value {
    match origin {
        Some(TextureOrigin::Embedded) => json!({"path": path, "drawable_index": drawable_index}),
        Some(TextureOrigin::Dictionary(name) | TextureOrigin::Added(name)) => json!({"path": name}),
        Some(TextureOrigin::Shared) | None => Value::Null,
    }
}

fn texture_rows<'a>(
    dictionaries: impl IntoIterator<Item = (&'a str, Option<usize>, &'a TextureDictionary)>,
    page: Page<'_>,
) -> (Vec<Value>, usize) {
    let entries = dictionaries.into_iter().flat_map(|(path, index, dictionary)| {
        dictionary.textures.iter().map(move |texture| (texture.name.as_str(), (path, index, texture)))
    });
    page.select(entries, |(path, index, texture)| texture_row(path, index, texture))
}

pub fn texture_row(path: &str, drawable_index: Option<usize>, texture: &Texture) -> Value {
    json!({
        "name": texture.name,
        "source_path": path,
        "drawable_index": drawable_index,
        "width": texture.width,
        "height": texture.height,
        "depth": texture.depth,
        "mip_levels": texture.levels,
        "pixel_format": texture.format.name(),
        "usage": texture.usage_name(),
        "stored_bytes": texture.data.len(),
    })
}

fn bounds(points: impl IntoIterator<Item = [f32; 3]>) -> Option<Value> {
    let mut lo = [f32::INFINITY; 3];
    let mut hi = [f32::NEG_INFINITY; 3];
    for point in points.into_iter().filter(|point| point.iter().all(|coordinate| coordinate.is_finite())) {
        for i in 0..3 {
            lo[i] = lo[i].min(point[i]);
            hi[i] = hi[i].max(point[i]);
        }
    }
    lo[0].is_finite().then(|| json!({"min": lo, "max": hi}))
}

pub fn find_texture<'a>(dict: &'a TextureDictionary, name: &str) -> Result<&'a Texture> {
    dict.textures
        .iter()
        .find(|texture| texture.name.eq_ignore_ascii_case(name))
        .with_context(|| format!("Texture '{name}' was not found in the selected dictionary"))
}
