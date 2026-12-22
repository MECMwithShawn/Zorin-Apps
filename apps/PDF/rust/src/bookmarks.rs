//! PDF outlines. Edit the existing objects so destinations, actions, styles and
//! vendor metadata survive ordinary title/hierarchy changes.
use crate::document::{Document, Operation};
use anyhow::{ensure, Context, Result};
use mupdf::pdf::{PdfDocument, PdfObject};
use std::collections::BTreeSet;

const MAX_NODES: usize = 10_000;
const MAX_DEPTH: usize = 64;

#[derive(Debug)]
pub struct Bookmark {
    pub title: String,
    pub page: Option<usize>,
    pub expanded: bool,
    pub children: Vec<Bookmark>,
}
pub enum BookmarkEdit {
    Add {
        after: Option<Vec<usize>>,
        title: String,
        page: usize,
    },
    Rename {
        path: Vec<usize>,
        title: String,
    },
    Delete(Vec<usize>),
    Move {
        path: Vec<usize>,
        down: bool,
    },
    Indent(Vec<usize>),
    Outdent(Vec<usize>),
}
struct Node {
    object: PdfObject,
    children: Vec<Node>,
    expanded: bool,
}
fn catalog(pdf: &PdfDocument) -> Result<PdfObject> {
    pdf.trailer()?
        .get_dict("Root")?
        .context("PDF catalog missing")
}
fn read_nodes(
    first: Option<PdfObject>,
    depth: usize,
    seen: &mut BTreeSet<i32>,
    count: &mut usize,
) -> Result<Vec<Node>> {
    ensure!(depth <= MAX_DEPTH, "Bookmark hierarchy is too deep");
    let mut next = first;
    let mut nodes = vec![];
    while let Some(object) = next.filter(|o| !o.is_null().unwrap_or(false)) {
        *count += 1;
        ensure!(*count <= MAX_NODES, "Too many bookmarks");
        ensure!(object.is_dict()?, "Invalid bookmark object");
        if object.is_indirect()? {
            ensure!(
                seen.insert(object.as_indirect()?),
                "Cyclic bookmark hierarchy"
            );
        }
        let expanded = object
            .get_dict("Count")?
            .map(|v| v.as_int())
            .transpose()?
            .unwrap_or(0)
            >= 0;
        let children = read_nodes(object.get_dict("First")?, depth + 1, seen, count)?;
        next = object.get_dict("Next")?;
        nodes.push(Node {
            object,
            children,
            expanded,
        });
    }
    Ok(nodes)
}
fn read(pdf: &PdfDocument) -> Result<Vec<Node>> {
    let first = catalog(pdf)?
        .get_dict("Outlines")?
        .map(|o| o.get_dict("First"))
        .transpose()?
        .flatten();
    read_nodes(first, 0, &mut BTreeSet::new(), &mut 0)
}
fn named_destination(pdf: &PdfDocument, name: &str) -> Result<Option<PdfObject>> {
    let root = catalog(pdf)?;
    if let Some(dest) = root
        .get_dict("Dests")?
        .map(|d| d.get_dict(name))
        .transpose()?
        .flatten()
    {
        return Ok(Some(dest));
    }
    let Some(tree) = root
        .get_dict("Names")?
        .map(|d| d.get_dict("Dests"))
        .transpose()?
        .flatten()
    else {
        return Ok(None);
    };
    let mut pending = vec![(tree, 0)];
    let mut seen = BTreeSet::new();
    let mut total = 0;
    while let Some((node, depth)) = pending.pop() {
        total += 1;
        ensure!(
            depth <= MAX_DEPTH && total <= MAX_NODES,
            "Destination tree is too large"
        );
        if node.is_indirect()? {
            ensure!(seen.insert(node.as_indirect()?), "Cyclic destination tree");
        }
        if let Some(names) = node.get_dict("Names")? {
            ensure!(
                names.is_array()? && names.len()? % 2 == 0 && names.len()? <= 20_000,
                "Invalid named destinations"
            );
            for i in (0..names.len()?).step_by(2) {
                if names
                    .get_array(i as i32)?
                    .context("Missing destination name")?
                    .as_string()?
                    == name
                {
                    return Ok(names.get_array(i as i32 + 1)?);
                }
            }
        }
        if let Some(kids) = node.get_dict("Kids")? {
            ensure!(
                kids.is_array()? && kids.len()? <= MAX_NODES,
                "Invalid destination tree"
            );
            for kid in kids.array_iter()? {
                pending.push((kid?, depth + 1));
            }
        }
    }
    Ok(None)
}
fn destination_page(pdf: &PdfDocument, item: &PdfObject) -> Result<Option<usize>> {
    let mut target = item.get_dict("Dest")?;
    if target.is_none() {
        if let Some(action) = item.get_dict("A")? {
            if action
                .get_dict("S")?
                .map(|s| s.as_name())
                .transpose()?
                .as_deref()
                == Some(b"GoTo")
            {
                target = action.get_dict("D")?;
            }
        }
    }
    let Some(mut target) = target else {
        return Ok(None);
    };
    if target.is_name()? || target.is_string()? {
        let name = if target.is_name()? {
            String::from_utf8(target.as_name()?)?
        } else {
            target.as_string()?
        };
        let Some(resolved) = named_destination(pdf, &name)? else {
            return Ok(None);
        };
        target = resolved;
    }
    if target.is_dict()? {
        target = target
            .get_dict("D")?
            .context("Named destination missing D")?;
    }
    if !target.is_array()? {
        return Ok(None);
    }
    let Some(page) = target.get_array(0)? else {
        return Ok(None);
    };
    let index = if page.is_int()? {
        page.as_int()?
    } else {
        pdf.lookup_page_number(&page)?
    };
    Ok((index >= 0 && index < pdf.page_count()?).then_some(index as usize))
}
fn present(pdf: &PdfDocument, nodes: &[Node]) -> Result<Vec<Bookmark>> {
    nodes
        .iter()
        .map(|node| {
            Ok(Bookmark {
                title: node
                    .object
                    .get_dict("Title")?
                    .map(|s| s.as_string())
                    .transpose()?
                    .unwrap_or_default(),
                // A malformed or external destination must not make the whole pane
                // unusable. Preserve it verbatim and simply disable internal navigation.
                page: destination_page(pdf, &node.object).ok().flatten(),
                expanded: node.expanded,
                children: present(pdf, &node.children)?,
            })
        })
        .collect()
}
fn siblings<'a>(nodes: &'a mut Vec<Node>, parent: &[usize]) -> Result<&'a mut Vec<Node>> {
    let mut list = nodes;
    for &index in parent {
        list = &mut list
            .get_mut(index)
            .context("Bookmark no longer exists")?
            .children;
    }
    Ok(list)
}
fn location(path: &[usize]) -> Result<(&[usize], usize)> {
    let (&last, parent) = path.split_last().context("Select a bookmark first")?;
    Ok((parent, last))
}
fn title(text: &str) -> Result<()> {
    ensure!(
        !text.trim().is_empty() && text.len() <= 4096 && !text.contains('\0'),
        "Bookmark titles must contain 1–4096 bytes and no NUL characters"
    );
    Ok(())
}
fn references(
    pdf: &mut PdfDocument,
    nodes: &mut [Node],
    depth: usize,
    total: &mut usize,
) -> Result<()> {
    ensure!(depth <= MAX_DEPTH, "Bookmark hierarchy is too deep");
    for node in nodes {
        *total += 1;
        ensure!(*total <= MAX_NODES, "Too many bookmarks");
        if !node.object.is_indirect()? {
            node.object = pdf.add_object(&node.object)?;
        }
        references(pdf, &mut node.children, depth + 1, total)?;
    }
    Ok(())
}
fn link(nodes: &mut [Node], parent: &mut PdfObject) -> Result<i32> {
    if nodes.is_empty() {
        parent.dict_delete("First")?;
        parent.dict_delete("Last")?;
        parent.dict_delete("Count")?;
        return Ok(0);
    }
    parent.dict_put("First", nodes.first().unwrap().object.try_clone()?)?;
    parent.dict_put("Last", nodes.last().unwrap().object.try_clone()?)?;
    let mut visible = 0;
    for i in 0..nodes.len() {
        let prev = i
            .checked_sub(1)
            .map(|j| nodes[j].object.try_clone())
            .transpose()?;
        let next = nodes.get(i + 1).map(|n| n.object.try_clone()).transpose()?;
        let node = &mut nodes[i];
        node.object.dict_put("Parent", parent.try_clone()?)?;
        for (key, value) in [("Prev", prev), ("Next", next)] {
            if let Some(value) = value {
                node.object.dict_put(key, value)?;
            } else {
                node.object.dict_delete(key)?;
            }
        }
        let children = link(&mut node.children, &mut node.object)?;
        if children > 0 {
            node.object.dict_put(
                "Count",
                PdfObject::new_int(if node.expanded { children } else { -children })?,
            )?;
        }
        visible += 1 + if node.expanded { children } else { 0 };
    }
    Ok(visible)
}
fn write(pdf: &mut PdfDocument, nodes: &mut [Node]) -> Result<()> {
    references(pdf, nodes, 0, &mut 0)?;
    let mut outline = match catalog(pdf)?.get_dict("Outlines")? {
        Some(object) if object.is_indirect()? => object,
        Some(object) => pdf.add_object(&object)?,
        None => {
            let mut object = pdf.new_dict()?;
            object.dict_put("Type", PdfObject::new_name("Outlines")?)?;
            pdf.add_object(&object)?
        }
    };
    let visible = link(nodes, &mut outline)?;
    outline.dict_put("Count", PdfObject::new_int(visible)?)?;
    catalog(pdf)?.dict_put("Outlines", outline)?;
    Ok(())
}
impl Document {
    pub fn bookmarks(&self) -> Result<Vec<Bookmark>> {
        present(&self.inner, &read(&self.inner)?)
    }
    /// Returns the new selection path. All mutations share permission checks,
    /// signed-document protection, atomic rollback and the document undo stack.
    pub fn edit_bookmark(&mut self, edit: BookmarkEdit) -> Result<Option<Vec<usize>>> {
        self.edit("Edit bookmarks", Operation::Assemble, |pdf| {
            let mut nodes = read(pdf)?;
            let selection = match edit {
                BookmarkEdit::Add {
                    after,
                    title: name,
                    page,
                } => {
                    title(&name)?;
                    ensure!(
                        page < pdf.page_count()? as usize,
                        "Bookmark page out of range"
                    );
                    let mut object = pdf.new_dict()?;
                    object.dict_put("Title", PdfObject::new_string(&name)?)?;
                    let mut dest = pdf.new_array()?;
                    dest.array_push(pdf.find_page(page as i32)?)?;
                    dest.array_push(PdfObject::new_name("Fit")?)?;
                    object.dict_put("Dest", dest)?;
                    let (parent, index) = match after.as_deref() {
                        Some(path) => {
                            let (parent, index) = location(path)?;
                            ensure!(
                                index < siblings(&mut nodes, parent)?.len(),
                                "Bookmark no longer exists"
                            );
                            (parent.to_vec(), index + 1)
                        }
                        None => (vec![], nodes.len()),
                    };
                    siblings(&mut nodes, &parent)?.insert(
                        index,
                        Node {
                            object,
                            expanded: true,
                            children: vec![],
                        },
                    );
                    let mut path = parent;
                    path.push(index);
                    Some(path)
                }
                BookmarkEdit::Rename { path, title: name } => {
                    title(&name)?;
                    let (parent, index) = location(&path)?;
                    siblings(&mut nodes, parent)?
                        .get_mut(index)
                        .context("Bookmark no longer exists")?
                        .object
                        .dict_put("Title", PdfObject::new_string(&name)?)?;
                    Some(path)
                }
                BookmarkEdit::Delete(path) => {
                    let (parent, index) = location(&path)?;
                    let list = siblings(&mut nodes, parent)?;
                    ensure!(index < list.len(), "Bookmark no longer exists");
                    list.remove(index);
                    None
                }
                BookmarkEdit::Move { path, down } => {
                    let (parent, index) = location(&path)?;
                    let list = siblings(&mut nodes, parent)?;
                    let target = if down {
                        index.checked_add(1)
                    } else {
                        index.checked_sub(1)
                    };
                    let target = target
                        .filter(|&i| i < list.len())
                        .context("Already at the end")?;
                    ensure!(index < list.len(), "Bookmark no longer exists");
                    list.swap(index, target);
                    let mut path = parent.to_vec();
                    path.push(target);
                    Some(path)
                }
                BookmarkEdit::Indent(path) => {
                    let (parent, index) = location(&path)?;
                    let list = siblings(&mut nodes, parent)?;
                    ensure!(
                        index > 0 && index < list.len(),
                        "No preceding bookmark to indent beneath"
                    );
                    let node = list.remove(index);
                    let previous = &mut list[index - 1];
                    let child = previous.children.len();
                    previous.children.push(node);
                    previous.expanded = true;
                    let mut path = parent.to_vec();
                    path.extend([index - 1, child]);
                    Some(path)
                }
                BookmarkEdit::Outdent(path) => {
                    let (parent, index) = location(&path)?;
                    let (grand, parent_index) = location(parent)?;
                    let list = siblings(&mut nodes, parent)?;
                    ensure!(index < list.len(), "Bookmark no longer exists");
                    let node = list.remove(index);
                    siblings(&mut nodes, grand)?.insert(parent_index + 1, node);
                    let mut path = grand.to_vec();
                    path.push(parent_index + 1);
                    Some(path)
                }
            };
            write(pdf, &mut nodes)?;
            Ok(selection)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::security::{SecurityMethod, SecuritySettings};
    use mupdf::pdf::Permission;
    use zeroize::Zeroizing;
    fn add(doc: &mut Document, name: &str, page: usize) -> Result<()> {
        doc.edit_bookmark(BookmarkEdit::Add {
            after: None,
            title: name.into(),
            page,
        })?;
        Ok(())
    }
    #[test]
    fn hierarchy_unicode_undo_and_save_reopen() -> Result<()> {
        let mut doc = Document::blank()?;
        doc.add_blank_page(200., 300.)?;
        add(&mut doc, "Introduction", 0)?;
        add(&mut doc, "Résumé — 文書", 1)?;
        assert_eq!(
            doc.edit_bookmark(BookmarkEdit::Indent(vec![1]))?,
            Some(vec![0, 0])
        );
        assert_eq!(doc.bookmarks()?[0].children[0].page, Some(1));
        doc.edit_bookmark(BookmarkEdit::Rename {
            path: vec![0, 0],
            title: "Child".into(),
        })?;
        doc.undo()?;
        assert_eq!(doc.bookmarks()?[0].children[0].title, "Résumé — 文書");
        doc.redo()?;
        doc.edit_bookmark(BookmarkEdit::Outdent(vec![0, 0]))?;
        doc.edit_bookmark(BookmarkEdit::Move {
            path: vec![1],
            down: false,
        })?;
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("outline.pdf");
        doc.save(&file)?;
        let mut reopened = Document::open(&file, None)?;
        assert_eq!(reopened.bookmarks()?[0].title, "Child");
        assert_eq!(reopened.bookmarks()?[0].page, Some(1));
        reopened.edit_bookmark(BookmarkEdit::Indent(vec![1]))?;
        reopened.edit_bookmark(BookmarkEdit::Delete(vec![0]))?;
        assert!(reopened.bookmarks()?.is_empty());
        reopened.undo()?;
        assert_eq!(reopened.bookmarks()?[0].children.len(), 1);
        Ok(())
    }
    #[test]
    fn existing_actions_styles_named_targets_and_collapsed_counts_survive() -> Result<()> {
        let mut doc = Document::blank()?;
        add(&mut doc, "Named", 0)?;
        add(&mut doc, "External", 0)?;
        doc.edit("Complex outline fixture", Operation::Assemble, |pdf| {
            let mut nodes = read(pdf)?;
            nodes[0]
                .object
                .dict_put("Dest", PdfObject::new_name("chapter")?)?;
            nodes[0].object.dict_put("F", PdfObject::new_int(3)?)?;
            let mut xyz = pdf.new_array()?;
            xyz.array_push(pdf.find_page(0)?)?;
            xyz.array_push(PdfObject::new_name("XYZ")?)?;
            for number in [25., 400., 1.5] {
                xyz.array_push(PdfObject::new_real(number)?)?;
            }
            let mut dests = pdf.new_dict()?;
            dests.dict_put("chapter", xyz)?;
            catalog(pdf)?.dict_put("Dests", dests)?;
            nodes[1].object.dict_delete("Dest")?;
            let mut action = pdf.new_dict()?;
            action.dict_put("S", PdfObject::new_name("URI")?)?;
            action.dict_put(
                "URI",
                PdfObject::new_string("https://example.org/unchanged")?,
            )?;
            nodes[1].object.dict_put("A", action)?;
            nodes[1]
                .object
                .dict_put("AxentraFixture", PdfObject::new_string("retain")?)?;
            Ok(())
        })?;
        assert_eq!(doc.bookmarks()?[0].page, Some(0));
        assert_eq!(doc.bookmarks()?[1].page, None);
        doc.edit_bookmark(BookmarkEdit::Rename {
            path: vec![0],
            title: "Renamed".into(),
        })?;
        doc.edit_bookmark(BookmarkEdit::Indent(vec![1]))?;
        doc.edit("Collapsed fixture", Operation::Assemble, |pdf| {
            let mut nodes = read(pdf)?;
            nodes[0].expanded = false;
            write(pdf, &mut nodes)
        })?;
        add(&mut doc, "Last", 0)?;
        let nodes = read(&doc.inner)?;
        assert_eq!(
            nodes[0].object.get_dict("Dest")?.unwrap().as_name()?,
            b"chapter"
        );
        assert_eq!(nodes[0].object.get_dict("F")?.unwrap().as_int()?, 3);
        assert_eq!(nodes[0].object.get_dict("Count")?.unwrap().as_int()?, -1);
        assert_eq!(
            nodes[0].children[0]
                .object
                .get_dict("AxentraFixture")?
                .unwrap()
                .as_string()?,
            "retain"
        );
        assert_eq!(
            nodes[0].children[0]
                .object
                .get_dict("A")?
                .unwrap()
                .get_dict("URI")?
                .unwrap()
                .as_string()?,
            "https://example.org/unchanged"
        );
        assert_eq!(
            catalog(&doc.inner)?
                .get_dict("Outlines")?
                .unwrap()
                .get_dict("Count")?
                .unwrap()
                .as_int()?,
            2
        );
        Ok(())
    }
    #[test]
    fn malformed_trees_and_restricted_edits_fail_without_changes() -> Result<()> {
        let mut doc = Document::blank()?;
        add(&mut doc, "One", 0)?;
        assert!(doc.edit_bookmark(BookmarkEdit::Indent(vec![0])).is_err());
        assert!(doc
            .edit_bookmark(BookmarkEdit::Rename {
                path: vec![99],
                title: "No".into()
            })
            .is_err());
        assert_eq!(doc.bookmarks()?.len(), 1);
        doc.edit("Cycle fixture", Operation::Assemble, |pdf| {
            let mut node = read(pdf)?.remove(0).object;
            node.dict_put("Next", node.try_clone()?)?;
            Ok(())
        })?;
        assert!(doc.bookmarks().is_err());
        assert!(add(&mut doc, "No", 0).is_err());
        doc.undo()?;
        doc.set_security(&SecuritySettings {
            method: SecurityMethod::Aes256,
            open_password: Zeroizing::new("reader".into()),
            permissions_password: Zeroizing::new("owner".into()),
            permissions: Permission::PRINT,
        })?;
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("restricted.pdf");
        doc.save(&file)?;
        let mut reader = Document::open(&file, Some("reader"))?;
        assert_eq!(reader.bookmarks()?.len(), 1);
        assert!(add(&mut reader, "No", 0).is_err());
        assert!(!reader.is_modified());
        Ok(())
    }
}
