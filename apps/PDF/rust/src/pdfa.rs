//! Archival copies through Ghostscript with explicit sRGB output intent.
use crate::{
    document::{atomic_write, Document, Operation},
    exports::Cancelled,
};
use anyhow::{ensure, Context, Result};
use mupdf::pdf::{Encryption, PdfWriteOptions};
use std::{
    fs,
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
struct Job {
    child: Child,
    reaped: bool,
}
impl Drop for Job {
    fn drop(&mut self) {
        if !self.reaped {
            #[cfg(unix)]
            unsafe {
                libc::kill(-(self.child.id() as i32), libc::SIGKILL);
            }
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
impl Document {
    pub fn export_pdfa(
        &self,
        target: &Path,
        level: u8,
        mut progress: impl FnMut() -> bool,
    ) -> Result<()> {
        self.require(Operation::Copy)?;
        self.validate_export_path(target)?;
        ensure!(
            (1..=3).contains(&level),
            "Choose PDF/A-1b, PDF/A-2b or PDF/A-3b"
        );
        if !progress() {
            return Err(Cancelled.into());
        }
        let dir = tempfile::Builder::new().prefix("axentra-pdfa-").tempdir()?;
        let profile = Path::new("/usr/share/color/icc/ghostscript/srgb.icc");
        ensure!(
            profile.is_file(),
            "Install Ghostscript and its sRGB color profile to create PDF/A copies"
        );
        fs::copy(profile, dir.path().join("srgb.icc"))?;
        let mut bytes = zeroize::Zeroizing::new(Vec::new());
        let mut options = PdfWriteOptions::default();
        options.set_encryption(Encryption::None).set_compress(true);
        self.inner.write_to_with_options(&mut *bytes, options)?;
        atomic_write(&dir.path().join("input.pdf"), &bytes)?;
        fs::write(dir.path().join("archive.ps"),br#"%!
[/_objdef {icc_PDFA} /type /stream /OBJ pdfmark
[{icc_PDFA} << /N 3 >> /PUT pdfmark
[{icc_PDFA} (srgb.icc) (r) file /PUT pdfmark
[/_objdef {OutputIntent_PDFA} /type /dict /OBJ pdfmark
[{OutputIntent_PDFA} << /Type /OutputIntent /S /GTS_PDFA1 /DestOutputProfile {icc_PDFA} /OutputConditionIdentifier (sRGB) >> /PUT pdfmark
[{Catalog} << /OutputIntents [ {OutputIntent_PDFA} ] >> /PUT pdfmark
"#)?;
        let log = fs::File::create(dir.path().join("conversion.log"))?;
        let mut command = Command::new(if Path::new("/usr/bin/gs").is_file() {
            "/usr/bin/gs"
        } else {
            "gs"
        });
        command
            .current_dir(dir.path())
            .args([
                "-dSAFER",
                "-dBATCH",
                "-dNOPAUSE",
                "-dNOOUTERSAVE",
                "-dPDFSTOPONERROR",
                "-dPDFACompatibilityPolicy=2",
                "-sColorConversionStrategy=RGB",
                "-sDEVICE=pdfwrite",
                "-sOutputFile=output.pdf",
            ])
            .arg(format!("-dPDFA={level}"))
            .arg("--permit-file-read=srgb.icc")
            .args(["archive.ps", "input.pdf"])
            .stdin(Stdio::null())
            .stdout(Stdio::from(log.try_clone()?))
            .stderr(Stdio::from(log));
        #[cfg(unix)]
        {
            use std::os::unix::process::CommandExt;
            command.process_group(0);
        }
        let mut job = Job {
            child: command
                .spawn()
                .context("Install Ghostscript to create PDF/A copies")?,
            reaped: false,
        };
        let start = Instant::now();
        loop {
            if !progress() {
                return Err(Cancelled.into());
            }
            ensure!(
                start.elapsed() < Duration::from_secs(900),
                "PDF/A conversion timed out"
            );
            ensure!(
                fs::metadata(dir.path().join("conversion.log"))?.len() <= 1024 * 1024,
                "PDF/A conversion produced too many diagnostics"
            );
            if let Ok(meta) = fs::metadata(dir.path().join("output.pdf")) {
                ensure!(
                    meta.len() <= 512 * 1024 * 1024,
                    "PDF/A output exceeds 512 MiB"
                );
            }
            if let Some(status) = job.child.try_wait()? {
                job.reaped = true;
                ensure!(
                    status.success(),
                    "Ghostscript could not create this PDF/A copy: {}",
                    fs::read_to_string(dir.path().join("conversion.log"))?
                        .chars()
                        .rev()
                        .take(1600)
                        .collect::<String>()
                        .chars()
                        .rev()
                        .collect::<String>()
                );
                break;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        let output = dir.path().join("output.pdf");
        ensure!(
            fs::metadata(&output)?.len() <= 512 * 1024 * 1024,
            "PDF/A output exceeds 512 MiB"
        );
        let bytes = fs::read(output)?;
        let result = Document::from_bytes(&bytes, None)?;
        ensure!(
            result.page_count()? == self.page_count()?,
            "PDF/A conversion changed the page count"
        );
        let catalog = result
            .inner
            .trailer()?
            .get_dict("Root")?
            .context("Missing output catalog")?;
        let intents = catalog
            .get_dict("OutputIntents")?
            .context("Output has no archival color profile")?;
        ensure!(intents.len()? > 0, "Output has no archival color profile");
        let metadata = catalog
            .get_dict("Metadata")?
            .context("Output has no PDF/A metadata")?;
        let buffer = metadata.read_stream()?;
        let xmp = std::str::from_utf8(&buffer)?;
        let xml = roxmltree::Document::parse(xmp)?;
        let value = |name: &str| {
            let ns = "http://www.aiim.org/pdfa/ns/id/";
            xml.descendants().find_map(|node| {
                if node.tag_name().namespace() == Some(ns) && node.tag_name().name() == name {
                    node.text()
                } else {
                    node.attribute((ns, name))
                }
            })
        };
        ensure!(
            value("part") == Some(level.to_string().as_str()) && value("conformance") == Some("B"),
            "Ghostscript did not identify the requested archival format"
        );
        if !progress() {
            return Err(Cancelled.into());
        }
        self.validate_export_path(target)?;
        atomic_write(target, &bytes)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pdfa_source_protection_and_cancellation() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut doc = Document::blank()?;
        let source = dir.path().join("original.pdf");
        doc.save(&source)?;
        assert!(doc.export_pdfa(&source, 2, || true).is_err());
        let target = dir.path().join("archive.pdf");
        fs::write(&target, b"existing")?;
        assert!(doc
            .export_pdfa(&target, 2, || false)
            .unwrap_err()
            .is::<Cancelled>());
        assert!(doc.export_pdfa(&target, 4, || true).is_err());
        assert_eq!(fs::read(&target)?, b"existing");
        Ok(())
    }
    #[test]
    #[ignore = "Requires native Ghostscript and its sRGB profile"]
    fn three_archival_levels_encryption_and_cancel() -> Result<()> {
        use crate::security::{SecurityMethod, SecuritySettings};
        use mupdf::pdf::Permission;
        let dir = tempfile::tempdir()?;
        let mut doc = Document::from_bytes(
            include_bytes!("../../tests/fixtures/office/export-table.pdf"),
            None,
        )?;
        for level in 1..=3 {
            let target = dir.path().join(format!("archive-{level}.pdf"));
            let before = doc.snapshot()?;
            doc.export_pdfa(&target, level, || true)?;
            let result = Document::open(&target, None)?;
            assert!(result.text(0)?.contains("Quarterly"));
            assert_eq!(result.page_count()?, 2);
            assert_eq!(&*before, &*doc.snapshot()?);
        }
        doc.set_security(&SecuritySettings {
            method: SecurityMethod::Aes256,
            open_password: zeroize::Zeroizing::new("reader".into()),
            permissions_password: zeroize::Zeroizing::new("owner".into()),
            permissions: Permission::COPY,
        })?;
        let reader = Document::from_bytes(&doc.snapshot()?, Some("reader"))?;
        let target = dir.path().join("encrypted-copy.pdf");
        reader.export_pdfa(&target, 2, || true)?;
        assert!(Document::open(&target, None)?
            .text(0)?
            .contains("Quarterly"));
        let mut calls = 0;
        let before = fs::read(&target)?;
        assert!(doc
            .export_pdfa(&target, 2, || {
                calls += 1;
                calls < 3
            })
            .unwrap_err()
            .is::<Cancelled>());
        assert_eq!(fs::read(&target)?, before);
        doc.set_security(&SecuritySettings {
            method: SecurityMethod::Aes256,
            open_password: zeroize::Zeroizing::new("reader".into()),
            permissions_password: zeroize::Zeroizing::new("owner".into()),
            permissions: Permission::PRINT,
        })?;
        let reader = Document::from_bytes(&doc.snapshot()?, Some("reader"))?;
        assert!(reader.export_pdfa(&target, 2, || true).is_err());
        Ok(())
    }
}
