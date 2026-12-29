use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use openrage_app::{
    models::LoadedModel,
    render::{self, Camera, Materials, View},
};
use rage_formats::{drawable, ytd};
use rmcp::{
    model::{CallToolResult, ContentBlock},
    schemars,
};
use serde::Deserialize;
use serde_json::json;

use crate::{assets, files};

#[derive(Default, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Angle {
    #[default]
    FrontThreeQuarter,
    RearThreeQuarter,
    Front,
    Rear,
    Left,
    Right,
    Top,
}

impl Angle {
    fn degrees(&self) -> (f32, f32) {
        match self {
            Self::FrontThreeQuarter => (133.0, 17.0),
            Self::RearThreeQuarter => (227.0, 17.0),
            Self::Front => (90.0, 0.0),
            Self::Rear => (270.0, 0.0),
            Self::Left => (180.0, 0.0),
            Self::Right => (0.0, 0.0),
            Self::Top => (90.0, 89.9),
        }
    }
}

#[derive(Default, Deserialize, schemars::JsonSchema)]
#[serde(rename_all = "snake_case")]
enum Background {
    #[default]
    Light,
    Dark,
    Transparent,
}

#[derive(Deserialize, schemars::JsonSchema)]
pub struct Request {
    /// Relative .yft or .ydr path, including !/ for assets inside RPF archives.
    path: String,
    /// Optional relative .ytd paths. Omit to find matching dictionaries beside the model.
    #[serde(default)]
    texture_paths: Vec<String>,
    /// Requested detail level, 0 (most detailed) to 3.
    #[serde(default)]
    lod: u8,
    /// Camera preset. Default: front_three_quarter.
    #[serde(default)]
    view: Angle,
    /// Override the preset's orbit angle in degrees. Front = 90, left = 180, rear = 270, right = 0.
    yaw: Option<f32>,
    /// Override the camera elevation in degrees, between -89.9 and 89.9.
    pitch: Option<f32>,
    /// Field of view in degrees (20 to 70). Default: 35.
    fov: Option<f32>,
    /// 1 fits the vehicle in frame. Use 0.5 to 3 for wider or tighter framing.
    zoom: Option<f32>,
    /// Screen-space shift as a fraction of the frame width (-0.5 to 0.5). Positive moves the vehicle right.
    shift_x: Option<f32>,
    /// Screen-space shift as a fraction of the frame height (-0.5 to 0.5). Positive moves the vehicle up.
    shift_y: Option<f32>,
    /// Image width in pixels (256 to 1600). Default: 1000.
    width: Option<u32>,
    /// Image height in pixels (256 to 1600). Default: 650.
    height: Option<u32>,
    /// Background fill. Default: light.
    #[serde(default)]
    background: Background,
}

pub fn take(root: &Path, request: Request) -> Result<CallToolResult> {
    let (width, height) = (request.width.unwrap_or(1000), request.height.unwrap_or(650));
    let (default_yaw, default_pitch) = request.view.degrees();
    let yaw = request.yaw.unwrap_or(default_yaw);
    let pitch = request.pitch.unwrap_or(default_pitch);
    let zoom = request.zoom.unwrap_or(1.0);
    let fov = request.fov.unwrap_or(35.0);
    let shift = [request.shift_x.unwrap_or(0.0), request.shift_y.unwrap_or(0.0)];
    ensure!((256..=1600).contains(&width) && (256..=1600).contains(&height), "Image sides must be 256 to 1600 pixels");
    ensure!(request.lod <= 3, "LOD must be between 0 and 3");
    ensure!(yaw.is_finite() && (-89.9..=89.9).contains(&pitch), "Invalid camera angles");
    ensure!((0.5..=3.0).contains(&zoom) && (20.0..=70.0).contains(&fov), "Invalid zoom or field of view");
    ensure!(shift.iter().all(|v| (-0.5..=0.5).contains(v)), "Camera shift must be between -0.5 and 0.5");
    let (mut model, lod) = load_model(root, &request.path, request.lod)?;
    let dictionaries = dictionaries(root, &request)?;
    let mut texture_errors = 0;
    for path in &dictionaries {
        let resource = assets::resource(&files::read(root, path, assets::MAX_ASSET)?)?;
        let dictionary = ytd::parse(&resource).with_context(|| format!("Cannot read textures from {path}"))?;
        texture_errors += dictionary.errors.len();
        model.add_dictionaries([(path.clone(), dictionary)]);
    }
    let textures = model
        .external
        .iter()
        .map(|(_, d)| d)
        .chain(model.drawables.iter().filter_map(|(_, d)| d.textures.as_ref()))
        .flat_map(|dictionary| &dictionary.textures);
    let mut pixels = 0;
    for texture in textures {
        ensure!(texture.width <= 8192 && texture.height <= 8192, "Texture dimensions exceed the render limit");
        pixels += u64::from(texture.width) * u64::from(texture.height);
        ensure!(pixels <= 96 * 1024 * 1024, "Texture dictionaries exceed the render pixel budget");
    }
    let look = model.default_look();
    let (lo, hi) = render::bounds(&model, &look.parts).context("The model contains no visible geometry")?;
    let view = View { yaw: yaw.rem_euclid(360.0).to_radians(), pitch: pitch.to_radians(), zoom };
    let camera = frame(lo, hi, view, fov.to_radians(), [width as f32, height as f32], shift);
    let materials = Materials::new(&model);
    let mut rgba = render::render_camera(&model, &look, &materials, &camera, None, width as usize, height as usize);
    ensure!(
        rgba.as_chunks::<4>().0.iter().any(|pixel| pixel[3] > 0),
        "The camera did not capture the model; try reset framing with zoom 1 and zero shift"
    );
    fill_background(&mut rgba, &request.background);
    let png = rage_formats::png(width, height, &rgba)?;
    let mut response = CallToolResult::structured(json!({
        "path": request.path,
        "width": width,
        "height": height,
        "lod_selected": lod,
        "yaw": yaw.rem_euclid(360.0),
        "pitch": pitch,
        "fov": fov,
        "zoom": zoom,
        "shift_x": shift[0],
        "shift_y": shift[1],
        "texture_paths": dictionaries,
        "texture_parse_errors": texture_errors,
    }));
    response.content.push(ContentBlock::image(STANDARD.encode(png), "image/png"));
    Ok(response)
}

fn load_model(root: &Path, path: &str, lod: u8) -> Result<(LoadedModel, u64)> {
    let extension = files::extension(path);
    ensure!(matches!(extension.as_deref(), Some("yft" | "ydr")), "Photos require a .yft or .ydr model");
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

fn dictionaries(root: &Path, request: &Request) -> Result<Vec<String>> {
    if !request.texture_paths.is_empty() {
        ensure!(request.texture_paths.len() <= 4, "Provide at most four texture dictionaries");
        for path in &request.texture_paths {
            if files::extension(path).as_deref() != Some("ytd") {
                bail!("Texture overrides must point to .ytd files");
            }
        }
        return Ok(request.texture_paths.clone());
    }
    let stem = Path::new(&request.path).file_stem().and_then(|stem| stem.to_str()).context("Invalid model name")?;
    let stem = stem.to_ascii_lowercase();
    let base = stem.strip_suffix("_hi").unwrap_or(&stem);
    files::siblings(root, &request.path, &[format!("{base}.ytd"), format!("{base}+hi.ytd"), "vehshare.ytd".to_owned()])
}

fn frame(lo: [f32; 3], hi: [f32; 3], view: View, fov: f32, size: [f32; 2], shift: [f32; 2]) -> Camera {
    let mut camera = render::orbit_camera(lo, hi, view);
    let center: [f32; 3] = std::array::from_fn(|i| (lo[i] + hi[i]) * 0.5);
    let focal = size[0].min(size[1]) * 0.5 / (fov * 0.5).tan();
    let dot = |a: [f32; 3], b: [f32; 3]| (a[0] * b[0]) + (a[1] * b[1]) + (a[2] * b[2]);
    // Match the renderer's projection and reserve 8% margin on each side.
    let [slope_x, slope_y] = size.map(|side| side * 0.42 / focal);
    let mut distance = 0.0_f32;
    let mut nearest = 0.0_f32;
    for corner in 0..8 {
        let p = std::array::from_fn(|i| if corner & (1 << i) == 0 { lo[i] - center[i] } else { hi[i] - center[i] });
        let z = dot(p, camera.forward);
        let x = dot(p, camera.right).abs();
        let y = dot(p, camera.up).abs();
        distance = distance.max((x / slope_x).max(y / slope_y) - z);
        nearest = nearest.max(-z);
    }
    let distance = (distance / view.zoom).max(nearest + camera.radius * 0.05);
    let [pan_x, pan_y] = std::array::from_fn(|i| shift[i] * size[i] * distance / focal);
    camera.eye = std::array::from_fn(|i| {
        center[i] - camera.forward[i] * distance - camera.right[i] * pan_x - camera.up[i] * pan_y
    });
    camera.distance = distance;
    camera.fov = fov;
    camera
}

fn fill_background(rgba: &mut [u8], background: &Background) {
    let color = match background {
        Background::Light => [233u16, 236, 241],
        Background::Dark => [32, 38, 48],
        Background::Transparent => return,
    };
    for pixel in rgba.as_chunks_mut::<4>().0 {
        let alpha = u16::from(pixel[3]);
        for channel in 0..3 {
            pixel[channel] = ((u16::from(pixel[channel]) * alpha + color[channel] * (255 - alpha)) / 255) as u8;
        }
        pixel[3] = 255;
    }
}
