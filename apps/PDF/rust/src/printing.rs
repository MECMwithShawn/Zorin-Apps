//! Print selection and rasterization remain in Rust. Qt provides the platform
//! printer dialog, spooler and paint device.
use crate::document::{Document, Operation};
use anyhow::{ensure, Result};

#[derive(Clone, Copy)]
pub enum Selection {
    All,
    Current(usize),
    Range { first: usize, last: usize },
}

pub fn selected_pages(count: usize, selection: Selection, reverse: bool) -> Result<Vec<usize>> {
    ensure!(count > 0, "This document contains no pages");
    let mut pages: Vec<usize> = match selection {
        Selection::All => (0..count).collect(),
        Selection::Current(index) => {
            ensure!(index < count, "Current page is outside the document");
            vec![index]
        }
        Selection::Range { first, last } => {
            ensure!(
                first > 0 && first <= last && last <= count,
                "Invalid print page range"
            );
            (first - 1..last).collect()
        }
    };
    if reverse {
        pages.reverse();
    }
    Ok(pages)
}

impl Document {
    pub fn print_dpi(&self, requested: u32) -> Result<u32> {
        self.require(Operation::Print)?;
        ensure!(requested > 0, "Invalid printer resolution");
        // PDF low-quality print permission permits at most 150 dpi.
        Ok(requested.min(if self.allows(Operation::PrintHighQuality) {
            300
        } else {
            150
        }))
    }
    pub fn render_for_print(&self, page: usize, requested: u32) -> Result<Vec<u8>> {
        let dpi = self.print_dpi(requested)?;
        self.render_page(page, dpi as f32 / 72.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mupdf::pdf::{Encryption, PdfWriteOptions, Permission};

    #[test]
    fn print_ranges_and_order() -> Result<()> {
        assert_eq!(selected_pages(3, Selection::All, false)?, [0, 1, 2]);
        assert_eq!(selected_pages(3, Selection::Current(1), false)?, [1]);
        assert_eq!(
            selected_pages(4, Selection::Range { first: 2, last: 4 }, true)?,
            [3, 2, 1]
        );
        for (first, last) in [(0, 2), (2, 1), (1, 4)] {
            assert!(selected_pages(3, Selection::Range { first, last }, false).is_err());
        }
        assert!(selected_pages(3, Selection::Current(3), false).is_err());
        assert!(selected_pages(0, Selection::All, false).is_err());
        Ok(())
    }

    #[test]
    fn print_permission_resolution_and_copy_independence() -> Result<()> {
        let doc = Document::blank()?;
        for (permission, expected) in [
            (Permission::empty(), None),
            (Permission::COPY, None),
            (Permission::PRINT, Some(150)),
            (Permission::PRINT | Permission::PRINT_HQ, Some(300)),
        ] {
            let mut settings = PdfWriteOptions::default();
            settings
                .set_encryption(Encryption::Aes256)
                .set_user_password("reader")
                .set_owner_password("owner")
                .set_permissions(permission);
            let mut bytes = vec![];
            doc.inner.write_to_with_options(&mut bytes, settings)?;
            let reader = Document::from_bytes(&bytes, Some("reader"))?;
            assert_eq!(reader.print_dpi(600).ok(), expected);
            if let Some(dpi) = expected {
                assert_eq!(reader.print_dpi(72)?, 72);
                assert_eq!(&reader.render_for_print(0, dpi)?[..8], b"\x89PNG\r\n\x1a\n");
                assert!(!reader.allows(Operation::Copy));
            } else {
                assert!(reader.render_for_print(0, 72).is_err());
            }
            assert!(reader.print_dpi(0).is_err());
        }
        Ok(())
    }
}
