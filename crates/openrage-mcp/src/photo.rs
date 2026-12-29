use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use openrage_app::render::{self, Camera, GlassOpacity, Materials, PhotoEffects, SceneItem, VehicleLights, View};
use rage_formats::math;
use rmcp::{
    model::{CallToolResult, ContentBlock},
    schemars,
};
use serde::Deserialize;
use serde_json::json;

use crate::{
    dashboard::{self, Display},
    plates, vehicle,
};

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
    Dashboard,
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
            Self::Dashboard => (90.0, 0.0),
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
    /// Vehicle glass opacity from 0 (invisible) to 1 (fully opaque). Omit to use the model's normal glazing.
    glass_opacity: Option<f32>,
    /// Optional diffuse texture name to apply glass_opacity to specific glass only, e.g. glass22 for the Audi's windows.
    glass_texture: Option<String>,
    /// Simulate illuminated exterior headlights.
    #[serde(default)]
    headlights: bool,
    /// Simulate illuminated red brake lights at the rear.
    #[serde(default)]
    brake_lights: bool,
    /// Lamp brightness multiplier (0 to 12). Default: 1.65 for a subtle LED look.
    light_intensity: Option<f32>,
    /// Bright halo around headlamps and brake lights (0 to 3). Default: 0.45.
    light_bloom: Option<f32>,
    /// Simulate this digital speed in km/h (0 to 500) on supported dashboard render targets.
    speed_kmh: Option<u16>,
    /// Simulate this engine speed (0 to 12000 RPM) on supported dashboard render targets.
    rpm: Option<u16>,
    /// Convert the displayed value to mph for instrument panels labeled MPH.
    #[serde(default)]
    dashboard_mph: bool,
    /// Background fill. Default: light.
    #[serde(default)]
    background: Background,
}

pub fn take(root: &vehicle::Roots, request: Request) -> Result<CallToolResult> {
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
    ensure!(
        request.glass_opacity.is_none_or(|opacity| (0.0..=1.0).contains(&opacity)),
        "Glass opacity must be between 0 and 1"
    );
    ensure!(request.glass_texture.is_none() || request.glass_opacity.is_some(), "glass_texture requires glass_opacity");
    let glass =
        request.glass_opacity.map(|opacity| GlassOpacity { opacity, texture: request.glass_texture.as_deref() });
    let light_intensity = request.light_intensity.unwrap_or(1.65);
    let light_bloom = request.light_bloom.unwrap_or(0.45);
    ensure!((0.0..=12.0).contains(&light_intensity), "Light intensity must be between 0 and 12");
    ensure!((0.0..=3.0).contains(&light_bloom), "Light bloom must be between 0 and 3");
    let speed = request.speed_kmh.unwrap_or(0);
    let rpm = request.rpm.unwrap_or(0);
    let displayed_speed = if request.dashboard_mph { (f32::from(speed) / 1.609_344).round() as u16 } else { speed };
    ensure!(speed <= 500 && rpm <= 12000, "Speed must be 0 to 500 km/h and RPM must be 0 to 12000");
    let dashboard_view = matches!(request.view, Angle::Dashboard);
    ensure!(
        !dashboard_view || (request.yaw.is_none() && request.pitch.is_none() && shift == [0.0; 2]),
        "Dashboard view uses automatic aiming; use fov and zoom to frame it"
    );
    let (mut model, lod) = vehicle::load(&root.mods, &request.path, request.lod)?;
    let texture_resolution = vehicle::attach_dictionaries(root, &request.path, &request.texture_paths, &mut model)?;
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
    let fallback_plate_textures = plates::apply(&mut model);
    let explicit_dashboard = dashboard_view || request.speed_kmh.is_some() || request.rpm.is_some();
    let missing_dashboard = model.drawables.iter().any(|(_, drawable)| {
        drawable.shaders.iter().any(|shader| {
            shader
                .base_texture()
                .filter(|texture| dashboard::target(texture).is_some())
                .is_some_and(|texture| model.find_texture(drawable, texture).is_none())
        })
    });
    let display =
        match Display::find(&model, &model.default_visibility()).filter(|_| explicit_dashboard || missing_dashboard) {
            Some(display) => match display.apply_texture(&mut model, displayed_speed, rpm) {
                Ok(()) => Some(display),
                Err(error) if explicit_dashboard => return Err(error),
                Err(_) => None,
            },
            None if explicit_dashboard => {
                anyhow::bail!("This model has no supported digital dashboard render target")
            }
            None => None,
        };
    let look = model.default_look();
    if let Some(option) = glass.filter(|option| option.texture.is_some()) {
        ensure!(
            model.shown(&look.parts).any(|(part, drawable)| drawable.meshes.iter().any(|mesh| {
                model.tint(&look, part.drawable, mesh.shader).is_some()
                    && drawable.shaders.get(usize::from(mesh.shader)).is_some_and(|shader| {
                        drawable.is_vehicle_glass_material(shader) && option.matches_texture(shader)
                    })
            })),
            "No visible vehicle glass uses that diffuse texture"
        );
    }
    let (lo, hi) = render::bounds(&model, &look.parts).context("The model contains no visible geometry")?;
    let view = View { yaw: yaw.rem_euclid(360.0).to_radians(), pitch: pitch.to_radians(), zoom };
    let camera = if dashboard_view {
        display.as_ref().context("Dashboard view requires a visible digital display")?.camera(zoom, fov.to_radians())
    } else {
        frame(lo, hi, view, fov.to_radians(), [width as f32, height as f32], shift)
    };
    let length = hi[1] - lo[1];
    let lights = (request.headlights || request.brake_lights).then_some(VehicleLights {
        front_y: request.headlights.then_some(hi[1] - length * 0.20),
        rear_y: request.brake_lights.then_some(lo[1] + length * 0.22),
        intensity: light_intensity,
        bloom: light_bloom,
    });
    let effects = PhotoEffects { glass, lights, dashboard_texture: display.as_ref().map(|display| display.texture) };
    let materials = Materials::new(&model);
    let item = SceneItem { model: &model, look: &look, materials: &materials, transform: math::IDENTITY, skin: None };
    let mut rgba = render::render_scene_with_effects(&[item], &camera, width as usize, height as usize, effects);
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
        "glass_opacity": request.glass_opacity,
        "glass_texture": request.glass_texture,
        "headlights": request.headlights,
        "brake_lights": request.brake_lights,
        "light_intensity": light_intensity,
        "light_bloom": light_bloom,
        "dashboard": display.as_ref().map(|display| json!({"texture": display.texture, "speed_kmh": speed, "displayed_speed": displayed_speed, "unit": if request.dashboard_mph { "mph" } else { "km/h" }, "rpm": rpm})),
        "texture_paths": texture_resolution.paths,
        "fallback_plate_textures": fallback_plate_textures,
        "texture_parse_errors": texture_resolution.parse_errors,
        "texture_warnings": texture_resolution.warnings,
        "texture_metadata": texture_resolution.dependencies.metadata,
        "declared_texture_dictionaries": texture_resolution.dependencies.dictionaries,
        "ambiguous_textures": texture_resolution.ambiguous,
    }));
    response.content.push(ContentBlock::image(STANDARD.encode(png), "image/png"));
    Ok(response)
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
