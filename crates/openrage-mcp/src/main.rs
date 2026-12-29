use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result};
use clap::Parser;
use rmcp::{
    ServerHandler, ServiceExt,
    handler::server::wrapper::Parameters,
    model::{CallToolResult, ContentBlock},
    schemars, tool, tool_handler, tool_router, transport,
};
use serde::Deserialize;

mod assets;
mod dashboard;
mod files;
mod inventory;
mod photo;
mod plates;
mod texture_library;
mod texture_preview;
mod txd;
mod vehicle;

#[derive(Parser)]
#[command(about = "Read-only MCP server for local GTA V vehicle mods")]
struct Options {
    /// Directory containing the mods that the MCP client may inspect.
    #[arg(long)]
    root: PathBuf,
    /// GTA V folder containing optional loose shared YTD files.
    #[arg(long)]
    game_root: Option<PathBuf>,
    /// Additional local folder of PNG, DDS and YTD textures. May be repeated.
    #[arg(long = "texture-root")]
    texture_roots: Vec<PathBuf>,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct ListRequest {
    /// Relative directory or RPF location. Use "dlc.rpf!/path/vehicles.rpf" for a nested RPF.
    path: String,
    /// Number of matching entries to skip.
    #[serde(default)]
    offset: usize,
}

#[derive(Deserialize, schemars::JsonSchema)]
struct InspectRequest {
    /// Relative asset path, for example "stream/car.yft" or "dlc.rpf!/x64/vehicles.rpf!/car.yft".
    path: String,
    /// Requested model detail level (0-3, 0 is most detailed). Omit for 0.
    #[serde(default)]
    lod: u8,
}

struct VehicleServer {
    roots: Arc<vehicle::Roots>,
    work_slot: Arc<tokio::sync::Semaphore>,
}

#[tool_router]
impl VehicleServer {
    #[tool(
        description = "List GTA V vehicle assets, metadata, directories and nested archives. Browse one directory at a time and use next_offset to continue.",
        annotations(title = "List vehicle mod files", read_only_hint = true, open_world_hint = false)
    )]
    async fn list_vehicle_files(&self, Parameters(request): Parameters<ListRequest>) -> CallToolResult {
        self.run(move |root| files::list(&root.mods, &request.path, request.offset).map(CallToolResult::structured))
            .await
    }

    #[tool(
        description = "Inspect GTA V YFT vehicle fragments, YDR drawables, YTD textures or XML META files. Returns model statistics, materials, texture references and skeleton details when available.",
        annotations(title = "Inspect vehicle asset", read_only_hint = true, open_world_hint = false)
    )]
    async fn inspect_vehicle_asset(&self, Parameters(request): Parameters<InspectRequest>) -> CallToolResult {
        self.run(move |root| assets::inspect(&root, &request.path, request.lod).map(CallToolResult::structured)).await
    }

    #[tool(
        description = "Render a PNG photo of a GTA V YFT or YDR from a camera preset or a custom angle. Auto-frame the entire vehicle by default, then adjust zoom, composition and glass opacity. Use glass_texture to target glass by diffuse texture. Optional headlights, brake_lights, light_intensity, light_bloom, speed_kmh and rpm simulate a vehicle state; use the dashboard view for supported digital displays.",
        annotations(title = "Take vehicle photo", read_only_hint = true, open_world_hint = false)
    )]
    async fn take_vehicle_photo(&self, Parameters(request): Parameters<photo::Request>) -> CallToolResult {
        self.run(move |root| photo::take(&root, request)).await
    }

    #[tool(
        description = "List vehicle parts, bones, meshes, materials, texture dictionaries or texture references. Includes model-space positions and transforms, geometry bounds and texture sources. Read all pages using next_offset.",
        annotations(title = "List vehicle components", read_only_hint = true, open_world_hint = false)
    )]
    async fn list_vehicle_components(&self, Parameters(request): Parameters<inventory::Request>) -> CallToolResult {
        self.run(move |root| inventory::list(&root, request).map(CallToolResult::structured)).await
    }

    #[tool(
        description = "Preview one GTA V texture as PNG using its source path and name from list_vehicle_components. Accepts a YTD path or an embedded texture's model path and drawable index.",
        annotations(title = "Preview vehicle texture", read_only_hint = true, open_world_hint = false)
    )]
    async fn preview_vehicle_texture(
        &self,
        Parameters(request): Parameters<texture_preview::Request>,
    ) -> CallToolResult {
        self.run(move |root| texture_preview::preview(&root, request)).await
    }

    async fn run(
        &self,
        work: impl FnOnce(Arc<vehicle::Roots>) -> Result<CallToolResult> + Send + 'static,
    ) -> CallToolResult {
        let Ok(permit) = self.work_slot.clone().acquire_owned().await else {
            return CallToolResult::error(vec![ContentBlock::text("The inspection worker is unavailable.")]);
        };
        let root = self.roots.clone();
        let result = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            work(root)
        })
        .await;
        match result {
            Ok(Ok(result)) => result,
            Ok(Err(err)) => CallToolResult::error(vec![ContentBlock::text(format!("{err:#}"))]),
            Err(_) => CallToolResult::error(vec![ContentBlock::text("The asset worker stopped unexpectedly.")]),
        }
    }
}

#[tool_handler(
    name = "openrage-mcp",
    instructions = "Inspect local GTA V vehicle mods in read-only mode. Start with list_vehicle_files. Use list_vehicle_components for positions, materials and textures, preview_vehicle_texture to see a texture, and take_vehicle_photo for model views. An add-on typically contains a DLC archive or vehicles.meta; a loose YFT/YTD pair alone does not establish whether the mod is replace or add-on."
)]
impl ServerHandler for VehicleServer {}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<()> {
    let options = Options::parse();
    let mods = options.root.canonicalize().context("Cannot open the configured mod directory")?;
    anyhow::ensure!(mods.is_dir(), "--root must be a directory");
    let game = options
        .game_root
        .as_deref()
        .map(std::fs::canonicalize)
        .transpose()
        .context("Cannot open the GTA V folder configured with --game-root")?;
    anyhow::ensure!(game.as_ref().is_none_or(|path| path.is_dir()), "--game-root must be a directory");
    anyhow::ensure!(options.texture_roots.len() <= 8, "At most eight texture libraries can be configured");
    let libraries = options
        .texture_roots
        .iter()
        .map(|directory| {
            let path = directory
                .canonicalize()
                .with_context(|| format!("Cannot open the configured texture library {}", directory.display()))?;
            anyhow::ensure!(path.is_dir(), "A --texture-root must be a directory");
            Ok(path)
        })
        .collect::<Result<Vec<_>>>()?;
    VehicleServer {
        roots: Arc::new(vehicle::Roots { mods, game, libraries }),
        work_slot: Arc::new(tokio::sync::Semaphore::new(1)),
    }
    .serve(transport::stdio())
    .await?
    .waiting()
    .await?;
    Ok(())
}
