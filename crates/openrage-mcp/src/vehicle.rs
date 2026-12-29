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

use crate::{assets, files, texture_library, txd};

const SHARED_DICTIONARIES: &[&str] = &["vehshare.ytd", "vehicles_race_generic.ytd"];
pub const GAME_PREFIX: &str = "game:";
const GAME_EXPORTS: &str = "openrage-textures";

pub struct Roots {
    pub mods: PathBuf,
    pub game: Option<PathBuf>,
    pub libraries: Vec<PathBuf>,
}

pub fn read_dictionary(roots: &Roots, path: &str) -> Result<TextureDictionary> {
    ensure!(files::extension(path).as_deref() == Some("ytd"), "Expected a .ytd texture dictionary");
    let (root, file) = if let Some(name) = path.strip_prefix(GAME_PREFIX) {
        let mut parts = name.split('/');
        let first = parts.next().unwrap_or_default();
        let exported = first.eq_ignore_ascii_case(GAME_EXPORTS)
            && parts.next().is_some_and(files::valid_name)
            && parts.next().is_none();
        ensure!(
            exported
                || SHARED_DICTIONARIES.iter().any(|allowed| name.eq_ignore_ascii_case(allowed))
                || name.eq_ignore_ascii_case("vehicles_cav_interior.ytd"),
            "Game sources accept known shared YTDs at the GTA V root or loose YTDs in openrage-textures"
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
    if texture_paths.is_empty() {
        let paths = dictionary_paths(roots, model_path, &mut resolution)?;
        attach_paths(roots, paths, model, &mut resolution, false)?;
        texture_library::resolve(roots, model_path, model, &mut resolution)?;
        attach_paths(roots, supplement_paths(roots, model_path)?, model, &mut resolution, false)?;
        texture_library::attach_constants(model, &mut resolution);
    } else {
        ensure!(texture_paths.len() <= 4, "Provide at most four texture dictionaries");
        attach_paths(roots, texture_paths.to_vec(), model, &mut resolution, true)?;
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

fn dictionary_paths(
    roots: &Roots,
    model_path: &str,
    resolution: &mut texture_library::Resolution,
) -> Result<Vec<String>> {
    let stem = Path::new(model_path).file_stem().and_then(|stem| stem.to_str()).context("Invalid model name")?;
    let stem = stem.to_ascii_lowercase();
    let base = stem.strip_suffix("_hi").unwrap_or(&stem);
    resolution.dependencies = txd::discover(&roots.mods, model_path, base, &mut resolution.warnings)?;
    let mut candidates = vec![format!("{base}.ytd"), format!("{base}+hi.ytd")];
    candidates.extend(
        resolution.dependencies.dictionaries.iter().flat_map(|name| [format!("{name}.ytd"), format!("{name}+hi.ytd")]),
    );
    candidates.extend(SHARED_DICTIONARIES.iter().map(|name| (*name).to_owned()));
    let candidates = unique(candidates);
    let mut paths = files::siblings(&roots.mods, model_path, &candidates)?;
    if let Some(metadata) = &resolution.dependencies.metadata {
        paths.extend(files::siblings(&roots.mods, metadata, &candidates)?);
    }
    let disk_path = model_path.split("!/").next().unwrap_or(model_path);
    if let Some((parent, _)) = disk_path.rsplit_once('/') {
        paths.extend(files::local_files(&roots.mods, parent, &candidates)?);
    }
    paths.extend(files::local_files(&roots.mods, ".", &candidates)?);
    if let Some(game) = &roots.game {
        let shared = candidates
            .iter()
            .filter(|name| SHARED_DICTIONARIES.contains(&name.as_str()) || name.as_str() == "vehicles_cav_interior.ytd")
            .cloned()
            .collect::<Vec<_>>();
        paths.extend(files::local_files(game, ".", &shared)?.into_iter().map(|path| format!("{GAME_PREFIX}{path}")));
        if game.join(GAME_EXPORTS).is_dir() {
            paths.extend(
                files::local_files(game, GAME_EXPORTS, &candidates)?
                    .into_iter()
                    .map(|path| format!("{GAME_PREFIX}{path}")),
            );
        }
    }
    // Keep the relationship priority even when a parent lives in a separate directory.
    paths.sort_by_key(|path| {
        let leaf = path.rsplit(['/', ':']).next().unwrap_or(path);
        candidates.iter().position(|name| name.eq_ignore_ascii_case(leaf)).unwrap_or(candidates.len())
    });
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
