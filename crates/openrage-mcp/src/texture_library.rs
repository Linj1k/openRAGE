use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context, Result, bail, ensure};
use openrage_app::models::LoadedModel;
use rage_formats::{
    dds,
    texture::{Dimension, Format, Texture},
    ytd::TextureDictionary,
};

use crate::{
    files,
    vehicle::{self, Roots},
};

pub const LIBRARY_PREFIX: &str = "library:";
pub const GENERATED_PREFIX: &str = "generated:";
const MAX_DICTIONARIES: usize = 16;
const MAX_EXTRA_BYTES: usize = 128 * 1024 * 1024;
const MAX_SIDE: u32 = 4096;

#[derive(Default)]
pub struct Resolution {
    pub paths: Vec<String>,
    pub parse_errors: usize,
    pub warnings: Vec<String>,
    pub ambiguous: BTreeMap<String, Vec<String>>,
    pub dependencies: crate::txd::Dependencies,
}

#[derive(Default)]
struct Candidates {
    maps: BTreeMap<String, Vec<(String, Texture)>>,
    over_budget: BTreeSet<String>,
    bytes: usize,
}

impl Candidates {
    fn insert(&mut self, name: String, path: String, texture: Texture, result: &mut Resolution) {
        let size = texture.data.len();
        if texture.width > MAX_SIDE || texture.height > MAX_SIDE || size > MAX_EXTRA_BYTES - self.bytes {
            result.warnings.push(format!("Skipped texture {name} from {path}: candidate budget exceeded"));
            self.over_budget.insert(name);
        } else {
            self.bytes += size;
            self.maps.entry(name).or_default().push((path, texture));
        }
    }
}

pub fn resolve(roots: &Roots, model_path: &str, model: &mut LoadedModel, result: &mut Resolution) -> Result<()> {
    let mut missing = missing_names(model);
    if missing.is_empty() {
        return Ok(());
    }

    let disk = model_path.split("!/").next().unwrap_or(model_path);
    let mut accepted = BTreeMap::new();
    let mut byte_count = 0usize;
    if let Some((parent, _)) = disk.rsplit_once('/') {
        let parent = parent.trim_end_matches('/');
        if parent != "." && !parent.is_empty() {
            let dir = files::rooted_path(&roots.mods, parent)?;
            let paths = files::file_names(&dir)?.into_iter().map(|name| format!("{parent}/{name}")).collect();
            let options = read_candidates(roots, paths, &missing, result);
            select(options, &mut missing, &mut accepted, &mut byte_count, result);
        }
    }

    if !missing.is_empty() {
        let options = read_candidates(roots, files::file_names(&roots.mods)?, &missing, result);
        select(options, &mut missing, &mut accepted, &mut byte_count, result);
    }

    if !missing.is_empty() && !roots.libraries.is_empty() {
        let files = roots
            .libraries
            .iter()
            .enumerate()
            .flat_map(|(i, directory)| match files::file_names(directory) {
                Ok(names) => names.into_iter().map(|name| format!("{LIBRARY_PREFIX}{}/{name}", i + 1)).collect(),
                Err(error) => {
                    result.warnings.push(format!("Cannot list texture library {}: {error:#}", i + 1));
                    Vec::new()
                }
            })
            .collect();
        let options = read_candidates(roots, files, &missing, result);
        select(options, &mut missing, &mut accepted, &mut byte_count, result);
    }

    result.paths.extend(accepted.keys().cloned());
    model.add_dictionaries(accepted.into_iter().map(|(path, textures)| (path, dictionary(textures))));
    Ok(())
}

pub fn attach_constants(model: &mut LoadedModel, result: &mut Resolution) {
    let textures = missing_names(model)
        .into_iter()
        .filter_map(|name| {
            if result.ambiguous.contains_key(&name) {
                return None;
            }
            let texture = constant(&name)?;
            let path = format!("{GENERATED_PREFIX}{name}");
            result.paths.push(path.clone());
            Some((path, dictionary(vec![texture])))
        })
        .collect::<Vec<_>>();
    model.add_dictionaries(textures);
}

fn missing_names(model: &LoadedModel) -> BTreeSet<String> {
    model
        .drawables
        .iter()
        .flat_map(|(_, drawable)| {
            drawable
                .shaders
                .iter()
                .flat_map(|shader| &shader.textures)
                .filter(|name| model.find_texture(drawable, name).is_none())
                .map(|name| name.to_ascii_lowercase())
        })
        .collect()
}

fn read_candidates(
    roots: &Roots,
    paths: Vec<String>,
    missing: &BTreeSet<String>,
    result: &mut Resolution,
) -> Candidates {
    let mut options = Candidates::default();
    let mut dictionaries = Vec::new();
    for path in paths {
        match files::extension(&path).as_deref() {
            Some("png" | "dds") => {}
            Some("ytd") => {
                let filename = path.rsplit('/').next().unwrap_or(&path);
                if !filename.eq_ignore_ascii_case("openrage-shared.ytd")
                    && !result.paths.iter().any(|loaded| loaded.trim_start_matches("./").eq_ignore_ascii_case(&path))
                {
                    dictionaries.push(path);
                }
                continue;
            }
            _ => continue,
        }
        let Some(name) = file_stem(&path).map(str::to_ascii_lowercase) else { continue };
        if !missing.contains(&name) {
            continue;
        }
        match read_loose(roots, &path) {
            Ok(texture) => options.insert(name, path, texture, result),
            Err(error) => result.warnings.push(format!("Cannot read {path}: {error:#}")),
        }
    }
    if dictionaries.len() > MAX_DICTIONARIES {
        dictionaries.retain(|path| {
            file_stem(path)
                .is_some_and(|stem| result.dependencies.dictionaries.iter().any(|name| name.eq_ignore_ascii_case(stem)))
        });
        result.warnings.push(format!(
            "Only declared YTD dependencies were searched because more than {MAX_DICTIONARIES} extra dictionaries are present at this priority"
        ));
        if dictionaries.len() > MAX_DICTIONARIES {
            result.warnings.push("Too many copies of declared dictionaries to resolve them reliably".into());
            return options;
        }
    }
    for path in dictionaries {
        match vehicle::read_dictionary(roots, &path) {
            Ok(dictionary) => {
                result.parse_errors += dictionary.errors.len();
                for texture in dictionary.textures {
                    let name = texture.name.to_ascii_lowercase();
                    if missing.contains(&name) {
                        options.insert(name, path.clone(), texture, result);
                    }
                }
            }
            Err(error) => {
                result.parse_errors += 1;
                result.warnings.push(format!("Cannot read {path}: {error:#}"));
            }
        }
    }
    options
}

fn select(
    options: Candidates,
    missing: &mut BTreeSet<String>,
    accepted: &mut BTreeMap<String, Vec<Texture>>,
    byte_count: &mut usize,
    result: &mut Resolution,
) {
    for (name, mut candidates) in options.maps {
        if options.over_budget.contains(&name) {
            continue;
        }
        candidates.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        let (_, first) = &candidates[0];
        let same = |other: &Texture| {
            first.width == other.width
                && first.height == other.height
                && first.depth == other.depth
                && first.levels == other.levels
                && first.dimension == other.dimension
                && first.format == other.format
                && first.data == other.data
        };
        if candidates.iter().skip(1).any(|(_, texture)| !same(texture)) {
            missing.remove(&name);
            result.ambiguous.insert(name, candidates.into_iter().map(|(path, _)| path).collect());
            continue;
        }
        let (path, texture) = candidates.remove(0);
        if texture.data.len() > MAX_EXTRA_BYTES - *byte_count {
            result
                .warnings
                .push(format!("Skipped texture {} from {path}: preview texture budget exceeded", texture.name));
            continue;
        }
        missing.remove(&name);
        *byte_count += texture.data.len();
        accepted.entry(path).or_default().push(texture);
    }
}

pub fn library_file<'a>(roots: &'a Roots, source: &'a str) -> Result<(&'a std::path::Path, &'a str)> {
    let (index, name) = source.split_once('/').context("Expected a library source such as library:1/file.png")?;
    let index = index.parse::<usize>()?.checked_sub(1).context("Library numbering starts at 1")?;
    ensure!(!name.is_empty() && !name.contains(['/', '\\', ':', '!']), "A library source must name one loose file");
    let root = roots.libraries.get(index).context("Texture library is not configured")?;
    Ok((root, name))
}

pub fn read_loose(roots: &Roots, path: &str) -> Result<Texture> {
    if let Some(name) = path.strip_prefix(GENERATED_PREFIX) {
        return constant(name).context("Unknown generated texture");
    }
    let (root, path) = if let Some(source) = path.strip_prefix(LIBRARY_PREFIX) {
        library_file(roots, source)?
    } else {
        (roots.mods.as_path(), path)
    };
    let name = file_stem(path).context("Invalid texture filename")?;
    let bytes = files::read(root, path, MAX_EXTRA_BYTES as u64)?;
    match files::extension(path).as_deref() {
        Some("dds") => Ok(dds::from_dds(name, &bytes)?),
        Some("png") => {
            let mut reader = image::ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Png);
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(MAX_SIDE);
            limits.max_image_height = Some(MAX_SIDE);
            reader.limits(limits);
            let pixels = reader.decode()?.into_rgba8();
            Ok(rgba(name, pixels.width(), pixels.height(), pixels.into_raw()))
        }
        _ => bail!("Expected a PNG or DDS texture"),
    }
}

fn file_stem(path: &str) -> Option<&str> {
    std::path::Path::new(path.rsplit('/').next()?).file_stem()?.to_str()
}

pub fn constant(name: &str) -> Option<Texture> {
    let color = match name {
        "black" => [0, 0, 0, 255],
        "blank_normal" => [128, 128, 255, 255],
        _ => {
            let encoded = name.strip_prefix("rgba")?;
            if encoded.len() != 8 {
                return None;
            }
            u32::from_str_radix(encoded, 16).ok()?.to_be_bytes()
        }
    };
    Some(rgba(name, 1, 1, color.to_vec()))
}

fn rgba(name: &str, width: u32, height: u32, data: Vec<u8>) -> Texture {
    Texture {
        name: name.to_owned(),
        width,
        height,
        depth: 1,
        levels: 1,
        format: Format::R8G8B8A8_UNORM,
        dimension: Dimension::Texture2D,
        usage: 0,
        data,
    }
}

fn dictionary(textures: Vec<Texture>) -> TextureDictionary {
    use rage_formats::ytd::{Layout, VERSION_LEGACY};
    TextureDictionary {
        textures,
        errors: Vec::new(),
        layout: Layout::Legacy,
        version: VERSION_LEGACY,
        root: Vec::new(),
        stored: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rage_formats::drawable::{Drawable, Shader, param};

    fn model(names: &[&str]) -> LoadedModel {
        let drawable = Drawable {
            shaders: names
                .iter()
                .map(|name| Shader {
                    textures: vec![(*name).to_owned()],
                    samplers: vec![(param::DIFFUSE_SAMPLER, (*name).to_owned())],
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        LoadedModel::from_drawables(vec![("test".into(), drawable)])
    }

    fn image(dir: &std::path::Path, name: &str, color: [u8; 4]) {
        std::fs::write(dir.join(name), rage_formats::png(1, 1, &color).unwrap()).unwrap();
    }

    #[test]
    fn exact_matches_and_constants_are_kept_separate_from_ambiguity() {
        let mods = tempfile::tempdir().unwrap();
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let roots = Roots {
            mods: mods.path().canonicalize().unwrap(),
            game: None,
            libraries: vec![first.path().canonicalize().unwrap(), second.path().canonicalize().unwrap()],
        };
        image(first.path(), "Concours.PNG", [1, 2, 3, 255]);
        image(first.path(), "same.png", [10, 20, 30, 255]);
        image(second.path(), "same.png", [10, 20, 30, 255]);
        image(first.path(), "ambiguous.png", [0, 0, 0, 255]);
        image(second.path(), "ambiguous.png", [255, 0, 0, 255]);
        image(second.path(), "local.png", [0, 255, 0, 255]);
        image(mods.path(), "local.png", [0, 0, 255, 255]);
        image(first.path(), "close_livery.png", [12, 12, 12, 255]);
        let packed = rgba("im_tex", 1, 1, vec![23, 45, 67, 255]);
        std::fs::write(first.path().join("im_tex.dds"), dds::to_dds(&packed)).unwrap();
        let layout = rage_formats::ytd::Layout::Legacy;
        let ytd = TextureDictionary {
            textures: vec![Texture { format: Format::B8G8R8A8_UNORM, ..rgba("ytd_tex", 1, 1, vec![2, 4, 6, 255]) }],
            stored: vec![rage_formats::ytd::Stored { template: vec![0; layout.texture_size()], data_ptr: 0 }],
            root: vec![0; 64],
            ..dictionary(Vec::new())
        };
        std::fs::write(second.path().join("local-pool.ytd"), rage_formats::ytd_write::rebuild(&ytd).unwrap()).unwrap();
        let mut model = model(&[
            "concours",
            "same",
            "ambiguous",
            "local",
            "livery",
            "rgba010203ff",
            "script_rt_dials_race",
            "im_tex",
            "ytd_tex",
        ]);
        let mut result = Resolution::default();
        resolve(&roots, "test.yft", &mut model, &mut result).unwrap();
        attach_constants(&mut model, &mut result);
        let drawable = &model.drawables[0].1;
        assert_eq!(model.texture(drawable, "concours").unwrap().data, [1, 2, 3, 255]);
        assert_eq!(model.texture(drawable, "same").unwrap().data, [10, 20, 30, 255]);
        assert_eq!(model.texture(drawable, "local").unwrap().data, [0, 0, 255, 255]);
        assert_eq!(model.texture(drawable, "im_tex").unwrap().data, [23, 45, 67, 255]);
        assert_eq!(model.texture(drawable, "ytd_tex").unwrap().data, [2, 4, 6, 255]);
        assert!(model.texture(drawable, "ambiguous").is_none());
        assert_eq!(result.ambiguous["ambiguous"].len(), 2);
        assert!(model.texture(drawable, "livery").is_none());
        assert!(model.texture(drawable, "script_rt_dials_race").is_none());
        assert!(result.paths.iter().any(|path| path == "generated:rgba010203ff"));
        assert_eq!(read_loose(&roots, "library:1/Concours.PNG").unwrap().data, [1, 2, 3, 255]);
        assert!(read_loose(&roots, "library:1/../Concours.PNG").is_err());
    }
}
