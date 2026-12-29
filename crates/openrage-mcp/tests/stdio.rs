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
        let mut child = Command::new(env!("CARGO_BIN_EXE_openrage-mcp"))
            .arg("--root")
            .arg(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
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
    let mut system = vec![0; 0x730];
    // An Enhanced YFT with a single triangle in the drawable's medium LOD.
    let pointers = [
        (0x30, 0x200),
        (0x58, 0x280),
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
    assert_eq!(tools["tools"].as_array().unwrap().len(), 3);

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
