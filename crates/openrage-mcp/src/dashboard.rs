use anyhow::{Result, ensure};
use std::collections::HashMap;

use openrage_app::{
    models::{ADDED_PREFIX, LoadedModel},
    render::{self, Camera},
};
use rage_formats::{
    drawable::Mesh,
    math,
    texture::{Dimension, Format, Texture},
    ytd::{Layout, TextureDictionary},
};

const TARGETS: &[&str] = &["script_rt_dials_race", "script_rt_dials_cavalcade"];

pub fn target(name: &str) -> Option<&'static str> {
    TARGETS.iter().copied().find(|target| name.eq_ignore_ascii_case(target))
}
const WIDTH: usize = 512;
const HEIGHT: usize = 256;

/// The visible dial surfaces used by the dashboard camera.
pub struct Display {
    center: [f32; 3],
    pub texture: &'static str,
}

impl Display {
    pub fn find(model: &LoadedModel, visible: &[bool]) -> Option<Self> {
        let mut lo = [f32::INFINITY; 3];
        let mut hi = [f32::NEG_INFINITY; 3];
        let mut selected = None;
        for (part, drawable) in model.shown(visible) {
            for mesh in &drawable.meshes {
                let Some(texture) = drawable
                    .shaders
                    .get(usize::from(mesh.shader))
                    .and_then(|shader| shader.base_texture())
                    .and_then(target)
                else {
                    continue;
                };
                if mesh.uvs.len() != mesh.positions.len() || selected.is_some_and(|selected| selected != texture) {
                    continue;
                }
                selected = Some(texture);
                for &position in &mesh.positions {
                    let p = math::transform_point(&part.transform, position);
                    for i in 0..3 {
                        lo[i] = lo[i].min(p[i]);
                        hi[i] = hi[i].max(p[i]);
                    }
                }
            }
        }
        let center = std::array::from_fn(|i| (lo[i] + hi[i]) * 0.5);
        if !center.iter().all(|coordinate| coordinate.is_finite()) {
            return None;
        }
        Some(Self { center, texture: selected? })
    }

    pub fn camera(&self, zoom: f32, fov: f32) -> Camera {
        let [x, y, z] = self.center;
        let distance = 0.43 / zoom;
        let rise = 0.18 / zoom;
        let mut camera =
            render::fly_camera([x, y - distance, z + rise], std::f32::consts::FRAC_PI_2, (-rise).atan2(distance), 1.0);
        camera.distance = distance;
        camera.fov = fov;
        camera
    }

    pub fn apply_texture(&self, model: &mut LoadedModel, speed: u16, rpm: u16) -> Result<()> {
        let mut mapped = false;
        for (_, drawable) in &mut model.drawables {
            for mesh in &mut drawable.meshes {
                if drawable
                    .shaders
                    .get(usize::from(mesh.shader))
                    .and_then(|shader| shader.base_texture())
                    .is_some_and(|texture| texture.eq_ignore_ascii_case(self.texture))
                {
                    mapped |= map_display(mesh);
                }
            }
        }
        ensure!(mapped, "This instrument cluster has no supported rectangular readout");
        let mut panel = Panel { pixels: [5, 10, 19, 255].repeat(WIDTH * HEIGHT), uv: [0.0, 0.0, 0.49, 1.0] };
        panel.number(speed);
        panel.uv = [0.5, 0.0, 0.98, 1.0];
        panel.number(rpm);
        for index in 0..12 {
            let active = u32::from(rpm) >= (index + 1) * 750;
            let color = match (active, index >= 9) {
                (false, _) => [24, 41, 58, 255],
                (true, false) => [37, 207, 238, 255],
                (true, true) => [255, 75, 50, 255],
            };
            panel.rect(0.11 + index as f32 * 0.066, 0.68, 0.053, 0.10, color);
        }
        let texture = Texture {
            name: self.texture.to_owned(),
            width: WIDTH as u32,
            height: HEIGHT as u32,
            depth: 1,
            levels: 1,
            format: Format::R8G8B8A8_UNORM,
            dimension: Dimension::Texture2D,
            usage: 0,
            data: panel.pixels,
        };
        model.add_textures(
            format!("{ADDED_PREFIX}Dashboard preview"),
            TextureDictionary {
                textures: vec![texture],
                errors: Vec::new(),
                layout: Layout::Legacy,
                version: 13,
                root: Vec::new(),
                stored: Vec::new(),
            },
        );
        Ok(())
    }
}

#[derive(Default)]
struct Region {
    vertices: Vec<usize>,
    area: f32,
}

impl Region {
    fn bounds(&self, mesh: &Mesh) -> [f32; 4] {
        let mut box_xz = [f32::INFINITY, f32::INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY];
        for &index in &self.vertices {
            let [x, _, z] = mesh.positions[index];
            box_xz = [box_xz[0].min(x), box_xz[1].min(z), box_xz[2].max(x), box_xz[3].max(z)];
        }
        box_xz
    }
}

fn root(parent: &mut [usize], mut index: usize) -> usize {
    while parent[index] != index {
        parent[index] = parent[parent[index]];
        index = parent[index];
    }
    index
}

fn join(parent: &mut [usize], a: usize, b: usize) {
    let a = root(parent, a);
    let b = root(parent, b);
    parent[b] = a;
}

fn map_display(mesh: &mut Mesh) -> bool {
    let count = mesh.positions.len();
    let mut parent: Vec<_> = (0..count).collect();
    let mut positions = HashMap::new();
    for (index, point) in mesh.positions.iter().enumerate() {
        let key = point.map(|p| (p * 1_000_000.0).round() as i32);
        if let Some(previous) = positions.insert(key, index) {
            join(&mut parent, previous, index);
        }
    }
    let mut areas = HashMap::new();
    let triangles = || {
        mesh.indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|tri| tri.map(|i| i as usize))
            .filter(|tri| tri.iter().all(|i| *i < count))
    };
    for [a, b, c] in triangles() {
        join(&mut parent, a, b);
        join(&mut parent, a, c);
    }
    for [a, b, c] in triangles() {
        let id = root(&mut parent, a);
        let [a, b, c] = [a, b, c].map(|i| mesh.positions[i]);
        let area = ((b[0] - a[0]) * (c[2] - a[2]) - (c[0] - a[0]) * (b[2] - a[2])).abs() * 0.5;
        *areas.entry(id).or_insert(0.0) += area;
    }
    let mut regions = HashMap::<usize, Region>::new();
    for i in 0..count {
        let id = root(&mut parent, i);
        let region = regions.entry(id).or_default();
        region.vertices.push(i);
        region.area = areas.get(&id).copied().unwrap_or_default();
    }
    let mut candidates: Vec<_> = regions
        .values()
        .filter_map(|region| {
            let [x, z, max_x, max_z] = region.bounds(mesh);
            let (w, h) = (max_x - x, max_z - z);
            let rect = w * h;
            (rect > 0.00001 && w / h >= 0.65 && w / h <= 3.2 && region.area / rect >= 0.73).then_some((region, x, rect))
        })
        .collect();
    candidates.sort_unstable_by(|a, b| b.2.total_cmp(&a.2).then(a.1.total_cmp(&b.1)));
    // Wide numeric readouts are the largest rectangular panels. The speed readout is left of RPM.
    let mut readouts: Vec<_> = candidates.into_iter().take(2).collect();
    readouts.sort_unstable_by(|a, b| a.1.total_cmp(&b.1));
    if readouts.is_empty() {
        return false;
    }
    let single = readouts.len() == 1;
    mesh.uvs = vec![[0.999, 0.999]; count];
    for (slot, (region, _, _)) in readouts.into_iter().enumerate() {
        let [min_x, min_z, max_x, max_z] = region.bounds(mesh);
        for &index in &region.vertices {
            let [x, _, z] = mesh.positions[index];
            mesh.uvs[index] = [
                slot as f32 * 0.5 + (x - min_x) / (max_x - min_x) * if single { 0.98 } else { 0.49 },
                0.01 + (max_z - z) / (max_z - min_z) * 0.98,
            ];
        }
    }
    true
}

struct Panel {
    uv: [f32; 4],
    pixels: Vec<u8>,
}

impl Panel {
    fn rect(&mut self, x: f32, y: f32, width: f32, height: f32, rgba: [u8; 4]) {
        let [u0, v0, u1, v1] = self.uv;
        let px = |x: f32| ((u0 + x * (u1 - u0)) * WIDTH as f32).round() as usize;
        let py = |y: f32| ((v0 + y * (v1 - v0)) * HEIGHT as f32).round() as usize;
        for row in py(y)..py(y + height).min(HEIGHT) {
            let start = (row * WIDTH + px(x)) * 4;
            let end = (row * WIDTH + px(x + width).min(WIDTH)) * 4;
            for pixel in self.pixels[start..end].as_chunks_mut::<4>().0 {
                *pixel = rgba;
            }
        }
    }

    fn number(&mut self, value: u16) {
        let digits = value.to_string();
        let start = 0.5 - digits.len() as f32 * 0.092;
        for (index, digit) in digits.bytes().enumerate() {
            self.digit(usize::from(digit - b'0'), start + index as f32 * 0.185);
        }
    }

    fn digit(&mut self, digit: usize, left: f32) {
        const DIGITS: [u8; 10] = [0x3f, 0x06, 0x5b, 0x4f, 0x66, 0x6d, 0x7d, 0x07, 0x7f, 0x6f];
        let segments = [
            (0.023, 0.16, 0.114, 0.030),
            (0.135, 0.19, 0.024, 0.145),
            (0.135, 0.365, 0.024, 0.145),
            (0.023, 0.51, 0.114, 0.030),
            (0.000, 0.365, 0.024, 0.145),
            (0.000, 0.19, 0.024, 0.145),
            (0.023, 0.335, 0.114, 0.030),
        ];
        for (index, (x, y, w, h)) in segments.into_iter().enumerate() {
            if DIGITS[digit] & (1 << index) != 0 {
                self.rect(left + x, y, w, h, [194, 240, 253, 255]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separate_readouts_are_mapped_to_the_speed_and_rpm_atlas_regions() {
        let mut mesh = Mesh {
            positions: [0.0, 3.0]
                .into_iter()
                .flat_map(|x| [[x, 0.0, 0.0], [x + 1.0, 0.0, 0.0], [x, 0.0, 1.0], [x + 1.0, 0.0, 1.0]])
                .collect(),
            indices: vec![0, 1, 2, 1, 3, 2, 4, 5, 6, 5, 7, 6],
            ..Mesh::default()
        };
        assert!(map_display(&mut mesh));
        assert!(mesh.uvs[..4].iter().all(|uv| uv[0] < 0.5));
        assert!(mesh.uvs[4..].iter().all(|uv| uv[0] >= 0.5));
        assert!(mesh.uvs[0][1] > mesh.uvs[2][1], "the readout is upright");
    }
}
