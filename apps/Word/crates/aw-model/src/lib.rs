//! Axentra Word document model.
//!
//! The model mirrors WordprocessingML closely enough to round-trip a .docx without loss,
//! while keeping paragraph text in one `String` so editing and layout stay simple.
//!
//! Sharing rules (these make undo cheap):
//! * Top-level blocks of every story are `Arc<Block>`; edits use `Arc::make_mut`, so an
//!   undo snapshot is just a clone of the `Document` (pointer copies).
//! * Style sheet, numbering, settings, theme, images and package are `Arc`ed as well.
//!
//! See ARCHITECTURE.md at the workspace root for the contracts between crates.

pub mod color;
pub mod doc;
pub mod drawing;
pub mod helpers;
mod lookup;
pub mod numbering;
pub mod numfmt;
pub mod opaque;
pub mod pos;
pub mod props;
pub mod resolve;
pub mod style;
pub mod table_style;
pub mod template;
pub mod testing;
pub mod units;

pub use color::*;
pub use doc::*;
pub use drawing::{Drawing, DrawingSlot};
pub use numbering::*;
pub use numfmt::{format_field_number, format_number, format_page_number, number_to_words};
pub use opaque::OpaqueXml;
pub use pos::*;
pub use props::*;
pub use resolve::{ResolvedPara, ResolvedRun, overlay_run};
pub use style::*;
pub use table_style::{CellStyle, TableLook};
pub use units::*;
