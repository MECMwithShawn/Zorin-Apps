//! Visibility is a viewing preference, matching the original Layers pane.
//! It does not modify the file's default layer state or enter edit history.
use crate::document::Document;
use anyhow::Result;
pub use mupdf::pdf::document::LayerUiEntry;
impl Document {
    pub fn layers(&self) -> Result<Vec<LayerUiEntry>> {
        Ok(self.inner.layer_ui_entries()?)
    }
    pub fn set_layer_visible(&mut self, index: usize, visible: bool) -> Result<()> {
        Ok(self.inner.set_layer_ui_visible(index, visible)?)
    }
}

/// Disposable fixture shared by model and native acceptance tests.
#[doc(hidden)]
pub fn layer_fixture() -> Result<Document> {
    use crate::document::Operation;
    use mupdf::{pdf::PdfObject, Buffer};
    let mut doc = Document::blank()?;
    doc.edit("Layer fixture", Operation::Modify, |pdf| {
        let a = pdf.add_optional_content_group("Red rectangle")?;
        let b = pdf.add_optional_content_group("Locked blue rectangle")?;
        let a = pdf.new_indirect(a.xref(), 0)?;
        let b = pdf.new_indirect(b.xref(), 0)?;
        let mut properties = pdf.new_dict()?;
        properties.dict_put("Red", a.try_clone()?)?;
        properties.dict_put("Blue", b.try_clone()?)?;
        let mut resources = pdf.new_dict()?;
        resources.dict_put("Properties", properties)?;
        let stream = pdf.add_stream(&Buffer::from_bytes(
            b"/OC /Red BDC 1 0 0 rg 50 500 100 100 re f EMC\n/OC /Blue BDC 0 0 1 rg 250 500 100 100 re f EMC"
        )?, None, false)?;
        let mut page = pdf.find_page(0)?;
        page.dict_put("Resources", resources)?;
        page.dict_put("Contents", stream)?;
        let mut locked = pdf.new_array()?;
        locked.array_push(b)?;
        pdf.trailer()?.get_dict("Root")?.unwrap().get_dict("OCProperties")?.unwrap()
            .get_dict("D")?.unwrap().dict_put("Locked", locked)?;
        // Explicit default state makes save/reopen verification independent
        // of viewer defaults.
        pdf.trailer()?.get_dict("Root")?.unwrap().get_dict("OCProperties")?.unwrap()
            .get_dict("D")?.unwrap().dict_put("BaseState", PdfObject::new_name("ON")?)?;
        Ok(())
    })?;
    Ok(doc)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn layer_visibility_changes_rendering_but_preserves_saved_bytes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("layers.pdf");
        layer_fixture()?.save(&file)?;
        let before = std::fs::read(&file)?;
        let mut doc = Document::open(&file, None)?;
        let entries = doc.layers()?;
        assert_eq!(entries.len(), 2);
        assert!(entries[0].selected && entries[1].locked);
        let visible = doc.render_page(0, 1.)?;
        doc.set_layer_visible(0, false)?;
        assert_ne!(doc.render_page(0, 1.)?, visible);
        assert!(!doc.layers()?[0].selected);
        assert!(!doc.is_modified());
        assert!(doc.undo_label().is_none());
        assert!(doc.set_layer_visible(1, false).is_err());
        assert!(doc.set_layer_visible(99, false).is_err());
        doc.save(&file)?;
        assert_eq!(std::fs::read(&file)?, before);
        assert!(Document::open(&file, None)?.layers()?[0].selected);
        doc.set_layer_visible(0, true)?;
        assert_eq!(doc.render_page(0, 1.)?, visible);
        assert!(Document::blank()?.layers()?.is_empty());
        Ok(())
    }
    #[test]
    fn radio_groups_and_hierarchy_are_respected() -> Result<()> {
        use crate::document::Operation;
        use mupdf::pdf::PdfObject;
        let mut doc = layer_fixture()?;
        doc.edit("Radio layer fixture", Operation::Modify, |pdf| {
            let groups = pdf.optional_content_groups()?;
            let a = pdf.new_indirect(groups[0].reference.xref(), 0)?;
            let b = pdf.new_indirect(groups[1].reference.xref(), 0)?;
            let mut members = pdf.new_array()?;
            members.array_push(a.try_clone()?)?;
            members.array_push(b.try_clone()?)?;
            let mut radios = pdf.new_array()?;
            radios.array_push(members)?;
            let mut order = pdf.new_array()?;
            order.array_push(PdfObject::new_string("Colors")?)?;
            order.array_push(a)?;
            order.array_push(b)?;
            let mut outer = pdf.new_array()?;
            outer.array_push(order)?;
            let mut config = pdf
                .trailer()?
                .get_dict("Root")?
                .unwrap()
                .get_dict("OCProperties")?
                .unwrap()
                .get_dict("D")?
                .unwrap();
            config.dict_delete("Locked")?;
            config.dict_put("RBGroups", radios)?;
            config.dict_put("Order", outer)?;
            Ok(())
        })?;
        let entries = doc.layers()?;
        assert_eq!(entries.len(), 3);
        assert!(!entries[0].selectable);
        assert_eq!(entries[1].depth, 1);
        doc.set_layer_visible(1, true)?;
        assert!(doc.layers()?[1].selected);
        assert!(!doc.layers()?[2].selected);
        doc.set_layer_visible(2, true)?;
        assert!(!doc.layers()?[1].selected);
        assert!(doc.layers()?[2].selected);
        assert!(doc.set_layer_visible(0, true).is_err());
        Ok(())
    }
}
