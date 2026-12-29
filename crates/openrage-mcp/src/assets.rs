use std::io::Read;

use anyhow::{Context, Result, bail, ensure};
use flate2::read::DeflateDecoder;
use rage_formats::{
    drawable::{self, Drawable},
    ytd::TextureDictionary,
};
use rage_resource::{Resource, page_size_from_flags};
use serde_json::{Value, json};

use crate::{files, vehicle};

pub const MAX_ASSET: u64 = 128 * 1024 * 1024;
const MAX_METADATA: u64 = 8 * 1024 * 1024;
const MAX_PAGES: u64 = 256 * 1024 * 1024;
const DETAIL_LIMIT: usize = 64;

pub fn inspect(root: &vehicle::Roots, path: &str, lod: u8) -> Result<Value> {
    ensure!(lod <= 3, "LOD must be between 0 and 3");
    let extension = files::extension(path).unwrap_or_default();
    let mut report = match extension.as_str() {
        "yft" | "ydr" => {
            let resource = resource(&files::read(&root.mods, path, MAX_ASSET)?)?;
            let mut report = match extension.as_str() {
                "yft" => {
                    let (fragment, selected) =
                        drawable::with_first_lod(lod.into(), || drawable::parse_fragment(&resource));
                    let fragment = fragment?;
                    let children: Vec<_> = fragment
                        .children
                        .iter()
                        .take(DETAIL_LIMIT)
                        .map(|child| {
                            json!({
                                "bone_tag": child.bone_tag,
                                "mesh_count": child.drawable.meshes.len(),
                                "vertex_count": child.drawable.vertex_count(),
                                "triangle_count": child.drawable.triangle_count(),
                            })
                        })
                        .collect();
                    json!({
                        "model": model(&fragment.drawable, lod, selected),
                        "fragment_child_count": fragment.children.len(),
                        "fragment_children": children,
                    })
                }
                "ydr" => {
                    let (drawable, selected) = drawable::with_first_lod(lod.into(), || drawable::parse_ydr(&resource));
                    json!({ "model": model(&drawable?, lod, selected) })
                }
                _ => unreachable!(),
            };
            report["resource_version"] = json!(resource.version);
            report
        }
        "ytd" => {
            let dict = vehicle::read_dictionary(root, path)?;
            json!({"texture_dictionary": textures(&dict), "resource_version": dict.version})
        }
        "meta" | "xml" => metadata(&files::read(&root.mods, path, MAX_METADATA)?)?,
        _ => bail!("Supported extensions: .yft, .ydr, .ytd, .meta and .xml"),
    };
    report["path"] = json!(path);
    report["format"] = json!(extension);
    Ok(report)
}

pub fn resource(bytes: &[u8]) -> Result<Resource> {
    ensure!(bytes.len() >= 16 && bytes.starts_with(b"RSC7"), "Expected a GTA V RSC7 resource");
    let word = |offset| u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap());
    let (version, system, graphics) = (word(4), word(8), word(12));
    let expected = page_size_from_flags(system) as u64 + page_size_from_flags(graphics) as u64;
    ensure!(expected <= MAX_PAGES, "Resource pages exceed the decoded size limit");
    let mut pages = Vec::new();
    DeflateDecoder::new(&bytes[16..])
        .take(MAX_PAGES + 1)
        .read_to_end(&mut pages)
        .context("Cannot decompress the RSC7 resource")?;
    ensure!(pages.len() as u64 <= MAX_PAGES, "Resource pages exceed the decoded size limit");
    Ok(Resource::from_pages(version, system, graphics, pages)?)
}

fn short(text: &str) -> String {
    text.chars().take(160).collect()
}

fn model(drawable: &Drawable, requested: u8, selected: u64) -> Value {
    let shaders: Vec<_> = drawable
        .shaders
        .iter()
        .take(DETAIL_LIMIT)
        .enumerate()
        .map(|(index, shader)| {
            let references: Vec<_> = shader.textures.iter().take(16).map(|name| short(name)).collect();
            json!({
                "index": index,
                "name_hash": format!("0x{:08x}", shader.name_hash),
                "texture_reference_count": shader.textures.len(),
                "texture_references": references,
            })
        })
        .collect();
    let bones = drawable.skeleton.as_ref().map(|skeleton| {
        let entries: Vec<_> = skeleton.bones.iter().take(DETAIL_LIMIT).map(|bone| {
            json!({ "name": short(&bone.name), "tag": bone.tag, "parent_index": bone.parent, "translation": bone.translation })
        }).collect();
        json!({ "bone_count": skeleton.bones.len(), "bones": entries })
    });
    let meshes: Vec<_> = drawable.meshes.iter().take(DETAIL_LIMIT).map(|mesh| {
        json!({ "shader_index": mesh.shader, "vertex_count": mesh.positions.len(), "triangle_count": mesh.indices.len() / 3 })
    }).collect();
    json!({
        "name": short(&drawable.name),
        "lod_requested": requested,
        "lod_selected": (!drawable.meshes.is_empty()).then_some(selected),
        "bounds_min": drawable.bounds_min,
        "bounds_max": drawable.bounds_max,
        "mesh_count": drawable.meshes.len(),
        "vertex_count": drawable.vertex_count(),
        "triangle_count": drawable.triangle_count(),
        "meshes": meshes,
        "shader_count": drawable.shaders.len(),
        "shaders": shaders,
        "skeleton": bones,
        "embedded_textures": drawable.textures.as_ref().map(textures),
    })
}

fn textures(dictionary: &TextureDictionary) -> Value {
    let entries: Vec<_> = dictionary
        .textures
        .iter()
        .take(DETAIL_LIMIT)
        .map(|texture| {
            json!({
                "name": short(&texture.name),
                "width": texture.width,
                "height": texture.height,
                "depth": texture.depth,
                "mip_levels": texture.levels,
                "pixel_format": format!("{:?}", texture.format),
                "stored_bytes": texture.data.len(),
            })
        })
        .collect();
    json!({
        "layout": format!("{:?}", dictionary.layout),
        "texture_count": dictionary.textures.len(),
        "textures": entries,
        "parse_error_count": dictionary.errors.len(),
        "parse_errors": dictionary.errors.iter().take(DETAIL_LIMIT).map(|error| short(error)).collect::<Vec<_>>(),
    })
}

fn metadata(bytes: &[u8]) -> Result<Value> {
    let text = std::str::from_utf8(bytes).context("Expected UTF-8 XML metadata")?;
    let document = roxmltree::Document::parse(text.trim_start_matches('\u{feff}')).context("Invalid XML metadata")?;
    let root = document.root_element();
    let sections: Vec<_> = root
        .children()
        .filter(|node| node.is_element())
        .take(DETAIL_LIMIT)
        .map(|node| short(node.tag_name().name()))
        .collect();
    let records = root.descendants().filter(|node| node.has_tag_name("Item")).filter_map(|item| {
        let fields: serde_json::Map<_, _> = item
            .children()
            .filter(|child| child.is_element())
            .filter_map(|child| {
                let name = child.tag_name().name();
                if !matches!(
                    name,
                    "modelName"
                        | "txdName"
                        | "handlingId"
                        | "handlingName"
                        | "gameName"
                        | "vehicleMakeName"
                        | "vehicleClass"
                ) {
                    return None;
                }
                Some((name.to_owned(), json!(short(child.text()?.trim()))))
            })
            .collect();
        (!fields.is_empty()).then_some(fields)
    });
    let mut record_count = 0;
    let mut entries = Vec::new();
    for record in records {
        record_count += 1;
        if entries.len() < DETAIL_LIMIT {
            entries.push(record);
        }
    }
    Ok(json!({
        "xml_root": short(root.tag_name().name()),
        "sections": sections,
        "vehicle_record_count": record_count,
        "vehicle_records": entries,
    }))
}
