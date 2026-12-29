//! What a vehicle's model lacks and the game always puts on it: the bed of a pickup, the body of a
//! truck, the outboard engines of a boat, the handlebars of a few motorbikes.
//!
//! Like the liveries they are mods in the slots of the vehicle's presets, each with its odds. Such a mod
//! lists elements: a model and the bone of the vehicle it goes on. A truck has several bodies to
//! choose from; it is shown with the likeliest.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use rage_core::bytes::LeRead;
use rage_formats::meta::Meta;

use super::super::{Folder, model_name, name_hash};
use super::liveries::{CHOICE, Items, MOD, SLOT, SLOTS, words};
use super::{MODELS, PARTS, colours::PRESET};
use crate::gta6::cache::PerGame;

/// The slots that belong to a whole vehicle: the bed or body behind the cab, the engines of a boat, the
/// handlebars.
const NEEDED: [u32; 3] = [0x1C9D_D6FE, 0xBE7E_6E4D, 0xF284_77CE];
/// An element of a mod: its bone and its model, by the 64-bit hash of its name.
const ELEMENT: u32 = 0x77F2_B89E;
const ELEMENT_BONE: u32 = 0x079B_ABA7;
const ELEMENT_MODEL: u32 = 0x8605_BF0E;

/// A mod by its name and its odds.
type Choice = (u32, f32);

/// What the presets of a file put into the needed slots.
#[derive(Default)]
pub(super) struct Mods {
    /// Per preset the needed slots it fills, with what there is to choose from.
    presets: Vec<(u32, u32, Vec<Choice>)>,
    /// The elements of a mod.
    mods: HashMap<u32, Vec<u32>>,
    /// The bone and the model of an element.
    elements: HashMap<u32, (u32, u64)>,
}

impl Mods {
    pub(super) fn read(meta: &Meta) -> Self {
        let [name, slot, options, named, odds, elements] =
            ["name", "slot", "options", "mod", "probability", "elements"].map(name_hash);
        let mut found = Self::default();
        let (presets, slots, choices) = (Items::new(meta, PRESET), Items::new(meta, SLOT), Items::new(meta, CHOICE));
        for preset in presets.all() {
            for item in slots.of(&presets.list(preset, SLOTS, slots.size)) {
                let (Some(preset), Some(slot)) = (presets.number(preset, name), slots.number(item, slot)) else {
                    continue;
                };
                let option = |choice| Some((choices.number(choice, named)?, choices.number(choice, odds)?));
                if NEEDED.contains(&slot) {
                    let list = slots.list(item, options, choices.size);
                    let all = choices.of(&list).filter_map(option).map(|(named, odds)| (named, f32::from_bits(odds)));
                    found.presets.push((preset, slot, all.collect()));
                }
            }
        }
        let mods = Items::new(meta, MOD);
        for item in mods.all() {
            if let Some(name) = mods.number(item, name) {
                found.mods.insert(name, words(&mods.list(item, elements, 4)));
            }
        }
        let parts = Items::new(meta, ELEMENT);
        for item in parts.all() {
            let model = parts.at(item, ELEMENT_MODEL).and_then(|m| m.u64_at(0));
            if let (Some(name), Some(bone), Some(model)) =
                (parts.number(item, name), parts.number(item, ELEMENT_BONE), model)
            {
                found.elements.insert(name, (bone, model));
            }
        }
        found
    }

    /// The bones and models of a mod; none for one that is nothing.
    fn elements(&self, named: u32, shared: &Mods) -> Vec<(u32, u64)> {
        let mods = self.mods.get(&named).or_else(|| shared.mods.get(&named));
        let element = |name| self.elements.get(name).or_else(|| shared.elements.get(name)).copied();
        mods.into_iter().flatten().filter_map(element).filter(|(_, model)| *model != 0).collect()
    }

    /// The likeliest of the options, the odds of the same one added up; of equally likely ones nothing
    /// before a model, then the first.
    fn likeliest<'a>(&self, options: impl Iterator<Item = &'a Choice>, shared: &Mods) -> Vec<(u32, u64)> {
        let mut sums: Vec<(Vec<(u32, u64)>, f32)> = vec![(Vec::new(), 0.0)];
        for (named, odds) in options {
            let elements = self.elements(*named, shared);
            match sums.iter_mut().find(|(known, _)| *known == elements) {
                Some((_, sum)) => *sum += odds,
                None => sums.push((elements, *odds)),
            }
        }
        let best = sums.into_iter().reduce(|best, other| if other.1 > best.1 { other } else { best });
        best.map(|(elements, _)| elements).unwrap_or_default()
    }

    /// The bones and models to put on the vehicle: those of the preset it is shown in, else of all
    /// its presets.
    pub(super) fn fitted(&self, preset: Option<u32>, shared: &Mods) -> Vec<(u32, u64)> {
        let of_slot = |slot: u32| {
            let options = |of: Option<u32>| {
                let slots = self.presets.iter().filter(move |(p, s, _)| *s == slot && of.is_none_or(|of| of == *p));
                self.likeliest(slots.flat_map(|(_, _, options)| options), shared)
            };
            let own = preset.map(|preset| options(Some(preset))).filter(|own| !own.is_empty());
            own.unwrap_or_else(|| options(None))
        };
        NEEDED.into_iter().flat_map(of_slot).collect()
    }
}

/// The models of the vehicles' folder by the 64-bit hash of their names.
fn models(game_dir: &Path) -> Arc<HashMap<u64, String>> {
    static MODEL_PATHS: PerGame<HashMap<u64, String>> = PerGame::new();
    let read = || {
        let archives = Folder::open(game_dir, MODELS).map(|f| f.archives(|name| name != PARTS)).unwrap_or_default();
        let mut paths = HashMap::new();
        for file in archives.iter().flat_map(Folder::files) {
            if let Some((stem, _)) = model_name(file.name()) {
                paths.entry(rage_rpf::rpf9::names::hash64(stem.as_bytes())).or_insert_with(|| file.path.clone());
            }
        }
        paths
    };
    // Own threads: those of the caller could wait for this very lock.
    MODEL_PATHS.get(game_dir, || rage_rpf::in_own_threads(read), |paths| !paths.is_empty())
}

/// The files of these models, with their bones; without those that are in no archive.
pub(super) fn paths(game_dir: &Path, fitted: &[(u32, u64)]) -> Vec<(u32, String)> {
    if fitted.is_empty() {
        return Vec::new();
    }
    let models = models(game_dir);
    fitted.iter().filter_map(|(bone, model)| Some((*bone, models.get(model)?.clone()))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const BED: u32 = NEEDED[0];
    const ENGINES: u32 = NEEDED[1];

    /// The vehicle's own mods: 10 a bed with a bumper, 11 nothing.
    fn own() -> Mods {
        Mods {
            presets: vec![
                (1, BED, vec![(10, 60.0), (20, 40.0)]),
                (2, BED, vec![(20, 50.0), (11, 50.0)]),
                (3, BED, vec![(11, 100.0)]),
            ],
            mods: HashMap::from([(10, vec![100, 101, 199]), (11, vec![])]),
            elements: HashMap::from([(100, (7, 0xA)), (101, (8, 0xB))]),
        }
    }

    /// What all share: 20 a box.
    fn shared() -> Mods {
        Mods { mods: HashMap::from([(20, vec![200])]), elements: [(200, (9, 0xC))].into(), ..Mods::default() }
    }

    #[test]
    fn the_bed_is_that_of_the_preset_shown() {
        // The element 199 is in no file.
        assert_eq!(own().fitted(Some(1), &shared()), [(7, 0xA), (8, 0xB)]);
        // As likely as nothing in the second: the likeliest of all.
        let mut all = own();
        all.presets.push((4, BED, vec![(20, 100.0)]));
        assert_eq!(all.fitted(Some(2), &shared()), [(9, 0xC)]);
        assert_eq!(all.fitted(None, &shared()), [(9, 0xC)]);
    }

    #[test]
    fn nothing_is_fitted_where_nothing_is_as_likely() {
        let mut own = own();
        own.presets = vec![(1, ENGINES, vec![(12, 50.0), (10, 50.0)])];
        assert!(own.fitted(Some(1), &shared()).is_empty());
        own.presets[0].2[1].1 = 51.0;
        assert_eq!(own.fitted(Some(1), &shared()).len(), 2);
        assert!(Mods::default().fitted(None, &shared()).is_empty());
    }
}
