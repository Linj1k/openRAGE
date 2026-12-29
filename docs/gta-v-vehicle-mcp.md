# GTA V vehicle MCP server

`openrage-mcp` exposes OpenRAGE's GTA V asset readers to MCP clients over standard input and output. It reads local mods from a directory you choose at launch.

## Build and connect

From the repository root, build the binary with the Rust toolchain pinned by OpenRAGE.

```sh
cargo build --locked --release -p openrage-mcp
```

For Codex on Windows, run this from the repository root in PowerShell, replacing `D:\GTA V Mods` with the directory containing your vehicle mods.

```powershell
codex mcp add openrage -- (Resolve-Path .\target\release\openrage-mcp.exe).Path --root 'D:\GTA V Mods'
codex mcp get openrage
```

For other MCP clients, configure a stdio server with the absolute path to the executable as its command and `["--root", "<absolute path to your mod directory>"]` as its arguments. The binary is named `openrage-mcp` on Linux and macOS.

To include loose shared textures from your GTA V installation, add `--game-root` to the server arguments.

```powershell
codex mcp add openrage -- (Resolve-Path .\target\release\openrage-mcp.exe).Path --root 'D:\GTA V Mods' --game-root 'D:\Grand Theft Auto V'
```

OpenRAGE searches next to the model first, including its directory inside an open RPF. It then checks next to the outer archive or loose model and at the mod root. These locations can supply the model's YTD, its `+hi` variant, `vehshare.ytd`, and `vehicles_race_generic.ytd`. The optional GTA V root is a final fallback for loose copies of the two shared dictionaries. Sources from the game root appear as `game:vehshare.ytd` or `game:vehicles_race_generic.ytd` and can be opened in the texture preview. The lookup does not read the game's protected archives. Put a project-specific `openrage-shared.ytd` beside the model, next to its outer archive, or at the mod root to supply additional local maps. Original dictionaries and exact local matches take precedence.

The resolver checks loose PNG, DDS and YTD files beside the model and at the mod root. To extend this search, add one or more `--texture-root <absolute folder>` arguments. Each directory is searched directly, using exact case-insensitive names for references that the model still needs. The extra YTD search runs when there are at most 16 extra dictionaries at that priority. Two maps with the same name and different data at the same priority are reported as ambiguous. Identical copies are safe to reuse. Files added to these directories are picked up on the next request. Read errors in automatically discovered dictionaries are reported in `texture_warnings`, and the search continues.

Model dictionaries and ordinary shared GTA dictionaries are searched first. The optional project sidecar `openrage-shared.ytd` is used after the dynamic lookup. Unambiguous constants such as `blank_normal` and `rgba000000ff` can be produced for the preview. The returned status distinguishes a resolved source, a generated map, an ambiguous reference, a runtime texture and a missing source. Use `preview_vehicle_texture` with the returned source path, such as `library:1/body_spec.png`, to verify which texture was selected.

The resolver reads the matching vehicle's `txdName`, `txdRelationships` and `residentTxd` from nearby `vehicles.meta` or from the DLC metadata. Both the inventory and the photo report expose `texture_metadata` and `declared_texture_dictionaries`. Keep exported shared YTDs loose at the configured GTA V root for the standard dictionaries, or in its `openrage-textures` directory for any declared parent. For example, `game:openrage-textures/vehicles_cav_interior.ytd` can supply the interior maps for an add-on inheriting that dictionary. The MCP can also read loose local exports configured with `--texture-root`.

## Tools

| Tool | Arguments | Result |
| --- | --- | --- |
| `list_vehicle_files` | `path`, optional `offset` | One directory of files and subdirectories. Start with `.`. Pass `next_offset` as `offset` to read the next page. |
| `inspect_vehicle_asset` | `path`, optional `lod` (0-3) | JSON describing a model, texture dictionary or XML metadata. |
| `take_vehicle_photo` | `path`, optional camera and image settings | PNG image and the camera settings used. |
| `list_vehicle_components` | `path`, `category`, optional `name_contains`, `offset`, `limit`, `lod`, `texture_paths` | Paginated inventory of parts, positions, geometry, materials and textures. |
| `preview_vehicle_texture` | `path`, `name`, optional `drawable_index`, `mip` | PNG of an individual texture, with its source and original dimensions. |

Use the paths returned by the listing tool. For a replace mod, list its folder and inspect files such as `replace/car.yft`, `replace/car_hi.yft`, and `replace/car.ytd`. For an add-on, list `addon/dlc.rpf` and follow directories and nested archives. For example, an inner file might have the path `addon/dlc.rpf!/x64/vehicles.rpf!/car.yft`. Inspect the add-on's `vehicles.meta` to find entries such as `modelName`, `txdName`, and `handlingId`.

The model report includes mesh, vertex and triangle counts, bounds, shader hashes and texture references, embedded textures, bones, and readable fragment children. LOD 0 is the most detailed. If the requested LOD is unavailable, the parser uses an available level and reports the level selected for the main drawable. Fragment children can use different levels. The texture report includes dimensions, pixel formats, mip counts and parser errors. Detail arrays show up to 64 entries and each shader shows up to 16 texture references.

You can ask the client to compare the base model and the `_hi.yft` variant, or compare the material's texture references with the texture names found in the supplied dictionaries. References may also resolve against shared game dictionaries. A loose YFT/YTD pair can be used in either kind of mod. A DLC manifest or vehicle registration metadata gives the client more evidence about how the mod is installed.

## Vehicle inventory and texture previews

Use `list_vehicle_components` with a model path and one of these categories.

| Category | Returned data |
| --- | --- |
| `parts` | Placed components such as the body and wheels, positions, bounding boxes, attached bones and visibility. |
| `bones` | Bone names, tags, parent indices, local transforms and model-space positions. |
| `meshes` | Drawable and mesh indices, triangle and vertex counts, drawable-space bounds, UV presence and shader indices. |
| `materials` | Shaders by drawable, shader names and labels, texture maps and sampler references. Rows can share a material index across drawables. |
| `textures` | Textures found in the model and in its loaded YTD dictionaries, with dimensions, pixel formats, mip counts and source paths. This category also accepts a YTD path directly. |
| `texture_references` | Unique names used by visible shaders, the sources OpenRAGE could resolve, and a flag for dynamic `script_rt_*` textures. For example, GTA V draws the live dashboard into `script_rt_dials_race` at runtime. |

Positions use model coordinates `[x, y, z]` in the rest pose, with +Y forward and +Z up. A bone's `local_position` is relative to its parent. The 4×4 transforms are column-major. Mesh bounds are in drawable space. The same drawable may be placed several times, for example on four wheels.

Use `name_contains` for a case-insensitive filter, such as `wheel_` in the bones. Pass `next_offset` as `offset` to continue. For a texture preview, pass the row's `source_path` as `path` and its `name`; include `drawable_index` when the texture is embedded in the model. The PNG shows the first slice of the selected mip level.

## Vehicle photos

Use `take_vehicle_photo` with the path to a `.yft` or `.ydr`. The default shot centers the vehicle in a three-quarter front view. The camera fits the whole model to the image and the tool returns a PNG directly in the MCP response.

- Set `view` to `front_three_quarter`, `rear_three_quarter`, `front`, `rear`, `left`, `right`, or `top`. Override the preset with `yaw` and `pitch` in degrees.
- Set `zoom` above 1 for a close-up and adjust `shift_x` and `shift_y` to place the subject in the frame. Positive shifts move it right and up. Use `fov` to adjust the perspective.
- Set `glass_opacity` from 0 (invisible) to 1 (opaque). Pass `glass_texture` to target glazing that uses the diffuse texture shown by `list_vehicle_components`. Glazing that uses a different texture keeps its usual opacity. Omit both to use the normal material shading.
- Set `width` and `height` between 256 and 1600 pixels. Set `background` to `light`, `dark`, or `transparent`.
- Matching YTD dictionaries are loaded automatically, including for `_hi.yft` files. Pass `texture_paths` if you want to use an explicit set of dictionaries.

Example MCP arguments for a square three-quarter rear shot.

```json
{
  "path": "addon/dlc.rpf!/x64/vehicles.rpf!/car_hi.yft",
  "view": "rear_three_quarter",
  "width": 900,
  "height": 900,
  "zoom": 1.15,
  "background": "dark"
}
```

These previews use the OpenRAGE software renderer. The model's normal maps affect surface detail and specular maps control highlights when the material has compatible UVs. Glossy paint and glass use a simplified studio reflection. Vehicle glass shaders blend over the interior and lamp housings, including badges layers that reuse a glazing texture. Glass becomes more opaque at grazing angles. Reflections, refraction and other lighting effects can differ from GTA V.

When a plate texture or its normal map is missing, the renderer uses an original preview plate labeled with the model name or a flat normal map. Photos report the generated maps as `fallback_plate_textures`; inventories still show which original references are absent. When the dashboard render target is missing, supported digital panels show the simulated parked values. Vehicles with their own plate textures keep those maps.

### Simulated vehicle states

- `headlights: true` brightens compatible emissive materials at the front. `brake_lights: true` brightens red emissive areas at the rear. `light_intensity` sets their brightness (0-12, default 1.65). `light_bloom` controls the halo from visible lamps (0-3, default 0.45).
- `speed_kmh` (0-500) and `rpm` (0-12000) set the digital readouts on supported `script_rt_dials_race` and `script_rt_dials_cavalcade` geometry. Set `dashboard_mph: true` when the instrument panel is labeled MPH.
- Set `view: "dashboard"` to frame the dashboard from the driver's seat. Adjust its framing with `zoom` and `fov`.

For example, use `{"view":"dashboard","speed_kmh":128,"rpm":4650,"dashboard_mph":true}` for the Audi RS6 instrument cluster. The preview draws its own readouts on the model's digital panels. Analog gauges, the original game scripts and light beams cast onto the surroundings are outside this preview.

## Scope

The server reads GTA V Legacy and Enhanced RSC7 assets supported by OpenRAGE, unencrypted RPF7 archives with up to four `!/` separators, and UTF-8 XML metadata. Extract downloaded ZIP, RAR, 7z or OIV packages into the mod directory before indexing their contents. The server provides file inspection and local previews. It has no in-game validation or installation tools.

Only use directories containing mods you want the client to inspect. Model and texture statistics and selected metadata are returned to the MCP client. The server reads files locally and does not upload assets or modify them.

## Test

```sh
cargo test --locked -p openrage-mcp
```

The stdio tests inspect a generated YFT, YTD and add-on archive, then check the PNG from a portrait shot with automatic texture lookup.
