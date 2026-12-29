use std::{
    fs::{self, File},
    io::Read,
    path::{Component, Path, PathBuf},
};

use anyhow::{Context, Result, bail, ensure};
use rage_rpf::{EntryId, EntryKind, Rpf7, RpfError};
use serde::Serialize;
use serde_json::{Value, json};

const PAGE_SIZE: usize = 60;
const MAX_ARCHIVE_DEPTH: usize = 4;
const MAX_PATH_BYTES: usize = 4096;

enum Location {
    Disk(PathBuf),
    Archive { archive: Rpf7, entry: EntryId },
}

impl Location {
    fn resolve(root: &Path, path: &str) -> Result<Self> {
        ensure!(!path.is_empty() && path.len() <= MAX_PATH_BYTES, "Invalid path length");
        let parts: Vec<_> = path.split("!/").collect();
        ensure!(parts.len() <= MAX_ARCHIVE_DEPTH + 1, "Too many nested archives");
        let disk = rooted_path(root, parts[0])?;
        if extension(parts[0]).as_deref() != Some("rpf") {
            ensure!(parts.len() == 1, "An archive path must begin with a .rpf file");
            return Ok(Self::Disk(disk));
        }
        ensure!(disk.is_file(), "RPF location must be a regular file");
        let mut archive = Rpf7::open(&disk, None).map_err(open_error)?;
        for (index, member) in parts.iter().skip(1).enumerate() {
            let entry = archive_entry(&archive, member)?;
            if archive.entry(entry).is_archive() {
                archive = archive.open_child(entry).map_err(open_error)?;
            } else {
                ensure!(index + 2 == parts.len(), "Expected an RPF archive before '!/'");
                return Ok(Self::Archive { archive, entry });
            }
        }
        Ok(Self::Archive { archive, entry: Rpf7::ROOT })
    }
}

fn open_error(error: RpfError) -> anyhow::Error {
    match error {
        RpfError::KeysRequired(_) => anyhow::anyhow!("Only unencrypted RPF7 archives are supported"),
        other => other.into(),
    }
}

pub fn rooted_path(root: &Path, path: &str) -> Result<PathBuf> {
    let relative = Path::new(path);
    ensure!(
        !path.contains(':')
            && !path.contains('\\')
            && relative.components().all(|part| matches!(part, Component::Normal(_) | Component::CurDir)),
        "Use a path relative to the configured mod directory, with '/' as the separator"
    );
    let target = root.join(relative).canonicalize().context("Mod path does not exist or cannot be opened")?;
    ensure!(target.starts_with(root), "Path is outside the configured mod directory");
    Ok(target)
}

fn archive_entry(archive: &Rpf7, path: &str) -> Result<EntryId> {
    let mut entry = Rpf7::ROOT;
    for name in path.split('/') {
        ensure!(valid_name(name), "Invalid path inside the archive");
        entry = archive.find_child(entry, name).with_context(|| format!("Archive entry not found: {path}"))?;
    }
    Ok(entry)
}

pub fn valid_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\\', ':', '\0', '!'])
}

pub fn extension(path: &str) -> Option<String> {
    Path::new(path).extension()?.to_str().map(str::to_ascii_lowercase)
}

#[derive(Serialize)]
struct ListedEntry {
    path: String,
    kind: &'static str,
}

fn entry_kind(name: &str, is_dir: bool) -> Option<&'static str> {
    if is_dir {
        return Some("directory");
    }
    match extension(name).as_deref() {
        Some("rpf") => Some("archive"),
        Some("yft" | "ydr") => Some("model"),
        Some("ytd") => Some("textures"),
        Some("meta") => Some("metadata"),
        Some("xml") if name.eq_ignore_ascii_case("content.xml") || name.eq_ignore_ascii_case("setup2.xml") => {
            Some("metadata")
        }
        _ => None,
    }
}

pub fn list(root: &Path, path: &str, offset: usize) -> Result<Value> {
    let mut entries = Vec::new();
    let path = path.trim_end_matches('/');
    match Location::resolve(root, path)? {
        Location::Disk(dir) => {
            let prefix = if path == "." { String::new() } else { format!("{path}/") };
            for entry in fs::read_dir(dir).context("Expected a readable mod directory")? {
                let entry = entry?;
                let kind = entry.file_type()?;
                if !kind.is_dir() && !kind.is_file() {
                    continue;
                }
                if let Some(name) = entry.file_name().to_str().filter(|name| valid_name(name))
                    && let Some(kind) = entry_kind(name, kind.is_dir())
                {
                    entries.push(ListedEntry { path: format!("{prefix}{name}"), kind });
                }
            }
        }
        Location::Archive { archive, entry } => {
            ensure!(archive.entry(entry).is_dir(), "Expected an RPF archive or a directory inside it");
            let separator = if entry == Rpf7::ROOT { "!/" } else { "/" };
            for id in archive.children(entry) {
                let child = archive.entry(id);
                if valid_name(&child.name)
                    && let Some(kind) = entry_kind(&child.name, child.is_dir())
                {
                    let child_path = format!("{path}{separator}{}", child.name);
                    if child_path.len() <= MAX_PATH_BYTES {
                        entries.push(ListedEntry { path: child_path, kind });
                    }
                }
            }
        }
    }
    entries.sort_unstable_by(|a, b| a.path.cmp(&b.path));
    let total = entries.len();
    let entries: Vec<_> = entries.into_iter().skip(offset).take(PAGE_SIZE).collect();
    let end = offset.saturating_add(entries.len());
    Ok(json!({
        "path": path,
        "entries": entries,
        "total": total,
        "next_offset": (end < total).then_some(end),
    }))
}

pub fn read(root: &Path, path: &str, limit: u64) -> Result<Vec<u8>> {
    let bytes = match Location::resolve(root, path)? {
        Location::Disk(path) => {
            ensure!(path.is_file(), "Expected a regular asset file");
            let file = File::open(path)?;
            ensure!(file.metadata()?.len() <= limit, "Asset exceeds the input size limit");
            let mut bytes = Vec::new();
            file.take(limit + 1).read_to_end(&mut bytes)?;
            bytes
        }
        Location::Archive { archive, entry } => {
            let asset = archive.entry(entry);
            if matches!(asset.kind, EntryKind::Binary { encrypted: true, .. }) {
                bail!("Only unencrypted asset entries are supported");
            }
            let (_, stored) = archive.file_span(entry).context("Expected an asset file inside the archive")?;
            ensure!(stored <= limit && asset.size() <= limit, "Asset exceeds the input size limit");
            archive.read(entry)?
        }
    };
    ensure!(bytes.len() as u64 <= limit, "Asset exceeds the input size limit");
    Ok(bytes)
}

/// Finds neighboring files in the same directory, including inside the same RPF.
pub fn siblings(root: &Path, path: &str, candidates: &[String]) -> Result<Vec<String>> {
    let names = match Location::resolve(root, path)? {
        Location::Disk(asset) => {
            let parent = asset.parent().context("Asset has no parent directory")?;
            file_names(parent)?
        }
        Location::Archive { archive, entry } => {
            let parent = archive.entry(entry).parent.context("Asset has no parent directory")?;
            archive
                .children(parent)
                .filter_map(|id| {
                    let entry = archive.entry(id);
                    (!entry.is_dir()).then(|| entry.name.clone())
                })
                .collect()
        }
    };
    let prefix = path.rfind('/').map_or("", |index| &path[..=index]);
    Ok(candidates
        .iter()
        .filter_map(|candidate| {
            let found = names.iter().find(|name| valid_name(name) && name.eq_ignore_ascii_case(candidate))?;
            Some(format!("{prefix}{found}"))
        })
        .collect())
}

/// Selects matching loose files in a configured root or one of its directories.
pub fn local_files(root: &Path, directory: &str, candidates: &[String]) -> Result<Vec<String>> {
    let dir = rooted_path(root, directory)?;
    let names = file_names(&dir)?;
    let prefix = if directory == "." { String::new() } else { format!("{directory}/") };
    Ok(candidates
        .iter()
        .filter_map(|candidate| {
            let name = names.iter().find(|name| name.eq_ignore_ascii_case(candidate))?;
            Some(format!("{prefix}{name}"))
        })
        .collect())
}

pub fn file_names(dir: &Path) -> Result<Vec<String>> {
    let mut names = fs::read_dir(dir)?
        .filter_map(|entry| {
            let entry = entry.ok()?;
            entry.file_type().ok()?.is_file().then_some(())?;
            entry.file_name().into_string().ok().filter(|name| valid_name(name))
        })
        .collect::<Vec<_>>();
    names.sort_unstable();
    Ok(names)
}
