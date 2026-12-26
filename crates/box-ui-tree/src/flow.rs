//! Robust UI flow primitives: scroll-to-find and swipe planning.

use crate::Rect;

/// Direction to scroll the content while searching.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScrollDirection {
    Down,
    Up,
    Left,
    Right,
}

impl ScrollDirection {
    pub fn parse(raw: &str) -> Result<Self, String> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "down" => Ok(Self::Down),
            "up" => Ok(Self::Up),
            "left" => Ok(Self::Left),
            "right" => Ok(Self::Right),
            other => Err(format!(
                "invalid scroll direction {other:?}: expected up, down, left or right"
            )),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Down => "down",
            Self::Up => "up",
            Self::Left => "left",
            Self::Right => "right",
        }
    }

    /// Swipe gesture inside `bounds` that scrolls the content in this direction.
    pub fn swipe(self, bounds: Rect) -> ((i32, i32), (i32, i32)) {
        let left = bounds.left.min(bounds.right);
        let right = bounds.left.max(bounds.right);
        let top = bounds.top.min(bounds.bottom);
        let bottom = bounds.top.max(bounds.bottom);
        let width = (right - left).max(1);
        let height = (bottom - top).max(1);
        let center_x = left + width / 2;
        let center_y = top + height / 2;
        let near_x = left + width / 4;
        let far_x = left + width * 3 / 4;
        let near_y = top + height / 4;
        let far_y = top + height * 3 / 4;
        match self {
            Self::Down => ((center_x, far_y), (center_x, near_y)),
            Self::Up => ((center_x, near_y), (center_x, far_y)),
            Self::Right => ((far_x, center_y), (near_x, center_y)),
            Self::Left => ((near_x, center_y), (far_x, center_y)),
        }
    }
}

/// Options for [`scroll_to_find`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScrollToFindOptions {
    pub max_swipes: usize,
    pub direction: ScrollDirection,
    pub duration_ms: u64,
    pub settle_ms: u64,
}

impl Default for ScrollToFindOptions {
    fn default() -> Self {
        Self {
            max_swipes: 5,
            direction: ScrollDirection::Down,
            duration_ms: 300,
            settle_ms: 200,
        }
    }
}

/// Outcome of [`scroll_to_find`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScrollToFindResult<Found> {
    pub found: Option<Found>,
    pub swipes: usize,
    /// True when the UI stopped changing before the element was found.
    pub reached_end: bool,
}

/// Driver used by [`scroll_to_find`]; every `find`/`snapshot` call must read
/// the current UI tree rather than reusing a cached tree from before the swipe.
pub trait ScrollToFindDriver {
    type Found;
    type Snapshot: PartialEq;

    fn find(&mut self) -> Result<Option<Self::Found>, String>;
    fn snapshot(&mut self) -> Result<Self::Snapshot, String>;
    fn scroll(
        &mut self,
        snapshot: &Self::Snapshot,
        direction: ScrollDirection,
    ) -> Result<(), String>;
}

/// Search the current tree, then repeatedly scroll and re-read until the node
/// appears, the UI stops changing, or `max_swipes` is reached.
pub fn scroll_to_find<D: ScrollToFindDriver>(
    driver: &mut D,
    options: &ScrollToFindOptions,
) -> Result<ScrollToFindResult<D::Found>, String> {
    let mut snapshot = driver.snapshot()?;
    if let Some(found) = driver.find()? {
        return Ok(ScrollToFindResult {
            found: Some(found),
            swipes: 0,
            reached_end: false,
        });
    }
    for swipes in 1..=options.max_swipes {
        driver.scroll(&snapshot, options.direction)?;
        if options.settle_ms > 0 {
            std::thread::sleep(std::time::Duration::from_millis(options.settle_ms));
        }
        let next = driver.snapshot()?;
        if let Some(found) = driver.find()? {
            return Ok(ScrollToFindResult {
                found: Some(found),
                swipes,
                reached_end: false,
            });
        }
        if next == snapshot {
            return Ok(ScrollToFindResult {
                found: None,
                swipes,
                reached_end: true,
            });
        }
        snapshot = next;
    }
    Ok(ScrollToFindResult {
        found: None,
        swipes: options.max_swipes,
        reached_end: false,
    })
}

/// Largest visible scrollable node's bounds, if any.
pub fn largest_scrollable_bounds(nodes: &[box_proto::BoxLensNode]) -> Option<Rect> {
    nodes
        .iter()
        .filter(|node| node.scrollable)
        .filter_map(|node| {
            let [left, top, right, bottom] = node.bounds;
            let rect = Rect {
                left: left.min(right),
                top: top.min(bottom),
                right: left.max(right),
                bottom: top.max(bottom),
            };
            (rect.right > rect.left && rect.bottom > rect.top).then_some(rect)
        })
        .max_by_key(|rect| i64::from(rect.right - rect.left) * i64::from(rect.bottom - rect.top))
}

/// Bounding rectangle covered by the current nodes, used when no node is
/// explicitly marked scrollable.
pub fn content_bounds(nodes: &[box_proto::BoxLensNode]) -> Option<Rect> {
    let mut right = 0i32;
    let mut bottom = 0i32;
    let mut found = false;
    for node in nodes {
        let [left, top, node_right, node_bottom] = node.bounds;
        let node_right = node_right.max(left);
        let node_bottom = node_bottom.max(top);
        if node_right > 0 && node_bottom > 0 {
            right = right.max(node_right);
            bottom = bottom.max(node_bottom);
            found = true;
        }
    }
    found.then_some(Rect {
        left: 0,
        top: 0,
        right,
        bottom,
    })
}
