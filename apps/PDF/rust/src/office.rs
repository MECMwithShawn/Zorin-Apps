//! Office import through the original native LibreOffice engine. Every job uses
//! a private profile and input copy; cancellation terminates its process group.
use crate::document::Document;
use anyhow::{bail, ensure, Context, Result};
use std::{
    fs,
    io::{Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};
pub const KINDS: &[&str] = &[
    "doc", "docx", "odt", "rtf", "xls", "xlsx", "ods", "csv", "ppt", "pptx", "odp", "html", "htm",
    "wpd", "pages", "vsd", "vsdx", "odg", "pub",
];
#[derive(Debug)]
pub struct Cancelled;
impl std::fmt::Display for Cancelled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Conversion cancelled")
    }
}
impl std::error::Error for Cancelled {}
struct Job {
    child: Child,
    reaped: bool,
}
impl Drop for Job {
    fn drop(&mut self) {
        if self.reaped {
            return;
        }
        #[cfg(unix)]
        unsafe {
            libc::kill(-(self.child.id() as i32), libc::SIGKILL);
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
fn profile_url(path: &Path) -> String {
    let mut url = String::from("file://");
    for &byte in path.as_os_str().as_encoded_bytes() {
        if byte.is_ascii_alphanumeric() || b"/-._~".contains(&byte) {
            url.push(byte as char);
        } else {
            url.push_str(&format!("%{byte:02X}"));
        }
    }
    url
}
impl Document {
    pub fn from_office_file(path: &Path, mut keep_going: impl FnMut() -> bool) -> Result<Self> {
        if !keep_going() {
            return Err(Cancelled.into());
        }
        let kind = path
            .extension()
            .and_then(|x| x.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        ensure!(
            KINDS.contains(&kind.as_str()),
            "Unsupported Office file type"
        );
        let source = crate::document::open_regular_file(path)?;
        ensure!(
            source.metadata()?.is_file() && source.metadata()?.len() <= 256 * 1024 * 1024,
            "Choose a regular Office document smaller than 256 MiB"
        );
        let temp = tempfile::Builder::new()
            .prefix("axentra-office-")
            .tempdir()?;
        let input = temp.path().join(format!("input.{kind}"));
        let mut copied = fs::File::create(&input)?;
        let size = std::io::copy(&mut source.take(256 * 1024 * 1024 + 1), &mut copied)?;
        ensure!(
            size <= 256 * 1024 * 1024,
            "Input grew beyond the conversion limit"
        );
        copied.flush()?;
        drop(copied);
        let profile = temp.path().join("profile");
        fs::create_dir_all(profile.join("user"))?;
        fs::write(profile.join("user/registrymodifications.xcu"), br#"<?xml version="1.0" encoding="UTF-8"?>
<oor:items xmlns:oor="http://openoffice.org/2001/registry">
<item oor:path="/org.openoffice.Office.Common/Security/Scripting"><prop oor:name="MacroSecurityLevel" oor:op="fuse"><value>3</value></prop><prop oor:name="DisableMacrosExecution" oor:op="fuse"><value>true</value></prop><prop oor:name="BlockUntrustedRefererLinks" oor:op="fuse"><value>true</value></prop></item>
<item oor:path="/org.openoffice.Office.Writer/Content/Update"><prop oor:name="Link" oor:op="fuse"><value>0</value></prop></item>
</oor:items>"#)?;
        let log = fs::File::create(temp.path().join("conversion.log"))?;
        // Prefer the system installation to a development/runtime PATH wrapper.
        let executable = if Path::new("/usr/bin/libreoffice").is_file() {
            "/usr/bin/libreoffice"
        } else {
            "libreoffice"
        };
        let mut command = Command::new(executable);
        command
            .arg(format!("-env:UserInstallation={}", profile_url(&profile)))
            .args([
                "--headless",
                "--norestore",
                "--nodefault",
                "--nofirststartwizard",
                "--convert-to",
                "pdf",
                "--outdir",
            ])
            .arg(temp.path())
            .arg(&input)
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
                .context("Install LibreOffice to import Office documents")?,
            reaped: false,
        };
        let start = Instant::now();
        loop {
            if !keep_going() {
                return Err(Cancelled.into());
            }
            ensure!(
                start.elapsed() < Duration::from_secs(600),
                "Office conversion timed out"
            );
            ensure!(
                fs::metadata(temp.path().join("conversion.log"))?.len() <= 1024 * 1024,
                "Office conversion produced too many errors"
            );
            if let Some(status) = job.child.try_wait()? {
                job.reaped = true;
                ensure!(
                    status.success(),
                    "LibreOffice could not convert this document"
                );
                break;
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        let output = temp.path().join("input.pdf");
        if !output.is_file() {
            let diagnostic =
                fs::read_to_string(temp.path().join("conversion.log")).unwrap_or_default();
            bail!(
                "LibreOffice did not create a PDF: {}",
                diagnostic.chars().take(2000).collect::<String>()
            );
        }
        ensure!(
            fs::metadata(&output)?.len() <= 512 * 1024 * 1024,
            "Converted PDF exceeds 512 MiB"
        );
        let mut doc = Self::from_bytes(&fs::read(output)?, None)?;
        ensure!(doc.page_count()? > 0, "Converted PDF has no pages");
        doc.mark_generated();
        Ok(doc)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires the system LibreOffice integration"]
    fn libreoffice_import_and_cancellation_preserve_inputs() -> Result<()> {
        let root = tempfile::tempdir()?;
        let path = root.path().join("résumé ; $(literal).rtf");
        let bytes = br"{\rtf1\ansi Native Office import\par Second paragraph}";
        fs::write(&path, bytes)?;
        let doc = Document::from_office_file(&path, || true)?;
        assert_eq!(doc.page_count()?, 1);
        assert!(doc.text(0)?.contains("Native Office import"));
        assert!(doc.path().is_none() && doc.is_modified());
        assert_eq!(fs::read(&path)?, bytes);
        let mut polls = 0;
        let error = Document::from_office_file(&path, || {
            polls += 1;
            polls < 4
        })
        .err()
        .context("Conversion did not cancel")?;
        assert!(error.is::<Cancelled>());
        assert_eq!(fs::read(&path)?, bytes);
        Ok(())
    }
    #[test]
    #[ignore = "requires LibreOffice Writer, Calc and Impress"]
    fn original_office_formats_retain_text_and_formulas() -> Result<()> {
        let root = tempfile::tempdir()?;
        let cases: &[(&str, &[u8], &str)] = &[
            (
                "word.docx",
                include_bytes!("../../tests/fixtures/office/word.docx"),
                "Native Word import",
            ),
            (
                "sheet.xlsx",
                include_bytes!("../../tests/fixtures/office/sheet.xlsx"),
                "Native Excel import",
            ),
            (
                "slides.pptx",
                include_bytes!("../../tests/fixtures/office/slides.pptx"),
                "Native PowerPoint import",
            ),
        ];
        for &(name, bytes, expected) in cases {
            let path = root.path().join(name);
            fs::write(&path, bytes)?;
            let mut doc = Document::from_office_file(&path, || true)?;
            assert_eq!(doc.page_count()?, 1, "{name}");
            let text = doc.text(0)?;
            assert!(text.contains(expected), "{name}: {text}");
            if name == "sheet.xlsx" {
                assert!(
                    text.contains("40"),
                    "Formula result was not rendered: {text}"
                );
            }
            assert!(doc.path().is_none() && doc.is_modified());
            let output = root.path().join(name).with_extension("pdf");
            doc.save(&output)?;
            let reopened = Document::open(&output, None)?;
            assert!(reopened.text(0)?.contains(expected));
            assert_eq!(fs::read(&path)?, bytes);
        }
        Ok(())
    }
}
