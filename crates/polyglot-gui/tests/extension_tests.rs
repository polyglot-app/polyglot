//! Unit and headless GPUI integration tests for the `polyglot-gui` extension API.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui_kit::assets::IconName;
use gpui_kit::base::Root;
use gpui_kit::component::WindowExt as _;
use gpui_kit::test::TestWindowExt as _;
use gpui_kit::{
    AnyElement, App, AppContext as _, Entity, Focusable as _, InteractiveElement as _, IntoElement,
    ParentElement as _, TestAppContext, VisualTestContext, Window, WindowHandle, div,
};
use polyglot_gui::PolyglotStudio;
use polyglot_gui::app_menu::{ExtensionMenuAction, OpenAbout};
use polyglot_gui::command_palette::CommandGroup;
use polyglot_gui::extension::{
    AppBrand, ExtensionCommand, ExtensionMenuItem, ExtensionMenuTarget, ExtensionSettingsTab,
    HostCommand, NoopExtension, NotificationKind, SidebarFooterSlot, SidebarRowContext,
    SidebarRowKind, StudioEvent, StudioExtension, StudioHost, active_brand, active_extension,
    install_extension,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

static TEMP_DIR_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempTestDir(PathBuf);

impl TempTestDir {
    fn new(name: &str) -> Self {
        let seq = TEMP_DIR_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "polyglot-ext-test-{name}-{}-{nanos}-{seq}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).expect("create temp test dir");
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempTestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn write_minimal_project(dir: &Path) -> PathBuf {
    std::fs::create_dir_all(dir.join("locales/en")).unwrap();
    std::fs::create_dir_all(dir.join("locales/fr")).unwrap();
    let cfg = dir.join("polyglot.toml");
    std::fs::write(
        &cfg,
        r#"[project]
name = "ExtTestApp"
source_locale = "en"
source_dir = "locales"
source_format = "mf2"

[[targets]]
id = "fluent"
format = "fluent"
output = "build/fluent"
"#,
    )
    .unwrap();
    std::fs::write(dir.join("locales/en/ui.mf2"), ".message greeting = Hello\n").unwrap();
    std::fs::write(
        dir.join("locales/fr/ui.mf2"),
        ".message greeting = Bonjour\n",
    )
    .unwrap();
    cfg
}

#[derive(Default)]
struct MockProState {
    hosts: Mutex<Vec<StudioHost>>,
    events: Mutex<Vec<StudioEvent>>,
    toolbar_rendered: AtomicBool,
    sidebar_footer_rendered: AtomicBool,
    sidebar_rows_seen: Mutex<Vec<SidebarRowKind>>,
    settings_tab_rendered: AtomicBool,
    settings_profile_extra_rendered: AtomicBool,
    launch_extra_rendered: AtomicBool,
    modal_rendered: Mutex<Vec<String>>,
}

struct MockProExtension {
    state: Arc<MockProState>,
}

impl StudioExtension for MockProExtension {
    fn on_attach(&self, host: StudioHost) {
        self.state.hosts.lock().unwrap().push(host);
    }

    fn on_event(&self, event: StudioEvent) {
        self.state.events.lock().unwrap().push(event);
    }

    fn render_toolbar_status(&self, _window: &mut Window, _cx: &mut App) -> Option<AnyElement> {
        self.state.toolbar_rendered.store(true, Ordering::SeqCst);
        Some(
            div()
                .id("pro-toolbar-sync-status")
                .child("Synced")
                .into_any_element(),
        )
    }

    fn render_sidebar_badge(
        &self,
        row: &SidebarRowContext,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Option<AnyElement> {
        self.state.sidebar_rows_seen.lock().unwrap().push(row.kind);
        if row.kind == SidebarRowKind::Project {
            Some(
                div()
                    .id("pro-project-badge")
                    .child("P2P")
                    .into_any_element(),
            )
        } else {
            None
        }
    }

    fn render_sidebar_footer(&self, _window: &mut Window, _cx: &mut App) -> SidebarFooterSlot {
        self.state
            .sidebar_footer_rendered
            .store(true, Ordering::SeqCst);
        SidebarFooterSlot::Custom(
            div()
                .id("pro-activate-polyglot")
                .child("Activate Polyglot")
                .into_any_element(),
        )
    }

    fn render_settings_profile_extra(
        &self,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Option<AnyElement> {
        self.state
            .settings_profile_extra_rendered
            .store(true, Ordering::SeqCst);
        Some(
            div()
                .id("pro-settings-profile-avatar")
                .child("Profile Photo")
                .into_any_element(),
        )
    }

    fn render_launch_extra(&self, _window: &mut Window, _cx: &mut App) -> Option<AnyElement> {
        self.state
            .launch_extra_rendered
            .store(true, Ordering::SeqCst);
        Some(
            div()
                .id("pro-launch-peers-card")
                .child("Offline")
                .into_any_element(),
        )
    }

    fn settings_tabs(&self) -> Vec<ExtensionSettingsTab> {
        vec![ExtensionSettingsTab {
            id: "pro-sync".to_string(),
            label: "Sync & License".to_string(),
            tooltip: Some("Configure Polyglot Pro P2P sync and license".to_string()),
        }]
    }

    fn render_settings_tab(
        &self,
        tab_id: &str,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Option<AnyElement> {
        if tab_id == "pro-sync" {
            self.state
                .settings_tab_rendered
                .store(true, Ordering::SeqCst);
            Some(
                div()
                    .id("pro-settings-tab-body")
                    .child("Polyglot Pro Sync Settings")
                    .into_any_element(),
            )
        } else {
            None
        }
    }

    fn command_palette_items(&self) -> Vec<ExtensionCommand> {
        vec![ExtensionCommand {
            id: "pro.open-sync-modal".to_string(),
            group: CommandGroup::Projects,
            label: "Pro: Manage Team Sync".to_string(),
            keywords: vec!["sync".to_string(), "p2p".to_string(), "team".to_string()],
            shortcut: Some("Ctrl+Alt+S".to_string()),
            icon: IconName::Globe,
        }]
    }

    fn app_menu_items(&self) -> Vec<ExtensionMenuItem> {
        vec![
            ExtensionMenuItem {
                action_id: "pro.manage-license".to_string(),
                label: "Manage License…".to_string(),
                menu: ExtensionMenuTarget::App,
            },
            ExtensionMenuItem {
                action_id: "pro.sync-now".to_string(),
                label: "Sync Project Now".to_string(),
                menu: ExtensionMenuTarget::Project,
            },
        ]
    }

    fn render_modal(
        &self,
        modal_id: &str,
        _host: &StudioHost,
        _window: &mut Window,
        _cx: &mut App,
    ) -> Option<AnyElement> {
        self.state
            .modal_rendered
            .lock()
            .unwrap()
            .push(modal_id.to_string());
        Some(
            div()
                .id("pro-modal-host")
                .child(format!("Pro Modal: {modal_id}"))
                .into_any_element(),
        )
    }
}

#[test]
fn window_screen_and_dock_layout_state_helpers() {
    use polyglot_gui::{DockLayoutState, ScreenMode, WindowScreen};

    let studio = WindowScreen::default();
    assert_eq!(studio.mode(), ScreenMode::Studio);
    assert!(!studio.is_launch());
    assert!(!studio.is_database_missing());
    assert_eq!(studio.launch_tip_index(), 0);
    assert_eq!(studio.database_missing_error(), None);

    let launch = WindowScreen::Launch { tip_index: 3 };
    assert_eq!(launch.mode(), ScreenMode::Launch);
    assert!(launch.is_launch());
    assert_eq!(launch.launch_tip_index(), 3);

    let missing = WindowScreen::DatabaseMissing {
        error: Some("disk full".to_string()),
    };
    assert_eq!(missing.mode(), ScreenMode::DatabaseMissing);
    assert!(missing.is_database_missing());
    assert_eq!(missing.database_missing_error(), Some("disk full"));

    let mut dock = DockLayoutState {
        left_sidebar_width: 220.,
        notes_panel_width: 300.,
        history_panel_width: 320.,
        ai_panel_width: 360.,
        diagnostics_height: 240.,
        ..DockLayoutState::default()
    };
    assert!(!dock.all_hidden());
    dock.show_sidebar = false;
    dock.show_editor = false;
    dock.show_diagnostics = false;
    dock.show_notes = false;
    dock.show_history = false;
    dock.show_ai_chat = false;
    assert!(dock.all_hidden());
    let clamped = DockLayoutState {
        left_sidebar_width: 10.0,
        diagnostics_height: f32::NAN,
        ..dock
    }
    .clamped();
    assert_eq!(clamped.left_sidebar_width, 170.0);
    assert_eq!(
        clamped.diagnostics_height,
        polyglot_gui::DEFAULT_DIAGNOSTICS_HEIGHT
    );
}

#[test]
fn overlay_stack_orders_tiers_stacks_side_panel_and_modal_and_animates_close() {
    use polyglot_gui::ui_state::{SIDE_PANEL_CLOSE_DURATION, SIDE_PANEL_OPEN_DURATION};
    use polyglot_gui::{EXTENSION_SIDE_PANEL_WIDTH_PX, OverlayId, OverlayStack, OverlayTier};
    use std::time::Instant;

    let mut stack = OverlayStack::default();
    assert!(stack.is_empty());

    // Open in reverse priority order; ordered_entries must still sort SidePanel < Modal < Palette.
    stack.open(OverlayId::CommandPalette, None);
    stack.open(OverlayId::ExtensionModal("share-project".to_string()), None);
    stack.open(
        OverlayId::ExtensionSidePanel("people-and-teams".to_string()),
        None,
    );

    let ordered: Vec<_> = stack
        .ordered_entries()
        .into_iter()
        .map(|e| (e.tier, e.id))
        .collect();
    assert_eq!(
        ordered,
        vec![
            (
                OverlayTier::SidePanel,
                OverlayId::ExtensionSidePanel("people-and-teams".to_string())
            ),
            (
                OverlayTier::Modal,
                OverlayId::ExtensionModal("share-project".to_string())
            ),
            (OverlayTier::CommandPalette, OverlayId::CommandPalette),
        ]
    );
    assert_eq!(stack.active_extension_id(), Some("share-project"));

    // Closing the modal leaves the side panel open underneath.
    let (removed, _) = stack.close_extension_by_id("share-project");
    assert!(removed);
    assert_eq!(stack.active_extension_id(), Some("people-and-teams"));
    assert!(stack.is_open(&OverlayId::ExtensionSidePanel(
        "people-and-teams".to_string()
    )));

    // Settle the side-panel open animation, then close it (starts slide-out instead of instant pop).
    let now_open = Instant::now() + SIDE_PANEL_OPEN_DURATION + std::time::Duration::from_millis(5);
    let (still, closed) = stack.advance_animations(now_open);
    assert!(!still);
    assert!(closed.is_empty());

    let (removed_now, _) = stack.close_extension_by_id("people-and-teams");
    assert!(!removed_now, "side panel close must animate before unmount");
    assert!(!stack.is_open(&OverlayId::ExtensionSidePanel(
        "people-and-teams".to_string()
    )));
    assert!(stack.is_present(&OverlayId::ExtensionSidePanel(
        "people-and-teams".to_string()
    )));

    // Re-opening mid-close smoothly reverses without losing the entry.
    stack.open(
        OverlayId::ExtensionSidePanel("people-and-teams".to_string()),
        None,
    );
    assert!(stack.is_open(&OverlayId::ExtensionSidePanel(
        "people-and-teams".to_string()
    )));

    // Now close to completion and verify advance_animations removes it cleanly.
    let _ = stack.close_extension_by_id("people-and-teams");
    let anim = stack
        .ordered_entries()
        .into_iter()
        .find(|e| e.id == OverlayId::ExtensionSidePanel("people-and-teams".to_string()))
        .and_then(|e| e.anim)
        .expect("closing animation active");
    let (r_end, op_end, done) = anim.sample(
        EXTENSION_SIDE_PANEL_WIDTH_PX,
        anim.started_at + SIDE_PANEL_CLOSE_DURATION + std::time::Duration::from_millis(5),
    );
    assert!(done);
    assert!((r_end + EXTENSION_SIDE_PANEL_WIDTH_PX).abs() < 0.01);
    assert!(op_end <= 0.21);

    let (still_after, finished_closed) = stack.advance_animations(
        anim.started_at + SIDE_PANEL_CLOSE_DURATION + std::time::Duration::from_millis(5),
    );
    assert!(!still_after);
    assert_eq!(finished_closed.len(), 1);
    assert_eq!(
        finished_closed[0].0,
        OverlayId::ExtensionSidePanel("people-and-teams".to_string())
    );
    assert!(!stack.is_present(&OverlayId::ExtensionSidePanel(
        "people-and-teams".to_string()
    )));
}

#[test]
fn app_brand_builders_and_defaults() {
    let default_brand = AppBrand::new();
    assert_eq!(default_brand.product_name, None);
    assert_eq!(default_brand.icon_png, None);
    assert_eq!(default_brand.tagline, None);

    let custom = AppBrand::new()
        .with_product_name("Polyglot Pro")
        .with_edition_label("  Pro  ")
        .with_icon_png(vec![1u8, 2, 3, 4])
        .with_tagline("Commercial team localization studio");
    assert_eq!(custom.product_name.as_deref(), Some("Polyglot Pro"));
    assert_eq!(custom.edition_label.as_deref(), Some("Pro"));
    assert_eq!(custom.icon_png.as_deref(), Some(&[1u8, 2, 3, 4][..]));
    assert_eq!(
        custom.tagline.as_deref(),
        Some("Commercial team localization studio")
    );

    let blank = AppBrand::new()
        .with_product_name("   ")
        .with_edition_label("")
        .with_tagline(" \t ");
    assert_eq!(blank.product_name, None);
    assert_eq!(blank.tagline, None);
}

#[test]
fn studio_host_channel_delivers_all_commands() {
    let (host, mut rx) = StudioHost::channel();
    assert!(host.notify(
        NotificationKind::Success,
        Some("Sync".to_string()),
        "Up to date"
    ));
    assert!(host.reload_project(PathBuf::from("/tmp/demo")));
    assert!(host.open_modal("license-dialog"));
    assert!(host.close_modal());
    assert!(host.refresh_ui());

    assert_eq!(
        rx.try_recv().unwrap(),
        HostCommand::Notify {
            kind: NotificationKind::Success,
            title: Some("Sync".to_string()),
            message: "Up to date".to_string(),
        }
    );
    assert_eq!(
        rx.try_recv().unwrap(),
        HostCommand::ReloadProject {
            root_dir: PathBuf::from("/tmp/demo"),
            touched_keys: None,
        }
    );
    assert_eq!(
        rx.try_recv().unwrap(),
        HostCommand::OpenModal {
            modal_id: "license-dialog".to_string(),
        }
    );
    assert_eq!(rx.try_recv().unwrap(), HostCommand::CloseModal);
    assert_eq!(rx.try_recv().unwrap(), HostCommand::RefreshUi);

    drop(rx);
    assert!(!host.refresh_ui());
}

#[test]
fn hide_sidebar_cta_toggles_visibility_flag() {
    polyglot_gui::set_sidebar_cta_hidden(false);
    assert!(!polyglot_gui::is_sidebar_cta_hidden());
    polyglot_gui::hide_sidebar_cta();
    assert!(polyglot_gui::is_sidebar_cta_hidden());
    polyglot_gui::set_sidebar_cta_hidden(false);
    assert!(!polyglot_gui::is_sidebar_cta_hidden());
}

#[test]
fn sidebar_cta_url_matches_build_profile() {
    #[cfg(debug_assertions)]
    assert_eq!(
        polyglot_gui::SIDEBAR_CTA_URL,
        "https://staging.polyglotstudio.app/upgrade/"
    );
    #[cfg(not(debug_assertions))]
    assert_eq!(
        polyglot_gui::SIDEBAR_CTA_URL,
        "https://polyglotstudio.app/upgrade/"
    );
}

#[test]
fn noop_extension_defaults_are_empty() {
    let noop = NoopExtension;
    let (host, _rx) = StudioHost::channel();
    noop.on_attach(host);
    noop.on_event(StudioEvent::ActionTriggered {
        action_id: "noop".to_string(),
    });
    assert!(noop.settings_tabs().is_empty());
    assert!(noop.command_palette_items().is_empty());
    assert!(noop.app_menu_items().is_empty());
}

#[gpui_kit::test]
fn headless_studio_wires_extension_slots_events_and_host_commands(cx: &mut TestAppContext) {
    cx.update(polyglot_gui::init_gui_kit);

    let state = Arc::new(MockProState::default());
    let brand = AppBrand::new()
        .with_product_name("Polyglot Pro")
        .with_edition_label("Pro")
        .with_tagline("Team localization with P2P sync");
    cx.update(|cx| {
        install_extension(
            brand.clone(),
            Box::new(MockProExtension {
                state: Arc::clone(&state),
            }),
            cx,
        );
        assert_eq!(
            active_brand(cx).product_name.as_deref(),
            Some("Polyglot Pro")
        );
        assert_eq!(active_extension(cx).settings_tabs().len(), 1);
    });

    let tmp = TempTestDir::new("ext-flow");
    let cfg_path = write_minimal_project(tmp.path());

    let studio_slot: Arc<Mutex<Option<Entity<PolyglotStudio>>>> = Arc::new(Mutex::new(None));
    let slot_clone = Arc::clone(&studio_slot);
    let initial_cfg = cfg_path.clone();
    let win: WindowHandle<Root> = cx.add_window(move |window, cx| {
        let studio = cx.new(|cx| PolyglotStudio::new_isolated(vec![initial_cfg], window, cx));
        *slot_clone.lock().unwrap() = Some(studio.clone());
        Root::new(studio, window, cx)
    });
    let mut vcx = VisualTestContext::from_window(win.into(), cx);
    let studio = studio_slot.lock().unwrap().clone().expect("studio entity");

    // Initial render exercises toolbar status slot and sidebar row badge slot.
    vcx.update(|window, cx| {
        window.render_frame(cx);
    });
    assert!(state.toolbar_rendered.load(Ordering::SeqCst));
    assert!(state.sidebar_footer_rendered.load(Ordering::SeqCst));
    assert!(
        state
            .sidebar_rows_seen
            .lock()
            .unwrap()
            .contains(&SidebarRowKind::Project)
    );

    // on_attach captured StudioHost and open_project_path emitted ProjectOpened.
    let host = state
        .hosts
        .lock()
        .unwrap()
        .first()
        .cloned()
        .expect("on_attach should provide StudioHost");
    assert!(
        state.events.lock().unwrap().iter().any(
            |ev| matches!(ev, StudioEvent::ProjectOpened { name, .. } if name == "ExtTestApp")
        )
    );

    // Push HostCommands through the async command bridge.
    assert!(host.notify(
        NotificationKind::Info,
        Some("Pro".to_string()),
        "Peer online"
    ));
    assert!(host.notify(NotificationKind::Success, None, "Synced"));
    assert!(host.notify(NotificationKind::Warning, None, "Conflict resolved"));
    assert!(host.notify(NotificationKind::Error, None, "Offline"));
    assert!(host.reload_project(tmp.path()));
    assert!(host.open_modal("team-sync"));
    assert!(host.refresh_ui());
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
    });
    assert_eq!(
        studio.read_with(&vcx, |s, _| s.active_extension_modal().map(str::to_owned)),
        Some("team-sync".to_string())
    );
    assert!(
        state
            .modal_rendered
            .lock()
            .unwrap()
            .iter()
            .any(|id| id == "team-sync")
    );

    // Close modal via HostCommand.
    assert!(host.close_modal());
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
    });
    assert_eq!(
        studio.read_with(&vcx, |s, _| s.active_extension_modal().map(str::to_owned)),
        None
    );

    // Extra Settings tab renders when opened to tab index 3.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| s.open_settings(3, window, cx));
        window.render_frame(cx);
    });
    assert!(state.settings_tab_rendered.load(Ordering::SeqCst));

    // About dialog renders with custom AppBrand, then close dialogs to return focus to studio.
    vcx.update(|window, cx| {
        window.dispatch_action(Box::new(OpenAbout), cx);
        window.render_frame(cx);
        window.close_dialog(cx);
        window.render_frame(cx);
    });

    // Native menu ExtensionMenuAction dispatches StudioEvent::ActionTriggered.
    vcx.update(|window, cx| {
        let handle = studio.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        window.dispatch_action(
            Box::new(ExtensionMenuAction {
                action_id: "pro.manage-license".to_string(),
            }),
            cx,
        );
        window.render_frame(cx);
    });
    assert!(state.events.lock().unwrap().iter().any(|ev| matches!(
        ev,
        StudioEvent::ActionTriggered { action_id } if action_id == "pro.manage-license"
    )));

    // Command palette filters and renders extension commands; clicking triggers ActionTriggered.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| s.toggle_command_palette(window, cx));
        window.render_frame(cx);
    });
    vcx.simulate_input("team sync");
    vcx.update(|window, cx| {
        window.render_frame(cx);
        window.click("command-palette-item-pro.open-sync-modal", cx);
        window.render_frame(cx);
    });
    assert!(state.events.lock().unwrap().iter().any(|ev| matches!(
        ev,
        StudioEvent::ActionTriggered { action_id } if action_id == "pro.open-sync-modal"
    )));

    // Updating the local user's profile username emits StudioEvent::ProfileUpdated.
    vcx.update(|_window, cx| {
        studio.update(cx, |s, cx| s.set_profile_username("carbon", cx));
    });
    assert!(state.events.lock().unwrap().iter().any(|ev| matches!(
        ev,
        StudioEvent::ProfileUpdated { display_name, .. } if display_name == "carbon"
    )));

    // Typed extension overlay stacking: SidePanel + Modal coexist; closing Modal emits
    // OverlayClosed and keeps SidePanel open underneath; Escape dismisses top extension overlay.
    vcx.update(|window, cx| {
        let host = state.hosts.lock().unwrap().first().unwrap().clone();
        host.open_side_panel("pro-side");
        host.open_overlay("pro-share", polyglot_gui::ExtensionOverlaySlot::Modal);
        window.render_frame(cx);
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            studio
                .read(cx)
                .is_overlay_open(&polyglot_gui::OverlayId::ExtensionSidePanel(
                    "pro-side".to_string()
                ))
        );
        assert!(
            studio
                .read(cx)
                .is_overlay_open(&polyglot_gui::OverlayId::ExtensionModal(
                    "pro-share".to_string()
                ))
        );
        let host = state.hosts.lock().unwrap().first().unwrap().clone();
        host.close_overlay("pro-share");
        window.render_frame(cx);
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            !studio
                .read(cx)
                .is_overlay_open(&polyglot_gui::OverlayId::ExtensionModal(
                    "pro-share".to_string()
                ))
        );
        assert!(
            studio
                .read(cx)
                .is_overlay_open(&polyglot_gui::OverlayId::ExtensionSidePanel(
                    "pro-side".to_string()
                )),
            "closing extension modal must leave extension side panel open underneath"
        );
    });
    assert!(state.events.lock().unwrap().iter().any(|ev| matches!(
        ev,
        StudioEvent::OverlayClosed { id } if id == "pro-share"
    )));

    // Closing project emits ProjectClosed, transitions to ScreenMode::Launch, clears active
    // extension modals, emits ScreenChanged(Launch), and preserves prior dock panel visibility.
    vcx.update(|window, cx| {
        studio.update(cx, |s, cx| {
            s.set_diagnostics_visible(false, cx);
            s.set_history_visible(true, cx);
        });
        state
            .hosts
            .lock()
            .unwrap()
            .first()
            .unwrap()
            .open_modal("pro-sync-modal");
        window.render_frame(cx);
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert_eq!(
            studio.read(cx).active_extension_modal(),
            Some("pro-sync-modal")
        );
        studio.update(cx, |s, cx| s.close_all_project_tabs(window, cx));
        window.render_frame(cx);
        assert!(
            state.launch_extra_rendered.load(Ordering::SeqCst),
            "Launch screen must render extension render_launch_extra below main CTA buttons"
        );
    });
    assert!(
        state
            .events
            .lock()
            .unwrap()
            .iter()
            .any(|ev| matches!(ev, StudioEvent::ProjectClosed { .. }))
    );
    assert!(state.events.lock().unwrap().iter().any(|ev| matches!(
        ev,
        StudioEvent::ScreenChanged {
            mode: polyglot_gui::ScreenMode::Launch
        }
    )));
    vcx.update(|window, cx| {
        assert_eq!(
            studio.read(cx).screen_mode(),
            polyglot_gui::ScreenMode::Launch
        );
        assert_eq!(
            studio.read(cx).active_extension_modal(),
            None,
            "returning to Launch screen must clear active extension modals"
        );
        // Re-opening a project transitions Launch -> Studio and preserves prior dock layout
        // (diagnostics stayed false, history stayed true).
        studio
            .update(cx, |s, cx| s.open_project_path(&cfg_path, window, cx))
            .unwrap();
        window.render_frame(cx);
        assert_eq!(
            studio.read(cx).screen_mode(),
            polyglot_gui::ScreenMode::Studio
        );
        assert!(!studio.read(cx).is_diagnostics_visible());
        assert!(studio.read(cx).is_history_visible());
        studio.update(cx, |s, cx| s.close_all_project_tabs(window, cx));
        window.render_frame(cx);
        assert!(
            state.launch_extra_rendered.load(Ordering::SeqCst),
            "Launch screen must render extension render_launch_extra below main CTA buttons"
        );
    });
    assert!(state.events.lock().unwrap().iter().any(|ev| matches!(
        ev,
        StudioEvent::ScreenChanged {
            mode: polyglot_gui::ScreenMode::Studio
        }
    )));

    // Regression: opening Settings via OpenSettings, editing profile username, hitting Enter,
    // and letting the dialog close must return focus to PolyglotStudio so menu actions and
    // OpenSettings key bindings keep working.
    vcx.update(|window, cx| {
        let handle = studio.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        window.render_frame(cx);
        window.dispatch_action(Box::new(polyglot_gui::app_menu::OpenSettings), cx);
        window.render_frame(cx);
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(window.has_active_dialog(cx), "Settings dialog should open");
        assert!(
            state
                .settings_profile_extra_rendered
                .load(Ordering::SeqCst),
            "Settings General → Profile section should render extension render_settings_profile_extra"
        );
        window
            .within("settings-profile-username-wrap")
            .click("input-state", cx);
        window.render_frame(cx);
    });
    vcx.simulate_input("new-name");
    vcx.simulate_keystrokes("enter");
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        if window.has_active_dialog(cx) {
            window.close_dialog(cx);
        }
        window.render_frame(cx);
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            !window.has_active_dialog(cx),
            "Settings dialog should be closed"
        );
        assert!(
            studio.read(cx).focus_handle(cx).contains_focused(window, cx),
            "PolyglotStudio must retain focus after closing Settings so menu items and key bindings stay enabled"
        );
        // Dispatching OpenSettings again must re-open the dialog without clicking the window.
        window.dispatch_action(Box::new(polyglot_gui::app_menu::OpenSettings), cx);
        window.render_frame(cx);
    });
    vcx.run_until_parked();
    vcx.update(|window, cx| {
        window.render_frame(cx);
        assert!(
            window.has_active_dialog(cx),
            "OpenSettings key binding must still work after editing profile name + Enter"
        );
    });
}
