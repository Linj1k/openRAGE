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

## Tools

| Tool | Arguments | Result |
| --- | --- | --- |
| `list_vehicle_files` | `path`, optional `offset` | One directory of files and subdirectories. Start with `.`. Pass `next_offset` as `offset` to read the next page. |
| `inspect_vehicle_asset` | `path`, optional `lod` (0-3) | JSON describing a model, texture dictionary or XML metadata. |

Use the paths returned by the listing tool. For a replace mod, list its folder and inspect files such as `replace/car.yft`, `replace/car_hi.yft`, and `replace/car.ytd`. For an add-on, list `addon/dlc.rpf` and follow directories and nested archives. For example, an inner file might have the path `addon/dlc.rpf!/x64/vehicles.rpf!/car.yft`. Inspect the add-on's `vehicles.meta` to find entries such as `modelName`, `txdName`, and `handlingId`.

The model report includes mesh, vertex and triangle counts, bounds, shader hashes and texture references, embedded textures, bones, and readable fragment children. LOD 0 is the most detailed. If the requested LOD is unavailable, the parser uses an available level and reports the level selected for the main drawable. Fragment children can use different levels. The texture report includes dimensions, pixel formats, mip counts and parser errors. Detail arrays show up to 64 entries and each shader shows up to 16 texture references.

You can ask the client to compare the base model and the `_hi.yft` variant, or compare the material's texture references with the texture names found in the supplied dictionaries. References may also resolve against shared game dictionaries. A loose YFT/YTD pair can be used in either kind of mod. A DLC manifest or vehicle registration metadata gives the client more evidence about how the mod is installed.

## Scope

The server reads GTA V Legacy and Enhanced RSC7 assets supported by OpenRAGE, unencrypted RPF7 archives with up to four `!/` separators, and UTF-8 XML metadata. Extract downloaded ZIP, RAR, 7z or OIV packages into the mod directory before indexing their contents. Analysis covers file structure and metadata. This version has no 3D rendering, in-game validation or installation tools.

Only use directories containing mods you want the client to inspect. Model and texture statistics and selected metadata are returned to the MCP client. The server reads files locally and does not upload assets or modify them.

## Test

```sh
cargo test --locked -p openrage-mcp
```

The stdio integration test opens an MCP session and inspects a generated YFT, YTD and add-on archive containing a nested RPF and vehicle metadata.
