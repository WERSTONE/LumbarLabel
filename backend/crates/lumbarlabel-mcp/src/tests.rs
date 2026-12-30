use std::path::{Path, PathBuf};

use base64::Engine;
use serde_json::{json, Value};

use lumbarlabel_core::models::Template;
use lumbarlabel_core::session::Session;
use lumbarlabel_core::store::scan_subject;

use crate::instructions::INSTRUCTIONS;
use crate::server::{handle_message, Server};
use crate::tool_defs::tool_definitions;

fn rpc(server: &Server, method: &str, params: Value) -> Value {
    let request = json!({
        "jsonrpc": "2.0",
        "id": 7,
        "method": method,
        "params": params
    });
    handle_message(server, &request.to_string()).expect("expected a response")
}

fn tool_call(server: &Server, name: &str, arguments: Value) -> Value {
    rpc(
        server,
        "tools/call",
        json!({"name": name, "arguments": arguments}),
    )
}

fn tool_success(server: &Server, name: &str, arguments: Value) -> Value {
    let response = tool_call(server, name, arguments);
    assert!(
        response.get("error").is_none(),
        "{name} returned JSON-RPC error: {response}"
    );
    let result = &response["result"];
    assert_eq!(result["isError"], json!(false), "{name} failed: {result}");
    result.clone()
}

fn tool_text_json(server: &Server, name: &str, arguments: Value) -> Value {
    let result = tool_success(server, name, arguments);
    let text = result["content"][0]["text"]
        .as_str()
        .expect("text content");
    serde_json::from_str(text).expect("valid JSON text payload")
}

fn assert_tool_error_contains(server: &Server, name: &str, arguments: Value, needle: &str) -> Value {
    let response = tool_call(server, name, arguments);
    assert!(response.get("error").is_none(), "expected tool error, got: {response}");
    let result = &response["result"];
    assert_eq!(result["isError"], json!(true), "{name} unexpectedly succeeded: {result}");
    let text = result["content"][0]["text"].as_str().unwrap_or_default();
    assert!(
        text.to_lowercase().contains(&needle.to_lowercase()),
        "expected `{needle}` in error text, got: {text}"
    );
    result.clone()
}

fn write_image(path: &Path, width: u32, height: u32, fill: f32) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    let mut image = image::GrayImage::new(width, height);
    let width_f = width as f32;
    let height_f = height as f32;
    for y in 0..height {
        for x in 0..width {
            let value = fill
                + 35.0
                    * ((x as f32) / width_f * 12.0).sin()
                    * ((y as f32) / height_f * 8.0).cos();
            image.put_pixel(x, y, image::Luma([value.clamp(0.0, 255.0) as u8]));
        }
    }
    image.save(path).unwrap();
}

fn make_subject() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("S01");
    write_image(&root.join("高剂量X线").join("R01.jpg"), 240, 200, 40.0);
    for index in 1..=3 {
        write_image(
            &root
                .join("低剂量X线序列")
                .join(format!("f{index:04}.jpg")),
            160,
            120,
            110.0,
        );
    }
    let mut session = Session::new(&root).unwrap();
    for vertebra in ["L3", "L1"] {
        let mut template = Template::build(
            vertebra,
            &[[20.0, 20.0], [70.0, 20.0], [70.0, 80.0], [20.0, 80.0]],
            &[0, 1],
            "高剂量X线/R01.jpg",
            -1,
            2.0,
        )
        .unwrap();
        session.save_template(&mut template).unwrap();
    }
    (dir, root)
}

fn find_tool<'a>(defs: &'a [Value], name: &str) -> &'a Value {
    defs.iter()
        .find(|tool| tool["name"] == json!(name))
        .unwrap_or_else(|| panic!("missing tool {name}"))
}

#[test]
fn initialize_ping_and_notifications_protocol() {
    let server = Server::new(None);
    let id_request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {"protocolVersion": "2024-11-05", "capabilities": {}, "clientInfo": {"name": "test", "version": "1"}}
    });
    let response = handle_message(&server, &id_request.to_string()).unwrap();
    assert_eq!(response["jsonrpc"], json!("2.0"));
    assert_eq!(response["id"], json!(1));
    assert_eq!(response["result"]["protocolVersion"], json!("2024-11-05"));
    assert_eq!(
        response["result"]["capabilities"],
        json!({"tools": {"listChanged": false}})
    );
    assert_eq!(response["result"]["serverInfo"]["name"], json!("lumbarlabel"));
    assert_eq!(
        response["result"]["serverInfo"]["version"],
        json!(lumbarlabel_core::version())
    );
    let instructions = response["result"]["instructions"].as_str().unwrap();
    assert_eq!(instructions, INSTRUCTIONS);
    for needle in [
        "quad",
        "endplate_points",
        "BLIND / SAFETY",
        "overwrite_confirmed",
        "track_from_previous",
    ] {
        assert!(instructions.contains(needle), "missing {needle}");
    }

    // Missing protocolVersion falls back to 2024-11-05; client value is echoed.
    let fallback = handle_message(
        &server,
        &json!({"jsonrpc": "2.0", "id": "abc", "method": "initialize", "params": {}}).to_string(),
    )
    .unwrap();
    assert_eq!(fallback["id"], json!("abc"));
    assert_eq!(fallback["result"]["protocolVersion"], json!("2024-11-05"));
    let echoed = handle_message(
        &server,
        &json!({"jsonrpc": "2.0", "id": 2, "method": "initialize", "params": {"protocolVersion": "2025-03-26"}}).to_string(),
    )
    .unwrap();
    assert_eq!(echoed["result"]["protocolVersion"], json!("2025-03-26"));

    // Notifications never produce a response.
    assert!(handle_message(
        &server,
        &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}).to_string()
    )
    .is_none());
    assert!(handle_message(
        &server,
        &json!({"jsonrpc": "2.0", "method": "notifications/cancelled", "params": {"requestId": 1}}).to_string()
    )
    .is_none());

    let ping = rpc(&server, "ping", json!({}));
    assert_eq!(ping["id"], json!(7));
    assert_eq!(ping["result"], json!({}));
}

#[test]
fn tools_list_exposes_all_22_tools_and_expected_schemas() {
    let server = Server::new(None);
    let response = rpc(&server, "tools/list", json!({}));
    let tools = response["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 22);
    let names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        vec![
            "list_subjects",
            "list_series",
            "list_frames",
            "list_templates",
            "get_annotation_guide",
            "propose_chain_from_seed",
            "adjust_candidate",
            "fit_template",
            "get_frame_context",
            "render_template",
            "propose_chain_from_seeds",
            "render_candidate_sweep",
            "render_frame",
            "render_template_atlas",
            "render_landmarks",
            "render_grid",
            "render_vertebra",
            "save_draft",
            "save_drafts",
            "mark_missing",
            "track_from_previous",
            "get_qc_issues",
        ]
    );
    assert_eq!(tool_definitions().len(), 22);

    let save_draft = find_tool(tools, "save_draft");
    let props = &save_draft["inputSchema"]["properties"];
    for field in [
        "cx",
        "cy",
        "lam",
        "phi_deg",
        "sign",
        "template_version",
        "template_source",
        "bbox",
        "quad",
        "endplate_points",
        "endplate_angle_deg",
        "overwrite_confirmed",
        "repeat",
    ] {
        assert!(props.get(field).is_some(), "save_draft missing {field}");
    }
    assert_eq!(props["quad"]["anyOf"][0]["type"], json!("array"));
    assert_eq!(props["endplate_points"]["anyOf"][0]["type"], json!("array"));
    assert_eq!(props["bbox"]["anyOf"][0]["type"], json!("array"));
    assert_eq!(
        save_draft["inputSchema"]["required"],
        json!(["subject", "series", "frame", "vertebra"])
    );
    let description = save_draft["description"].as_str().unwrap();
    assert!(description.contains("quad"));
    assert!(description.contains("endplate_points"));
    assert!(find_tool(tools, "save_drafts")["description"]
        .as_str()
        .unwrap()
        .contains("endplate_points"));
    assert!(find_tool(tools, "save_drafts")["description"]
        .as_str()
        .unwrap()
        .contains("quad"));
    assert!(find_tool(tools, "render_vertebra")["description"]
        .as_str()
        .unwrap()
        .contains("endplate_points"));
    assert!(find_tool(tools, "render_frame")["description"]
        .as_str()
        .unwrap()
        .contains("quad"));
    assert!(find_tool(tools, "render_frame")["description"]
        .as_str()
        .unwrap()
        .contains("endplate_points"));

    // Schema key defaults / types.
    let list_frames = find_tool(tools, "list_frames");
    assert_eq!(list_frames["inputSchema"]["required"], json!(["subject", "series"]));
    assert_eq!(list_frames["inputSchema"]["properties"]["limit"]["default"], json!(40));
    assert_eq!(list_frames["inputSchema"]["properties"]["offset"]["default"], json!(0));
    let ctx = find_tool(tools, "get_frame_context");
    assert_eq!(ctx["inputSchema"]["properties"]["previous_lookback"]["default"], json!(20));
    assert_eq!(ctx["inputSchema"]["properties"]["include_annotations"]["default"], json!(true));
    let render_frame = find_tool(tools, "render_frame");
    assert_eq!(render_frame["inputSchema"]["properties"]["max_size"]["default"], json!(640));
    assert_eq!(render_frame["inputSchema"]["properties"]["show_existing"]["default"], json!(true));
    assert_eq!(render_frame["inputSchema"]["properties"]["grid"]["default"], json!(true));
    assert_eq!(render_frame["inputSchema"]["properties"]["auto_crop"]["default"], json!(false));
    assert_eq!(
        render_frame["inputSchema"]["properties"]["candidates"]["anyOf"][0]["type"],
        json!("array")
    );
    let render_vertebra = find_tool(tools, "render_vertebra");
    assert!(render_vertebra["inputSchema"]["properties"]["focus_endplate"].is_object());
    assert_eq!(render_vertebra["inputSchema"]["properties"]["max_size"]["default"], json!(512));
    assert_eq!(render_vertebra["inputSchema"]["properties"]["zoom"]["default"], json!(3.0));
    assert_eq!(render_vertebra["inputSchema"]["properties"]["grid_step"]["default"], json!(25.0));
    assert_eq!(
        render_vertebra["inputSchema"]["properties"]["candidate"]["anyOf"][0]["type"],
        json!("object")
    );
    let sweep = find_tool(tools, "render_candidate_sweep");
    assert_eq!(sweep["inputSchema"]["properties"]["tile_size"]["default"], json!(300));
    assert_eq!(sweep["inputSchema"]["properties"]["denoise"]["default"], json!(true));
    assert_eq!(sweep["inputSchema"]["properties"]["grid"]["default"], json!(false));
    let atlas = find_tool(tools, "render_template_atlas");
    assert_eq!(atlas["inputSchema"]["properties"]["max_size"]["default"], json!(1100));
    assert_eq!(atlas["inputSchema"]["properties"]["grid"]["default"], json!(false));
    let landmarks = find_tool(tools, "render_landmarks");
    assert_eq!(landmarks["inputSchema"]["properties"]["max_size"]["default"], json!(640));
    let grid = find_tool(tools, "render_grid");
    assert_eq!(grid["inputSchema"]["properties"]["rows"]["default"], json!(4));
    assert_eq!(grid["inputSchema"]["properties"]["cols"]["default"], json!(4));
    assert_eq!(grid["inputSchema"]["properties"]["max_size"]["default"], json!(640));
    let adjust = find_tool(tools, "adjust_candidate");
    assert_eq!(adjust["inputSchema"]["properties"]["dx"]["default"], json!(0.0));
    assert_eq!(adjust["inputSchema"]["properties"]["scale_factor"]["default"], json!(1.0));
    assert_eq!(adjust["inputSchema"]["required"], json!(["candidate"]));
    let fit = find_tool(tools, "fit_template");
    assert_eq!(
        fit["inputSchema"]["required"],
        json!(["subject", "series", "frame", "vertebra"])
    );
    assert_eq!(fit["inputSchema"]["properties"]["search_radius"]["default"], json!(24.0));
    assert_eq!(fit["inputSchema"]["properties"]["scale_range"]["default"], json!(0.12));
    assert_eq!(fit["inputSchema"]["properties"]["angle_range_deg"]["default"], json!(10.0));
    assert_eq!(fit["inputSchema"]["properties"]["max_candidates"]["default"], json!(3));
    let mm = find_tool(tools, "mark_missing");
    assert_eq!(mm["inputSchema"]["properties"]["reason"]["default"], json!("occluded"));
    assert_eq!(mm["inputSchema"]["properties"]["note"]["default"], json!(""));
    assert_eq!(mm["inputSchema"]["properties"]["overwrite_confirmed"]["default"], json!(false));
    let track = find_tool(tools, "track_from_previous");
    assert_eq!(track["inputSchema"]["properties"]["max_lookback"]["default"], json!(30));
    let qc = find_tool(tools, "get_qc_issues");
    assert_eq!(qc["inputSchema"]["properties"]["limit"]["default"], json!(100));

    for name in [
        "list_frames",
        "get_frame_context",
        "render_frame",
        "render_vertebra",
        "get_qc_issues",
        "track_from_previous",
        "save_draft",
        "save_drafts",
        "mark_missing",
    ] {
        assert!(
            find_tool(tools, name)["inputSchema"]["properties"]
                .get("repeat")
                .is_some(),
            "{name} missing repeat property"
        );
    }
}

#[test]
fn unknown_method_parse_error_and_argument_validation() {
    let server = Server::new(None);
    let unknown = rpc(&server, "does/not/exist", json!({}));
    assert_eq!(unknown["id"], json!(7));
    assert_eq!(unknown["error"]["code"], json!(-32601));

    let parse = handle_message(&server, "{not json").unwrap();
    assert_eq!(parse["id"], Value::Null);
    assert_eq!(parse["error"]["code"], json!(-32700));

    let unknown_tool = tool_call(&server, "no_such_tool", json!({}));
    assert_eq!(unknown_tool["error"]["code"], json!(-32602));

    // Missing required argument -> isError true tool result.
    let missing = assert_tool_error_contains(&server, "list_series", json!({}), "subject");
    assert_eq!(missing["content"][0]["type"], json!("text"));
    // Wrong argument type -> isError true.
    assert_tool_error_contains(&server, "list_series", json!({"subject": 42}), "subject");
    assert_tool_error_contains(
        &server,
        "render_frame",
        json!({"subject": "S01", "series": "low_dose", "frame": "f0001", "show_existing": "yes"}),
        "show_existing",
    );
    // Missing arguments object entirely still yields a tool error for required fields.
    let response = handle_message(
        &server,
        &json!({"jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": {"name": "list_series"}}).to_string(),
    )
    .unwrap();
    assert_eq!(response["result"]["isError"], json!(true));

    // get_annotation_guide returns raw text, not a JSON-quoted string.
    let guide = tool_success(&server, "get_annotation_guide", json!({}));
    let text = guide["content"][0]["text"].as_str().unwrap();
    assert!(text.starts_with("LumbarLabel 多轮视觉标注指南"));
    assert!(text.contains("endplate_points"));
}

#[test]
fn stdio_protocol_end_to_end_tools_and_safety() {
    let (dir, root) = make_subject();
    let server = Server::new(Some(dir.path().to_path_buf()));

    // listings / context
    let subjects = tool_text_json(&server, "list_subjects", json!({}));
    assert_eq!(subjects[0]["name"], json!("S01"));
    let series = tool_text_json(&server, "list_series", json!({"subject": "S01"}));
    assert!(series
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["name"] == json!("低剂量X线序列")));
    let frames = tool_text_json(
        &server,
        "list_frames",
        json!({"subject": "S01", "series": "低剂量X线序列"}),
    );
    assert_eq!(frames["count"], json!(3));
    assert_eq!(frames["frames"].as_array().unwrap().len(), 3);
    let context = tool_text_json(
        &server,
        "get_frame_context",
        json!({
            "subject": "S01",
            "series": "低剂量X线序列",
            "frame": "f0001.jpg",
            "include_annotations": false
        }),
    );
    assert_eq!(context["frame_status"], json!("hidden"));
    assert_eq!(context["annotations"], json!({}));
    assert_eq!(context["templates"]["L3"][0]["version"], json!(1));
    assert_eq!(context["image_size"], json!([160, 120]));

    let templates = tool_text_json(&server, "list_templates", json!({"subject": "S01"}));
    assert!(templates["templates"]["L3"].is_array());

    // render_template returns [image, metadata JSON] with decodable PNG bytes.
    let rendered = tool_success(
        &server,
        "render_template",
        json!({"subject": "S01", "vertebra": "L3"}),
    );
    let content = rendered["content"].as_array().unwrap();
    assert_eq!(content.len(), 2);
    assert_eq!(content[0]["type"], json!("image"));
    assert_eq!(content[0]["mimeType"], json!("image/png"));
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(content[0]["data"].as_str().unwrap())
        .unwrap();
    assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]));
    assert!(image::load_from_memory(&bytes).is_ok());
    let meta: Value = serde_json::from_str(content[1]["text"].as_str().unwrap()).unwrap();
    let meta_path = meta["path"].as_str().unwrap();
    assert!(Path::new(meta_path).is_file());
    assert_eq!(meta["vertebra"], json!("L3"));

    // save_draft quad mode -> draft only.
    let quad_saved = tool_text_json(
        &server,
        "save_draft",
        json!({
            "subject": "S01",
            "series": "低剂量X线序列",
            "frame": "f0001.jpg",
            "vertebra": "L3",
            "quad": [[80, 20], [140, 20], [140, 100], [80, 100]],
            "template_version": 1
        }),
    );
    assert_eq!(quad_saved["ok"], json!(true));
    assert_eq!(quad_saved["review_state"], json!("draft"));
    assert_eq!(quad_saved["source"], json!("llm"));
    assert_eq!(quad_saved["input_mode"], json!("quad"));
    assert_eq!(quad_saved["template_version"], json!(1));
    assert!(quad_saved["cx"].as_f64().is_some());
    assert_eq!(quad_saved["repeat"], Value::Null);

    // Confirm the record natively, then verify confirmed protection over MCP.
    let f0001 = root.join("低剂量X线序列").join("f0001.jpg");
    let mut session = Session::new(&root).unwrap();
    session.open_image(&f0001, 160, 120);
    session
        .frame
        .vertebrae
        .get_mut("L3")
        .unwrap()
        .review_state = "confirmed".to_string();
    session.save_frame().unwrap();

    assert_tool_error_contains(
        &server,
        "save_draft",
        json!({
            "subject": "S01",
            "series": "低剂量X线序列",
            "frame": "f0001.jpg",
            "vertebra": "L3",
            "endplate_points": [[60, 40], [140, 40]],
            "template_version": 1
        }),
        "confirmed",
    );
    assert_tool_error_contains(
        &server,
        "save_draft",
        json!({
            "subject": "S01",
            "series": "低剂量X线序列",
            "frame": "f0001.jpg",
            "vertebra": "L3",
            "cx": 80, "cy": 60, "lam": 0.5, "phi_deg": 0,
            "template_version": 1
        }),
        "confirmed",
    );
    // overwrite_confirmed=True explicitly allows replacing it as a draft.
    let overwritten = tool_text_json(
        &server,
        "save_draft",
        json!({
            "subject": "S01",
            "series": "低剂量X线序列",
            "frame": "f0001.jpg",
            "vertebra": "L3",
            "cx": 82, "cy": 62, "lam": 0.5, "phi_deg": 0,
            "template_version": 1,
            "overwrite_confirmed": true
        }),
    );
    assert_eq!(overwritten["review_state"], json!("draft"));
    // Re-confirm for the repeat-isolation check below.
    let mut session = Session::new(&root).unwrap();
    session.open_image(&f0001, 160, 120);
    session
        .frame
        .vertebrae
        .get_mut("L3")
        .unwrap()
        .review_state = "confirmed".to_string();
    session.save_frame().unwrap();

    // Explicit repeat scope writes only the repeat file and ignores primary confirmed.
    let repeat_saved = tool_text_json(
        &server,
        "save_draft",
        json!({
            "subject": "S01",
            "series": "低剂量X线序列",
            "frame": "f0001.jpg",
            "vertebra": "L3",
            "cx": 80, "cy": 60, "lam": 0.5, "phi_deg": 0,
            "template_version": 1,
            "repeat": "R2"
        }),
    );
    assert_eq!(repeat_saved["repeat"], json!("R2"));
    assert_eq!(repeat_saved["review_state"], json!("draft"));
    let store = Session::new(&root).unwrap().store;
    let repeat_frame = store.load_repeat(&f0001, "R2", 160, 120).unwrap();
    assert!(repeat_frame.vertebrae.contains_key("L3"));
    let primary_frame = store.load_frame(&f0001, 160, 120);
    assert_eq!(primary_frame.vertebrae["L3"].review_state, "confirmed");

    // save_draft endplate_points on another frame.
    let endplate_saved = tool_text_json(
        &server,
        "save_draft",
        json!({
            "subject": "S01",
            "series": "低剂量X线序列",
            "frame": "f0002.jpg",
            "vertebra": "L3",
            "endplate_points": [[60, 40], [140, 40]],
            "template_version": 1
        }),
    );
    assert_eq!(endplate_saved["input_mode"], json!("endplate_points"));
    assert_eq!(endplate_saved["review_state"], json!("draft"));
    assert_eq!(endplate_saved["source"], json!("llm"));
    assert!(endplate_saved["lam"].as_f64().unwrap() > 0.0);

    // save_drafts batch: standard + bbox, atomically draft-only.
    let batch = tool_text_json(
        &server,
        "save_drafts",
        json!({
            "subject": "S01",
            "series": "低剂量X线序列",
            "frame": "f0003.jpg",
            "candidates": [
                {"vertebra": "L3", "cx": 80.0, "cy": 60.0, "lam": 0.5, "phi_deg": 0.0, "template_version": 1},
                {"vertebra": "L1", "bbox": [60, 20, 120, 80], "template_version": 1}
            ]
        }),
    );
    assert_eq!(batch["ok"], json!(true));
    assert_eq!(batch["saved"], json!(2));
    assert_eq!(batch["frame_status"], json!("draft"));
    let rows = batch["results"].as_array().unwrap();
    assert_eq!(rows.len(), 2);
    assert!(rows.iter().all(|row| row["source"] == json!("llm") && row["review_state"] == json!("draft")));
    assert!(rows.iter().any(|row| row["vertebra"] == json!("L1") && row["input_mode"] == json!("bbox")));

    // mark_missing creates draft missing record.
    let missing = tool_text_json(
        &server,
        "mark_missing",
        json!({
            "subject": "S01",
            "series": "低剂量X线序列",
            "frame": "f0003.jpg",
            "vertebra": "S1",
            "reason": "out_of_view",
            "note": "not visible"
        }),
    );
    assert_eq!(missing["review_state"], json!("draft"));
    assert_eq!(missing["source"], json!("llm"));
    assert_eq!(missing["frame_status"], json!("draft"));
    // get_qc_issues returns a structured scan result.
    let qc = tool_text_json(&server, "get_qc_issues", json!({"subject": "S01"}));
    assert!(qc["count"].as_i64().is_some());
    assert!(qc["issues"].is_array());

    // render_vertebra returns image + metadata with resolved candidate.
    let vertebra_render = tool_success(
        &server,
        "render_vertebra",
        json!({
            "subject": "S01",
            "series": "低剂量X线序列",
            "frame": "f0003.jpg",
            "vertebra": "L3",
            "candidate": {
                "vertebra": "L3",
                "cx": 80.0, "cy": 60.0, "lam": 0.5, "phi_deg": 0.0,
                "template_version": 1
            },
            "show_existing": false,
            "temporal_window": 0
        }),
    );
    let content = vertebra_render["content"].as_array().unwrap();
    assert_eq!(content.len(), 2);
    let png = base64::engine::general_purpose::STANDARD
        .decode(content[0]["data"].as_str().unwrap())
        .unwrap();
    assert!(image::load_from_memory(&png).is_ok());
    let meta: Value = serde_json::from_str(content[1]["text"].as_str().unwrap()).unwrap();
    assert!(Path::new(meta["path"].as_str().unwrap()).is_file());
    assert_eq!(meta["candidate"]["vertebra"], json!("L3"));
    assert_eq!(meta["candidate"]["input_mode"], json!("transform"));

    // adjust_candidate pure helper does not write.
    let adjusted = tool_text_json(
        &server,
        "adjust_candidate",
        json!({
            "candidate": {
                "vertebra": "L3", "cx": 80, "cy": 60, "lam": 0.5, "phi_deg": 0,
                "sign": -1, "template_version": 1
            },
            "dx": 2, "dy": -3, "scale_factor": 1.1, "rotate_deg": 5
        }),
    );
    assert_eq!(adjusted["cx"], json!(82.0));
    assert_eq!(adjusted["cy"], json!(57.0));
    assert_eq!(adjusted["phi_deg"], json!(5.0));
    assert_eq!(adjusted["template_version"], json!(1));

    // fit_template aligns a rough candidate and returns top alternatives.
    let fitted = tool_text_json(
        &server,
        "fit_template",
        json!({
            "subject": "S01",
            "series": "低剂量X线序列",
            "frame": "f0003.jpg",
            "vertebra": "L3",
            "candidate": {
                "vertebra": "L3", "cx": 80, "cy": 60, "lam": 0.5, "phi_deg": 0,
                "sign": -1, "template_version": 1
            },
            "search_radius": 6,
            "max_candidates": 2,
            "temporal_window": 0
        }),
    );
    assert_eq!(fitted["ok"], json!(true));
    assert_eq!(fitted["candidate"]["vertebra"], json!("L3"));
    assert_eq!(fitted["candidate"]["input_mode"], json!("fit"));
    assert!(fitted["score"].as_f64().is_some());
    assert!(fitted["candidates"].as_array().unwrap().len() >= 1);
    assert!(fitted["candidates"].as_array().unwrap().len() <= 2);

    // track_from_previous rejects repeat scope.
    assert_tool_error_contains(
        &server,
        "track_from_previous",
        json!({
            "subject": "S01",
            "series": "低剂量X线序列",
            "frame": "f0001.jpg",
            "repeat": "R2"
        }),
        "repeat",
    );

    // invalid mark_missing reason is a tool error.
    assert_tool_error_contains(
        &server,
        "mark_missing",
        json!({
            "subject": "S01",
            "series": "低剂量X线序列",
            "frame": "f0003.jpg",
            "vertebra": "L5",
            "reason": "bogus"
        }),
        "reason",
    );

    // Confirm annotation files are where expected (silence unused warnings).
    assert!(scan_subject(&root).len() >= 2);
}
