//! UIAutomator XML parser, bounds/jitter math, and Selector DSL for Pixel 5 automation.

use box_adb::{AdbClient, AdbError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Rect {
    pub fn parse(s: &str) -> Option<Self> {
        let rest = s.strip_prefix('[')?;
        let (p1, rest) = rest.split_once("][")?;
        let p2 = rest.strip_suffix(']')?;
        let (l, t) = p1.split_once(',')?;
        let (r, b) = p2.split_once(',')?;
        Some(Self {
            left: l.parse().ok()?,
            top: t.parse().ok()?,
            right: r.parse().ok()?,
            bottom: b.parse().ok()?,
        })
    }

    pub fn center(self) -> (i32, i32) {
        ((self.left + self.right) / 2, (self.top + self.bottom) / 2)
    }

    /// Return a deterministic jittered point within ±15% of center, clamped to `[left..=right, top..=bottom]`.
    pub fn jittered_point(self, seed: u64) -> (i32, i32) {
        let (cx, cy) = self.center();
        let w = (self.right - self.left).max(0);
        let h = (self.bottom - self.top).max(0);
        let max_dx = (w * 15) / 100;
        let max_dy = (h * 15) / 100;

        // Simple xorshift64 mixing so callers can pass timestamps or counters.
        let mut x_rng = seed ^ 0x9E37_79B9_7F4A_7C15;
        x_rng ^= x_rng << 13;
        x_rng ^= x_rng >> 7;
        x_rng ^= x_rng << 17;

        let dx = if max_dx > 0 {
            ((x_rng % (2 * max_dx as u64 + 1)) as i32) - max_dx
        } else {
            0
        };
        let dy = if max_dy > 0 {
            (((x_rng >> 16) % (2 * max_dy as u64 + 1)) as i32) - max_dy
        } else {
            0
        };

        let px = (cx + dx).clamp(self.left, self.right);
        let py = (cy + dy).clamp(self.top, self.bottom);
        (px, py)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UiNode {
    pub resource_id: String,
    pub text: String,
    pub content_desc: String,
    pub class_name: String,
    pub clickable: bool,
    pub enabled: bool,
    pub bounds: Option<Rect>,
}

#[derive(Debug, Clone)]
pub enum By<'a> {
    Id(&'a str),
    IdSuffix(&'a str),
    Text(&'a str),
    TextContains(&'a str),
    Desc(&'a str),
    DescContains(&'a str),
    Clickable(bool),
    All(Vec<By<'a>>),
}

impl<'a> By<'a> {
    pub fn matches(&self, node: &UiNode) -> bool {
        match self {
            Self::Id(id) => node.resource_id == *id,
            Self::IdSuffix(suffix) => node.resource_id.ends_with(suffix),
            Self::Text(t) => node.text == *t,
            Self::TextContains(sub) => node.text.contains(sub),
            Self::Desc(d) => node.content_desc == *d,
            Self::DescContains(sub) => node.content_desc.contains(sub),
            Self::Clickable(c) => node.clickable == *c,
            Self::All(preds) => preds.iter().all(|p| p.matches(node)),
        }
    }
}

pub fn find_first<'n>(nodes: &'n [UiNode], by: &By<'_>) -> Option<&'n UiNode> {
    nodes.iter().find(|n| by.matches(n))
}

pub fn find_all<'n>(nodes: &'n [UiNode], by: &By<'_>) -> Vec<&'n UiNode> {
    nodes.iter().filter(|n| by.matches(n)).collect()
}

/// Iteratively parse `<node ...>` elements from UIAutomator XML without recursion.
pub fn parse_ui_nodes(xml: &str) -> Vec<UiNode> {
    let mut nodes = Vec::new();
    let mut rest = xml;

    while let Some(start) = rest.find("<node ") {
        let tag_body = &rest[start + 6..];
        let Some(end) = find_tag_end(tag_body) else {
            break;
        };
        let attrs_str = &tag_body[..end];
        nodes.push(parse_node_attrs(attrs_str));
        rest = &tag_body[end + 1..];
    }

    nodes
}

fn find_tag_end(s: &str) -> Option<usize> {
    let mut quote: Option<u8> = None;
    for (i, b) in s.bytes().enumerate() {
        match (quote, b) {
            (None, b'"') | (None, b'\'') => quote = Some(b),
            (Some(q), c) if q == c => quote = None,
            (None, b'>') => return Some(i),
            _ => {}
        }
    }
    None
}

fn parse_node_attrs(attrs: &str) -> UiNode {
    let mut resource_id = String::new();
    let mut text = String::new();
    let mut content_desc = String::new();
    let mut class_name = String::new();
    let mut clickable = false;
    let mut enabled = false;
    let mut bounds = None;

    let mut i = 0;
    let bytes = attrs.as_bytes();
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        let key_start = i;
        while i < bytes.len() && bytes[i] != b'=' && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            break;
        }
        let key = &attrs[key_start..i];
        i += 1; // skip '='
        if i >= bytes.len() {
            break;
        }
        let quote = bytes[i];
        if quote != b'"' && quote != b'\'' {
            continue;
        }
        i += 1;
        let val_start = i;
        while i < bytes.len() && bytes[i] != quote {
            i += 1;
        }
        let raw_val = &attrs[val_start..i];
        if i < bytes.len() {
            i += 1;
        }

        match key {
            "resource-id" => resource_id = unescape_xml(raw_val),
            "text" => text = unescape_xml(raw_val),
            "content-desc" => content_desc = unescape_xml(raw_val),
            "class" => class_name = unescape_xml(raw_val),
            "clickable" => clickable = raw_val == "true",
            "enabled" => enabled = raw_val == "true",
            "bounds" => bounds = Rect::parse(raw_val),
            _ => {}
        }
    }

    UiNode {
        resource_id,
        text,
        content_desc,
        class_name,
        clickable,
        enabled,
        bounds,
    }
}

fn unescape_xml(s: &str) -> String {
    if !s.contains('&') {
        return s.to_owned();
    }
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

/// Dump and parse the live UI tree from a connected Android device via `adb-proto`.
pub fn dump_ui_via_adb(client: &AdbClient, serial: &str) -> Result<Vec<UiNode>, AdbError> {
    let raw = client.shell(
        serial,
        "uiautomator dump /sdcard/ui.xml >/dev/null && cat /sdcard/ui.xml",
    )?;
    Ok(parse_ui_nodes(&raw))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_XML: &str = r#"<?xml version='1.0' encoding='UTF-8' standalone='yes' ?>
<hierarchy rotation="0">
  <node index="0" text="Recent posts" resource-id="com.instagram.barcelona:id/ig_text" class="android.widget.TextView" content-desc="" clickable="false" enabled="true" bounds="[44,339][294,387]" />
  <node index="1" text="" resource-id="com.instagram.barcelona:id/feed_post_ufi_reply_button" class="android.view.View" content-desc="Reply 16" clickable="true" enabled="true" bounds="[301,866][462,998]" />
  <node index="2" text="Who knows how to do the ai videos?" resource-id="" class="android.widget.TextView" content-desc="" clickable="false" enabled="true" bounds="[165,836][1047,866]" />
</hierarchy>"#;

    #[test]
    fn t3_01_selector_matching() {
        let nodes = parse_ui_nodes(SAMPLE_XML);
        assert_eq!(nodes.len(), 3);

        let reply = find_first(&nodes, &By::IdSuffix("feed_post_ufi_reply_button")).unwrap();
        assert_eq!(reply.content_desc, "Reply 16");
        assert!(reply.clickable);

        let recent = find_first(&nodes, &By::Text("Recent posts")).unwrap();
        assert_eq!(recent.bounds, Some(Rect { left: 44, top: 339, right: 294, bottom: 387 }));

        let combined = find_first(
            &nodes,
            &By::All(vec![By::DescContains("Reply"), By::Clickable(true)]),
        );
        assert!(combined.is_some());
        assert!(find_first(&nodes, &By::Text("NonExistent")).is_none());
    }

    #[test]
    fn t3_02_jittered_tap_stays_within_bounds() {
        let rect = Rect::parse("[132,866][301,998]").unwrap();
        assert_eq!(rect.center(), (216, 932));
        for seed in 0..100 {
            let (x, y) = rect.jittered_point(seed);
            assert!((rect.left..=rect.right).contains(&x));
            assert!((rect.top..=rect.bottom).contains(&y));
        }
    }

    #[test]
    fn t3_03_handles_large_trees_and_missing_bounds() {
        let mut xml = String::from("<hierarchy>");
        for idx in 0..600 {
            xml.push_str(&format!(
                r#"<node index="{idx}" text="item &amp; {idx}" resource-id="id_{idx}" clickable="true" enabled="true" bounds="" />"#
            ));
        }
        xml.push_str("</hierarchy>");
        let nodes = parse_ui_nodes(&xml);
        assert_eq!(nodes.len(), 600);
        assert_eq!(nodes[0].text, "item & 0");
        assert_eq!(nodes[0].bounds, None);
    }

    #[test]
    #[ignore]
    fn t3_04_live_ui_dump_on_pixel5() {
        let client = AdbClient::connect_default().unwrap();
        let nodes = dump_ui_via_adb(&client, "08101FDD4000BP").unwrap();
        assert!(!nodes.is_empty(), "expected non-empty UI tree from Pixel 5");
    }
}
