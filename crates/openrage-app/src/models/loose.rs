//! Ped parts of Red Dead Redemption 2 opened on their own (`coat_mr1_….ydd`): an outfit says which rows of which
//! palette colour a part, its file does not. A part is shown as most outfits wear it; one that no outfit wears
//! as most parts of its kind are worn.

use super::{TintedPart, tint_parts};
use crate::metaped::{Asset, AssetIndex, Look, most_frequent};
use crate::rdr2::TextureIndex;
use rage_core::hash::joaat;
use rage_formats::drawable::Drawable;
use rage_formats::ytd::TextureDictionary;
use std::path::Path;

/// What parts wear before the outfits have been read: the palette and rows that most clothes have.
const COMMON: (&str, [u8; 3]) = ("metaped_tint_generic", [21, 21, 21]);

/// Colours the tinted textures of a drawable dictionary's models. The outfits are only asked if they have been
/// read before, which takes half a minute.
pub(super) fn tint(
    game: &Path,
    drawables: &mut [(String, Drawable)],
    external: &mut Vec<(String, TextureDictionary)>,
    textures: Option<&TextureIndex>,
) {
    let tinted = crate::metaped::tinted_albedos(game);
    let is_tinted = |name: &str| tinted.is_tinted(joaat(&name.to_ascii_lowercase()), Some(name));
    if !drawables.iter().any(|(_, d)| colours(d).iter().any(|c| is_tinted(c))) {
        return;
    }
    let outfits = crate::metaped::index_if_built(game);
    let name_of = |hash| textures.and_then(|t| t.name_of(hash));
    let parts: Vec<TintedPart> = drawables
        .iter()
        .enumerate()
        .flat_map(|(at, (part, d))| colours(d).into_iter().map(move |name| (at, part, name)))
        .filter(|(_, _, name)| is_tinted(name))
        .map(|(at, part, name)| {
            let (palette, tints) = worn(outfits.as_deref(), hash_of(part), &name, &name_of);
            let look = Asset { drawable: 0, albedo: 0, normal: 0, material: 0, palette, tints };
            TintedPart { at, name, look }
        })
        .collect();
    tint_parts(game, drawables, parts, external);
}

/// The names of the colour textures of a model.
fn colours(d: &Drawable) -> Vec<String> {
    let mut names: Vec<String> = d.shaders.iter().filter_map(|s| s.base_texture().map(str::to_owned)).collect();
    names.sort();
    names.dedup();
    names
}

fn hash_of(part: &str) -> u32 {
    let hash = part.strip_prefix("hash_").and_then(|h| u32::from_str_radix(h, 16).ok());
    hash.unwrap_or_else(|| joaat(&part.to_ascii_lowercase()))
}

/// The palette and its rows for a part with the colour texture `albedo`.
fn worn<'n>(
    outfits: Option<&AssetIndex>,
    part: u32,
    albedo: &str,
    name_of: &dyn Fn(u32) -> Option<&'n str>,
) -> (u32, [u8; 3]) {
    let kind = kind(albedo);
    let look = outfits.and_then(|outfits| {
        outfits.look(part).copied().or_else(|| {
            let alike = outfits.looks().filter(|l| name_of(l.albedo).is_some_and(|n| self::kind(n) == kind));
            most_frequent(alike.map(|l| Look { albedo: 0, ..*l }))
        })
    });
    look.map_or((joaat(COMMON.0), COMMON.1), |l| (l.palette, l.tints))
}

/// The kind of garment a texture is for, and whose: `coat_mr1` of `mp_coat_mr1_022_open_c1_995_ab`.
fn kind(texture: &str) -> String {
    let lower = texture.to_ascii_lowercase();
    let own = lower.strip_prefix("mp_").unwrap_or(&lower);
    own.split('_').take_while(|t| t.len() != 3 || !t.bytes().all(|b| b.is_ascii_digit())).collect::<Vec<_>>().join("_")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_is_worn_as_by_the_outfits_else_as_those_of_its_kind() {
        let text = "openrage-rdr2-metapeds 2\nC\t00000001\t0000000a\t00000005\t1\t2\t3\n\
                    C\t00000002\t0000000b\t00000006\t4\t5\t6\nC\t00000003\t0000000b\t00000006\t4\t5\t6\n";
        let outfits = AssetIndex::from_text(text).unwrap();
        let names = |hash| match hash {
            0xa => Some("coat_mr1_000_c0_999_ab"),
            0xb => Some("hat_mr1_004_c0_999_ab"),
            _ => None,
        };
        let worn = |part, albedo| worn(Some(&outfits), part, albedo, &names);
        assert_eq!(worn(1, "hat_mr1_000_c0_999_ab"), (5, [1, 2, 3]));
        assert_eq!(worn(9, "MP_Hat_MR1_777_c0_990_ab"), (6, [4, 5, 6]));
        assert_eq!(worn(9, "hat_fr1_777_c0_990_ab").0, joaat(COMMON.0), "a woman's hat is another kind");
        assert_eq!(super::worn(None, 1, "hat_mr1_000_c0_999_ab", &names), (joaat(COMMON.0), COMMON.1));
    }

    #[test]
    fn a_parts_name_may_be_a_hash() {
        assert_eq!(hash_of("hash_0000002A"), 42);
        assert_eq!(hash_of("Coat_MR1_000"), joaat("coat_mr1_000"));
    }
}
