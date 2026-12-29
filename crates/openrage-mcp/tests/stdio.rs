use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

use base64::{Engine, engine::general_purpose::STANDARD};
use rage_formats::{
    drawable::VERSION_YFT_ENHANCED,
    texture::{Dimension, Format, Texture},
    ytd::{Layout, Stored, TextureDictionary, VERSION_LEGACY},
    ytd_write,
};
use rage_resource::{
    Resource,
    builder::{Builder, Segment},
};
use rage_rpf::rpf7::writer::ArchiveWriter;
use serde_json::{Value, json};

struct Client {
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
}

impl Client {
    fn start(root: &Path) -> Self {
        Self::with_game_root(root, None)
    }

    fn with_game_root(root: &Path, game_root: Option<&Path>) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_openrage-mcp"));
        command.arg("--root").arg(root);
        if let Some(game_root) = game_root {
            command.arg("--game-root").arg(game_root);
        }
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let input = child.stdin.take().unwrap();
        let output = BufReader::new(child.stdout.take().unwrap());
        let mut client = Self { child, input, output };
        let hello = client.request(
            "initialize",
            json!({
                "protocolVersion": "2025-11-25",
                "capabilities": {},
                "clientInfo": {"name": "openrage-mcp-smoke", "version": "1"},
            }),
        );
        assert_eq!(hello["serverInfo"]["name"], "openrage-mcp");
        client.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}));
        client
    }

    fn send(&mut self, message: Value) {
        writeln!(self.input, "{message}").unwrap();
        self.input.flush().unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> Value {
        self.send(json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}));
        let mut line = String::new();
        assert_ne!(self.output.read_line(&mut line).unwrap(), 0, "server exited during {method}");
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert!(reply.get("error").is_none(), "{reply}");
        reply["result"].clone()
    }

    fn call(&mut self, name: &str, args: Value) -> Value {
        self.request("tools/call", json!({"name": name, "arguments": args}))
    }

    fn inspect(&mut self, path: &str) -> Value {
        let reply = self.call("inspect_vehicle_asset", json!({"path": path}));
        assert_ne!(reply["isError"], true, "{reply}");
        reply["structuredContent"].clone()
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn fragment() -> Vec<u8> {
    let mut system = vec![0; 0x750];
    // An Enhanced YFT with a single triangle in the drawable's medium LOD.
    let pointers = [
        (0x30, 0x200),
        (0x58, 0x280),
        (0x218, 0x600),
        (0x620, 0x670),
        (0x6a8, 0x720),
        (0x6f8, 0x730),
        (0x258, 0x290),
        (0x290, 0x2a0),
        (0x2a0, 0x2b0),
        (0x2b8, 0x2f0),
        (0x2f0, 0x300),
        (0x318, 0x380),
        (0x338, 0x3c0),
        (0x398, 0x560),
        (0x3b8, 0x400),
        (0x3d8, 0x590),
    ];
    for (offset, target) in pointers {
        system[offset..offset + 8].copy_from_slice(&(Resource::ROOT + target).to_le_bytes());
    }
    system[0x280..0x28b].copy_from_slice(b"pack:/test\0");
    system[0x298] = 1; // One model.
    system[0x2c0] = 1; // One geometry.
    system[0x388] = 3; // Three vertices, stride 12.
    system[0x38c] = 12;
    system[0x3c8] = 3; // Three 16-bit indices.
    system[0x3cc] = 2;
    system[0x504] = 6; // Float3 position in the vertex declaration.
    let vertices = [0.0_f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0];
    for (target, component) in system[0x560..0x584].as_chunks_mut::<4>().0.iter_mut().zip(vertices) {
        target.copy_from_slice(&component.to_le_bytes());
    }
    system[0x590..0x596].copy_from_slice(&[0, 0, 1, 0, 2, 0]);
    // The chassis has a child wheel. The child's model position includes both translations.
    system[0x65e] = 2;
    system[0x6a2..0x6a4].copy_from_slice(&(-1i16).to_le_bytes());
    system[0x720..0x728].copy_from_slice(b"chassis\0");
    system[0x730..0x739].copy_from_slice(b"wheel_lf\0");
    for (offset, value) in [
        (0x67c, 1.0_f32),
        (0x680, 2.0),
        (0x690, 1.0),
        (0x694, 1.0),
        (0x698, 1.0),
        (0x6cc, 1.0),
        (0x6d4, 3.0),
        (0x6e0, 1.0),
        (0x6e4, 1.0),
        (0x6e8, 1.0),
    ] {
        system[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
    }
    let mut builder = Builder::new();
    builder.add(Segment::System, system);
    builder.build(VERSION_YFT_ENHANCED).unwrap()
}

fn dictionary() -> Vec<u8> {
    let texture = Texture {
        name: "test_diffuse".into(),
        width: 4,
        height: 4,
        depth: 1,
        levels: 1,
        format: Format::BC1_UNORM,
        dimension: Dimension::Texture2D,
        usage: 20,
        data: vec![0; 8],
    };
    ytd_write::rebuild(&TextureDictionary {
        textures: vec![texture],
        errors: Vec::new(),
        layout: Layout::Legacy,
        version: VERSION_LEGACY,
        root: vec![0; 64],
        stored: vec![Stored { template: vec![0; Layout::Legacy.texture_size()], data_ptr: 0 }],
    })
    .unwrap()
}

#[test]
fn lists_and_inspects_replace_and_addon_assets_over_stdio() {
    let mods = tempfile::tempdir().unwrap();
    let model = fragment();
    fs::create_dir(mods.path().join("replace")).unwrap();
    fs::write(mods.path().join("replace/test.yft"), &model).unwrap();
    fs::write(mods.path().join("replace/test.ytd"), dictionary()).unwrap();

    let mut vehicles = ArchiveWriter::new();
    vehicles.add_resource_file("test.yft", model).unwrap();
    let mut dlc = ArchiveWriter::new();
    dlc.add_file("x64/vehicles.rpf", vehicles.build().unwrap()).unwrap();
    dlc.add_file("data/vehicles.meta",
        b"<CVehicleModelInfo__InitDataList><InitDatas><Item><modelName>test</modelName><txdName>test</txdName></Item></InitDatas></CVehicleModelInfo__InitDataList>".to_vec(),
    ).unwrap();
    fs::write(mods.path().join("dlc.rpf"), dlc.build().unwrap()).unwrap();

    let mut client = Client::start(mods.path());
    let tools = client.request("tools/list", json!({}));
    assert_eq!(tools["tools"].as_array().unwrap().len(), 5);

    let result = client.call("list_vehicle_files", json!({"path": "."}));
    assert_eq!(result["structuredContent"]["entries"][0]["kind"], "archive");
    let result = client.call("list_vehicle_files", json!({"path": "dlc.rpf!/x64/vehicles.rpf"}));
    assert_eq!(result["structuredContent"]["entries"][0]["path"], "dlc.rpf!/x64/vehicles.rpf!/test.yft");

    let loose = client.inspect("replace/test.yft");
    assert_eq!(loose["model"]["name"], "test");
    assert_eq!(loose["model"]["triangle_count"], 1);
    assert_eq!(loose["model"]["vertex_count"], 3);
    assert_eq!(loose["model"]["lod_selected"], 1);
    assert_eq!(client.inspect("dlc.rpf!/x64/vehicles.rpf!/TEST.YFT")["model"], loose["model"]);

    let textures = client.inspect("replace/test.ytd");
    assert_eq!(textures["texture_dictionary"]["textures"][0]["name"], "test_diffuse");
    assert_eq!(textures["texture_dictionary"]["textures"][0]["width"], 4);

    let meta = client.inspect("dlc.rpf!/data/vehicles.meta");
    assert_eq!(meta["vehicle_records"][0]["modelName"], "test");
    let traversal = client.call("inspect_vehicle_asset", json!({"path": "../test.yft"}));
    assert_eq!(traversal["isError"], true);
    let invalid_lod = client.call("inspect_vehicle_asset", json!({"path": "replace/test.yft", "lod": 4}));
    assert_eq!(invalid_lod["isError"], true);
}

#[test]
fn renders_a_framed_png_with_camera_and_texture_settings() {
    let mods = tempfile::tempdir().unwrap();
    fs::write(mods.path().join("test_hi.yft"), fragment()).unwrap();
    fs::write(mods.path().join("TEST.YTD"), dictionary()).unwrap();
    let mut client = Client::start(mods.path());
    let photo = client.call(
        "take_vehicle_photo",
        json!({
            "path": "test_hi.yft", "view": "top", "width": 320, "height": 400, "background": "transparent",
        }),
    );
    assert_ne!(photo["isError"], true, "{photo}");
    assert_eq!(photo["structuredContent"]["lod_selected"], 1);
    let settings = &photo["structuredContent"];
    assert!((settings["light_intensity"].as_f64().unwrap() - 1.65).abs() < 1e-6);
    assert!((settings["light_bloom"].as_f64().unwrap() - 0.45).abs() < 1e-6);
    assert_eq!(photo["structuredContent"]["texture_paths"], json!(["TEST.YTD"]));
    let (x, y, w, h) = image_bounds(&photo);
    assert!(w > 50 && h > 50 && x > 0 && y > 0 && x + w < 320 && y + h < 400);
    let shifted = client.call(
        "take_vehicle_photo",
        json!({
            "path": "test_hi.yft", "view": "top", "width": 320, "height": 400, "background": "transparent",
            "shift_x": 0.1, "shift_y": 0.1,
        }),
    );
    let (right, up, _, _) = image_bounds(&shifted);
    assert!(right > x + 20 && up + 30 < y);

    let oversize = client.call("take_vehicle_photo", json!({"path": "test_hi.yft", "width": 2000}));
    assert_eq!(oversize["isError"], true);

    for arguments in [
        json!({"path": "test_hi.yft", "glass_opacity": 1.1}),
        json!({"path": "test_hi.yft", "speed_kmh": 900}),
        json!({"path": "test_hi.yft", "headlights": true, "light_intensity": 13}),
        json!({"path": "test_hi.yft", "brake_lights": true, "light_bloom": 4}),
        json!({"path": "test_hi.yft", "view": "dashboard"}),
        json!({"path": "test_hi.yft", "glass_texture": "test_diffuse"}),
        json!({"path": "test_hi.yft", "glass_opacity": 0.2, "glass_texture": "test_diffuse"}),
    ] {
        let rejected = client.call("take_vehicle_photo", arguments);
        assert_eq!(rejected["isError"], true);
    }
}

fn image_bounds(photo: &Value) -> (u32, u32, u32, u32) {
    let image = photo["content"].as_array().unwrap().iter().find(|block| block["type"] == "image").unwrap();
    assert_eq!(image["mimeType"], "image/png");
    let bytes = STANDARD.decode(image["data"].as_str().unwrap()).unwrap();
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes)).read_info().unwrap();
    let mut rgba = vec![0; decoder.output_buffer_size().unwrap()];
    let info = decoder.next_frame(&mut rgba).unwrap();
    assert_eq!((info.width, info.height), (320, 400));
    openrage_app::assets::thumbs::opaque_bounds(&rgba, info.width, info.height).unwrap()
}

#[test]
fn inventories_model_space_positions_and_previews_a_dictionary_texture() {
    let mods = tempfile::tempdir().unwrap();
    fs::write(mods.path().join("test.yft"), fragment()).unwrap();
    fs::write(mods.path().join("test.ytd"), dictionary()).unwrap();
    let mut client = Client::start(mods.path());
    let first = client.call(
        "list_vehicle_components",
        json!({
            "path": "test.yft", "category": "bones", "limit": 1,
        }),
    );
    assert_eq!(first["structuredContent"]["total"], 2);
    assert_eq!(first["structuredContent"]["next_offset"], 1);
    let wheel = client.call(
        "list_vehicle_components",
        json!({
            "path": "test.yft", "category": "bones", "limit": 1, "offset": 1,
        }),
    );
    let wheel = &wheel["structuredContent"]["entries"][0];
    assert_eq!(wheel["name"], "wheel_lf");
    assert_eq!(wheel["local_position"], json!([0.0, 3.0, 0.0]));
    assert_eq!(wheel["position"], json!([2.0, 3.0, 0.0]));
    let meshes = client.call(
        "list_vehicle_components",
        json!({
            "path": "test.yft", "category": "meshes",
        }),
    );
    assert_eq!(meshes["structuredContent"]["entries"][0]["drawable_space_bounds"]["max"], json!([1.0, 1.0, 0.0]));
    let textures = client.call(
        "list_vehicle_components",
        json!({
            "path": "test.yft", "category": "textures", "name_contains": "DIFFUSE",
        }),
    );
    assert_eq!(textures["structuredContent"]["total"], 1);
    assert_eq!(textures["structuredContent"]["entries"][0]["source_path"], "test.ytd");
    let preview = client.call("preview_vehicle_texture", json!({"path": "test.ytd", "name": "TEST_DIFFUSE"}));
    assert_eq!(preview["structuredContent"]["preview_width"], 4);
    let png = preview["content"].as_array().unwrap().iter().find(|block| block["type"] == "image").unwrap();
    assert!(STANDARD.decode(png["data"].as_str().unwrap()).unwrap().starts_with(b"\x89PNG"));
}

#[test]
fn finds_loose_shared_dictionaries_in_the_mod_and_game_folders() {
    let mods = tempfile::tempdir().unwrap();
    let game = tempfile::tempdir().unwrap();
    let addon = mods.path().join("addon");
    fs::create_dir(&addon).unwrap();
    let mut vehicles = ArchiveWriter::new();
    vehicles.add_resource_file("test_hi.yft", fragment()).unwrap();
    let mut pack = ArchiveWriter::new();
    pack.add_file("x64/vehicles.rpf", vehicles.build().unwrap()).unwrap();
    fs::write(addon.join("dlc.rpf"), pack.build().unwrap()).unwrap();
    fs::write(addon.join("test.ytd"), dictionary()).unwrap();
    fs::write(mods.path().join("Vehshare.YTD"), dictionary()).unwrap();
    fs::write(game.path().join("vehicles_race_generic.ytd"), dictionary()).unwrap();
    fs::write(game.path().join("other.ytd"), dictionary()).unwrap();
    fs::write(addon.join("OpenRAGE-Shared.YTD"), dictionary()).unwrap();

    let model = "addon/dlc.rpf!/x64/vehicles.rpf!/test_hi.yft";
    let mut client = Client::with_game_root(mods.path(), Some(game.path()));
    let response = client.call("list_vehicle_components", json!({"path": model, "category": "textures"}));
    let entries = response["structuredContent"]["entries"].as_array().unwrap();
    let sources: Vec<_> = entries.iter().map(|entry| entry["source_path"].as_str().unwrap()).collect();
    assert_eq!(
        sources,
        ["addon/test.ytd", "Vehshare.YTD", "game:vehicles_race_generic.ytd", "addon/OpenRAGE-Shared.YTD"]
    );
    let photo = client.call("take_vehicle_photo", json!({"path": model, "view": "top", "width": 320, "height": 400}));
    assert_eq!(photo["structuredContent"]["texture_paths"], json!(sources));
    let preview = client.call(
        "preview_vehicle_texture",
        json!({
            "path": "game:vehicles_race_generic.ytd", "name": "test_diffuse",
        }),
    );
    assert_eq!(preview["structuredContent"]["preview_width"], 4);
    let summary = client.inspect("game:vehicles_race_generic.ytd");
    assert_eq!(summary["texture_dictionary"]["texture_count"], 1);
    let reject = client.call(
        "preview_vehicle_texture",
        json!({
            "path": "game:other.ytd", "name": "test_diffuse",
        }),
    );
    assert_eq!(reject["isError"], true);
}

#[test]
fn follows_the_models_declared_texture_parents_from_dlc_metadata() {
    let mods = tempfile::tempdir().unwrap();
    let game = tempfile::tempdir().unwrap();
    let exported = game.path().join("openrage-textures");
    fs::create_dir(&exported).unwrap();
    fs::write(game.path().join("vehshare.ytd"), dictionary()).unwrap();

    let mut vehicles = ArchiveWriter::new();
    vehicles.add_resource_file("test_hi.yft", fragment()).unwrap();
    let mut pack = ArchiveWriter::new();
    pack.add_file("x64/vehicles.rpf", vehicles.build().unwrap()).unwrap();
    pack.add_file(
        "data/vehicles.meta",
        br#"
        <CVehicleModelInfo__InitDataList>
            <residentTxd>vehshare</residentTxd>
            <InitDatas><Item><modelName>test</modelName><txdName>alternate</txdName></Item></InitDatas>
            <txdRelationships>
                <Item><parent>cab</parent><child>alternate</child></Item>
                <Item><parent>cab_shared</parent><child>cab</child></Item>
                <Item><parent>cab</parent><child>cab_shared</child></Item>
                <Item><parent>unrelated</parent><child>different_vehicle</child></Item>
            </txdRelationships>
        </CVehicleModelInfo__InitDataList>"#
            .to_vec(),
    )
    .unwrap();
    fs::write(mods.path().join("dlc.rpf"), pack.build().unwrap()).unwrap();
    let path = "dlc.rpf!/x64/vehicles.rpf!/test_hi.yft";
    let mut client = Client::with_game_root(mods.path(), Some(game.path()));
    let args = json!({"path": path, "category": "textures"});
    let first = client.call("list_vehicle_components", args.clone());
    let first = &first["structuredContent"];
    assert_eq!(first["texture_metadata"], "dlc.rpf!/data/vehicles.meta");
    assert_eq!(first["declared_texture_dictionaries"], json!(["alternate", "cab", "cab_shared", "vehshare"]));
    assert_eq!(first["entries"][0]["source_path"], "game:vehshare.ytd");

    fs::write(exported.join("CAB_SHARED.YTD"), dictionary()).unwrap();
    fs::write(exported.join("unrelated.ytd"), dictionary()).unwrap();
    let next = client.call("list_vehicle_components", args);
    assert_eq!(next["structuredContent"]["entries"][0]["source_path"], "game:openrage-textures/CAB_SHARED.YTD");
    let preview = client.call(
        "preview_vehicle_texture",
        json!({"path": "game:openrage-textures/CAB_SHARED.YTD", "name": "test_diffuse"}),
    );
    assert_eq!(preview["structuredContent"]["preview_width"], 4);
}
