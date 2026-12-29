//! What some of GTA IV's peds need to look right: a picture for another skin
//! than the one in their dictionary, and copies of body parts left out.

use rage_formats::drawable::Drawable;
use rage_formats::ytd::TextureDictionary;

use super::Part;

/// A diffuse picture's name without the skin it is for: `head_diff_000_a_` of `head_diff_000_a_uni`.
fn without_skin(name: &str) -> Option<&str> {
    let at = name.rfind('_')? + 1;
    name[..at].contains("_diff_").then_some(&name[..at])
}

/// Shaders whose picture is missing take the same one for another skin (`cs_marta` names
/// `head_diff_000_a_uni`, her dictionary has `head_diff_000_a_bla`).
pub(super) fn take_other_skins(drawables: &mut [(String, Drawable)], external: &[(String, TextureDictionary)]) {
    for (_, d) in drawables {
        let own = d.textures.iter().chain(external.iter().map(|(_, t)| t));
        let there: Vec<&str> = own.flat_map(|t| &t.textures).map(|t| t.name.as_str()).collect();
        let mut found: Vec<(String, String)> = Vec::new();
        for name in d.shaders.iter().filter_map(|s| s.base_texture()) {
            if there.iter().any(|t| t.eq_ignore_ascii_case(name)) {
                continue;
            }
            let same_but_skin = |t: &&&str| match (without_skin(t), without_skin(name)) {
                (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                _ => false,
            };
            if let Some(other) = there.iter().filter(same_but_skin).min() {
                found.push((name.to_owned(), (*other).to_owned()));
            }
        }
        for s in &mut d.shaders {
            for name in s.samplers.iter_mut().map(|(_, n)| n).chain(&mut s.textures) {
                if let Some((_, other)) = found.iter().find(|(missing, _)| missing == name) {
                    name.clone_from(other);
                }
            }
        }
    }
}

/// Hides a piece without a known name (`m_y_genstreet_20#81e2e57d`) that has the shape of a shown body part:
/// both would be drawn at the same place.
pub(super) fn hide_copies(drawables: &[(String, Drawable)], parts: &mut [Part]) {
    let shape = |p: &Part| drawables[p.drawable].1.meshes.iter().flat_map(|m| &m.positions);
    let copies: Vec<usize> = (0..parts.len())
        .filter(|&i| {
            let copy = &parts[i];
            let of_body = |p: &&Part| p.visible && !p.name.contains('#') && p.transform == copy.transform;
            copy.visible
                && copy.name.contains('#')
                && shape(copy).next().is_some()
                && parts.iter().filter(of_body).any(|p| shape(p).eq(shape(copy)))
        })
        .collect();
    copies.into_iter().for_each(|i| parts[i].visible = false);
}
