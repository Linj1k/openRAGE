use std::{collections::BTreeMap, path::Path};

use anyhow::{Context, Result};

use crate::files;

const MAX_METADATA: u64 = 8 * 1024 * 1024;
const MAX_DICTIONARIES: usize = 16;

#[derive(Default)]
pub struct Dependencies {
    pub metadata: Option<String>,
    pub dictionaries: Vec<String>,
}

pub fn discover(root: &Path, model_path: &str, model: &str, warnings: &mut Vec<String>) -> Result<Dependencies> {
    let neighboring = files::siblings(root, model_path, &["vehicles.meta".to_owned()])?;
    let disk = model_path.split("!/").next().unwrap_or(model_path);
    let parents = std::iter::successors(disk.rsplit_once('/').map(|(dir, _)| dir), |dir| {
        dir.rsplit_once('/').map(|(parent, _)| parent)
    });
    let mut paths = neighboring;
    for parent in parents.chain(std::iter::once(".")) {
        paths.extend(files::local_files(root, parent, &["vehicles.meta".to_owned()])?);
    }
    // DLC metadata often lives in data/, outside the nested archive holding the model.
    for (index, _) in model_path.match_indices("!/").take(4) {
        let archive = &model_path[..index];
        for path in ["data/vehicles.meta", "common/data/levels/gta5/vehicles.meta", "common/data/vehicles.meta"] {
            paths.push(format!("{archive}!/{path}"));
        }
    }
    let mut checked = std::collections::BTreeSet::new();
    for path in paths {
        if !checked.insert(path.to_ascii_lowercase()) {
            continue;
        }
        let Ok(bytes) = files::read(root, &path, MAX_METADATA) else { continue };
        match parse(&bytes, model) {
            Ok(Some(dictionaries)) => return Ok(Dependencies { metadata: Some(path), dictionaries }),
            Ok(None) => {}
            Err(error) => warnings.push(format!("Cannot inspect texture dependencies in {path}: {error:#}")),
        }
    }
    Ok(Dependencies::default())
}

fn parse(bytes: &[u8], model: &str) -> Result<Option<Vec<String>>> {
    let text = std::str::from_utf8(bytes).context("Expected UTF-8 metadata")?;
    let xml = roxmltree::Document::parse(text.trim_start_matches('\u{feff}')).context("Invalid vehicles.meta")?;
    let root = xml.root_element();
    let entry = child(root, "InitDatas")
        .and_then(|items| items.children().find(|item| value(*item, "modelName").is_some_and(|name| name == model)));
    let mut parents: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (name, parent) in child(root, "txdRelationships")
        .into_iter()
        .flat_map(|items| items.children())
        .filter_map(|item| Some((value(item, "child")?, value(item, "parent")?)))
    {
        parents.entry(name).or_default().push(parent);
    }
    if entry.is_none() && !parents.contains_key(model) {
        return Ok(None);
    }
    let assigned = entry.and_then(|item| value(item, "txdName")).unwrap_or_else(|| model.to_owned());
    let mut dictionaries = Vec::new();
    let resident = value(root, "residentTxd");
    let mut index = 0;
    for start in std::iter::once(assigned).chain(resident) {
        if dictionaries.len() < MAX_DICTIONARIES && !dictionaries.contains(&start) {
            dictionaries.push(start);
        }
        while index < dictionaries.len() && dictionaries.len() < MAX_DICTIONARIES {
            for parent in parents.get(&dictionaries[index]).into_iter().flatten() {
                if !dictionaries.contains(parent) {
                    dictionaries.push(parent.clone());
                    if dictionaries.len() == MAX_DICTIONARIES {
                        break;
                    }
                }
            }
            index += 1;
        }
    }
    Ok(Some(dictionaries))
}

fn child<'a, 'input>(node: roxmltree::Node<'a, 'input>, tag: &str) -> Option<roxmltree::Node<'a, 'input>> {
    node.children().find(|node| node.has_tag_name(tag))
}

fn value(node: roxmltree::Node<'_, '_>, tag: &str) -> Option<String> {
    let name = child(node, tag)?.text()?.trim();
    (!name.is_empty()
        && name.len() <= 128
        && name.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-')))
    .then(|| name.to_ascii_lowercase())
}
