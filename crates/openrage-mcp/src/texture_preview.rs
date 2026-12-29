use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use rage_formats::texture::{Texture, mip_side};
use rmcp::{
    model::{CallToolResult, ContentBlock},
    schemars,
};
use serde::Deserialize;
use serde_json::json;

use crate::{files, inventory, texture_library, vehicle};

#[derive(Deserialize, schemars::JsonSchema)]
pub struct Request {
    /// Source path from list_vehicle_components, either a YTD dictionary or a model containing an embedded texture.
    path: String,
    /// Texture name, case-insensitive.
    name: String,
    /// Drawable index from the inventory for an embedded texture. Omit for a standalone YTD.
    drawable_index: Option<usize>,
    /// Mip level. Omit to use the first level whose longer side is at most 1024 pixels, when available.
    mip: Option<u32>,
}

pub fn preview(root: &vehicle::Roots, request: Request) -> Result<CallToolResult> {
    if files::extension(&request.path).as_deref() == Some("ytd") {
        ensure!(request.drawable_index.is_none(), "A standalone texture dictionary has no drawable index");
        let dictionary = vehicle::read_dictionary(root, &request.path)?;
        return image(inventory::find_texture(&dictionary, &request.name)?, &request);
    }
    if request.path.starts_with(texture_library::GENERATED_PREFIX)
        || matches!(files::extension(&request.path).as_deref(), Some("png" | "dds"))
    {
        ensure!(request.drawable_index.is_none(), "A loose texture has no drawable index");
        let texture = texture_library::read_loose(root, &request.path)?;
        ensure!(
            texture.name.eq_ignore_ascii_case(&request.name),
            "The source does not match the requested texture name"
        );
        return image(&texture, &request);
    }
    let drawable_index = request.drawable_index.context("Provide drawable_index for an embedded texture")?;
    let (model, _) = vehicle::load(&root.mods, &request.path, 0)?;
    let dictionary = model
        .drawables
        .get(drawable_index)
        .context("Unknown drawable index")?
        .1
        .textures
        .as_ref()
        .context("The drawable contains no texture dictionary")?;
    image(inventory::find_texture(dictionary, &request.name)?, &request)
}

fn image(texture: &Texture, request: &Request) -> Result<CallToolResult> {
    ensure!(texture.width > 0 && texture.height > 0 && texture.levels > 0, "Invalid texture dimensions or mip count");
    let last = (texture.levels - 1).min(31);
    let largest = texture.width.max(texture.height);
    let mip = request.mip.unwrap_or_else(|| (0..=last).find(|level| mip_side(largest, *level) <= 1024).unwrap_or(last));
    ensure!(mip <= last, "The texture does not contain mip level {mip}");
    let (width, height) = (mip_side(texture.width, mip), mip_side(texture.height, mip));
    ensure!(width <= 4096 && height <= 4096, "This mip exceeds the image decode limit; request a smaller mip");
    let start = (0..mip)
        .try_fold(0usize, |total, level| total.checked_add(texture.level_size(level)?))
        .context("Invalid texture mip offsets")?;
    let size = texture.level_size(mip).context("Unsupported texture format")?;
    let pixels = texture.data.get(start..start.saturating_add(size)).context("Incomplete texture data")?;
    let level = Texture {
        name: texture.name.clone(),
        width,
        height,
        depth: 1,
        levels: 1,
        format: texture.format,
        dimension: rage_formats::texture::Dimension::Texture2D,
        usage: texture.usage,
        data: pixels.to_vec(),
    };
    let rgba = level.to_rgba().context("OpenRAGE could not decode the texture")?;
    let image = image::RgbaImage::from_raw(width, height, rgba).context("Invalid decoded pixel buffer")?;
    let image = if width.max(height) > 1600 {
        image::DynamicImage::ImageRgba8(image).thumbnail(1600, 1600).into_rgba8()
    } else {
        image
    };
    let png = rage_formats::png(image.width(), image.height(), image.as_raw())?;
    let mut result = CallToolResult::structured(json!({
        "texture": inventory::texture_row(&request.path, request.drawable_index, texture),
        "mip": mip,
        "slice": 0,
        "preview_width": image.width(),
        "preview_height": image.height(),
    }));
    result.content.push(ContentBlock::image(STANDARD.encode(png), "image/png"));
    Ok(result)
}
