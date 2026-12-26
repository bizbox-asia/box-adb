//! Robust UI flow primitives: retry/re-read, scroll-to-find and branching.

use box_proto::BoxLensNode;
use box_ui::Rect;
use box_ui::flow::{
    ScrollDirection, ScrollToFindDriver, ScrollToFindOptions, content_bounds,
    largest_scrollable_bounds, scroll_to_find,
};

fn rect(left: i32, top: i32, right: i32, bottom: i32) -> Rect {
    Rect {
        left,
        top,
        right,
        bottom,
    }
}

#[test]
fn scroll_direction_parses_and_computes_swipes_inside_bounds() {
    assert_eq!(
        ScrollDirection::parse("down").unwrap(),
        ScrollDirection::Down
    );
    assert_eq!(ScrollDirection::parse("UP").unwrap(), ScrollDirection::Up);
    assert_eq!(
        ScrollDirection::parse("left").unwrap(),
        ScrollDirection::Left
    );
    assert_eq!(
        ScrollDirection::parse("right").unwrap(),
        ScrollDirection::Right
    );
    assert!(ScrollDirection::parse("sideways").is_err());

    let bounds = rect(0, 100, 1000, 2100);
    assert_eq!(
        ScrollDirection::Down.swipe(bounds),
        ((500, 1600), (500, 600))
    );
    assert_eq!(ScrollDirection::Up.swipe(bounds), ((500, 600), (500, 1600)));
    assert_eq!(
        ScrollDirection::Right.swipe(bounds),
        ((750, 1100), (250, 1100))
    );
    assert_eq!(
        ScrollDirection::Left.swipe(bounds),
        ((250, 1100), (750, 1100))
    );
    for direction in [
        ScrollDirection::Down,
        ScrollDirection::Up,
        ScrollDirection::Left,
        ScrollDirection::Right,
    ] {
        let ((x1, y1), (x2, y2)) = direction.swipe(bounds);
        for (x, y) in [(x1, y1), (x2, y2)] {
            assert!((bounds.left..=bounds.right).contains(&x));
            assert!((bounds.top..=bounds.bottom).contains(&y));
        }
    }
}

#[test]
fn largest_scrollable_bounds_prefers_the_biggest_scrollable_region() {
    let node = |scrollable: bool, bounds: [i32; 4]| BoxLensNode {
        scrollable,
        bounds,
        visible: true,
        ..BoxLensNode::default()
    };
    let nodes = vec![
        node(false, [0, 0, 1080, 2400]),
        node(true, [0, 100, 1080, 300]),
        node(true, [0, 300, 1080, 2300]),
        node(true, [0, 0, 0, 0]),
    ];
    assert_eq!(
        largest_scrollable_bounds(&nodes),
        Some(rect(0, 300, 1080, 2300))
    );
    assert_eq!(
        largest_scrollable_bounds(&[node(false, [0, 0, 1080, 2400])]),
        None
    );
}

#[test]
fn content_bounds_falls_back_to_the_largest_node_extents() {
    let nodes = vec![
        BoxLensNode {
            bounds: [10, 20, 500, 700],
            ..BoxLensNode::default()
        },
        BoxLensNode {
            bounds: [0, 100, 1080, 1600],
            ..BoxLensNode::default()
        },
    ];
    assert_eq!(content_bounds(&nodes), Some(rect(0, 0, 1080, 1600)));
    assert_eq!(content_bounds(&[]), None);
}

struct MockDriver {
    trees: Vec<Vec<&'static str>>,
    index: usize,
    find_calls: usize,
    snapshot_calls: usize,
    scrolls: Vec<ScrollDirection>,
}

impl ScrollToFindDriver for MockDriver {
    type Found = &'static str;
    type Snapshot = Vec<&'static str>;

    fn find(&mut self) -> Result<Option<Self::Found>, String> {
        self.find_calls += 1;
        Ok(self
            .trees
            .get(self.index)
            .and_then(|tree| tree.iter().copied().find(|node| *node == "target")))
    }

    fn snapshot(&mut self) -> Result<Self::Snapshot, String> {
        self.snapshot_calls += 1;
        Ok(self.trees.get(self.index).cloned().unwrap_or_default())
    }

    fn scroll(
        &mut self,
        _snapshot: &Self::Snapshot,
        direction: ScrollDirection,
    ) -> Result<(), String> {
        self.scrolls.push(direction);
        self.index += 1;
        Ok(())
    }
}

#[test]
fn scroll_to_find_re_reads_the_tree_until_the_off_screen_node_appears() {
    let mut driver = MockDriver {
        trees: vec![
            vec!["post-1", "post-2"],
            vec!["post-3", "post-4"],
            vec!["post-5", "target"],
        ],
        index: 0,
        find_calls: 0,
        snapshot_calls: 0,
        scrolls: Vec::new(),
    };
    let options = ScrollToFindOptions {
        max_swipes: 5,
        direction: ScrollDirection::Down,
        settle_ms: 0,
        ..ScrollToFindOptions::default()
    };
    let result = scroll_to_find(&mut driver, &options).unwrap();
    assert_eq!(result.found, Some("target"));
    assert_eq!(result.swipes, 2);
    assert!(!result.reached_end);
    assert_eq!(
        driver.scrolls,
        vec![ScrollDirection::Down, ScrollDirection::Down]
    );
    assert_eq!(
        driver.find_calls, 3,
        "find must be re-read after every swipe"
    );
    assert_eq!(driver.snapshot_calls, 3);
}

#[test]
fn scroll_to_find_stops_when_the_tree_stops_changing() {
    let mut driver = MockDriver {
        trees: vec![vec!["post-1"], vec!["post-1"]],
        index: 0,
        find_calls: 0,
        snapshot_calls: 0,
        scrolls: Vec::new(),
    };
    let options = ScrollToFindOptions {
        max_swipes: 5,
        direction: ScrollDirection::Up,
        settle_ms: 0,
        ..ScrollToFindOptions::default()
    };
    let result = scroll_to_find(&mut driver, &options).unwrap();
    assert_eq!(result.found, None);
    assert_eq!(result.swipes, 1);
    assert!(result.reached_end);
    assert_eq!(driver.scrolls, vec![ScrollDirection::Up]);
    assert_eq!(driver.find_calls, 2);
}

#[test]
fn scroll_to_find_respects_max_swipes() {
    let mut driver = MockDriver {
        trees: vec![vec!["a"], vec!["b"], vec!["c"], vec!["d"]],
        index: 0,
        find_calls: 0,
        snapshot_calls: 0,
        scrolls: Vec::new(),
    };
    let options = ScrollToFindOptions {
        max_swipes: 2,
        direction: ScrollDirection::Right,
        settle_ms: 0,
        ..ScrollToFindOptions::default()
    };
    let result = scroll_to_find(&mut driver, &options).unwrap();
    assert_eq!(result.found, None);
    assert_eq!(result.swipes, 2);
    assert!(!result.reached_end);
    assert_eq!(driver.scrolls.len(), 2);
    assert_eq!(driver.find_calls, 3);

    let mut empty = MockDriver {
        trees: vec![vec!["a"]],
        index: 0,
        find_calls: 0,
        snapshot_calls: 0,
        scrolls: Vec::new(),
    };
    let no_swipes = ScrollToFindOptions {
        max_swipes: 0,
        ..ScrollToFindOptions::default()
    };
    let result = scroll_to_find(&mut empty, &no_swipes).unwrap();
    assert_eq!(result.found, None);
    assert_eq!(result.swipes, 0);
    assert!(empty.scrolls.is_empty());
    assert_eq!(empty.find_calls, 1);
}
