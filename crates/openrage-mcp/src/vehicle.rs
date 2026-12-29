use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, ensure};
use openrage_app::models::LoadedModel;
use rage_formats::{
    drawable,
    ytd::{self, TextureDictionary},
};

use crate::{assets, files, texture_library};

const SHARED_DICTIONARIES: &[&str] = &["vehshare.ytd", "vehicles_race_generic.ytd"];
pub const GAME_PREFIX: &str = "game:";

pub struct Roots {
    pub mods: PathBuf,
    pub game: Option<PathBuf>,
    pub libraries: Vec<PathBuf>,
}

pub fn read_dictionary(roots: &Roots, path: &str) -> Result<TextureDictionary> {
    ensure!(files::extension(path).as_deref() == Some("ytd"), "Expected a .ytd texture dictionary");
    let (root, file) = if let Some(name) = path.strip_prefix(GAME_PREFIX) {
        ensure!(
            SHARED_DICTIONARIES.iter().any(|allowed| name.eq_ignore_ascii_case(allowed)),
            "Game sources only accept recognized shared YTD files at the GTA V root"
        );
        let root = roots.game.as_deref().context("No GTA V folder is configured (--game-root)")?;
        (root, name)
    } else if let Some(source) = path.strip_prefix(texture_library::LIBRARY_PREFIX) {
        texture_library::library_file(roots, source)?
    } else {
        (roots.mods.as_path(), path)
    };
    let resource = assets::resource(&files::read(root, file, assets::MAX_ASSET)?)?;
    ytd::parse(&resource).with_context(|| format!("Cannot read textures from {path}"))
}

pub fn attach_dictionaries(
    roots: &Roots,
    model_path: &str,
    texture_paths: &[String],
    model: &mut LoadedModel,
) -> Result<texture_library::Resolution> {
    let mut resolution = texture_library::Resolution::default();
    attach_paths(
        roots,
        dictionary_paths(roots, model_path, texture_paths)?,
        model,
        &mut resolution,
        !texture_paths.is_empty(),
    )?;
    if texture_paths.is_empty() {
        texture_library::resolve(roots, model_path, model, &mut resolution)?;
        attach_paths(roots, supplement_paths(roots, model_path)?, model, &mut resolution, false)?;
        texture_library::attach_constants(model, &mut resolution);
    }
    Ok(resolution)
}

fn attach_paths(
    roots: &Roots,
    paths: Vec<String>,
    model: &mut LoadedModel,
    result: &mut texture_library::Resolution,
    required: bool,
) -> Result<()> {
    let mut dictionaries = Vec::new();
    for path in paths {
        let dictionary = match read_dictionary(roots, &path) {
            Ok(dictionary) => dictionary,
            Err(error) if !required => {
                result.parse_errors += 1;
                result.warnings.push(format!("Cannot read {path}: {error:#}"));
                continue;
            }
            Err(error) => return Err(error),
        };
        result.parse_errors += dictionary.errors.len();
        result.paths.push(path.clone());
        dictionaries.push((path, dictionary));
    }
    model.add_dictionaries(dictionaries);
    Ok(())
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

fn dictionary_paths(roots: &Roots, model_path: &str, texture_paths: &[String]) -> Result<Vec<String>> {
    if !texture_paths.is_empty() {
        ensure!(texture_paths.len() <= 4, "Provide at most four texture dictionaries");
        return Ok(texture_paths.to_vec());
    }
    let stem = Path::new(model_path).file_stem().and_then(|stem| stem.to_str()).context("Invalid model name")?;
    let stem = stem.to_ascii_lowercase();
    let base = stem.strip_suffix("_hi").unwrap_or(&stem);
    let shared: Vec<_> = SHARED_DICTIONARIES.iter().map(|name| (*name).to_owned()).collect();
    let mut candidates = vec![format!("{base}.ytd"), format!("{base}+hi.ytd")];
    candidates.extend(shared.iter().cloned());
    let mut paths = files::siblings(&roots.mods, model_path, &candidates)?;
    let disk_path = model_path.split("!/").next().unwrap_or(model_path);
    if let Some((parent, _)) = disk_path.rsplit_once('/') {
        paths.extend(files::local_files(&roots.mods, parent, &candidates)?);
    }
    paths.extend(files::local_files(&roots.mods, ".", &candidates)?);
    if let Some(game) = &roots.game {
        paths.extend(files::local_files(game, ".", &shared)?.into_iter().map(|path| format!("{GAME_PREFIX}{path}")));
    }
    Ok(unique(paths))
}

fn supplement_paths(roots: &Roots, model_path: &str) -> Result<Vec<String>> {
    let supplements = ["openrage-shared.ytd".to_owned()];
    let mut paths = files::siblings(&roots.mods, model_path, &supplements)?;
    let disk_path = model_path.split("!/").next().unwrap_or(model_path);
    if let Some((parent, _)) = disk_path.rsplit_once('/') {
        paths.extend(files::local_files(&roots.mods, parent, &supplements)?);
    }
    paths.extend(files::local_files(&roots.mods, ".", &supplements)?);
    Ok(unique(paths))
}

fn unique(mut paths: Vec<String>) -> Vec<String> {
    let mut seen = HashSet::new();
    paths.retain(|path| seen.insert(path.trim_start_matches("./").to_ascii_lowercase()));
    paths
}
