//! Password security settings. Passwords are kept out of diagnostics and are
//! zeroed when settings/history are dropped.
use anyhow::{bail, Result};
use mupdf::pdf::{Encryption, Permission};
use zeroize::Zeroizing;

#[derive(Clone, Copy, PartialEq)]
pub enum SecurityMethod {
    Aes256,
    Aes128,
    Rc4_128,
}
impl SecurityMethod {
    pub(crate) fn encryption(self) -> Encryption {
        match self {
            Self::Aes256 => Encryption::Aes256,
            Self::Aes128 => Encryption::Aes128,
            Self::Rc4_128 => Encryption::Rc4_128,
        }
    }
}
pub struct SecuritySettings {
    pub method: SecurityMethod,
    pub open_password: Zeroizing<String>,
    pub permissions_password: Zeroizing<String>,
    pub permissions: Permission,
}
impl SecuritySettings {
    pub fn validate(&self) -> Result<()> {
        if self.open_password.is_empty() && self.permissions_password.is_empty() {
            bail!("Choose an open password and/or editing restrictions.")
        }
        if !self.permissions_password.is_empty()
            && *self.open_password == *self.permissions_password
        {
            bail!("The permissions password must differ from the open password.")
        }
        if self.permissions_password.is_empty()
            && self.permissions.bits() != Permission::all().bits()
        {
            bail!("An owner password is required for editing restrictions.")
        }
        for password in [&self.open_password, &self.permissions_password] {
            if password.contains('\0') || password.len() > 127 {
                bail!("Passwords must contain at most 127 UTF-8 bytes and no NUL character.")
            }
            if self.method != SecurityMethod::Aes256
                && (!password.is_ascii() || password.len() > 32)
            {
                bail!("Legacy encryption supports at most 32 ASCII characters; use AES 256-bit for longer or Unicode passwords.")
            }
        }
        Ok(())
    }
    pub(crate) fn owner_password(&self) -> &str {
        if self.permissions_password.is_empty() {
            &self.open_password
        } else {
            &self.permissions_password
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::{Document, Operation};
    fn settings(method: SecurityMethod, user: &str, owner: &str) -> SecuritySettings {
        SecuritySettings {
            method,
            open_password: Zeroizing::new(user.into()),
            permissions_password: Zeroizing::new(owner.into()),
            permissions: Permission::PRINT,
        }
    }
    #[test]
    fn security_changes_are_atomic_and_password_history_survives_edits_and_saves() -> Result<()> {
        for method in [
            SecurityMethod::Aes256,
            SecurityMethod::Aes128,
            SecurityMethod::Rc4_128,
        ] {
            let dir = tempfile::tempdir()?;
            let file = dir.path().join("document.pdf");
            let mut doc = Document::blank()?;
            doc.add_text(0, 40., 80., 12., "Security fixture")?;
            doc.set_security(&settings(method, "old-open", "old-owner"))?;
            doc.save(&file)?;
            let original = std::fs::read(&file)?;
            doc.set_security(&settings(method, "new-open", "new-owner"))?;
            doc.rotate_page(0, 90)?;
            doc.undo()?;
            assert_eq!(doc.undo_label(), Some("Change security"));
            // Nothing on disk changes before Save.
            assert_eq!(std::fs::read(&file)?, original);
            doc.save(&file)?;
            let restricted = Document::open(&file, Some("new-open"))?;
            assert!(restricted.allows(Operation::Print));
            assert!(!restricted.allows(Operation::Copy));
            assert!(!restricted.allows(Operation::ChangeSecurity));
            assert!(Document::open(&file, Some("old-open")).is_err());
            assert!(Document::open(&file, Some("new-owner"))?
                .text(0)?
                .contains("Security fixture"));
            doc.undo()?;
            doc.save(&file)?;
            assert!(Document::open(&file, Some("old-open")).is_ok());
            assert!(Document::open(&file, Some("new-open")).is_err());
            doc.redo()?;
            doc.remove_security()?;
            assert!(!doc.encrypted());
            assert!(Document::from_bytes(&doc.snapshot()?, None)?
                .text(0)?
                .contains("Security fixture"));
            doc.undo()?;
            assert!(doc.encrypted());
            assert!(Document::from_bytes(&doc.snapshot()?, Some("new-open")).is_ok());
            doc.redo()?;
            doc.save(&file)?;
            assert!(!Document::open(&file, None)?.encrypted());
        }
        Ok(())
    }
    #[test]
    fn failed_owner_unlock_does_not_change_permissions_or_bytes() -> Result<()> {
        let mut doc = Document::blank()?;
        let mut policy = settings(SecurityMethod::Aes256, "reader", "owner");
        policy.permissions = Permission::all();
        doc.set_security(&policy)?;
        let bytes = doc.snapshot()?;
        let mut reader = Document::from_bytes(&bytes, Some("reader"))?;
        assert!(reader.remove_security().is_err());
        assert!(reader.set_security(&policy).is_err());
        for wrong in ["incorrect", "reader"] {
            assert!(reader.unlock_owner(wrong).is_err());
            assert!(!reader.allows(Operation::ChangeSecurity));
            assert_eq!(*reader.snapshot()?, *bytes);
        }
        reader.unlock_owner("owner")?;
        assert!(reader.allows(Operation::ChangeSecurity));
        assert!(!reader.is_modified());
        reader.remove_security()?;
        assert!(!reader.encrypted());
        Ok(())
    }
    #[test]
    fn open_only_owner_only_unicode_and_invalid_passwords() -> Result<()> {
        let mut doc = Document::blank()?;
        let mut policy = settings(SecurityMethod::Aes256, "文書-password", "");
        policy.permissions = Permission::all();
        doc.set_security(&policy)?;
        assert!(Document::from_bytes(&doc.snapshot()?, None).is_err());
        assert!(
            Document::from_bytes(&doc.snapshot()?, Some("文書-password"))?
                .allows(Operation::ChangeSecurity)
        );
        doc.set_security(&settings(SecurityMethod::Aes256, "", "owner"))?;
        let reader = Document::from_bytes(&doc.snapshot()?, None)?;
        assert!(reader.encrypted());
        assert!(!reader.allows(Operation::ChangeSecurity));
        let before = doc.snapshot()?;
        for (user, owner) in [("", ""), ("same", "same"), ("has\0nul", "owner")] {
            assert!(doc
                .set_security(&settings(SecurityMethod::Aes256, user, owner))
                .is_err());
        }
        assert!(doc
            .set_security(&settings(SecurityMethod::Aes256, &"a".repeat(128), "owner"))
            .is_err());
        assert!(doc
            .set_security(&settings(SecurityMethod::Aes128, &"a".repeat(33), "owner"))
            .is_err());
        assert!(doc
            .set_security(&settings(SecurityMethod::Rc4_128, "文書", "owner"))
            .is_err());
        assert_eq!(*before, *doc.snapshot()?);
        Ok(())
    }
}
