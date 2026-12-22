//! Link annotation editing with independent undo, permission checks and stale selection rejection.
use crate::document::{Document, Operation};
use anyhow::{ensure, Context, Result};
use mupdf::{
    pdf::{FileSpec, LinkAction, PdfAction, PdfDestination, PdfLink},
    DestinationKind, Rect,
};
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub struct PageLink {
    pub page: usize,
    pub rect: Rect,
    pub action: Option<LinkAction>,
    slot: usize,
    ordinal: usize,
    xref: i32,
}
#[derive(Clone, Debug)]
pub enum LinkTarget {
    Page(usize),
    Web(String),
}
#[derive(Clone, Debug, PartialEq)]
pub enum LinkNavigation {
    Page { page: usize, view: DestinationKind },
    Web(String),
    File(PathBuf),
    Unsupported,
}
impl Document {
    pub fn page_links(&self, index: usize) -> Result<Vec<PageLink>> {
        let page = self.inner.load_pdf_page(self.check_page(index)?)?;
        let Some(annots) = page.object().get_dict("Annots")? else {
            return Ok(vec![]);
        };
        ensure!(
            annots.is_array()? && annots.len()? <= 10_000,
            "Invalid or excessively large page annotation array"
        );
        let ctm = page.ctm()?;
        let mut parsed = page.link_annotations()?;
        let mut found = Vec::new();
        for (slot, value) in annots.array_iter()?.enumerate() {
            let value = value?;
            if !value
                .get_dict("Subtype")?
                .is_some_and(|v| v.as_name().is_ok_and(|name| name == b"Link"))
            {
                continue;
            }
            let link = parsed.next().context("Missing link annotation")??;
            let rect = link.rect(Some(&ctm))?;
            ensure!(
                [rect.x0, rect.y0, rect.x1, rect.y1]
                    .iter()
                    .all(|n| n.is_finite()),
                "Link rectangle is not finite"
            );
            found.push(PageLink {
                page: index,
                rect,
                action: link.action(&self.inner, Some(index as i32))?,
                slot,
                ordinal: found.len(),
                xref: value.as_indirect()?,
            });
        }
        Ok(found)
    }
    fn checked_link(&self, selected: &PageLink) -> Result<()> {
        ensure!(
            self.page_links(selected.page)?
                .iter()
                .any(|current| current == selected),
            "That link changed. Select it again"
        );
        Ok(())
    }
    fn link_action(&self, target: &LinkTarget) -> Result<LinkAction> {
        Ok(match target {
            LinkTarget::Page(page) => {
                self.check_page(*page)?;
                PdfAction::GoTo(PdfDestination::Page {
                    page: *page as u32,
                    kind: DestinationKind::XYZ {
                        left: Some(0.),
                        top: Some(0.),
                        zoom: None,
                    },
                })
                .into()
            }
            LinkTarget::Web(uri) => {
                ensure!(
                    !uri.is_empty() && uri.len() <= 8192 && !uri.chars().any(char::is_control),
                    "Enter an address without control characters (at most 8192 bytes)"
                );
                let (scheme, address) = uri
                    .split_once(':')
                    .context("Use a complete address, such as https://example.com")?;
                ensure!(
                    matches!(
                        scheme.to_ascii_lowercase().as_str(),
                        "http" | "https" | "mailto"
                    ) && !address.trim().is_empty(),
                    "Use an http, https or mailto address"
                );
                if !scheme.eq_ignore_ascii_case("mailto") {
                    ensure!(
                        address.starts_with("//")
                            && address[2..]
                                .split('/')
                                .next()
                                .is_some_and(|host| !host.is_empty()
                                    && !host.chars().any(char::is_whitespace)),
                        "Enter a complete web address"
                    );
                }
                PdfAction::Uri(uri.clone()).into()
            }
        })
    }
    pub fn add_page_link(&mut self, index: usize, rect: Rect, target: LinkTarget) -> Result<()> {
        self.require(Operation::Modify)?;
        let bounds = self.page_bounds(index)?;
        ensure!(
            [rect.x0, rect.y0, rect.x1, rect.y1]
                .iter()
                .all(|n| n.is_finite())
                && rect.width() > 0.
                && rect.height() > 0.
                && rect.x0 >= bounds.x0
                && rect.y0 >= bounds.y0
                && rect.x1 <= bounds.x1
                && rect.y1 <= bounds.y1,
            "Place the link inside the page"
        );
        let action = self.link_action(&target)?;
        self.edit("Add link", Operation::Modify, |doc| {
            let mut page = doc.load_pdf_page(index as i32)?;
            if let Some(annots) = page.object().get_dict("Annots")? {
                page.object().dict_put("Annots", annots.copy_array()?)?;
            }
            page.add_links(
                doc,
                &[PdfLink {
                    bounds: rect,
                    action,
                }],
            )?;
            Ok(())
        })
    }
    pub fn update_page_link(&mut self, selected: &PageLink, target: LinkTarget) -> Result<()> {
        self.require(Operation::Modify)?;
        self.checked_link(selected)?;
        let action = self.link_action(&target)?;
        self.edit("Edit link", Operation::Modify, |doc| {
            let page = doc.load_pdf_page(selected.page as i32)?;
            // Some imported PDFs share annotation arrays/objects between pages.
            // Isolate both before editing so only the selected page link changes.
            let mut annots = page
                .object()
                .get_dict("Annots")?
                .context("Link missing")?
                .copy_array()?;
            let value = annots
                .get_array(selected.slot as i32)?
                .context("Link missing")?
                .copy_dict()?;
            annots.array_put(selected.slot as i32, doc.add_object(&value)?)?;
            page.object().dict_put("Annots", annots)?;
            let mut link = page
                .link_annotations()?
                .nth(selected.ordinal)
                .context("Link missing")??;
            link.set_action(doc, &action)?;
            Ok(())
        })
    }
    pub fn delete_page_link(&mut self, selected: &PageLink) -> Result<()> {
        self.require(Operation::Modify)?;
        self.checked_link(selected)?;
        self.edit("Delete link", Operation::Modify, |doc| {
            let page = doc.load_pdf_page(selected.page as i32)?;
            let mut annots = page
                .object()
                .get_dict("Annots")?
                .context("Link missing")?
                .copy_array()?;
            annots.array_delete(selected.slot as i32)?;
            page.object().dict_put("Annots", annots)?;
            Ok(())
        })
    }
    pub fn link_navigation(&self, selected: &PageLink) -> Result<LinkNavigation> {
        self.checked_link(selected)?;
        let Some(action) = selected.action.clone() else {
            return Ok(LinkNavigation::Unsupported);
        };
        Ok(match action.into_pdf_action() {
            PdfAction::GoTo(PdfDestination::Page { page, kind })
                if (page as usize) < self.page_count()? =>
            {
                LinkNavigation::Page {
                    page: page as usize,
                    view: kind,
                }
            }
            PdfAction::GoTo(named @ PdfDestination::Named(_)) => {
                match self.inner.resolve_link(&format!("#{}", named.to_uri()))? {
                    Some(dest) => LinkNavigation::Page {
                        page: dest.loc.page_number as usize,
                        view: dest.kind,
                    },
                    None => LinkNavigation::Unsupported,
                }
            }
            PdfAction::Uri(uri) => {
                // Existing custom URI actions are retained; they are never passed to a shell.
                if self.link_action(&LinkTarget::Web(uri.clone())).is_ok() {
                    LinkNavigation::Web(uri)
                } else {
                    LinkNavigation::Unsupported
                }
            }
            PdfAction::GoToR {
                file: FileSpec::Path(path),
                ..
            }
            | PdfAction::Launch(FileSpec::Path(path)) => {
                let file = PathBuf::from(path);
                let file = if file.is_absolute() {
                    file
                } else if let Some(parent) = self.path().and_then(|p| p.parent()) {
                    parent.join(file)
                } else {
                    return Ok(LinkNavigation::Unsupported);
                };
                if file
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
                    && file.is_file()
                {
                    LinkNavigation::File(file)
                } else {
                    LinkNavigation::Unsupported
                }
            }
            _ => LinkNavigation::Unsupported,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mupdf::pdf::PdfObject;
    #[test]
    fn links_rotated_cropped_roundtrip_and_exact_undo() {
        for rotation in [0, 90, 180, 270] {
            let mut doc = Document::blank().unwrap();
            doc.add_blank_page(595., 842.).unwrap();
            doc.edit("Fixture", Operation::Modify, |pdf| {
                let mut p = pdf.load_pdf_page(0)?;
                p.set_crop_box(Rect::new(20., 30., 570., 800.))?;
                p.set_rotation(rotation)?;
                Ok(())
            })
            .unwrap();
            let before = doc.snapshot().unwrap();
            let rect = Rect::new(40., 50., 240., 90.);
            doc.add_page_link(0, rect, LinkTarget::Page(1)).unwrap();
            let links = doc.page_links(0).unwrap();
            assert_eq!(links.len(), 1);
            assert_eq!(links[0].rect, rect);
            assert!(matches!(
                doc.link_navigation(&links[0]).unwrap(),
                LinkNavigation::Page { page: 1, .. }
            ));
            doc.update_page_link(
                &links[0],
                LinkTarget::Web("https://example.com/résumé?q=a&b=2".into()),
            )
            .unwrap();
            assert!(doc
                .update_page_link(&links[0], LinkTarget::Page(0))
                .is_err());
            let links = doc.page_links(0).unwrap();
            assert!(matches!(
                doc.link_navigation(&links[0]).unwrap(),
                LinkNavigation::Web(_)
            ));
            doc.delete_page_link(&links[0]).unwrap();
            assert!(doc.page_links(0).unwrap().is_empty());
            for _ in 0..3 {
                doc.undo().unwrap();
            }
            assert_eq!(*doc.snapshot().unwrap(), *before);
            for _ in 0..3 {
                doc.redo().unwrap();
            }
            assert!(doc.page_links(0).unwrap().is_empty());
        }
    }
    #[test]
    fn link_updates_preserve_appearance_comments_fields_and_pixels() {
        use crate::forms::{FieldKind, NewField};
        let mut doc = Document::blank().unwrap();
        doc.add_text(0, 72., 90., 12., "Unchanged link label")
            .unwrap();
        doc.add_note(0, 100., 150., "Keep note").unwrap();
        doc.create_field(
            0,
            Rect::new(72., 200., 230., 225.),
            NewField::new(FieldKind::Text),
        )
        .unwrap();
        doc.add_page_link(
            0,
            Rect::new(70., 70., 250., 95.),
            LinkTarget::Web("https://example.com".into()),
        )
        .unwrap();
        doc.edit("Styled link fixture", Operation::Modify, |pdf| {
            let p = pdf.load_pdf_page(0)?;
            let mut a = p.link_annotations()?.next().unwrap()?;
            a.dict_put("Contents", PdfObject::new_string("Keep tooltip")?)?;
            a.dict_put("NM", PdfObject::new_string("link-identifier")?)?;
            Ok(())
        })
        .unwrap();
        let pixels = doc.render_rgb(0, 1.).unwrap().samples().to_vec();
        let frame = doc.page_links(0).unwrap()[0].clone();
        doc.update_page_link(&frame, LinkTarget::Page(0)).unwrap();
        let page = doc.inner.load_pdf_page(0).unwrap();
        let link = page.link_annotations().unwrap().next().unwrap().unwrap();
        assert_eq!(
            link.get_dict("Contents")
                .unwrap()
                .unwrap()
                .as_string()
                .unwrap(),
            "Keep tooltip"
        );
        assert_eq!(
            link.get_dict("NM").unwrap().unwrap().as_string().unwrap(),
            "link-identifier"
        );
        assert_eq!(doc.render_rgb(0, 1.).unwrap().samples(), pixels);
        assert_eq!(doc.fields().unwrap().len(), 1);
        let frame = doc.page_links(0).unwrap()[0].clone();
        doc.delete_page_link(&frame).unwrap();
        assert_eq!(doc.fields().unwrap().len(), 1);
        assert!(doc.text(0).unwrap().contains("Unchanged link label"));
        assert_eq!(doc.render_rgb(0, 1.).unwrap().samples(), pixels);
    }
    #[test]
    fn links_permissions_and_invalid_inputs_are_atomic() {
        use crate::security::{SecurityMethod, SecuritySettings};
        use mupdf::pdf::Permission;
        let mut doc = Document::blank().unwrap();
        let rect = Rect::new(20., 20., 120., 60.);
        let before = doc.snapshot().unwrap();
        for target in [
            LinkTarget::Page(99),
            LinkTarget::Web("javascript:alert(1)".into()),
            LinkTarget::Web("https://".into()),
            LinkTarget::Web("https://example.com/\0bad".into()),
        ] {
            assert!(doc.add_page_link(0, rect, target).is_err());
        }
        assert_eq!(*doc.snapshot().unwrap(), *before);
        doc.add_page_link(0, rect, LinkTarget::Page(0)).unwrap();
        doc.set_security(&SecuritySettings {
            method: SecurityMethod::Aes256,
            open_password: zeroize::Zeroizing::new("reader".into()),
            permissions_password: zeroize::Zeroizing::new("owner".into()),
            permissions: Permission::PRINT,
        })
        .unwrap();
        let mut reader = Document::from_bytes(&doc.snapshot().unwrap(), Some("reader")).unwrap();
        let link = reader.page_links(0).unwrap()[0].clone();
        let before = reader.snapshot().unwrap();
        assert!(matches!(
            reader.link_navigation(&link).unwrap(),
            LinkNavigation::Page { page: 0, .. }
        ));
        assert!(reader.add_page_link(0, rect, LinkTarget::Page(0)).is_err());
        assert!(reader.update_page_link(&link, LinkTarget::Page(0)).is_err());
        assert!(reader.delete_page_link(&link).is_err());
        assert_eq!(*reader.snapshot().unwrap(), *before);
    }
    #[test]
    fn named_and_local_file_links_are_resolved_without_executing_actions() {
        let temp = tempfile::tempdir().unwrap();
        let file = temp.path().join("second.pdf");
        Document::blank().unwrap().save(&file).unwrap();
        let mut doc = Document::blank().unwrap();
        doc.add_blank_page(595., 842.).unwrap();
        doc.edit("Named fixture", Operation::Modify, |pdf| {
            let mut dest = pdf.new_array()?;
            dest.array_push(pdf.find_page(1)?)?;
            dest.array_push(PdfObject::new_name("XYZ")?)?;
            for value in [20, 700, 0] {
                dest.array_push(PdfObject::new_int(value)?)?;
            }
            let mut names = pdf.new_dict()?;
            names.dict_put("Chapter", dest)?;
            pdf.trailer()?
                .get_dict("Root")?
                .unwrap()
                .dict_put("Dests", names)?;
            let mut page = pdf.load_pdf_page(0)?;
            page.add_links(
                pdf,
                &[
                    PdfLink {
                        bounds: Rect::new(20., 20., 120., 60.),
                        action: PdfDestination::Named("Chapter".into()).into(),
                    },
                    PdfLink {
                        bounds: Rect::new(20., 80., 120., 120.),
                        action: PdfAction::Launch(FileSpec::Path("second.pdf".into())).into(),
                    },
                    PdfLink {
                        bounds: Rect::new(20., 140., 120., 180.),
                        action: PdfAction::Uri("javascript:alert(1)".into()).into(),
                    },
                ],
            )?;
            Ok(())
        })
        .unwrap();
        doc.save(&temp.path().join("source.pdf")).unwrap();
        let links = doc.page_links(0).unwrap();
        match doc.link_navigation(&links[0]).unwrap() {
            LinkNavigation::Page {
                page,
                view: DestinationKind::XYZ { top, .. },
            } => {
                assert_eq!(page, 1);
                assert!((top.unwrap() - 142.).abs() < 0.1)
            }
            other => panic!("{other:?}"),
        };
        assert_eq!(
            doc.link_navigation(&links[1]).unwrap(),
            LinkNavigation::File(file)
        );
        assert_eq!(
            doc.link_navigation(&links[2]).unwrap(),
            LinkNavigation::Unsupported
        );
        let before = doc.snapshot().unwrap();
        let after = Document::from_bytes(&before, None).unwrap();
        assert_eq!(after.page_links(0).unwrap()[2].action, links[2].action);
    }
    #[test]
    fn shared_annotation_arrays_and_links_are_isolated_per_page() {
        let mut doc = Document::blank().unwrap();
        doc.add_blank_page(595., 842.).unwrap();
        doc.add_page_link(
            0,
            Rect::new(20., 20., 120., 60.),
            LinkTarget::Web("https://example.com/original".into()),
        )
        .unwrap();
        doc.edit("Shared fixture", Operation::Modify, |pdf| {
            let a = pdf.load_pdf_page(0)?.object().get_dict("Annots")?.unwrap();
            let shared = pdf.add_object(&a)?;
            pdf.load_pdf_page(0)?
                .object()
                .dict_put("Annots", shared.try_clone()?)?;
            pdf.load_pdf_page(1)?.object().dict_put("Annots", shared)?;
            Ok(())
        })
        .unwrap();
        let untouched = doc.page_links(1).unwrap();
        doc.add_page_link(0, Rect::new(20., 80., 120., 120.), LinkTarget::Page(1))
            .unwrap();
        assert_eq!(doc.page_links(1).unwrap(), untouched);
        doc.update_page_link(
            &doc.page_links(0).unwrap()[0],
            LinkTarget::Web("https://example.com/changed".into()),
        )
        .unwrap();
        assert_eq!(doc.page_links(1).unwrap(), untouched);
        doc.delete_page_link(&doc.page_links(0).unwrap()[0])
            .unwrap();
        assert_eq!(doc.page_links(1).unwrap(), untouched);
    }
}
