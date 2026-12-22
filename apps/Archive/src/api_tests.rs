use super::*;

fn request(path: &str, origin: Option<&str>, body: Vec<u8>) -> Request<Vec<u8>> {
    let mut builder = Request::builder()
        .method("POST")
        .uri(format!("{ORIGIN}{path}"));
    if let Some(origin) = origin {
        builder = builder.header("Origin", origin);
    }
    builder.body(body).unwrap()
}

#[test]
fn idle_status_uses_boolean_flags_and_has_no_archive() {
    let response = handle(
        request("/api/status", Some(ORIGIN), b"{}".to_vec()),
        &State::new(),
        &rfd::FileDialog::new(),
    );
    assert_eq!(response.status(), 200);
    let status: Value = serde_json::from_slice(response.body()).unwrap();
    assert_eq!(status["job"]["running"], false);
    assert_eq!(status["job"]["phase"], "idle");
    assert!(status["archive"].is_null());
    assert_eq!(status["sources"], json!([]));
}

#[test]
fn api_rejects_external_origins_and_malformed_requests() {
    let s = State::new();
    for origin in [
        None,
        Some("null"),
        Some("http://example.com"),
        Some("http://zip.localhost.evil"),
    ] {
        assert_eq!(
            handle(
                request("/api/status", origin, b"{}".to_vec()),
                &s,
                &rfd::FileDialog::new()
            )
            .status(),
            403
        );
    }
    assert_eq!(
        handle(
            request("/api/status", Some(ORIGIN), vec![b'x'; 1024 * 1024 + 1]),
            &s,
            &rfd::FileDialog::new(),
        )
        .status(),
        403
    );
    assert_eq!(
        handle(
            request("/api/status", Some(ORIGIN), b"bad json".to_vec()),
            &s,
            &rfd::FileDialog::new(),
        )
        .status(),
        400
    );
}

#[test]
fn active_job_rejects_new_work_but_accepts_cancellation() {
    let s = State::new();
    s.job.lock().unwrap().running = true;
    assert!(api("/api/pick-archive", &json!({}), &s, &rfd::FileDialog::new()).is_err());
    assert!(api("/api/cancel", &json!({}), &s, &rfd::FileDialog::new()).is_ok());
    assert!(s.cancel.load(Ordering::SeqCst));
}
