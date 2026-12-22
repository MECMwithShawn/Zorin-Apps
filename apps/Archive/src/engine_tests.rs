use super::*;
use zip::{write::SimpleFileOptions, CompressionMethod, ZipWriter};

struct Sandbox(PathBuf);
impl Sandbox {
    fn new() -> Self {
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/scratch");
        fs::create_dir_all(&base).unwrap();
        let root = base.join(format!("axentra-zip-test-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&root).unwrap();
        Self(root)
    }
    fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}
impl Drop for Sandbox {
    fn drop(&mut self) {
        let base = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/scratch")
            .canonicalize()
            .unwrap();
        let resolved = self.0.canonicalize().unwrap();
        if resolved.parent() == Some(&base)
            && self
                .0
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("axentra-zip-test-")
        {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
}
fn fixture(path: &Path, entries: &[(&str, &[u8])]) {
    let mut writer = ZipWriter::new(fs::File::create(path).unwrap());
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    for (name, content) in entries {
        writer.start_file(*name, options).unwrap();
        writer.write_all(content).unwrap();
    }
    writer.finish().unwrap();
}
fn no_staging(root: &Path) {
    assert!(!fs::read_dir(root).unwrap().any(|e| e
        .unwrap()
        .file_name()
        .to_string_lossy()
        .starts_with(".axentra-")));
}

#[test]
fn zip_and_7z_encrypted_round_trips() {
    let temp = Sandbox::new();
    crate::smoke(&temp.path("round-trips")).unwrap();
}

#[test]
#[ignore = "requires a separately installed WinRAR Rar.exe"]
fn rar_creation_plain_encrypted_levels_and_literal_names() {
    assert!(
        rar_path().is_some(),
        "Install WinRAR before running this integration test"
    );
    let temp = Sandbox::new();
    let source = temp.path("source");
    fs::create_dir_all(source.join("nested/empty")).unwrap();
    fs::write(source.join("nested/résumé.txt"), "RAR round trip ✓").unwrap();
    fs::write(source.join("@literal.txt"), b"literal name").unwrap();
    let s = State::new();
    for level in [0, 1, 5, 9] {
        for password in ["", "RAR test password ! &"] {
            let archive = temp.path(&format!("level-{level}-{}.rar", !password.is_empty()));
            create(
                std::slice::from_ref(&source),
                &archive,
                "rar",
                level,
                password,
                &s,
            )
            .unwrap();
            assert_eq!(&fs::read(&archive).unwrap()[..8], b"Rar!\x1a\x07\x01\x00");
            test(&archive, password, &s).unwrap();
            if !password.is_empty() {
                assert!(
                    list(&archive, "incorrect", &s).is_err(),
                    "RAR headers must be encrypted"
                );
                assert!(extract(&archive, &temp.0, "incorrect", &[], &s).is_err());
                no_staging(&temp.0);
            }
            let result = extract(&archive, &temp.0, password, &[], &s).unwrap();
            let dest = PathBuf::from(result["path"].as_str().unwrap()).join("source");
            assert_eq!(
                fs::read_to_string(dest.join("nested/résumé.txt")).unwrap(),
                "RAR round trip ✓"
            );
            assert_eq!(
                fs::read(dest.join("@literal.txt")).unwrap(),
                b"literal name"
            );
            assert!(dest.join("nested/empty").is_dir());
            let original = fs::read(&archive).unwrap();
            assert!(create(
                std::slice::from_ref(&source),
                &archive,
                "rar",
                level,
                password,
                &s
            )
            .is_err());
            assert_eq!(fs::read(&archive).unwrap(), original);
            no_staging(&temp.0);
        }
    }
    // A top-level @ name must be a file operand, never a response file.
    let literal = temp.path("@files.txt");
    fs::write(&literal, b"must not be read as a file list").unwrap();
    let archive = temp.path("literal.rar");
    create(&[literal], &archive, "rar", 1, "", &s).unwrap();
    assert_eq!(list(&archive, "", &s).unwrap()[0].path, "@files.txt");
    s.cancel.store(true, Ordering::SeqCst);
    assert!(create(&[source], &temp.path("cancel.rar"), "rar", 5, "", &s).is_err());
    assert!(!temp.path("cancel.rar").exists());
    no_staging(&temp.0);
}

#[test]
fn stored_and_compressed_rar5_extract_correct_bytes() {
    let temp = Sandbox::new();
    let s = State::new();
    let fixtures = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let stored = fixtures.join("test_read_format_rar5_stored.rar");
    test(&stored, "", &s).unwrap();
    let result = extract(&stored, &temp.0, "", &[], &s).unwrap();
    assert_eq!(
        fs::read(PathBuf::from(result["path"].as_str().unwrap()).join("helloworld.txt")).unwrap(),
        b"hello libarchive test suite!\n"
    );
    let compressed = fixtures.join("test_read_format_rar5_compressed.rar");
    test(&compressed, "", &s).unwrap();
    let result = extract(&compressed, &temp.0, "", &[], &s).unwrap();
    let bytes = fs::read(PathBuf::from(result["path"].as_str().unwrap()).join("test.bin")).unwrap();
    assert_eq!(bytes.len(), 1200);
    // Fixture generator described by libarchive's RAR5 test; see fixture licenses.
    for (index, chunk) in bytes.as_chunks::<4>().0.iter().enumerate() {
        let k = index as i32 + 1;
        assert_eq!(i32::from_le_bytes(*chunk), (k * k - 3 * k + 1).max(0));
    }
}

#[test]
fn archive_paths_and_symbolic_links_cannot_escape_destination() {
    let temp = Sandbox::new();
    let s = State::new();
    for (i, name) in [
        "../outside.txt",
        "C:/outside.txt",
        "file:stream",
        "NUL.txt",
        "a/../../outside.txt",
        "a\nPath = ../outside.txt",
    ]
    .iter()
    .enumerate()
    {
        let archive = temp.path(&format!("unsafe-{i}.zip"));
        fixture(&archive, &[(name, b"blocked")]);
        assert!(
            extract(&archive, &temp.0, "", &[], &s).is_err(),
            "accepted {name}"
        );
        no_staging(&temp.0);
    }
    let archive = temp.path("links.zip");
    let mut writer = ZipWriter::new(fs::File::create(&archive).unwrap());
    writer
        .add_symlink("link", "../outside.txt", SimpleFileOptions::default())
        .unwrap();
    writer.finish().unwrap();
    assert!(extract(&archive, &temp.0, "", &[], &s).is_err());
    assert!(!temp.path("outside.txt").exists());
    no_staging(&temp.0);
}

#[test]
fn literal_at_names_and_selected_folder_contents_round_trip() {
    let temp = Sandbox::new();
    let s = State::new();
    let input = temp.path("@input.txt");
    fs::write(&input, "another-file.txt\n").unwrap();
    fs::write(temp.path("another-file.txt"), "must not be included").unwrap();
    let archive = temp.path("literal.zip");
    create(&[input], &archive, "zip", 1, "", &s).unwrap();
    let entries = list(&archive, "", &s).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].path, "@input.txt");
    let result = extract(&archive, &temp.0, "", &[], &s).unwrap();
    assert_eq!(
        fs::read_to_string(PathBuf::from(result["path"].as_str().unwrap()).join("@input.txt"))
            .unwrap(),
        "another-file.txt\n"
    );

    let folder = temp.path("documents");
    fs::create_dir(&folder).unwrap();
    fs::create_dir(folder.join("nested")).unwrap();
    fs::write(folder.join("nested/note.txt"), "selected folder").unwrap();
    let archive = temp.path("folder.7z");
    create(&[folder], &archive, "7z", 1, "", &s).unwrap();
    let result = extract(&archive, &temp.0, "", &["documents".into()], &s).unwrap();
    assert_eq!(
        fs::read_to_string(
            PathBuf::from(result["path"].as_str().unwrap()).join("documents/nested/note.txt")
        )
        .unwrap(),
        "selected folder"
    );
}

#[test]
fn rejects_case_collisions_and_cleans_partial_failures() {
    let temp = Sandbox::new();
    let s = State::new();
    let collision = temp.path("collision.zip");
    fixture(&collision, &[("Note.txt", b"one"), ("note.txt", b"two")]);
    assert!(extract(&collision, &temp.0, "", &[], &s).is_err());
    no_staging(&temp.0);
    let conflict = temp.path("conflict.zip");
    fixture(
        &conflict,
        &[("parent", b"file"), ("parent/child", b"child")],
    );
    assert!(extract(&conflict, &temp.0, "", &[], &s).is_err());
    no_staging(&temp.0);
    let broken = temp.path("broken.zip");
    fs::write(&broken, b"not an archive").unwrap();
    assert!(test(&broken, "", &s).is_err());
    assert!(extract(&broken, &temp.0, "", &[], &s).is_err());
    no_staging(&temp.0);
}

#[test]
fn never_replaces_existing_files_or_directories() {
    let temp = Sandbox::new();
    let from = temp.path("new.txt");
    let to = temp.path("existing.txt");
    fs::write(&from, b"new").unwrap();
    fs::write(&to, b"existing").unwrap();
    assert!(publish_new(&from, &to).is_err());
    assert_eq!(fs::read(&to).unwrap(), b"existing");
    assert!(from.exists());
    let from_dir = temp.path("new-folder");
    let to_dir = temp.path("existing-folder");
    fs::create_dir(&from_dir).unwrap();
    fs::create_dir(&to_dir).unwrap();
    assert!(publish_new(&from_dir, &to_dir).is_err());
    assert!(from_dir.is_dir());
    assert!(to_dir.is_dir());
    let archive = temp.path("existing-folder.zip");
    fixture(&archive, &[("hello.txt", b"hello")]);
    let result = extract(&archive, &temp.0, "", &[], &State::new()).unwrap();
    assert_eq!(
        PathBuf::from(result["path"].as_str().unwrap()),
        temp.path("existing-folder (2)")
    );
    assert_eq!(fs::read_dir(&to_dir).unwrap().count(), 0);
}

#[test]
fn wrong_password_does_not_leave_partial_output() {
    let temp = Sandbox::new();
    let s = State::new();
    let input = temp.path("secret.txt");
    fs::write(&input, b"protected bytes").unwrap();
    let archive = temp.path("protected.zip");
    create(&[input], &archive, "zip", 1, "test-only password", &s).unwrap();
    assert!(extract(&archive, &temp.0, "incorrect", &[], &s).is_err());
    no_staging(&temp.0);
    assert!(!temp.path("protected").exists());
}

#[test]
fn cancellation_kills_compression_and_removes_temporary_archive() {
    cancel_creation("7z");
}

#[test]
#[ignore = "requires a separately installed WinRAR Rar.exe"]
fn rar_creation_cancellation_kills_process_and_cleans_output() {
    assert!(rar_path().is_some());
    cancel_creation("rar");
}

fn cancel_creation(format: &'static str) {
    let temp = Sandbox::new();
    let input = temp.path("payload.bin");
    let mut value = 0x12345678u32;
    let mut data = vec![0u8; 8 * 1024 * 1024];
    for byte in &mut data {
        value ^= value << 13;
        value ^= value >> 17;
        value ^= value << 5;
        *byte = value as u8;
    }
    fs::write(&input, data).unwrap();
    let archive = temp.path(&format!("cancelled.{format}"));
    let out = archive.clone();
    let s = State::new();
    s.begin("Starting cancellation test", move |s| {
        create(&[input], &out, format, 9, "", &s)
    })
    .unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !fs::read_dir(&temp.0).unwrap().any(|e| {
        e.unwrap()
            .file_name()
            .to_string_lossy()
            .starts_with(".axentra-")
    }) {
        assert!(
            s.job.lock().unwrap().running,
            "Compression completed before cancellation could be exercised"
        );
        assert!(
            std::time::Instant::now() < deadline,
            "Compression did not start"
        );
        thread::sleep(Duration::from_millis(5));
    }
    s.cancel.store(true, Ordering::SeqCst);
    while s.job.lock().unwrap().running {
        assert!(
            std::time::Instant::now() < deadline,
            "Cancellation did not finish"
        );
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(s.job.lock().unwrap().phase, "cancelled");
    assert!(!archive.exists());
    no_staging(&temp.0);
}

#[test]
fn completed_jobs_have_distinct_stable_ids() {
    let state = State::new();
    let mut previous = String::new();
    for _ in 0..2 {
        state
            .begin("Test", |_| Ok(serde_json::json!({"kind":"test"})))
            .unwrap();
        let id = state.job.lock().unwrap().id.clone();
        assert!(!id.is_empty());
        assert_ne!(id, previous);
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while state.job.lock().unwrap().running {
            assert!(std::time::Instant::now() < deadline);
            thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(state.job.lock().unwrap().id, id);
        previous = id;
    }
}
