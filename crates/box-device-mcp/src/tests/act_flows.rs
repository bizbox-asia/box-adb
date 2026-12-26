//! `box_ui_act` flow tests: scripted mock agent, delta payload and call budget.

use super::*;
use crate::tools::ui::{ActParams, act_on_remote};
use crate::validate::snapshot_nodes;
use box_proto::{ControlMsg, TouchAction, UiNodeBin};
use box_ui::By;
use serde_json::Value;
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

fn bin(id: &str, text: &str, desc: &str, clickable: bool, bounds: [i32; 4]) -> UiNodeBin {
    UiNodeBin {
        id: id.to_owned(),
        text: text.to_owned(),
        desc: desc.to_owned(),
        clickable,
        bounds,
    }
}

fn feed_tree(posts: usize, liked: bool) -> Vec<UiNodeBin> {
    let mut nodes = Vec::new();
    for post in 0..posts {
        let top = 100 + (post as i32) * 280;
        nodes.push(bin(
            &format!("com.test:id/post_{post}_author"),
            &format!("Author {post}"),
            "",
            false,
            [40, top, 500, top + 40],
        ));
        nodes.push(bin(
            &format!("com.test:id/post_{post}_body"),
            &format!("Post body {post} with a longer caption"),
            "",
            false,
            [40, top + 50, 1000, top + 120],
        ));
        nodes.push(bin(
            &format!("com.test:id/post_{post}_image"),
            "",
            "Photo",
            false,
            [40, top + 130, 1000, top + 200],
        ));
        if liked && post == 3 {
            nodes.push(bin(
                "com.test:id/liked_3",
                "Liked 3",
                "Liked post",
                true,
                [40, top + 210, 140, top + 250],
            ));
        } else {
            nodes.push(bin(
                &format!("com.test:id/like_{post}"),
                &format!("Like {post}"),
                "Like post",
                true,
                [40, top + 210, 140, top + 250],
            ));
        }
        nodes.push(bin(
            &format!("com.test:id/reply_{post}"),
            "Reply",
            "Reply",
            true,
            [160, top + 210, 260, top + 250],
        ));
    }
    nodes.push(bin("com.test:id/layout", "", "", false, [0, 0, 1080, 2400]));
    nodes
}

fn before_tree(posts: usize) -> Vec<UiNodeBin> {
    feed_tree(posts, false)
}

fn after_tree(posts: usize) -> Vec<UiNodeBin> {
    feed_tree(posts, true)
}

fn encode_ui_snapshot(package: &str, nodes: &[UiNodeBin]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&(package.len() as u16).to_be_bytes());
    out.extend_from_slice(package.as_bytes());
    out.extend_from_slice(&(nodes.len() as u16).to_be_bytes());
    for node in nodes {
        out.push(u8::from(node.clickable));
        for value in node.bounds {
            out.extend_from_slice(&value.to_be_bytes());
        }
        for field in [&node.id, &node.text, &node.desc] {
            out.extend_from_slice(&(field.len() as u16).to_be_bytes());
            out.extend_from_slice(field.as_bytes());
        }
    }
    out
}

fn nodes_json(nodes: &[UiNodeBin], query: Option<&str>) -> String {
    let rows: Vec<Value> = nodes
        .iter()
        .filter(|n| {
            query.is_none_or(|q| n.text.contains(q) || n.desc.contains(q) || n.id.contains(q))
        })
        .map(|n| {
            json!({
                "id": n.id, "text": n.text, "desc": n.desc, "clickable": n.clickable,
                "bounds": [n.bounds[0], n.bounds[1], n.bounds[2], n.bounds[3]],
            })
        })
        .collect();
    serde_json::to_string(&rows).unwrap()
}

struct ScriptedAgent {
    port: u16,
    frames: Arc<Mutex<Vec<ControlMsg>>>,
}

/// Serves one UI session whose tree switches from `before` to `after` on touch-up.
fn spawn_scripted_agent(before: Vec<UiNodeBin>, after: Vec<UiNodeBin>) -> ScriptedAgent {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let frames = Arc::new(Mutex::new(Vec::new()));
    let frames_bg = Arc::clone(&frames);
    let current = Arc::new(Mutex::new(before));
    thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        while let Ok(msg) = read_mock_frame_opt(&mut sock) {
            frames_bg.lock().unwrap().push(msg.clone());
            thread::sleep(Duration::from_millis(5));
            let reply = match msg {
                ControlMsg::GetUiSnapshot { .. } => Some(ControlMsg::UiSnapshot(
                    encode_ui_snapshot("com.test", &current.lock().unwrap()),
                )),
                ControlMsg::FindUiNode { query } => Some(ControlMsg::UiTreeData(nodes_json(
                    &current.lock().unwrap(),
                    Some(&query),
                ))),
                ControlMsg::GetUiTree => Some(ControlMsg::UiTreeData(nodes_json(
                    &current.lock().unwrap(),
                    None,
                ))),
                ControlMsg::Ping(seq) => Some(ControlMsg::Pong(seq)),
                ControlMsg::InjectTouchFast {
                    action: TouchAction::Up,
                    ..
                } => {
                    *current.lock().unwrap() = after.clone();
                    None
                }
                ControlMsg::InjectTouchFast { .. } => None,
                _ => Some(ControlMsg::Pong(0)),
            };
            if let Some(reply) = reply {
                sock.write_all(&reply.encode_frame().unwrap()).unwrap();
            }
        }
    });
    ScriptedAgent { port, frames }
}

fn connect(port: u16) -> RemoteClient {
    RemoteClient::connect(("127.0.0.1", port)).unwrap()
}

/// Agent whose "Like 3" target appears later or moves after the first tap.
fn spawn_retry_agent(start_with_target: bool) -> ScriptedAgent {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let frames = Arc::new(Mutex::new(Vec::new()));
    let frames_bg = Arc::clone(&frames);
    let taps = Arc::new(Mutex::new(0u8));
    let snapshots = Arc::new(Mutex::new(0u8));
    thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        while let Ok(msg) = read_mock_frame_opt(&mut sock) {
            frames_bg.lock().unwrap().push(msg.clone());
            thread::sleep(Duration::from_millis(5));
            let taps_now = *taps.lock().unwrap();
            let snapshots_now = *snapshots.lock().unwrap();
            let mut nodes = feed_tree(8, false);
            if start_with_target {
                if taps_now >= 2 {
                    nodes = feed_tree(8, true);
                } else if taps_now == 1 {
                    for node in &mut nodes {
                        if node.text == "Like 3" {
                            node.bounds = [400, 1070, 500, 1110];
                        }
                    }
                }
            } else if taps_now >= 1 {
                nodes = feed_tree(8, true);
            } else if snapshots_now == 0 {
                nodes.retain(|node| node.text != "Like 3");
            }
            let reply = match msg {
                ControlMsg::GetUiSnapshot { .. } => {
                    let mut guard = snapshots.lock().unwrap();
                    *guard = guard.saturating_add(1);
                    Some(ControlMsg::UiSnapshot(encode_ui_snapshot(
                        "com.test", &nodes,
                    )))
                }
                ControlMsg::FindUiNode { query } => Some(ControlMsg::UiTreeData(nodes_json(
                    &nodes,
                    Some(&query),
                ))),
                ControlMsg::GetUiTree => Some(ControlMsg::UiTreeData(nodes_json(&nodes, None))),
                ControlMsg::Ping(seq) => Some(ControlMsg::Pong(seq)),
                ControlMsg::InjectTouchFast {
                    action: TouchAction::Up,
                    ..
                } => {
                    let mut guard = taps.lock().unwrap();
                    *guard = guard.saturating_add(1);
                    None
                }
                ControlMsg::InjectTouchFast { .. } => None,
                _ => Some(ControlMsg::Pong(0)),
            };
            if let Some(reply) = reply {
                sock.write_all(&reply.encode_frame().unwrap()).unwrap();
            }
        }
    });
    ScriptedAgent { port, frames }
}

#[test]
fn retry_rereads_tree_and_reacquires_moved_target() {
    let agent = spawn_retry_agent(true);
    let mut remote = connect(agent.port);
    let args = json!({
        "text_contains": "Like 3",
        "expect": "gone",
        "timeout_ms": 60,
        "poll_ms": 20,
        "retries": 1
    });
    let params = ActParams::parse(&args).unwrap();
    let value = act_on_remote(&mut remote, &params, 7).unwrap();
    assert_eq!(value["verified"], true);
    assert_eq!(value["attempts"], 2);

    let frames = agent.frames.lock().unwrap().clone();
    let tap_points: Vec<(i32, i32)> = frames
        .iter()
        .filter_map(|msg| match msg {
            ControlMsg::InjectTouchFast {
                action: TouchAction::Down,
                x,
                y,
                ..
            } => Some((*x, *y)),
            _ => None,
        })
        .collect();
    assert_eq!(tap_points.len(), 2, "action must be retried after re-reading");
    assert_ne!(
        tap_points[0], tap_points[1],
        "retry must tap the re-read coordinates, not stale ones"
    );
}

#[test]
fn retry_refinds_a_target_that_appears_on_the_next_read() {
    let agent = spawn_retry_agent(false);
    let mut remote = connect(agent.port);
    let args = json!({
        "text_contains": "Like 3",
        "expect": "gone",
        "timeout_ms": 60,
        "poll_ms": 20,
        "retries": 1
    });
    let params = ActParams::parse(&args).unwrap();
    let value = act_on_remote(&mut remote, &params, 9).unwrap();
    assert_eq!(value["verified"], true);
    assert_eq!(value["attempts"], 2);

    let frames = agent.frames.lock().unwrap().clone();
    let first_refresh_index = frames
        .iter()
        .position(|msg| matches!(msg, ControlMsg::GetUiSnapshot { refresh: true }))
        .expect("retry must force a fresh UI snapshot read");
    let first_tap_index = frames
        .iter()
        .position(|msg| {
            matches!(
                msg,
                ControlMsg::InjectTouchFast {
                    action: TouchAction::Down,
                    ..
                }
            )
        })
        .expect("target should eventually be tapped");
    assert!(
        first_refresh_index < first_tap_index,
        "UI must be re-read before the retried action"
    );
}

fn envelope_bytes(id: u64, value: &Value) -> usize {
    let envelope = json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": { "content": [{ "type": "text", "text": serde_json::to_string_pretty(value).unwrap() }] }
    });
    serde_json::to_string(&envelope).unwrap().len()
}

#[test]
fn t16_01_act_taps_waits_and_returns_only_a_delta() {
    let agent = spawn_scripted_agent(before_tree(8), after_tree(8));
    let mut remote = connect(agent.port);
    let args =
        json!({ "text_contains": "Like 3", "expect": "gone", "timeout_ms": 500, "poll_ms": 20 });
    let params = ActParams::parse(&args).unwrap();

    let value = act_on_remote(&mut remote, &params, 1).unwrap();
    assert_eq!(value["action"], "tap");
    assert_eq!(value["verified"], true);
    assert_eq!(value["polls"], 1);
    assert_eq!(value["target"]["text"], "Like 3");
    assert_eq!(value["delta"]["counts"]["added"], 1);
    assert_eq!(value["delta"]["counts"]["removed"], 1);
    assert!(value.get("nodes").is_none(), "full tree must stay opt-in");

    let frames = agent.frames.lock().unwrap().clone();
    assert!(
        frames
            .iter()
            .any(|m| matches!(m, ControlMsg::GetUiSnapshot { .. }))
    );
    assert!(
        !frames
            .iter()
            .any(|m| matches!(m, ControlMsg::FindUiNode { .. } | ControlMsg::GetUiTree)),
        "act must not re-query the device for a node it already saw"
    );
}

#[test]
fn t16_02_act_times_out_without_change_and_can_include_the_tree() {
    let tree = before_tree(8);
    let agent = spawn_scripted_agent(tree.clone(), tree);
    let mut remote = connect(agent.port);
    let args = json!({
        "x": 10, "y": 20, "expect": "change", "timeout_ms": 150, "poll_ms": 20,
        "include_snapshot": true
    });
    let params = ActParams::parse(&args).unwrap();

    let value = act_on_remote(&mut remote, &params, 1).unwrap();
    assert_eq!(value["verified"], false);
    assert!(value["polls"].as_u64().unwrap() >= 2);
    assert_eq!(value["delta"]["counts"]["added"], 0);
    assert!(!value["nodes"].as_array().unwrap().is_empty());
}

fn measure_manual_vs_act(
    posts: usize,
) -> (
    usize,
    usize,
    usize,
    usize,
    std::time::Duration,
    std::time::Duration,
) {
    // Manual sequence: snapshot -> find -> tap -> snapshot.
    let agent = spawn_scripted_agent(before_tree(posts), after_tree(posts));
    let mut remote = connect(agent.port);
    let started = Instant::now();
    let snap1 = remote.get_ui_snapshot(false).unwrap();
    let found_raw = remote.find_ui_node("Like 3").unwrap();
    let found = parse_agent_ui_json(&found_raw).unwrap();
    let target = box_ui::find_first(&found, &By::TextContains("Like 3")).unwrap();
    let (x, y) = target.bounds.unwrap().jittered_point(7);
    remote.tap_fast(x, y).unwrap();
    let snap2 = remote.get_ui_snapshot(false).unwrap();
    let manual_elapsed = started.elapsed();
    let manual_frames = agent.frames.lock().unwrap().len();

    let matches: Vec<Value> = found
        .iter()
        .map(|n| {
            json!({
                "id": n.resource_id, "text": n.text, "desc": n.content_desc,
                "clickable": n.clickable, "center": n.bounds.map(|b| b.center()),
            })
        })
        .collect();
    let manual_values = [
        json!({ "nodes": snapshot_nodes(snap1.nodes), "active_package": snap1.active_package,
            "transport": "fast_socket", "refresh_applied": false }),
        json!({ "matches": matches }),
        json!({ "tapped": [x, y] }),
        json!({ "nodes": snapshot_nodes(snap2.nodes), "active_package": snap2.active_package,
            "transport": "fast_socket", "refresh_applied": false }),
    ];
    let manual_bytes: usize = manual_values
        .iter()
        .enumerate()
        .map(|(i, v)| envelope_bytes(i as u64, v))
        .sum();

    // One `box_ui_act` call on an identical session.
    let agent = spawn_scripted_agent(before_tree(posts), after_tree(posts));
    let mut remote = connect(agent.port);
    let args =
        json!({ "text_contains": "Like 3", "expect": "gone", "timeout_ms": 500, "poll_ms": 20 });
    let params = ActParams::parse(&args).unwrap();
    let started = Instant::now();
    let value = act_on_remote(&mut remote, &params, 1).unwrap();
    let act_elapsed = started.elapsed();
    let act_frames = agent.frames.lock().unwrap().len();
    let act_bytes = envelope_bytes(0, &value);
    assert!(
        !value["delta"]["added"]["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    (
        manual_frames,
        manual_bytes,
        act_frames,
        act_bytes,
        manual_elapsed,
        act_elapsed,
    )
}

#[test]
fn t16_03_act_beats_the_manual_sequence_on_calls_frames_and_bytes() {
    for posts in [8usize, 24, 60] {
        let (manual_frames, manual_bytes, act_frames, act_bytes, manual_elapsed, act_elapsed) =
            measure_manual_vs_act(posts);
        println!(
            "{posts} posts -> {} nodes\n\
             manual: 4 calls, {manual_frames} frames, {manual_bytes} B, {manual_elapsed:?}\n\
             act:    1 call,  {act_frames} frames, {act_bytes} B, {act_elapsed:?}\n\
             payload: {:.1}x smaller",
            posts * 5 + 1,
            manual_bytes as f64 / act_bytes as f64,
        );
        assert!(
            act_bytes * 2 < manual_bytes,
            "act payload must be < 50% of the manual sequence"
        );
        assert!(
            act_frames < manual_frames,
            "act must send fewer device frames"
        );
    }
}

#[test]
fn t16_04_act_is_routed_and_validated_through_jsonrpc() {
    for (args, needle) in [
        (json!({ "text_contains": "x", "timeout_ms": 0 }), "timeout_ms"),
        (json!({ "text_contains": "x", "poll_ms": 500, "timeout_ms": 100 }), "poll_ms"),
        (json!({ "x": 1, "y": 2, "expect": "gone" }), "gone/appeared"),
        (json!({ "text_contains": "x", "action": "fly" }), "action must be"),
        (json!({ "text_contains": "x", "retries": -1 }), "retries"),
        (json!({ "text_contains": "x", "retries": 6 }), "retries"),
    ] {
        let req = json!({
            "jsonrpc": "2.0", "id": 1604, "method": "tools/call",
            "params": { "name": "box_ui_act", "arguments": args }
        });
        let resp = handle_json_rpc(&req).unwrap();
        assert_eq!(resp["result"]["isError"], true, "{needle}");
        let text = resp["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.contains(needle), "expected {needle} in: {text}");
    }
}
