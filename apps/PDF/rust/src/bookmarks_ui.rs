use super::*;
use axentra_pdf::{
    bookmarks::{Bookmark, BookmarkEdit},
    document::Operation,
};
use qt_core::q_event::Type;
use qt_core::{DockWidgetArea, ItemFlag, Key, KeyboardModifier};
use qt_gui::QKeyEvent;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum BookmarkCommand {
    Show,
    Add,
    Rename,
    Delete,
    Indent,
    Outdent,
    Up,
    Down,
}
pub(super) struct BookmarkPane {
    dock: Ptr<QDockWidget>,
    tree: Ptr<QTreeWidget>,
    entries: Vec<(Ptr<QTreeWidgetItem>, Vec<usize>, Option<usize>)>,
    selection: Option<Vec<usize>>,
    /// Folders the user opened or closed, by path, for the document shown
    /// (`shown`), so a refresh keeps them instead of resetting to the PDF's
    /// stored state.
    expanded: std::collections::HashMap<Vec<usize>, bool>,
    shown: usize,
}
pub(super) fn actions() -> Vec<(&'static str, BookmarkCommand, &'static str, &'static str)> {
    use BookmarkCommand::*;
    vec![
        ("bookmarks", Show, "Bookmarks", "bookmark"),
        (
            "bookmark-add",
            Add,
            "Add bookmark for the current page",
            "bookmark",
        ),
        ("bookmark-rename", Rename, "Rename", "textbox"),
        ("bookmark-delete", Delete, "Delete", "trash"),
        ("bookmark-outdent", Outdent, "Outdent", "prev"),
        ("bookmark-indent", Indent, "Indent", "next"),
        ("bookmark-down", Down, "Move down", "chevron-down"),
        ("bookmark-up", Up, "Move up", "export"),
    ]
}
pub(super) fn enabled(doc: &Document, command: BookmarkCommand) -> bool {
    command == BookmarkCommand::Show || (!doc.has_signature() && doc.allows(Operation::Assemble))
}
pub(super) unsafe fn pane(state: &Shared, actions: &BTreeMap<&str, Ptr<QAction>>) -> BookmarkPane {
    let window = state.borrow().window;
    let pages = state.borrow().pages;
    let dock = QDockWidget::from_q_string_q_widget(&qs("Bookmarks"), window);
    dock.set_object_name(&qs("BookmarksPane"));
    dock.set_minimum_width(250);
    let body = QWidget::new_1a(&dock);
    let column = QVBoxLayout::new_1a(&body);
    column.set_contents_margins_4a(0, 0, 0, 0);
    let bar = QWidget::new_1a(&body);
    let row = QHBoxLayout::new_1a(&bar);
    row.set_contents_margins_4a(0, 0, 0, 0);
    row.set_spacing(0);
    for id in [
        "bookmark-add",
        "bookmark-rename",
        "bookmark-delete",
        "bookmark-outdent",
        "bookmark-indent",
        "bookmark-down",
        "bookmark-up",
    ] {
        let control = button(bar.as_ptr(), actions[id], false);
        control.set_tool_button_style(ToolButtonStyle::ToolButtonIconOnly);
        control.set_tool_tip(&actions[id].text());
        control.set_fixed_width(28);
        row.add_widget(&control);
    }
    column.add_widget(&bar);
    let tree = QTreeWidget::new_1a(&body);
    tree.set_object_name(&qs("BookmarksTree"));
    tree.set_header_hidden(true);
    tree.set_column_count(1);
    tree.set_edit_triggers(q_abstract_item_view::EditTrigger::EditKeyPressed.into());
    column.add_widget(&tree);
    let selected = state.clone();
    let clicked = SlotOfQTreeWidgetItemInt::new(&tree, move |item, _| {
        if let Ok(mut ui) = selected.try_borrow_mut() {
            let result = (|| -> Result<()> {
                let pane = ui.bookmarks.as_ref().context("Bookmark pane missing")?;
                let entry = pane
                    .entries
                    .iter()
                    .find(|e| e.0.as_raw_ptr() == item.as_raw_ptr())
                    .map(|e| (e.1.clone(), e.2));
                if let Some((path, page)) = entry {
                    ui.bookmarks.as_mut().unwrap().selection = Some(path);
                    if let Some(page) = page {
                        let index = ui.current()?;
                        ui.documents[index].page = page;
                        ui.refresh()?;
                    }
                }
                Ok(())
            })();
            if let Err(error) = result {
                report(window, &error);
            }
        }
    });
    tree.item_clicked().connect(&clicked);
    tree.item_activated().connect(&clicked);
    let edited = state.clone();
    let changed = SlotOfQTreeWidgetItemInt::new(&tree, move |item, _| {
        if let Ok(mut ui) = edited.try_borrow_mut() {
            let result = (|| -> Result<()> {
                let pane = ui.bookmarks.as_ref().context("Bookmark pane missing")?;
                let path = pane
                    .entries
                    .iter()
                    .find(|e| e.0.as_raw_ptr() == item.as_raw_ptr())
                    .map(|e| e.1.clone())
                    .context("Bookmark no longer exists")?;
                let index = ui.current()?;
                ui.documents[index]
                    .doc
                    .edit_bookmark(BookmarkEdit::Rename {
                        path: path.clone(),
                        title: item.text(0).to_std_string(),
                    })?;
                ui.bookmarks.as_mut().unwrap().selection = Some(path);
                Ok(())
            })();
            // Rebuild even after an error to restore the authoritative title.
            let refresh = ui.refresh();
            if let Err(error) = result.and(refresh) {
                report(window, &error);
            }
        }
    });
    tree.item_changed().connect(&changed);
    dock.set_widget(&body);
    window.add_dock_widget_2a(DockWidgetArea::LeftDockWidgetArea, &dock);
    if let Ok(attachments) = window.find_child::<QDockWidget>("AttachmentsPane") {
        window.tabify_dock_widget(attachments, &dock);
    }
    let visibility =
        qt_core::SlotOfBool::new(&dock, move |_| update_navigation_visibility(window, pages));
    dock.visibility_changed().connect(&visibility);
    dock.hide();
    BookmarkPane {
        dock: dock.as_ptr(),
        tree: tree.as_ptr(),
        entries: vec![],
        selection: None,
        expanded: Default::default(),
        shown: 0,
    }
}
unsafe fn populate(
    pane: &mut BookmarkPane,
    nodes: &[Bookmark],
    parent: Ptr<QTreeWidgetItem>,
    path: &[usize],
    editable: bool,
) {
    for (index, node) in nodes.iter().enumerate() {
        let item = if parent.is_null() {
            QTreeWidgetItem::from_q_tree_widget(pane.tree).into_ptr()
        } else {
            QTreeWidgetItem::from_q_tree_widget_item(parent).into_ptr()
        };
        item.set_text(0, &qs(&node.title));
        if editable {
            item.set_flags(item.flags() | ItemFlag::ItemIsEditable);
        }
        let mut path = path.to_vec();
        path.push(index);
        pane.entries.push((item, path.clone(), node.page));
        populate(pane, &node.children, item, &path, editable);
        item.set_expanded(pane.expanded.get(&path).copied().unwrap_or(node.expanded));
        if pane.selection.as_deref() == Some(&path) {
            pane.tree.set_current_item_1a(item);
        }
    }
}
impl Desktop {
    pub(super) unsafe fn refresh_bookmarks(&mut self) -> Result<()> {
        let data = self.current().ok().map(|i| {
            let doc = &self.documents[i].doc;
            (doc.bookmarks(), enabled(doc, BookmarkCommand::Add))
        });
        let shown = self
            .current()
            .ok()
            .map_or(0, |i| self.documents[i].container.as_raw_ptr() as usize);
        let Some(pane) = self.bookmarks.as_mut() else {
            return Ok(());
        };
        pane.tree.block_signals(true);
        if pane.shown == shown {
            for (item, path, _) in &pane.entries {
                if item.child_count() > 0 {
                    pane.expanded.insert(path.clone(), item.is_expanded());
                }
            }
        } else {
            pane.expanded.clear();
            pane.shown = shown;
        }
        // Preserve current selection before replacing the QTreeWidgetItems.
        let selected = pane.tree.current_item();
        if let Some(entry) = pane
            .entries
            .iter()
            .find(|e| e.0.as_raw_ptr() == selected.as_raw_ptr())
        {
            if pane.selection.is_none() {
                pane.selection = Some(entry.1.clone());
            }
        }
        pane.tree.clear();
        pane.entries.clear();
        let result = match data {
            Some((Ok(nodes), editable)) => {
                populate(pane, &nodes, Ptr::null(), &[], editable);
                Ok(())
            }
            Some((Err(error), _)) => {
                // A damaged outline must not prevent rendering its document.
                let item = QTreeWidgetItem::from_q_tree_widget(pane.tree).into_ptr();
                item.set_text(0, &qs("Bookmarks could not be read"));
                item.set_tool_tip(0, &qs(format!("{error:#}")));
                Ok(())
            }
            None => {
                pane.selection = None;
                Ok(())
            }
        };
        pane.tree.block_signals(false);
        result
    }
    pub(super) unsafe fn dispatch_bookmark(&mut self, command: BookmarkCommand) -> Result<()> {
        use BookmarkCommand::*;
        let index = self.current()?;
        let pane = self.bookmarks.as_mut().context("Bookmark pane missing")?;
        if command == Show {
            pane.dock.show();
            pane.dock.raise();
            return Ok(());
        }
        let current = pane.tree.current_item();
        let path = pane
            .entries
            .iter()
            .find(|e| e.0.as_raw_ptr() == current.as_raw_ptr())
            .map(|e| e.1.clone());
        if command == Rename {
            if path.is_some() {
                pane.tree.edit_item_1a(current);
            }
            return Ok(());
        }
        let edit = if command == Add {
            BookmarkEdit::Add {
                after: path,
                title: format!("Page {}", self.documents[index].page + 1),
                page: self.documents[index].page,
            }
        } else {
            let Some(path) = path else { return Ok(()) };
            match command {
                Delete => BookmarkEdit::Delete(path),
                Indent => {
                    if path.last() == Some(&0) {
                        return Ok(());
                    }
                    BookmarkEdit::Indent(path)
                }
                Outdent => {
                    if path.len() == 1 {
                        return Ok(());
                    }
                    BookmarkEdit::Outdent(path)
                }
                Up | Down => {
                    let parent = current.parent();
                    let count = if parent.is_null() {
                        pane.tree.top_level_item_count()
                    } else {
                        parent.child_count()
                    };
                    let position = *path.last().unwrap();
                    if (command == Up && position == 0)
                        || (command == Down && position + 1 == count as usize)
                    {
                        return Ok(());
                    }
                    BookmarkEdit::Move {
                        path,
                        down: command == Down,
                    }
                }
                _ => unreachable!(),
            }
        };
        pane.selection = self.documents[index].doc.edit_bookmark(edit)?;
        pane.dock.show();
        pane.dock.raise();
        self.refresh()
    }
}
pub(super) unsafe fn smoke(
    state: &Shared,
    output: &Path,
    actions: &BTreeMap<&str, Ptr<QAction>>,
) -> Result<()> {
    use anyhow::ensure;
    actions["new"].trigger();
    let index = state.borrow().current()?;
    {
        let mut ui = state.borrow_mut();
        ui.documents[index].doc.add_blank_page(300., 400.)?;
        ui.refresh()?;
    }
    actions["bookmarks"].trigger();
    actions["bookmark-add"].trigger();
    actions["next"].trigger();
    actions["bookmark-add"].trigger();
    actions["bookmark-indent"].trigger();
    {
        let ui = state.borrow();
        ensure!(
            ui.documents[index].doc.bookmarks()?[0].children[0].page == Some(1),
            "Bookmark indent failed"
        );
        ensure!(
            ui.bookmarks.as_ref().unwrap().dock.is_visible(),
            "Bookmark pane hidden"
        );
    }
    {
        // A folder the user opened or closed keeps that state across refreshes.
        let tree = state.borrow().bookmarks.as_ref().unwrap().tree;
        let wanted = !tree.top_level_item(0).is_expanded();
        tree.top_level_item(0).set_expanded(wanted);
        state.borrow_mut().refresh()?;
        ensure!(
            tree.top_level_item(0).is_expanded() == wanted,
            "Bookmark folder expansion was reset by a refresh"
        );
        tree.top_level_item(0).set_expanded(true);
        state.borrow_mut().refresh()?;
    }
    // Exercise the real inline editor with keyboard events outside the model.
    actions["bookmark-rename"].trigger();
    QCoreApplication::process_events_0a();
    let tree = state.borrow().bookmarks.as_ref().unwrap().tree;
    let editor = tree
        .item_widget(tree.current_item(), 0)
        .dynamic_cast::<QLineEdit>();
    ensure!(
        !editor.is_null() && editor.is_visible(),
        "Bookmark rename editor is not visible"
    );
    editor.set_text(&qs("Résumé — 文書"));
    let event = QKeyEvent::from_type_int_q_flags_keyboard_modifier(
        Type::KeyPress,
        Key::KeyReturn.to_int(),
        KeyboardModifier::NoModifier.to_int().into(),
    );
    QCoreApplication::send_event(editor, &event);
    for _ in 0..10 {
        QCoreApplication::process_events_0a();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    ensure!(
        state.borrow().documents[index].doc.bookmarks()?[0].children[0].title == "Résumé — 文書",
        "Inline rename failed"
    );
    actions["bookmark-outdent"].trigger();
    actions["bookmark-up"].trigger();
    actions["bookmark-down"].trigger();
    actions["bookmark-delete"].trigger();
    actions["undo"].trigger();
    {
        let ui = state.borrow();
        let nodes = ui.documents[index].doc.bookmarks()?;
        ensure!(
            nodes.len() == 2 && nodes[1].title == "Résumé — 文書",
            "Bookmark order/undo failed"
        );
    }
    actions["previous"].trigger();
    let tree = state.borrow().bookmarks.as_ref().unwrap().tree;
    let item = tree.top_level_item(1);
    tree.set_current_item_1a(item);
    let event = QKeyEvent::from_type_int_q_flags_keyboard_modifier(
        Type::KeyPress,
        Key::KeyReturn.to_int(),
        KeyboardModifier::NoModifier.to_int().into(),
    );
    QCoreApplication::send_event(tree, &event);
    for _ in 0..10 {
        QCoreApplication::process_events_0a();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    ensure!(
        state.borrow().documents[index].page == 1,
        "Bookmark activation did not navigate"
    );
    {
        let mut ui = state.borrow_mut();
        ui.documents[index]
            .doc
            .save(&output.join("bookmarks.pdf"))?;
        ui.refresh()?;
        ui.window
            .grab_0a()
            .save_q_string(&qs(output.join("bookmarks-window.png").to_string_lossy()));
    }
    let reopened = Document::open(&output.join("bookmarks.pdf"), None)?;
    ensure!(
        reopened.bookmarks()?[1].title == "Résumé — 文書",
        "Saved bookmarks changed"
    );
    atomic_write(
        &output.join("bookmarks-native.json"),
        &serde_json::to_vec_pretty(&serde_json::json!({
            "ok": true, "checks": 10, "workflows": ["pane", "add current page", "indent", "expansion kept on refresh", "inline Unicode rename",
                "outdent", "move up/down", "delete/undo", "activate page", "save/reopen"]
        }))?,
    )?;
    Ok(())
}
