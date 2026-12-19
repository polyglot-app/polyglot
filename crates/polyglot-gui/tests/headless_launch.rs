//! Polyglot headless_launch.

mod common;

use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{AppContext as _, TestAppContext, px, size};

#[gpui_kit::test]
fn launches_empty_studio_headless(cx: &mut TestAppContext) {
    let (handle, studio) = common::open_studio_window(cx, size(px(1280.), px(800.)), Vec::new());

    cx.update_window(handle.into(), |_, window, cx| {
        window.render_frame(cx);

        let open_btn = window.find("empty-open-btn");
        assert!(open_btn.visible(), "open project button should be visible");
        assert!(open_btn.bounds().size.width > px(0.));
        assert!(open_btn.bounds().size.height > px(0.));

        let new_btn = window.find("empty-new-btn");
        assert!(new_btn.visible(), "new project button should be visible");
        assert!(new_btn.bounds().size.width > px(0.));
        assert!(new_btn.bounds().size.height > px(0.));
    })
    .expect("headless window update should succeed");

    cx.update(|cx| {
        assert_eq!(studio.read(cx).open_project_count(), 0);
    });
}
