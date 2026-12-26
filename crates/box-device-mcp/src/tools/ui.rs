//! MCP tool handlers (ui).

use std::time::{Duration, Instant};

use serde_json::{Value, json};

use box_adb::AdbClient;
use box_client::RemoteClient;
use box_proto::UiNodeBin;
use box_ui::{By, Rect, UiNode, dump_ui_via_adb, find_first};

use crate::agent::parse_agent_ui_json;
use crate::delta::{changed, node_delta, node_summary};
use crate::input::gesture_duration;
use crate::session::{pick_serial, with_cached_remote, with_cached_remote_with_serial};
use crate::validate::snapshot_nodes;

/// Cap on each delta list in a tool reply; the counts always report the full number.
const DELTA_LIMIT: usize = 8;

pub(crate) fn call(name: &str, args: &Value) -> Result<Value, String> {
    let serial_opt = args.get("serial").and_then(Value::as_str);
    match name {
        "box_ui_snapshot" => {
            let refresh = args
                .get("refresh")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let want_delta = args.get("delta").and_then(Value::as_bool).unwrap_or(false);
            let since = args.get("since").and_then(Value::as_u64);
            let snapshot = with_cached_remote_with_serial(serial_opt, |r| {
                r.get_box_lens_snapshot(refresh)
                    .or_else(|_| r.get_box_lens_tree())
                    .map_err(|e| format!("{e:?}"))
            });
            match snapshot {
                Ok((serial, snapshot)) => {
                    let box_proto::BoxLensSnapshot {
                        active_package,
                        activity,
                        windows,
                        nodes,
                    } = snapshot;
                    let windows: Vec<Value> = windows
                        .iter()
                        .map(|w| {
                            json!({
                                "id": w.id, "type": w.kind_name(), "layer": w.layer,
                                "active": w.active, "focused": w.focused,
                                "bounds": w.bounds, "title": w.title,
                            })
                        })
                        .collect();
                    let mut reply = crate::snapshot_delta::snapshot_reply(
                        &serial,
                        nodes.iter().map(|n| n.to_v1()).collect(),
                        active_package,
                        "boxlens",
                        refresh,
                        want_delta,
                        since,
                    );
                    reply["activity"] = json!(activity);
                    reply["windows"] = json!(windows);
                    Ok(reply)
                }
                Err(_) => {
                    match with_cached_remote(serial_opt, |r| {
                        r.get_ui_tree_bin().map_err(|e| format!("{e:?}"))
                    }) {
                        Ok(nodes) => Ok(
                            json!({ "nodes": snapshot_nodes(nodes), "active_package": Value::Null,
                            "transport": "legacy_socket", "refresh_applied": false }),
                        ),
                        Err(_) => {
                            let client = AdbClient::connect_default().map_err(|e| e.to_string())?;
                            let serial = pick_serial(&client, serial_opt)?;
                            let nodes =
                                dump_ui_via_adb(&client, &serial).map_err(|e| e.to_string())?;
                            let nodes: Vec<Value> = nodes.into_iter().filter(|n| n.clickable || !n.text.is_empty() || !n.content_desc.is_empty())
                                .map(|n| json!({
                                    "id": n.resource_id, "text": n.text, "desc": n.content_desc, "clickable": n.clickable,
                                    "center": n.bounds.map(Rect::center),
                                })).collect();
                            Ok(
                                json!({ "nodes": nodes, "active_package": Value::Null, "transport": "adb",
                                "refresh_applied": refresh }),
                            )
                        }
                    }
                }
            }
        }
        "box_ui_find" => {
            let query = args
                .get("query")
                .and_then(Value::as_str)
                .ok_or("missing 'query'")?;
            let nodes = with_cached_remote(serial_opt, |r| {
                let raw = r.find_ui_node(query).map_err(|e| format!("{e:?}"))?;
                parse_agent_ui_json(&raw)
            })?;
            let out: Vec<Value> = nodes
                .into_iter()
                .map(|n| {
                    json!({
                        "id": n.resource_id,
                        "text": n.text,
                        "desc": n.content_desc,
                        "clickable": n.clickable,
                        "center": n.bounds.map(|b| b.center()),
                    })
                })
                .collect();
            Ok(json!({ "matches": out }))
        }
        "box_ui_tap" => {
            static TAP_SEED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            let seed = TAP_SEED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let (tx, ty) = if let (Some(x), Some(y)) = (
                args.get("x").and_then(Value::as_i64),
                args.get("y").and_then(Value::as_i64),
            ) {
                let x = i32::try_from(x)
                    .ok()
                    .filter(|&v| v >= 0)
                    .ok_or("invalid 'x' coordinate")?;
                let y = i32::try_from(y)
                    .ok()
                    .filter(|&v| v >= 0)
                    .ok_or("invalid 'y' coordinate")?;
                (x, y)
            } else {
                let (pred, pred_query) = selector(args)?;
                let fast_hit = with_cached_remote(serial_opt, |r| {
                    let raw = r.find_ui_node(pred_query).map_err(|e| format!("{e:?}"))?;
                    let nodes = parse_agent_ui_json(&raw)?;
                    if let Some(m) = find_first(&nodes, &pred)
                        && let Some(b) = m.bounds
                    {
                        return Ok(Some(b.jittered_point(seed)));
                    }
                    let all_raw = r.get_ui_tree().map_err(|e| format!("{e:?}"))?;
                    let all_nodes = parse_agent_ui_json(&all_raw)?;
                    Ok(find_first(&all_nodes, &pred)
                        .and_then(|n| n.bounds.map(|b| b.jittered_point(seed))))
                });
                match fast_hit {
                    Ok(Some(pt)) => pt,
                    Ok(None) => return Err("element not found".to_owned()),
                    Err(_) => {
                        let client = AdbClient::connect_default().map_err(|e| e.to_string())?;
                        let serial = pick_serial(&client, serial_opt)?;
                        let nodes = dump_ui_via_adb(&client, &serial).map_err(|e| e.to_string())?;
                        let found = find_first(&nodes, &pred).ok_or("element not found")?;
                        found
                            .bounds
                            .ok_or("element has no bounds")?
                            .jittered_point(1)
                    }
                }
            };
            if with_cached_remote(serial_opt, |r| {
                r.tap_fast(tx, ty).map_err(|e| format!("{e:?}"))
            })
            .is_err()
            {
                let client = AdbClient::connect_default().map_err(|e| e.to_string())?;
                let serial = pick_serial(&client, serial_opt)?;
                client
                    .shell(&serial, &format!("input tap {tx} {ty}"))
                    .map_err(|e| e.to_string())?;
            }
            Ok(json!({ "tapped": [tx, ty] }))
        }
        "box_ui_act" => {
            static ACT_SEED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
            let params = ActParams::parse(args)?;
            let seed = ACT_SEED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let fast =
                with_cached_remote_with_serial(serial_opt, |r| Ok(act_on_remote(r, &params, seed)));
            let fast_error = match fast {
                Ok((_serial, Ok(value))) => return Ok(value),
                Ok((_serial, Err(ActFailure::Rejected(message)))) => return Err(message),
                Ok((_serial, Err(ActFailure::Unavailable(message)))) => Some(message),
                Err(message) => Some(message),
            };
            act_via_adb(serial_opt, &params).map_err(|adb_error| match fast_error {
                Some(fast) => format!("{adb_error} (fast path: {fast})"),
                None => adb_error,
            })
        }
        _ => Err(format!("unknown tool: {name}")),
    }
}

fn selector<'a>(args: &'a Value) -> Result<(By<'a>, &'a str), String> {
    let mut predicates = Vec::new();
    let mut label = None;
    let mut push = |predicate: By<'a>, value: &'a str| {
        predicates.push(predicate);
        label.get_or_insert(value);
    };
    if let Some(id) = args.get("id_suffix").and_then(Value::as_str) {
        push(By::IdSuffix(id), id);
    }
    if let Some(id) = args.get("id_contains").and_then(Value::as_str) {
        push(By::IdContains(id), id);
    }
    if let Some(text) = args.get("text_contains").and_then(Value::as_str) {
        push(By::TextContains(text), text);
    }
    if let Some(desc) = args.get("desc_contains").and_then(Value::as_str) {
        push(By::DescContains(desc), desc);
    }
    if let Some(class) = args.get("class_contains").and_then(Value::as_str) {
        push(By::ClassContains(class), class);
    }
    let Some(label) = label else {
        return Err(
            "provide (x,y) or one of id_suffix/id_contains/text_contains/desc_contains/class_contains"
                .to_owned(),
        );
    };
    if let Some(enabled) = args.get("enabled").and_then(Value::as_bool) {
        predicates.push(By::Enabled(enabled));
    }
    if predicates.len() == 1 {
        Ok((predicates.pop().unwrap(), label))
    } else {
        Ok((By::All(predicates), label))
    }
}

fn to_ui_node(node: &UiNodeBin) -> UiNode {
    let [left, top, right, bottom] = node.bounds;
    UiNode {
        resource_id: node.id.clone(),
        text: node.text.clone(),
        content_desc: node.desc.clone(),
        class_name: String::new(),
        clickable: node.clickable,
        enabled: true,
        bounds: Some(Rect {
            left,
            top,
            right,
            bottom,
        }),
    }
}

fn from_ui_node(node: &UiNode) -> UiNodeBin {
    let b = node.bounds.unwrap_or(Rect {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    });
    UiNodeBin {
        id: node.resource_id.clone(),
        text: node.text.clone(),
        desc: node.content_desc.clone(),
        clickable: node.clickable,
        bounds: [b.left, b.top, b.right, b.bottom],
    }
}

/// Why an `act` attempt failed: `Unavailable` may fall back to plain ADB, `Rejected` may not.
#[derive(Debug)]
pub(crate) enum ActFailure {
    Unavailable(String),
    Rejected(String),
}

impl ActFailure {
    fn unavailable(e: impl std::fmt::Display) -> Self {
        Self::Unavailable(e.to_string())
    }

    fn rejected(message: impl Into<String>) -> Self {
        Self::Rejected(message.into())
    }
}

/// Validated `box_ui_act` arguments (borrows the request JSON).
pub(crate) struct ActParams<'a> {
    action: &'a str,
    expect: &'a str,
    expect_text: Option<&'a str>,
    by: Option<By<'a>>,
    point: Option<(i32, i32)>,
    duration_ms: u64,
    timeout_ms: u64,
    poll_ms: u64,
    retries: usize,
    include_snapshot: bool,
}

impl<'a> ActParams<'a> {
    pub(crate) fn parse(args: &'a Value) -> Result<Self, String> {
        let action = args.get("action").and_then(Value::as_str).unwrap_or("tap");
        if !matches!(action, "tap" | "long_press" | "wait") {
            return Err("action must be tap, long_press or wait".to_owned());
        }
        let expect = args
            .get("expect")
            .and_then(Value::as_str)
            .unwrap_or("change");
        if !matches!(expect, "change" | "gone" | "appeared" | "package_change") {
            return Err("expect must be change, gone, appeared or package_change".to_owned());
        }
        let expect_text = args
            .get("expect_text")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty());
        let by = selector(args).ok().map(|(by, _)| by);
        let point = match (args.get("x"), args.get("y")) {
            (Some(x), Some(y)) => {
                let x = x
                    .as_i64()
                    .and_then(|v| i32::try_from(v).ok())
                    .filter(|&v| v >= 0)
                    .ok_or("invalid 'x' coordinate")?;
                let y = y
                    .as_i64()
                    .and_then(|v| i32::try_from(v).ok())
                    .filter(|&v| v >= 0)
                    .ok_or("invalid 'y' coordinate")?;
                Some((x, y))
            }
            (None, None) => None,
            _ => return Err("provide both x and y, or neither".to_owned()),
        };
        if action != "wait" && by.is_none() && point.is_none() {
            return Err("provide (x,y) or one of id_suffix/text_contains/desc_contains".to_owned());
        }
        if matches!(expect, "gone" | "appeared") && expect_text.is_none() && by.is_none() {
            return Err("expect gone/appeared needs expect_text or a selector".to_owned());
        }
        let timeout_ms = args
            .get("timeout_ms")
            .and_then(Value::as_u64)
            .unwrap_or(1_500);
        if !(1..=10_000).contains(&timeout_ms) {
            return Err("timeout_ms must be between 1 and 10000".to_owned());
        }
        let poll_ms = args.get("poll_ms").and_then(Value::as_u64).unwrap_or(100);
        if !(20..=1_000).contains(&poll_ms) {
            return Err("poll_ms must be between 20 and 1000".to_owned());
        }
        if poll_ms > timeout_ms {
            return Err("poll_ms must not exceed timeout_ms".to_owned());
        }
        let retries = match args.get("retries") {
            None | Some(Value::Null) => 0,
            Some(raw) => raw
                .as_u64()
                .filter(|value| *value <= 5)
                .ok_or("retries must be an integer between 0 and 5")?
                as usize,
        };
        Ok(Self {
            action,
            expect,
            expect_text,
            by,
            point,
            duration_ms: gesture_duration(args, 600)?,
            timeout_ms,
            poll_ms,
            retries,
            include_snapshot: args
                .get("include_snapshot")
                .and_then(Value::as_bool)
                .unwrap_or(false),
        })
    }
}

fn target_key(node: &UiNode) -> (String, String, String) {
    (
        node.resource_id.clone(),
        node.text.clone(),
        node.content_desc.clone(),
    )
}

fn resolve_target(nodes: &[UiNodeBin], params: &ActParams) -> Option<UiNode> {
    let by = params.by.as_ref()?;
    let ui_nodes: Vec<UiNode> = nodes.iter().map(to_ui_node).collect();
    find_first(&ui_nodes, by).cloned()
}

fn expectation_met(
    params: &ActParams,
    before: &[UiNodeBin],
    key: Option<&(String, String, String)>,
    after: &[UiNodeBin],
    after_package: Option<&str>,
    before_package: Option<&str>,
) -> bool {
    match params.expect {
        "change" => changed(before, after),
        "package_change" => after_package != before_package,
        "gone" => {
            if let Some(key) = key {
                !after
                    .iter()
                    .any(|n| n.id == key.0 && n.text == key.1 && n.desc == key.2)
            } else if let Some(text) = params.expect_text {
                !after
                    .iter()
                    .any(|n| n.text.contains(text) || n.desc.contains(text))
            } else {
                false
            }
        }
        "appeared" => {
            if let Some(text) = params.expect_text {
                after
                    .iter()
                    .any(|n| n.text.contains(text) || n.desc.contains(text))
            } else if let Some(by) = params.by.as_ref() {
                let ui_nodes: Vec<UiNode> = after.iter().map(to_ui_node).collect();
                find_first(&ui_nodes, by).is_some()
            } else {
                false
            }
        }
        _ => false,
    }
}

/// Find, act, wait and verify on one agent session; returns the compact result value.
///
/// With `retries > 0`, a failed attempt re-reads the UI tree before re-resolving
/// the selector and re-acting, so the retry never reuses stale coordinates.
pub(crate) fn act_on_remote(
    remote: &mut RemoteClient,
    params: &ActParams,
    seed: u64,
) -> Result<Value, ActFailure> {
    let max_attempts = params.retries.saturating_add(1);
    let overall_started = Instant::now();
    let mut total_polls = 0u32;

    for attempt in 1..=max_attempts {
        // A retry must observe the new screen before re-acting.
        let before = remote
            .get_ui_snapshot(attempt > 1)
            .map_err(ActFailure::unavailable)?;
        let before_nodes = before.nodes;
        let before_package = before.active_package;

        let mut target_identity: Option<(String, String, String)> = None;
        let mut target_summary: Option<Value> = None;
        if params.action != "wait" {
            let node = if params.point.is_some() {
                None
            } else {
                match resolve_target(&before_nodes, params) {
                    Some(node) => Some(node),
                    None => {
                        let message =
                            format!("element not found among {} nodes", before_nodes.len());
                        if attempt < max_attempts {
                            std::thread::sleep(Duration::from_millis(params.poll_ms));
                            continue;
                        }
                        return Err(ActFailure::rejected(message));
                    }
                }
            };
            let (x, y, summary) = match (params.point, node.as_ref()) {
                (Some(point), _) => (point.0, point.1, json!({ "point": [point.0, point.1] })),
                (None, Some(node)) => {
                    let (x, y) = node
                        .bounds
                        .ok_or_else(|| ActFailure::rejected("element has no bounds"))?
                        .jittered_point(seed + attempt as u64 - 1);
                    (x, y, node_summary(&from_ui_node(node)))
                }
                (None, None) => unreachable!("validated target"),
            };
            match params.action {
                "tap" => remote.tap_fast(x, y).map_err(ActFailure::unavailable)?,
                "long_press" => remote
                    .timed_swipe((x, y), (x, y), Duration::from_millis(params.duration_ms))
                    .map_err(ActFailure::unavailable)?,
                _ => unreachable!("validated action"),
            }
            if let Some(node) = &node {
                target_identity = Some(target_key(node));
            }
            target_summary = Some(summary);
        }

        let started = Instant::now();
        let mut polls = 0u32;
        let mut verified = false;
        let mut last_nodes = before_nodes.clone();
        let mut last_package = before_package.clone();
        let mut poll_error = None;
        loop {
            if started.elapsed() >= Duration::from_millis(params.timeout_ms) {
                break;
            }
            polls += 1;
            let refresh = polls == 1 || polls.is_multiple_of(3);
            match remote.get_ui_snapshot(refresh) {
                Ok(snapshot) => {
                    last_nodes = snapshot.nodes;
                    last_package = snapshot.active_package;
                    if expectation_met(
                        params,
                        &before_nodes,
                        target_identity.as_ref(),
                        &last_nodes,
                        last_package.as_deref(),
                        before_package.as_deref(),
                    ) {
                        verified = true;
                        break;
                    }
                }
                Err(error) => {
                    poll_error = Some(format!("{error:?}"));
                    break;
                }
            }
            if started.elapsed() + Duration::from_millis(params.poll_ms)
                >= Duration::from_millis(params.timeout_ms)
            {
                break;
            }
            std::thread::sleep(Duration::from_millis(params.poll_ms));
        }
        total_polls += polls;

        let mut out = json!({
            "action": params.action,
            "expect": params.expect,
            "verified": verified,
            "polls": total_polls,
            "attempts": attempt,
            "elapsed_ms": overall_started.elapsed().as_millis() as u64,
            "active_package": last_package,
            "delta": node_delta(&before_nodes, &last_nodes, DELTA_LIMIT),
        });
        if let Some(summary) = target_summary {
            out["target"] = summary;
        }
        if params.include_snapshot {
            out["nodes"] = json!(snapshot_nodes(last_nodes));
        }
        if let Some(error) = poll_error {
            out["poll_error"] = json!(error);
        }
        if verified || attempt == max_attempts {
            return Ok(out);
        }
        std::thread::sleep(Duration::from_millis(params.poll_ms));
    }

    Err(ActFailure::rejected(
        "element not found after retries".to_owned(),
    ))
}

/// Degraded path for devices without the fast agent: dump, act, dump, verify,
/// repeating with a fresh dump when `retries` is set.
fn act_via_adb(serial_opt: Option<&str>, params: &ActParams) -> Result<Value, String> {
    let client = box_adb::AdbClient::connect_default().map_err(|e| e.to_string())?;
    let serial = pick_serial(&client, serial_opt)?;
    let max_attempts = params.retries.saturating_add(1);
    let overall_started = Instant::now();
    for attempt in 1..=max_attempts {
        let before = dump_ui_via_adb(&client, &serial).map_err(|e| e.to_string())?;

        let mut target_identity: Option<(String, String, String)> = None;
        let mut target_summary: Option<Value> = None;
        if params.action != "wait" {
            let node = if params.point.is_some() {
                None
            } else {
                match resolve_target(&before.iter().map(from_ui_node).collect::<Vec<_>>(), params) {
                    Some(node) => Some(node),
                    None => {
                        if attempt < max_attempts {
                            continue;
                        }
                        return Err("element not found".to_owned());
                    }
                }
            };
            let (x, y, summary) = match (params.point, node.as_ref()) {
                (Some(point), _) => (point.0, point.1, json!({ "point": [point.0, point.1] })),
                (None, Some(node)) => {
                    let (x, y) = node
                        .bounds
                        .ok_or("element has no bounds")?
                        .jittered_point(attempt as u64);
                    (x, y, node_summary(&from_ui_node(node)))
                }
                (None, None) => unreachable!("validated target"),
            };
            let command = match params.action {
                "tap" => format!("input tap {x} {y}"),
                "long_press" => format!("input swipe {x} {y} {x} {y} {}", params.duration_ms),
                _ => unreachable!("validated action"),
            };
            crate::operations::checked_shell(&client, &serial, &command)?;
            if let Some(node) = &node {
                target_identity = Some(target_key(node));
            }
            target_summary = Some(summary);
        }

        let after = dump_ui_via_adb(&client, &serial).map_err(|e| e.to_string())?;
        let before_bin: Vec<UiNodeBin> = before.iter().map(from_ui_node).collect();
        let after_bin: Vec<UiNodeBin> = after.iter().map(from_ui_node).collect();
        let verified =
            expectation_met(params, &before_bin, target_identity.as_ref(), &after_bin, None, None);
        let mut out = json!({
            "action": params.action,
            "expect": params.expect,
            "verified": verified,
            "polls": attempt,
            "attempts": attempt,
            "elapsed_ms": overall_started.elapsed().as_millis() as u64,
            "active_package": Value::Null,
            "transport": "adb",
            "delta": node_delta(&before_bin, &after_bin, DELTA_LIMIT),
        });
        if let Some(summary) = target_summary {
            out["target"] = summary;
        }
        if params.include_snapshot {
            out["nodes"] = json!(
                after
                    .iter()
                    .filter(|n| n.clickable || !n.text.is_empty() || !n.content_desc.is_empty())
                    .map(
                        |n| json!({ "id": n.resource_id, "text": n.text, "desc": n.content_desc,
                    "clickable": n.clickable, "center": n.bounds.map(Rect::center) })
                    )
                    .collect::<Vec<_>>()
            );
        }
        if verified || attempt == max_attempts {
            return Ok(out);
        }
    }
    Err("element not found after retries".to_owned())
}

#[cfg(test)]
mod selector_tests {
    use super::selector;
    use box_ui::By;
    use serde_json::json;

    #[test]
    fn selector_supports_the_extended_predicates() {
        let args = json!({
            "id_suffix": "send",
            "class_contains": "Button",
            "enabled": true
        });
        let (by, label) = selector(&args).unwrap();
        assert_eq!(label, "send");
        assert!(matches!(by, By::All(_)));

        let args = json!({"text_contains": "Like"});
        let (by, label) = selector(&args).unwrap();
        assert_eq!(label, "Like");
        assert!(matches!(by, By::TextContains("Like")));

        let args = json!({"enabled": true});
        assert!(selector(&args).is_err());
        let args = json!({"x": 1, "y": 2});
        assert!(selector(&args).is_err());
    }
}
