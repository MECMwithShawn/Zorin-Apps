//! PDF outline (bookmarks) from `LayoutDoc::headings` (Word's "Create bookmarks using
//! headings").

use std::ops::Range;

use aw_layout::HeadingEntry;
use krilla::destination::XyzDestination;
use krilla::geom::Point;
use krilla::outline::{Outline, OutlineNode};

use crate::meta::clean_text;

/// Bookmark titles are cut to this many chars.
const MAX_TITLE_CHARS: usize = 512;
/// Deepest outline level used (Heading 9 = 8).
const MAX_LEVEL: u8 = 8;
/// Destinations are clamped to the largest page height written (points).
const MAX_Y: f32 = 14_400.0;

/// A bookmark before conversion to krilla (plain data, testable).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Node {
    pub title: String,
    pub level: u8,
    /// 0-based index of the exported page.
    pub page: usize,
    pub y: f32,
    pub children: Vec<Node>,
}

/// The bookmark tree of the headings on exported pages (`exported` holds absolute layout
/// page indices). A heading becomes a child of the closest preceding heading with a
/// smaller level, so skipped levels (Heading 1 then Heading 3) nest as Word does.
/// Headings on pages outside the range and headings without text are left out.
pub(crate) fn tree(headings: &[HeadingEntry], exported: &Range<usize>) -> Vec<Node> {
    let mut roots = Vec::new();
    for h in headings {
        if !exported.contains(&h.page) {
            continue;
        }
        let title = clean_text(&h.text, MAX_TITLE_CHARS);
        if title.is_empty() {
            continue;
        }
        insert(
            &mut roots,
            Node {
                title,
                level: h.level.min(MAX_LEVEL),
                page: h.page - exported.start,
                y: if h.y.is_finite() {
                    h.y.clamp(0.0, MAX_Y)
                } else {
                    0.0
                },
                children: Vec::new(),
            },
        );
    }
    roots
}

fn insert(siblings: &mut Vec<Node>, node: Node) {
    match siblings.last_mut() {
        Some(last) if last.level < node.level => insert(&mut last.children, node),
        _ => siblings.push(node),
    }
}

/// The krilla outline, or `None` when there are no bookmarks.
pub(crate) fn outline(nodes: &[Node]) -> Option<Outline> {
    if nodes.is_empty() {
        return None;
    }
    let mut outline = Outline::new();
    for node in nodes {
        outline.push_child(convert(node));
    }
    Some(outline)
}

fn convert(node: &Node) -> OutlineNode {
    let mut out = OutlineNode::new(
        node.title.clone(),
        XyzDestination::new(node.page, Point::from_xy(0.0, node.y)),
    );
    for child in &node.children {
        out.push_child(convert(child));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use aw_model::BlockPath;

    fn h(level: u8, text: &str, page: usize) -> HeadingEntry {
        HeadingEntry {
            level,
            text: text.into(),
            page,
            y: 72.0,
            path: BlockPath::default(),
        }
    }

    fn shape(nodes: &[Node]) -> String {
        nodes
            .iter()
            .map(|n| {
                if n.children.is_empty() {
                    n.title.clone()
                } else {
                    format!("{}({})", n.title, shape(&n.children))
                }
            })
            .collect::<Vec<_>>()
            .join(",")
    }

    #[test]
    fn nests_by_level() {
        let headings = [
            h(0, "A", 0),
            h(1, "A.1", 0),
            h(2, "A.1.a", 1),
            h(1, "A.2", 1),
            h(0, "B", 2),
            h(2, "B..x", 2), // skipped level: still a child of B
            h(1, "B.1", 2),
        ];
        let nodes = tree(&headings, &(0..3));
        assert_eq!(shape(&nodes), "A(A.1(A.1.a),A.2),B(B..x,B.1)");
        assert!(outline(&nodes).is_some());
    }

    #[test]
    fn page_range_and_empty_titles() {
        let headings = [
            h(0, "Intro", 0),
            h(1, "Detail", 1),
            h(1, " \t ", 1),
            h(0, "Later", 3),
            h(250, "Deep", 2),
        ];
        let nodes = tree(&headings, &(1..3));
        assert_eq!(shape(&nodes), "Detail(Deep)");
        assert_eq!(
            nodes[0].page, 0,
            "pages are renumbered from the range start"
        );
        assert_eq!(nodes[0].children[0].level, MAX_LEVEL);
        assert!(tree(&headings, &(5..9)).is_empty());
        assert!(outline(&[]).is_none());
    }

    #[test]
    fn destinations_stay_on_the_page() {
        let mut headings = [h(0, "a", 0), h(0, "b", 0), h(0, "c", 0)];
        headings[0].y = 1.0e30;
        headings[1].y = f32::NEG_INFINITY;
        headings[2].y = -5.0;
        let ys: Vec<f32> = tree(&headings, &(0..1)).iter().map(|n| n.y).collect();
        assert_eq!(ys, vec![MAX_Y, 0.0, 0.0]);
    }

    #[test]
    fn deep_nesting_is_bounded() {
        let headings: Vec<_> = (0..1000).map(|i| h((i % 9) as u8, "x", 0)).collect();
        let nodes = tree(&headings, &(0..1));
        fn depth(n: &[Node]) -> usize {
            n.iter().map(|c| 1 + depth(&c.children)).max().unwrap_or(0)
        }
        assert_eq!(depth(&nodes), 9);
    }
}
