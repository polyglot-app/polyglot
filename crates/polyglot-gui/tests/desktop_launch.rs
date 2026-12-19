//! Polyglot desktop_launch.

mod common;

use common::driver::DriverSession;
use serde_json::Value;
use std::path::Path;

#[test]
fn launches_empty_studio_in_desktop_window() {
    let bin = Path::new(env!("CARGO_BIN_EXE_polyglot-gui"));
    let mut session = DriverSession::launch_isolated(bin, "1280x800", &[]);

    let windows = session.send("windows");
    assert_eq!(
        windows.get("ok").and_then(Value::as_bool),
        Some(true),
        "windows command failed: {windows}"
    );
    let window_list = windows
        .get("windows")
        .and_then(Value::as_array)
        .expect("windows reply should include windows array");
    assert!(
        !window_list.is_empty(),
        "expected at least one open window, got: {windows}"
    );

    for id in ["empty-open-btn", "empty-new-btn"] {
        let reply = session.send(&format!("find id:{id}"));
        assert_eq!(
            reply.get("ok").and_then(Value::as_bool),
            Some(true),
            "find id:{id} failed: {reply}"
        );
        let elements = reply
            .get("elements")
            .and_then(Value::as_array)
            .expect("find reply should include elements array");
        assert_eq!(
            elements.len(),
            1,
            "expected exactly one `{id}` element, got: {reply}"
        );
        let elem = &elements[0];
        assert_eq!(
            elem.get("visible").and_then(Value::as_bool),
            Some(true),
            "`{id}` should be visible: {elem}"
        );
        let width = elem["bounds"]["width"].as_f64().unwrap_or(0.0);
        let height = elem["bounds"]["height"].as_f64().unwrap_or(0.0);
        assert!(
            width > 0.0 && height > 0.0,
            "`{id}` should have non-zero bounds: {elem}"
        );
    }

    session.quit();
}
