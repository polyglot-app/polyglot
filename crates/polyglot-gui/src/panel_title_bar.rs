//! Shared consistent-height title bar for all docked panels and split editors.

use gpui_kit::base::TestSupportExt as _;
use gpui_kit::component::{ActiveTheme as _, h_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, ElementId, Hsla, InteractiveElement as _, IntoElement, ParentElement as _,
    Pixels, SharedString, StatefulInteractiveElement as _, Styled as _, px, rems,
};

/// Canonical height (in root `rem` units) enforced on every panel title bar so adjacent panels
/// align flush and scale cleanly across user-configured base font sizes (`12px..=22px`).
/// At the default `14px` base font size this equals `36.4px`.
pub const PANEL_TITLE_BAR_HEIGHT_REMS: f32 = 2.6;

/// Consistent-height horizontal title bar with a flexible, truncating left slot and a
/// shrink-protected right action slot.
///
/// Height and vertical padding are intentionally not configurable so panel toolbars cannot drift.
pub struct PanelTitleBar {
    id: ElementId,
    accessibility_id: Option<SharedString>,
    bg: Option<Hsla>,
    left: Vec<AnyElement>,
    right: Vec<AnyElement>,
    left_gap: Pixels,
    right_gap: Pixels,
    test_support: bool,
}

impl PanelTitleBar {
    /// Creates a new [`PanelTitleBar`] with the given element `id`.
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            accessibility_id: None,
            bg: None,
            left: Vec::new(),
            right: Vec::new(),
            left_gap: px(8.0),
            right_gap: px(6.0),
            test_support: false,
        }
    }

    /// Sets an accessibility identifier on the title bar container.
    pub fn accessibility_id(mut self, id: impl Into<SharedString>) -> Self {
        self.accessibility_id = Some(id.into());
        self
    }

    /// Marks the title bar for headless GPUI test lookup (`window.find(...)`).
    pub fn test_support(mut self) -> Self {
        self.test_support = true;
        self
    }

    /// Applies an optional background fill (defaults to transparent / inherits panel background).
    pub fn bg(mut self, color: Hsla) -> Self {
        self.bg = Some(color);
        self
    }

    /// Sets the horizontal gap between items in the left slot.
    pub fn left_gap(mut self, gap: Pixels) -> Self {
        self.left_gap = gap;
        self
    }

    /// Sets the horizontal gap between items in the right action slot.
    pub fn right_gap(mut self, gap: Pixels) -> Self {
        self.right_gap = gap;
        self
    }

    /// Appends an element to the left (title / leading controls) slot.
    pub fn left(mut self, child: impl IntoElement) -> Self {
        self.left.push(child.into_any_element());
        self
    }

    /// Conditionally appends an element to the left slot.
    pub fn left_when(self, condition: bool, f: impl FnOnce() -> AnyElement) -> Self {
        if condition { self.left(f()) } else { self }
    }

    /// Conditionally appends an element to the left slot when `option` is `Some`.
    pub fn left_when_some<T>(self, option: Option<T>, f: impl FnOnce(T) -> AnyElement) -> Self {
        match option {
            Some(v) => self.left(f(v)),
            None => self,
        }
    }

    /// Appends an element to the right (actions / close button) slot.
    pub fn right(mut self, child: impl IntoElement) -> Self {
        self.right.push(child.into_any_element());
        self
    }

    /// Conditionally appends an element to the right slot.
    pub fn right_when(self, condition: bool, f: impl FnOnce() -> AnyElement) -> Self {
        if condition { self.right(f()) } else { self }
    }

    /// Builds the consistent-height title bar element using the active theme.
    pub fn build(self, cx: &App) -> AnyElement {
        let h = rems(PANEL_TITLE_BAR_HEIGHT_REMS);
        let bar = h_flex()
            .id(self.id)
            .w_full()
            .h(h)
            .min_h(h)
            .flex_shrink_0()
            .px_3()
            .border_b_1()
            .border_color(cx.theme().border)
            .items_center()
            .justify_between()
            .gap_2()
            .when_some(self.accessibility_id, |el, a11y| el.accessibility_id(a11y))
            .when_some(self.bg, |el, bg| el.bg(bg))
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(self.left_gap)
                    .children(self.left),
            )
            .when(!self.right.is_empty(), |el| {
                el.child(
                    h_flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap(self.right_gap)
                        .children(self.right),
                )
            });
        if self.test_support {
            bar.test_support().into_any_element()
        } else {
            bar.into_any_element()
        }
    }
}
