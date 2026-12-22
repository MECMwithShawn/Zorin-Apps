use super::*;
use qt_core::q_event::Type;
use qt_core::{CheckState, DockWidgetArea, ItemFlag, Key, KeyboardModifier};
use qt_gui::QKeyEvent;

pub(super) struct LayerPane {
    pub dock: Ptr<QDockWidget>,
    list: Ptr<QListWidget>,
    ids: Vec<usize>,
}
pub(super) unsafe fn pane(state: &Shared) -> LayerPane {
    let window = state.borrow().window;
    let pages = state.borrow().pages;
    let dock = QDockWidget::from_q_string_q_widget(&qs("Layers"), window);
    dock.set_object_name(&qs("LayersPane"));
    dock.set_minimum_width(250);
    let list = QListWidget::new_1a(&dock);
    list.set_object_name(&qs("LayersList"));
    let updated = state.clone();
    let changed = SlotOfQListWidgetItem::new(&list, move |item| {
        if let Ok(mut ui) = updated.try_borrow_mut() {
            let result = (|| -> Result<()> {
                let pane = ui.layers.as_ref().context("Layer pane missing")?;
                let row = pane.list.row(item);
                let id = *pane
                    .ids
                    .get(row as usize)
                    .context("Layer no longer exists")?;
                let index = ui.current()?;
                ui.documents[index]
                    .doc
                    .set_layer_visible(id, item.check_state() == CheckState::Checked)?;
                Ok(())
            })();
            let refresh = ui.refresh();
            if let Err(error) = result.and(refresh) {
                report(window, &error);
            }
        }
    });
    list.item_changed().connect(&changed);
    dock.set_widget(&list);
    window.add_dock_widget_2a(DockWidgetArea::LeftDockWidgetArea, &dock);
    if let Ok(bookmarks) = window.find_child::<QDockWidget>("BookmarksPane") {
        window.tabify_dock_widget(bookmarks, &dock);
    }
    let visibility =
        qt_core::SlotOfBool::new(&dock, move |_| update_navigation_visibility(window, pages));
    dock.visibility_changed().connect(&visibility);
    dock.hide();
    LayerPane {
        dock: dock.as_ptr(),
        list: list.as_ptr(),
        ids: vec![],
    }
}
impl Desktop {
    pub(super) unsafe fn refresh_layers(&mut self) -> Result<()> {
        let entries = self
            .current()
            .ok()
            .map(|i| self.documents[i].doc.layers())
            .transpose();
        let Some(pane) = self.layers.as_mut() else {
            return Ok(());
        };
        let selected = pane.list.current_row();
        pane.list.block_signals(true);
        pane.list.clear();
        pane.ids.clear();
        let empty = match entries {
            Ok(Some(entries)) if !entries.is_empty() => {
                for entry in entries {
                    let item = QListWidgetItem::from_q_string(&qs(format!(
                        "{}{}",
                        "    ".repeat(entry.depth),
                        entry.name
                    )));
                    let mut flags =
                        ItemFlag::ItemIsSelectable.to_int() | ItemFlag::ItemIsEnabled.to_int();
                    if entry.selectable {
                        flags |= ItemFlag::ItemIsUserCheckable.to_int();
                    }
                    if entry.locked {
                        flags &= !ItemFlag::ItemIsEnabled.to_int();
                    }
                    item.set_flags(flags.into());
                    if entry.selectable {
                        item.set_check_state(if entry.selected {
                            CheckState::Checked
                        } else {
                            CheckState::Unchecked
                        });
                    }
                    pane.ids.push(entry.index);
                    pane.list.add_item_q_list_widget_item(item.into_ptr());
                }
                if selected >= 0 && selected < pane.list.count() {
                    pane.list.set_current_row_1a(selected);
                }
                None
            }
            Err(error) => Some(format!("Layers could not be read: {error}")),
            _ => Some("This document has no layers".into()),
        };
        if let Some(message) = empty {
            let item = QListWidgetItem::from_q_string(&qs(message));
            item.set_flags(ItemFlag::NoItemFlags.into());
            pane.list.add_item_q_list_widget_item(item.into_ptr());
        }
        pane.list.block_signals(false);
        Ok(())
    }
}
pub(super) unsafe fn smoke(
    state: &Shared,
    output: &Path,
    actions: &BTreeMap<&str, Ptr<QAction>>,
) -> Result<()> {
    use anyhow::ensure;
    let fixture = output.join("layers.pdf");
    axentra_pdf::layers::layer_fixture()?.save(&fixture)?;
    {
        let mut ui = state.borrow_mut();
        ui.add_document(Document::open(&fixture, None)?)?;
    }
    actions["layers"].trigger();
    QCoreApplication::process_events_0a();
    let index = state.borrow().current()?;
    let list = state.borrow().layers.as_ref().unwrap().list;
    let before = state.borrow().documents[index].doc.render_page(0, 1.)?;
    ensure!(
        list.count() == 2 && !list.item(1).flags().test_flag(ItemFlag::ItemIsEnabled),
        "Locked layer was not disabled"
    );
    list.set_current_row_1a(0);
    let key = QKeyEvent::from_type_int_q_flags_keyboard_modifier(
        Type::KeyPress,
        Key::KeySpace.to_int(),
        KeyboardModifier::NoModifier.to_int().into(),
    );
    QCoreApplication::send_event(list, &key);
    {
        let ui = state.borrow();
        ensure!(
            !ui.documents[index].doc.layers()?[0].selected,
            "Layer checkbox did not toggle"
        );
        ensure!(
            ui.documents[index].doc.render_page(0, 1.)? != before,
            "Layer render did not change"
        );
        ensure!(
            !ui.documents[index].doc.is_modified(),
            "Viewing layers dirtied the PDF"
        );
        ui.window
            .grab_0a()
            .save_q_string(&qs(output.join("layers-window.png").to_string_lossy()));
    }
    QCoreApplication::send_event(list, &key);
    ensure!(
        state.borrow().documents[index].doc.render_page(0, 1.)? == before,
        "Restoring layer did not restore rendering"
    );
    actions["new"].trigger();
    ensure!(
        list.count() == 1 && list.item(0).text().to_std_string() == "This document has no layers",
        "Empty layer pane did not reset"
    );
    atomic_write(
        &output.join("layers-native.json"),
        &serde_json::to_vec_pretty(&serde_json::json!({
            "ok": true, "checks": 6,
            "workflows": ["pane", "locked layer", "native checkbox", "render changes", "no saved-file edit", "empty document"]
        }))?,
    )?;
    Ok(())
}
