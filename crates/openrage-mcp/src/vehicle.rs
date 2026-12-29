use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use openrage_app::models::LoadedModel;
use rage_formats::{
    drawable,
    ytd::{self, TextureDictionary},
};

use crate::{assets, files};

pub fn read_dictionary(root: &Path, path: &str) -> Result<TextureDictionary> {
    ensure!(files::extension(path).as_deref() == Some("ytd"), "Expected a .ytd texture dictionary");
    let resource = assets::resource(&files::read(root, path, assets::MAX_ASSET)?)?;
    ytd::parse(&resource).with_context(|| format!("Cannot read textures from {path}"))
}

pub fn load_dictionaries(
    root: &Path,
    model_path: &str,
    texture_paths: &[String],
) -> Result<Vec<(String, TextureDictionary)>> {
    dictionary_paths(root, model_path, texture_paths)?
        .into_iter()
        .map(|path| {
            let dictionary = read_dictionary(root, &path)?;
            Ok((path, dictionary))
        })
        .collect()
}

pub fn load(root: &Path, path: &str, lod: u8) -> Result<(LoadedModel, u64)> {
    ensure!(lod <= 3, "LOD must be between 0 and 3");
    let extension = files::extension(path);
    ensure!(matches!(extension.as_deref(), Some("yft" | "ydr")), "Expected a .yft or .ydr model");
    let resource = assets::resource(&files::read(root, path, assets::MAX_ASSET)?)?;
    let name = Path::new(path).file_stem().and_then(|stem| stem.to_str()).context("Invalid model name")?;
    let (model, selected) = drawable::with_first_lod(lod.into(), || {
        Ok::<_, anyhow::Error>(if extension.as_deref() == Some("yft") {
            LoadedModel::from_gta5_fragment(drawable::parse_fragment(&resource)?, name)
        } else {
            LoadedModel::from_drawables(vec![(name.to_owned(), drawable::parse_ydr(&resource)?)])
        })
    });
    Ok((model?, selected))
}

fn dictionary_paths(root: &Path, model_path: &str, texture_paths: &[String]) -> Result<Vec<String>> {
    if !texture_paths.is_empty() {
        ensure!(texture_paths.len() <= 4, "Provide at most four texture dictionaries");
        for path in texture_paths {
            if files::extension(path).as_deref() != Some("ytd") {
                bail!("Texture overrides must point to .ytd files");
            }
        }
        return Ok(texture_paths.to_vec());
    }
    let stem = Path::new(model_path).file_stem().and_then(|stem| stem.to_str()).context("Invalid model name")?;
    let stem = stem.to_ascii_lowercase();
    let base = stem.strip_suffix("_hi").unwrap_or(&stem);
    files::siblings(root, model_path, &[format!("{base}.ytd"), format!("{base}+hi.ytd"), "vehshare.ytd".to_owned()])
}
