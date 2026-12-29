use std::collections::BTreeMap;

use openrage_app::models::LoadedModel;
use rage_formats::{
    shaders,
    texture::{Dimension, Format, Texture},
    ytd::{Layout, TextureDictionary},
};

/// Supplies original preview textures only where a plate's own maps are absent.
pub fn apply(model: &mut LoadedModel) -> Vec<String> {
    let mut missing = BTreeMap::new();
    for (_, drawable) in &model.drawables {
        for shader in &drawable.shaders {
            if shaders::name(shader.name_hash) != Some("vehicle_licenseplate") {
                continue;
            }
            for (name, is_normal) in [(shader.base_texture(), false), (shader.normal_texture(), true)] {
                if let Some(name) = name.filter(|name| model.find_texture(drawable, name).is_none()) {
                    missing.insert(name.to_ascii_lowercase(), is_normal);
                }
            }
        }
    }
    let names = missing.keys().cloned().collect();
    if !missing.is_empty() {
        let stem = model.drawables.first().map_or(String::new(), |(name, _)| name.to_ascii_uppercase());
        let registration: Vec<_> =
            stem.strip_suffix("_HI").unwrap_or(&stem).bytes().filter(u8::is_ascii_alphanumeric).take(8).collect();
        let textures = missing
            .into_iter()
            .map(|(name, normal)| {
                if normal {
                    texture(name, 1, 1, vec![128, 128, 255, 255])
                } else {
                    texture(name, 128, 64, plate_pixels(&registration))
                }
            })
            .collect();
        model.add_textures(
            "Generated preview plates".to_owned(),
            TextureDictionary {
                textures,
                errors: Vec::new(),
                layout: Layout::Legacy,
                version: 13,
                root: Vec::new(),
                stored: Vec::new(),
            },
        );
    }
    names
}

fn texture(name: String, width: u32, height: u32, data: Vec<u8>) -> Texture {
    Texture {
        name,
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

/// A generic plate with the model's label, drawn without the game's font atlas.
fn plate_pixels(registration: &[u8]) -> Vec<u8> {
    let mut pixels: Vec<_> = (0..64)
        .flat_map(|y| {
            (0..128).flat_map(move |x| {
                if !(4..124).contains(&x) || !(4..60).contains(&y) { [55, 60, 67, 255] } else { [219, 224, 227, 255] }
            })
        })
        .collect();
    let scale = if registration.len() > 5 { 2 } else { 3 };
    let width = (registration.len() * 6).saturating_sub(1) * scale;
    let left = (128 - width) / 2;
    let top = (64 - 7 * scale) / 2;
    for (index, &character) in registration.iter().enumerate() {
        let glyph = if character.is_ascii_digit() { character - b'0' + 26 } else { character - b'A' };
        for (row, bits) in GLYPHS[glyph as usize].into_iter().enumerate() {
            for col in 0..5 {
                if bits & (1 << (4 - col)) == 0 {
                    continue;
                }
                let x = left + (index * 6 + col) * scale;
                for y in top + row * scale..top + (row + 1) * scale {
                    for pixel in pixels[(y * 128 + x) * 4..(y * 128 + x + scale) * 4].as_chunks_mut::<4>().0 {
                        *pixel = [23, 30, 39, 255];
                    }
                }
            }
        }
    }
    pixels
}

// Five pixels per row, letters A-Z followed by digits 0-9.
const GLYPHS: [[u8; 7]; 36] = [
    [14, 17, 17, 31, 17, 17, 17],
    [30, 17, 17, 30, 17, 17, 30],
    [14, 17, 16, 16, 16, 17, 14],
    [30, 17, 17, 17, 17, 17, 30],
    [31, 16, 16, 30, 16, 16, 31],
    [31, 16, 16, 30, 16, 16, 16],
    [14, 17, 16, 23, 17, 17, 14],
    [17, 17, 17, 31, 17, 17, 17],
    [14, 4, 4, 4, 4, 4, 14],
    [7, 2, 2, 2, 2, 18, 12],
    [17, 18, 20, 24, 20, 18, 17],
    [16, 16, 16, 16, 16, 16, 31],
    [17, 27, 21, 21, 17, 17, 17],
    [17, 25, 21, 19, 17, 17, 17],
    [14, 17, 17, 17, 17, 17, 14],
    [30, 17, 17, 30, 16, 16, 16],
    [14, 17, 17, 17, 21, 18, 13],
    [30, 17, 17, 30, 20, 18, 17],
    [15, 16, 16, 14, 1, 1, 30],
    [31, 4, 4, 4, 4, 4, 4],
    [17, 17, 17, 17, 17, 17, 14],
    [17, 17, 17, 17, 17, 10, 4],
    [17, 17, 17, 21, 21, 21, 10],
    [17, 17, 10, 4, 10, 17, 17],
    [17, 17, 10, 4, 4, 4, 4],
    [31, 1, 2, 4, 8, 16, 31],
    [14, 17, 19, 21, 25, 17, 14],
    [4, 12, 4, 4, 4, 4, 14],
    [14, 17, 1, 2, 4, 8, 31],
    [30, 1, 1, 14, 1, 1, 30],
    [2, 6, 10, 18, 31, 2, 2],
    [31, 16, 16, 30, 1, 1, 30],
    [14, 16, 16, 30, 17, 17, 14],
    [31, 1, 2, 4, 8, 8, 8],
    [14, 17, 17, 14, 17, 17, 14],
    [14, 17, 17, 15, 1, 1, 14],
];

#[cfg(test)]
mod tests {
    use super::*;
    use rage_formats::drawable::{Drawable, Shader};

    fn model() -> LoadedModel {
        let plate = Shader {
            name_hash: 0x8a7a_2bef,
            textures: vec!["plate02".into(), "plate01_n".into()],
            samplers: vec![(0x5002_2388, "plate02".into()), (0x65df_0bce, "plate01_n".into())],
            ..Default::default()
        };
        LoadedModel::from_drawables(vec![("RS62_hi".into(), Drawable { shaders: vec![plate], ..Default::default() })])
    }

    #[test]
    fn preview_plate_fills_only_missing_maps_and_keeps_the_mods_originals() {
        let mut model = model();
        model.add_textures(
            "supplied.ytd".into(),
            TextureDictionary {
                textures: vec![texture("plate01_n".into(), 1, 1, vec![96, 96, 255, 255])],
                errors: Vec::new(),
                layout: Layout::Legacy,
                version: 13,
                root: Vec::new(),
                stored: Vec::new(),
            },
        );
        assert_eq!(apply(&mut model), ["plate02"]);
        let drawable = &model.drawables[0].1;
        let plate = model.texture(drawable, "plate02").unwrap();
        assert!(plate.data.as_chunks::<4>().0.contains(&[23, 30, 39, 255]));
        assert_eq!(model.texture(drawable, "plate01_n").unwrap().data, [96, 96, 255, 255]);
        assert!(apply(&mut model).is_empty());
    }
}
