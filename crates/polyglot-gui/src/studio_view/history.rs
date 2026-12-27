use super::*;

/// Number of history items fetched per lazy-loaded page.
pub(super) const HISTORY_PAGE_SIZE: usize = 50;

/// Maximum number of recently visited scopes cached in memory for instant language/tab switching.
pub(super) const HISTORY_CACHE_CAPACITY: usize = 8;

/// Short debounce (ms) coalescing rapid tree/tab switches before spawning a SQLite read.
pub(super) const HISTORY_SWITCH_DEBOUNCE_MS: u64 = 50;

/// Debounce (ms) coalescing keystrokes in the History search input before re-querying SQLite.
pub(super) const HISTORY_SEARCH_DEBOUNCE_MS: u64 = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum HistoryRefreshReason {
    Navigation,
    ExplicitControl,
    SearchQuery,
    DataChanged,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum HistoryLocaleKey {
    Workspace(PathBuf),
    Project(PathBuf),
}

#[derive(Clone, Copy)]
pub(super) struct HistoryPaginationCursor {
    pub(super) locale_before_row_id: Option<i64>,
    pub(super) glossary_before_row_id: Option<i64>,
}

#[derive(Clone)]
pub(super) struct HistoryPageResult {
    pub(super) snapshot: HistorySnapshot,
    pub(super) next_cursor: Option<HistoryPaginationCursor>,
    pub(super) has_more: bool,
}

#[derive(Clone)]
pub(super) struct CachedHistoryPage {
    pub(super) scope: crate::history_panel::HistoryScope,
    pub(super) filter: crate::history_panel::HistoryFilter,
    pub(super) edited_only: bool,
    pub(super) entry_key_filter: Option<String>,
    pub(super) search_query: String,
    pub(super) page: HistoryPageResult,
}

pub(super) enum HistoryRefreshRequest {
    Empty,
    Glossary {
        glossary_id: String,
    },
    Workspace {
        workspace_root: PathBuf,
        workspace_name: String,
        locale: Option<String>,
        available_locales: Vec<String>,
        members: Vec<(PathBuf, String)>,
    },
    Locale {
        project_root: PathBuf,
        project_name: String,
        locale: Option<String>,
        available_locales: Vec<String>,
        is_source: bool,
    },
    LocaleEntry {
        project_root: PathBuf,
        project_name: String,
        locale: Option<String>,
        available_locales: Vec<String>,
        is_source: bool,
        entry_key: String,
        is_document: bool,
    },
}

impl HistoryRefreshRequest {
    pub(super) fn entry_key_filter(&self) -> Option<&str> {
        match self {
            Self::LocaleEntry { entry_key, .. } => Some(entry_key.as_str()),
            _ => None,
        }
    }

    pub(super) fn target_scope(&self) -> Option<crate::history_panel::HistoryScope> {
        match self {
            Self::Empty => None,
            Self::Glossary { glossary_id } => Some(crate::history_panel::HistoryScope::Glossary {
                glossary_id: glossary_id.clone(),
                glossary_name: glossary_id.clone(),
            }),
            Self::Workspace {
                workspace_root,
                workspace_name,
                locale,
                available_locales,
                ..
            } => Some(crate::history_panel::HistoryScope::Workspace {
                workspace_root: workspace_root.clone(),
                workspace_name: workspace_name.clone(),
                locale: locale.clone(),
                available_locales: available_locales.clone(),
            }),
            Self::Locale {
                project_root,
                project_name,
                locale,
                available_locales,
                is_source,
            }
            | Self::LocaleEntry {
                project_root,
                project_name,
                locale,
                available_locales,
                is_source,
                ..
            } => Some(crate::history_panel::HistoryScope::Locale {
                project_root: project_root.clone(),
                project_name: project_name.clone(),
                locale: locale.clone(),
                available_locales: available_locales.clone(),
                is_source: *is_source,
            }),
        }
    }
}

#[derive(Clone)]
pub(super) enum HistorySnapshot {
    Empty,
    Glossary {
        glossary_id: String,
        glossary_name: String,
        items: Vec<polyglot_lib::GlossaryHistoryItem>,
    },
    Workspace {
        workspace_root: PathBuf,
        workspace_name: String,
        locale: Option<String>,
        available_locales: Vec<String>,
        items: Vec<crate::history_panel::WorkspaceHistoryItem>,
        glossary_items: Vec<polyglot_lib::GlossaryHistoryItem>,
    },
    Locale {
        project_root: PathBuf,
        project_name: String,
        locale: Option<String>,
        available_locales: Vec<String>,
        is_source: bool,
        items: Vec<polyglot_lib::LocaleHistoryItem>,
        glossary_items: Vec<polyglot_lib::GlossaryHistoryItem>,
    },
}

impl HistorySnapshot {
    pub(super) fn scope(&self) -> Option<crate::history_panel::HistoryScope> {
        match self {
            Self::Empty => None,
            Self::Glossary {
                glossary_id,
                glossary_name,
                ..
            } => Some(crate::history_panel::HistoryScope::Glossary {
                glossary_id: glossary_id.clone(),
                glossary_name: glossary_name.clone(),
            }),
            Self::Workspace {
                workspace_root,
                workspace_name,
                locale,
                available_locales,
                ..
            } => Some(crate::history_panel::HistoryScope::Workspace {
                workspace_root: workspace_root.clone(),
                workspace_name: workspace_name.clone(),
                locale: locale.clone(),
                available_locales: available_locales.clone(),
            }),
            Self::Locale {
                project_root,
                project_name,
                locale,
                available_locales,
                is_source,
                ..
            } => Some(crate::history_panel::HistoryScope::Locale {
                project_root: project_root.clone(),
                project_name: project_name.clone(),
                locale: locale.clone(),
                available_locales: available_locales.clone(),
                is_source: *is_source,
            }),
        }
    }
}

pub(super) fn load_current_history_item_text_fast(
    db_path: Option<&Path>,
    root: &Path,
    source_dir: &Path,
    locale: &str,
    entry_key: &str,
    kind: polyglot_lib::HistoryItemKind,
) -> String {
    if kind == polyglot_lib::HistoryItemKind::Document {
        let disk_path = root.join(source_dir).join(locale).join(entry_key);
        if let Ok(raw) = std::fs::read_to_string(&disk_path) {
            return raw.replace("\r\n", "\n");
        }
    }
    load_current_history_item_text(db_path, root, locale, entry_key, kind)
}

pub(super) fn load_current_history_item_text(
    db_path: Option<&Path>,
    root: &Path,
    locale: &str,
    entry_key: &str,
    kind: polyglot_lib::HistoryItemKind,
) -> String {
    let Ok(store) = open_store_for_path(db_path) else {
        return String::new();
    };
    let Ok(Some(rec)) = store.get_project_by_root(root) else {
        return String::new();
    };
    store
        .read_current_locale_item_value(rec.id, locale, entry_key, kind)
        .ok()
        .flatten()
        .unwrap_or_default()
}

#[allow(clippy::too_many_arguments)]
fn load_historical_item_text(
    db_path: Option<&Path>,
    root: &Path,
    locale: &str,
    entry_key: &str,
    attribute_name: Option<&str>,
    kind: polyglot_lib::HistoryItemKind,
    change_hash_hex: &str,
    restore_deleted_previous: bool,
) -> Option<String> {
    let store = open_store_for_path(db_path).ok()?;
    let rec = store.get_project_by_root(root).ok().flatten()?;
    store
        .read_historical_locale_item_value(
            rec.id,
            locale,
            entry_key,
            attribute_name,
            kind,
            change_hash_hex,
            restore_deleted_previous,
        )
        .ok()
        .flatten()
}

pub(super) fn open_store_for_path(
    db_path: Option<&Path>,
) -> std::result::Result<TranslationStore, polyglot_lib::PolyglotError> {
    match db_path {
        Some(path) => TranslationStore::open_at(path),
        None => TranslationStore::open_default(),
    }
}

pub(super) fn empty_history_page(req: HistoryRefreshRequest) -> HistoryPageResult {
    let snapshot = match req {
        HistoryRefreshRequest::Empty => HistorySnapshot::Empty,
        HistoryRefreshRequest::Glossary { glossary_id } => HistorySnapshot::Glossary {
            glossary_name: glossary_id.clone(),
            glossary_id,
            items: Vec::new(),
        },
        HistoryRefreshRequest::Workspace {
            workspace_root,
            workspace_name,
            locale,
            available_locales,
            ..
        } => HistorySnapshot::Workspace {
            workspace_root,
            workspace_name,
            locale,
            available_locales,
            items: Vec::new(),
            glossary_items: Vec::new(),
        },
        HistoryRefreshRequest::Locale {
            project_root,
            project_name,
            locale,
            available_locales,
            is_source,
        }
        | HistoryRefreshRequest::LocaleEntry {
            project_root,
            project_name,
            locale,
            available_locales,
            is_source,
            ..
        } => HistorySnapshot::Locale {
            project_root,
            project_name,
            locale,
            available_locales,
            is_source,
            items: Vec::new(),
            glossary_items: Vec::new(),
        },
    };
    HistoryPageResult {
        snapshot,
        next_cursor: None,
        has_more: false,
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn load_history_page(
    db_path: Option<&Path>,
    req: HistoryRefreshRequest,
    cursor: Option<HistoryPaginationCursor>,
    page_size: usize,
    filter: crate::history_panel::HistoryFilter,
    edited_only: bool,
    search_query: &str,
) -> HistoryPageResult {
    if matches!(req, HistoryRefreshRequest::Empty) {
        return empty_history_page(req);
    }
    match open_store_for_path(db_path) {
        Ok(store) => load_history_page_from_store(
            &store,
            req,
            cursor,
            page_size,
            filter,
            edited_only,
            search_query,
        ),
        Err(_) => empty_history_page(req),
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn load_history_page_from_store(
    store: &TranslationStore,
    req: HistoryRefreshRequest,
    cursor: Option<HistoryPaginationCursor>,
    page_size: usize,
    filter: crate::history_panel::HistoryFilter,
    edited_only: bool,
    search_query: &str,
) -> HistoryPageResult {
    let locale_before = cursor.and_then(|c| c.locale_before_row_id);
    let glossary_before = cursor.and_then(|c| c.glossary_before_row_id);
    let search_opt = (!search_query.trim().is_empty()).then(|| search_query.trim().to_string());
    match req {
        HistoryRefreshRequest::Empty => empty_history_page(HistoryRefreshRequest::Empty),
        HistoryRefreshRequest::Glossary { glossary_id } => {
            let glossary_name = store
                .get_glossary(&glossary_id)
                .ok()
                .flatten()
                .map(|g| g.name)
                .unwrap_or_else(|| glossary_id.clone());
            let page = store
                .query_glossary_history_page(
                    &glossary_id,
                    edited_only,
                    search_opt.as_deref(),
                    glossary_before,
                    page_size,
                )
                .ok();
            let (items, next_cursor, has_more) = match page {
                Some(p) => (
                    p.items,
                    p.next_before_row_id.map(|id| HistoryPaginationCursor {
                        locale_before_row_id: None,
                        glossary_before_row_id: Some(id),
                    }),
                    p.has_more,
                ),
                None => (Vec::new(), None, false),
            };
            HistoryPageResult {
                snapshot: HistorySnapshot::Glossary {
                    glossary_id,
                    glossary_name,
                    items,
                },
                next_cursor,
                has_more,
            }
        }
        HistoryRefreshRequest::Workspace {
            workspace_root,
            workspace_name,
            locale,
            available_locales,
            members,
        } => {
            let mut id_to_member: HashMap<i64, (PathBuf, String)> = HashMap::new();
            let mut project_ids = Vec::with_capacity(members.len());
            for (project_root, project_name) in members {
                if let Ok(Some(rec)) = store.get_project_by_root(&project_root) {
                    project_ids.push(rec.id);
                    id_to_member.insert(rec.id, (project_root, project_name));
                }
            }
            let load_locale = filter != crate::history_panel::HistoryFilter::Terms
                && (cursor.is_none() || locale_before.is_some());
            let (items, next_loc_id, loc_more) = if load_locale {
                let query = polyglot_lib::LocaleHistoryQuery {
                    kinds: filter.to_locale_kinds(),
                    edited_only,
                    entry_key: None,
                    search_query: search_opt.clone(),
                    before_row_id: locale_before,
                    page_size,
                };
                match store
                    .query_workspace_history_page(&project_ids, locale.as_deref(), &query)
                    .ok()
                {
                    Some(p) => {
                        let mapped = p
                            .items
                            .into_iter()
                            .filter_map(|rec| {
                                let (project_root, project_name) =
                                    id_to_member.get(&rec.project_id)?.clone();
                                Some(crate::history_panel::WorkspaceHistoryItem {
                                    project_root,
                                    project_name,
                                    item: rec.item,
                                })
                            })
                            .collect();
                        (mapped, p.next_before_row_id, p.has_more)
                    }
                    None => (Vec::new(), None, false),
                }
            } else {
                (Vec::new(), None, false)
            };
            let load_terms =
                filter.includes_glossary_terms() && (cursor.is_none() || glossary_before.is_some());
            let (glossary_items, next_gl_id, gl_more) = if load_terms {
                let gids = store
                    .list_glossary_ids_for_projects(&project_ids)
                    .unwrap_or_default();
                match store
                    .query_glossaries_history_page(
                        &gids,
                        locale.as_deref(),
                        edited_only,
                        search_opt.as_deref(),
                        glossary_before,
                        page_size,
                    )
                    .ok()
                {
                    Some(p) => (p.items, p.next_before_row_id, p.has_more),
                    None => (Vec::new(), None, false),
                }
            } else {
                (Vec::new(), None, false)
            };
            let has_more = loc_more || gl_more;
            let next_cursor = has_more.then_some(HistoryPaginationCursor {
                locale_before_row_id: next_loc_id,
                glossary_before_row_id: next_gl_id,
            });
            HistoryPageResult {
                snapshot: HistorySnapshot::Workspace {
                    workspace_root,
                    workspace_name,
                    locale,
                    available_locales,
                    items,
                    glossary_items,
                },
                next_cursor,
                has_more,
            }
        }
        HistoryRefreshRequest::Locale {
            project_root,
            project_name,
            locale,
            available_locales,
            is_source,
        } => {
            let project_id = store
                .get_project_by_root(&project_root)
                .ok()
                .flatten()
                .map(|r| r.id);
            let load_locale = filter != crate::history_panel::HistoryFilter::Terms
                && (cursor.is_none() || locale_before.is_some());
            let (items, next_loc_id, loc_more) = if load_locale && let Some(pid) = project_id {
                let query = polyglot_lib::LocaleHistoryQuery {
                    kinds: filter.to_locale_kinds(),
                    edited_only,
                    entry_key: None,
                    search_query: search_opt.clone(),
                    before_row_id: locale_before,
                    page_size,
                };
                match store
                    .query_locale_history_page(pid, locale.as_deref(), &query)
                    .ok()
                {
                    Some(p) => (p.items, p.next_before_row_id, p.has_more),
                    None => (Vec::new(), None, false),
                }
            } else {
                (Vec::new(), None, false)
            };
            let load_terms =
                filter.includes_glossary_terms() && (cursor.is_none() || glossary_before.is_some());
            let (glossary_items, next_gl_id, gl_more) = if load_terms && let Some(pid) = project_id
            {
                let gids = store
                    .list_glossary_ids_for_projects(&[pid])
                    .unwrap_or_default();
                match store
                    .query_glossaries_history_page(
                        &gids,
                        locale.as_deref(),
                        edited_only,
                        search_opt.as_deref(),
                        glossary_before,
                        page_size,
                    )
                    .ok()
                {
                    Some(p) => (p.items, p.next_before_row_id, p.has_more),
                    None => (Vec::new(), None, false),
                }
            } else {
                (Vec::new(), None, false)
            };
            let has_more = loc_more || gl_more;
            let next_cursor = has_more.then_some(HistoryPaginationCursor {
                locale_before_row_id: next_loc_id,
                glossary_before_row_id: next_gl_id,
            });
            HistoryPageResult {
                snapshot: HistorySnapshot::Locale {
                    project_root,
                    project_name,
                    locale,
                    available_locales,
                    is_source,
                    items,
                    glossary_items,
                },
                next_cursor,
                has_more,
            }
        }
        HistoryRefreshRequest::LocaleEntry {
            project_root,
            project_name,
            locale,
            available_locales,
            is_source,
            entry_key,
            is_document,
        } => {
            let kinds = if is_document {
                Some(vec![polyglot_lib::HistoryItemKind::Document])
            } else {
                Some(vec![
                    polyglot_lib::HistoryItemKind::Message,
                    polyglot_lib::HistoryItemKind::Attribute,
                    polyglot_lib::HistoryItemKind::Term,
                    polyglot_lib::HistoryItemKind::Note,
                ])
            };
            let query = polyglot_lib::LocaleHistoryQuery {
                kinds,
                edited_only: false,
                entry_key: Some(entry_key),
                search_query: None,
                before_row_id: locale_before,
                page_size,
            };
            let page = store
                .get_project_by_root(&project_root)
                .ok()
                .flatten()
                .and_then(|rec| {
                    store
                        .query_locale_history_page(rec.id, locale.as_deref(), &query)
                        .ok()
                });
            let (items, next_cursor, has_more) = match page {
                Some(p) => (
                    p.items,
                    p.next_before_row_id.map(|id| HistoryPaginationCursor {
                        locale_before_row_id: Some(id),
                        glossary_before_row_id: None,
                    }),
                    p.has_more,
                ),
                None => (Vec::new(), None, false),
            };
            HistoryPageResult {
                snapshot: HistorySnapshot::Locale {
                    project_root,
                    project_name,
                    locale,
                    available_locales,
                    is_source,
                    items,
                    glossary_items: Vec::new(),
                },
                next_cursor,
                has_more,
            }
        }
    }
}

impl PolyglotStudio {
    /// Shows or hides the History & Time Travel right-hand sidebar and refreshes its scope.
    pub fn set_history_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.show_history = visible;
        if visible {
            let locked = self.is_active_project_ai_locked();
            self.history_panel
                .update(cx, |panel, cx| panel.set_readonly(locked, cx));
            self.schedule_history_refresh(HistoryRefreshReason::ExplicitControl, cx);
        } else {
            self.history_refresh_task = None;
            self.history_load_more_task = None;
            if self.history_entry_key_filter.take().is_some() {
                self.history_panel
                    .update(cx, |panel, cx| panel.clear_pinned_entry_key(cx));
            }
        }
        self.sync_app_menus(cx);
        self.persist_session(cx);
        cx.notify();
    }

    /// Opens the History & Time Travel sidebar filtered to a specific message key (and optional
    /// locale), using the fast single-key Automerge query path.
    pub fn open_message_history(
        &mut self,
        project_ix: Option<usize>,
        key: String,
        locale: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(proj_ix) = project_ix.or(self.model.active_project_ix) else {
            return;
        };
        let Some(proj) = self.model.projects.get(proj_ix) else {
            return;
        };
        let project_root = proj.root_dir.clone();
        let selected_loc = locale.filter(|loc| {
            proj.config.project.locales.contains(loc) || proj.config.project.source_locale == *loc
        });
        self.history_selected_locales.insert(
            HistoryLocaleKey::Project(project_root.clone()),
            selected_loc,
        );
        self.history_entry_key_filter = Some((project_root, key.clone(), false));
        self.show_history = true;
        let locked = self.is_active_project_ai_locked();
        if self.history_filter == crate::history_panel::HistoryFilter::Documents {
            self.history_filter = crate::history_panel::HistoryFilter::Messages;
        }
        let active_filter = self.history_filter;
        self.history_search_query = key.clone();
        self.history_panel.update(cx, |panel, cx| {
            panel.set_readonly(locked, cx);
            panel.set_filter(active_filter, cx);
            panel.set_pinned_entry_key(Some(key), window, cx);
        });
        self.schedule_history_refresh(HistoryRefreshReason::ExplicitControl, cx);
        self.sync_app_menus(cx);
        self.persist_session(cx);
        cx.notify();
    }

    /// Opens the History & Time Travel sidebar filtered to a specific plain-text document
    /// (`rel_path`) and optional locale, switching to the Documents tab and using the fast
    /// single-document Automerge query path.
    pub fn open_document_history(
        &mut self,
        project_ix: Option<usize>,
        rel_path: String,
        locale: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(proj_ix) = project_ix.or(self.model.active_project_ix) else {
            return;
        };
        let Some(proj) = self.model.projects.get(proj_ix) else {
            return;
        };
        let project_root = proj.root_dir.clone();
        let selected_loc = locale.filter(|loc| {
            proj.config.project.locales.contains(loc) || proj.config.project.source_locale == *loc
        });
        self.history_selected_locales.insert(
            HistoryLocaleKey::Project(project_root.clone()),
            selected_loc,
        );
        self.history_entry_key_filter = Some((project_root, rel_path.clone(), true));
        self.show_history = true;
        let locked = self.is_active_project_ai_locked();
        self.history_filter = crate::history_panel::HistoryFilter::Documents;
        self.history_search_query = rel_path.clone();
        self.history_panel.update(cx, |panel, cx| {
            panel.set_readonly(locked, cx);
            panel.set_filter(crate::history_panel::HistoryFilter::Documents, cx);
            panel.set_pinned_entry_key(Some(rel_path), window, cx);
        });
        self.schedule_history_refresh(HistoryRefreshReason::ExplicitControl, cx);
        self.sync_app_menus(cx);
        self.persist_session(cx);
        cx.notify();
    }

    pub(super) fn workspace_history_refresh_request(
        &self,
        ws_ix: usize,
    ) -> Option<HistoryRefreshRequest> {
        let ws = self.model.workspaces.get(ws_ix)?;
        let mut members = Vec::new();
        let mut available_locales: Vec<String> = Vec::new();
        for proj_ix in self.model.workspace_member_project_indices(ws_ix) {
            let Some(proj) = self.model.projects.get(proj_ix) else {
                continue;
            };
            if !proj.is_configured || proj.is_missing {
                continue;
            }
            members.push((proj.root_dir.clone(), proj.config.project.name.clone()));
            if !available_locales.contains(&proj.config.project.source_locale) {
                available_locales.push(proj.config.project.source_locale.clone());
            }
            for loc in &proj.config.project.locales {
                if !available_locales.contains(loc) {
                    available_locales.push(loc.clone());
                }
            }
        }
        let ws_key = HistoryLocaleKey::Workspace(ws.root_dir.clone());
        let locale = self
            .history_selected_locales
            .get(&ws_key)
            .and_then(|opt| opt.as_ref())
            .filter(|loc| available_locales.contains(loc))
            .cloned();
        Some(HistoryRefreshRequest::Workspace {
            workspace_root: ws.root_dir.clone(),
            workspace_name: ws.name.clone(),
            locale,
            available_locales,
            members,
        })
    }

    pub(super) fn current_history_refresh_request(&self) -> HistoryRefreshRequest {
        if let Some((ref pinned_root, ref entry_key, is_document)) = self.history_entry_key_filter
            && let Some(proj) = self
                .model
                .projects
                .iter()
                .find(|p| &p.root_dir == pinned_root)
        {
            let proj_key = HistoryLocaleKey::Project(proj.root_dir.clone());
            let active_locale = self
                .history_selected_locales
                .get(&proj_key)
                .and_then(|opt| opt.as_ref())
                .filter(|loc| {
                    proj.config.project.locales.contains(loc)
                        || proj.config.project.source_locale == **loc
                })
                .cloned();
            let is_source =
                active_locale.as_deref() == Some(proj.config.project.source_locale.as_str());
            return HistoryRefreshRequest::LocaleEntry {
                project_root: proj.root_dir.clone(),
                project_name: proj.config.project.name.clone(),
                is_source,
                locale: active_locale,
                available_locales: proj.config.project.locales.clone(),
                entry_key: entry_key.clone(),
                is_document,
            };
        }

        if let Some(ws_ix) = self.model.active_workspace_summary_ix
            && let Some(req) = self.workspace_history_refresh_request(ws_ix)
        {
            return req;
        }

        let Some(proj) = self.model.active_project() else {
            return HistoryRefreshRequest::Empty;
        };
        if let Some(ActiveDocument::Glossary { glossary_id }) = &proj.active_doc {
            return HistoryRefreshRequest::Glossary {
                glossary_id: glossary_id.clone(),
            };
        }
        let proj_key = HistoryLocaleKey::Project(proj.root_dir.clone());
        let active_locale = self
            .history_selected_locales
            .get(&proj_key)
            .and_then(|opt| opt.as_ref())
            .filter(|loc| {
                proj.config.project.locales.contains(loc)
                    || proj.config.project.source_locale == **loc
            })
            .cloned();
        let is_source =
            active_locale.as_deref() == Some(proj.config.project.source_locale.as_str());
        HistoryRefreshRequest::Locale {
            project_root: proj.root_dir.clone(),
            project_name: proj.config.project.name.clone(),
            is_source,
            locale: active_locale,
            available_locales: proj.config.project.locales.clone(),
        }
    }

    pub(super) fn remember_history_locale_for_current_scope(&mut self, locale: Option<String>) {
        if let Some((ref pinned_root, _, _)) = self.history_entry_key_filter {
            self.history_selected_locales
                .insert(HistoryLocaleKey::Project(pinned_root.clone()), locale);
            return;
        }
        if let Some(ws_ix) = self.model.active_workspace_summary_ix
            && let Some(ws) = self.model.workspaces.get(ws_ix)
        {
            self.history_selected_locales
                .insert(HistoryLocaleKey::Workspace(ws.root_dir.clone()), locale);
            return;
        }
        if let Some(proj) = self.model.active_project() {
            self.history_selected_locales
                .insert(HistoryLocaleKey::Project(proj.root_dir.clone()), locale);
        }
    }

    pub(super) fn invalidate_history_cache(&mut self) {
        self.history_page_cache.clear();
    }

    pub(super) fn invalidate_history_cache_for_locale(
        &mut self,
        project_root: &Path,
        locale: &str,
    ) {
        self.history_page_cache.retain(|c| match &c.scope {
            crate::history_panel::HistoryScope::Locale {
                project_root: r,
                locale: l,
                ..
            } => !(r == project_root && (l.is_none() || l.as_deref() == Some(locale))),
            crate::history_panel::HistoryScope::Workspace { locale: l, .. } => {
                l.is_some() && l.as_deref() != Some(locale)
            }
            _ => true,
        });
    }

    pub(super) fn invalidate_history_cache_for_glossary(&mut self, glossary_id: &str) {
        self.history_page_cache.retain(|c| match &c.scope {
            crate::history_panel::HistoryScope::Glossary {
                glossary_id: gid, ..
            } => gid != glossary_id,
            crate::history_panel::HistoryScope::Locale { .. }
            | crate::history_panel::HistoryScope::Workspace { .. } => {
                !c.filter.includes_glossary_terms()
            }
            _ => true,
        });
    }

    pub(super) fn cache_history_page(
        &mut self,
        page: &HistoryPageResult,
        filter: crate::history_panel::HistoryFilter,
        edited_only: bool,
        entry_key_filter: Option<&str>,
        search_query: &str,
    ) {
        let Some(scope) = page.snapshot.scope() else {
            return;
        };
        let cache_edited_only = if entry_key_filter.is_some() {
            false
        } else {
            edited_only
        };
        let key_owned = entry_key_filter.map(str::to_string);
        let search_owned = search_query.trim().to_string();
        self.history_page_cache.retain(|c| {
            !(c.scope == scope
                && c.filter == filter
                && c.edited_only == cache_edited_only
                && c.entry_key_filter == key_owned
                && c.search_query == search_owned)
        });
        self.history_page_cache.insert(
            0,
            CachedHistoryPage {
                scope,
                filter,
                edited_only: cache_edited_only,
                entry_key_filter: key_owned,
                search_query: search_owned,
                page: page.clone(),
            },
        );
        if self.history_page_cache.len() > HISTORY_CACHE_CAPACITY {
            self.history_page_cache.truncate(HISTORY_CACHE_CAPACITY);
        }
    }

    pub(super) fn lookup_cached_history_page(
        &mut self,
        scope: &crate::history_panel::HistoryScope,
        filter: crate::history_panel::HistoryFilter,
        edited_only: bool,
        entry_key_filter: Option<&str>,
        search_query: &str,
    ) -> Option<HistoryPageResult> {
        let cache_edited_only = if entry_key_filter.is_some() {
            false
        } else {
            edited_only
        };
        let search_trimmed = search_query.trim();
        let pos = self.history_page_cache.iter().position(|c| {
            &c.scope == scope
                && c.filter == filter
                && c.edited_only == cache_edited_only
                && c.entry_key_filter.as_deref() == entry_key_filter
                && c.search_query == search_trimmed
        })?;
        let entry = self.history_page_cache.remove(pos);
        let page = entry.page.clone();
        self.history_page_cache.insert(0, entry);
        Some(page)
    }

    pub(super) fn apply_history_page(
        &mut self,
        page: HistoryPageResult,
        append: bool,
        cx: &mut Context<Self>,
    ) {
        self.history_cursor = page.next_cursor;
        let has_more = page.has_more;
        match page.snapshot {
            HistorySnapshot::Empty => {
                self.history_panel.update(cx, |p, cx| p.set_empty(cx));
            }
            HistorySnapshot::Glossary {
                glossary_id,
                glossary_name,
                items,
            } => {
                self.history_panel.update(cx, |p, cx| {
                    if append {
                        p.append_glossary_history_page(items, has_more, cx);
                    } else {
                        p.set_glossary_history_page(
                            glossary_id,
                            glossary_name,
                            items,
                            has_more,
                            cx,
                        );
                    }
                });
            }
            HistorySnapshot::Workspace {
                workspace_root,
                workspace_name,
                locale,
                available_locales,
                items,
                glossary_items,
            } => {
                self.history_panel.update(cx, |p, cx| {
                    if append {
                        p.append_workspace_history_with_terms_page(
                            items,
                            glossary_items,
                            has_more,
                            cx,
                        );
                    } else {
                        p.set_workspace_history_with_terms_page(
                            workspace_root,
                            workspace_name,
                            locale,
                            available_locales,
                            items,
                            glossary_items,
                            has_more,
                            cx,
                        );
                    }
                });
            }
            HistorySnapshot::Locale {
                project_root,
                project_name,
                locale,
                available_locales,
                is_source,
                items,
                glossary_items,
            } => {
                self.history_panel.update(cx, |p, cx| {
                    if append {
                        p.append_locale_history_with_terms_page(
                            items,
                            glossary_items,
                            has_more,
                            cx,
                        );
                    } else {
                        p.set_locale_history_with_terms_page(
                            project_root,
                            project_name,
                            locale,
                            available_locales,
                            is_source,
                            items,
                            glossary_items,
                            has_more,
                            cx,
                        );
                    }
                });
            }
        }
    }

    /// Reloads page 1 of the History & Time Travel sidebar synchronously for the focused scope.
    pub fn refresh_history_panel(&mut self, cx: &mut Context<Self>) {
        self.history_refresh_task = None;
        self.history_load_more_task = None;
        self.history_request_gen = self.history_request_gen.wrapping_add(1);
        let req = self.current_history_refresh_request();
        let entry_key_filter = req.entry_key_filter().map(str::to_string);
        let filter = self.history_filter;
        let edited_only = self.history_edited_only;
        let search_query = self.history_search_query.clone();
        let page = load_history_page(
            self.db_path.as_deref(),
            req,
            None,
            HISTORY_PAGE_SIZE,
            filter,
            edited_only,
            &search_query,
        );
        self.cache_history_page(
            &page,
            filter,
            edited_only,
            entry_key_filter.as_deref(),
            &search_query,
        );
        self.apply_history_page(page, false, cx);
    }

    /// Schedules an asynchronous off-UI-thread page-1 refresh of the History sidebar when visible.
    ///
    /// - `Navigation`: only reloads when the active workspace, project or glossary scope actually
    ///   changes (opening source/output files within the same project is a zero-cost no-op).
    /// - `ExplicitControl`: reloads immediately (or hits the cache) on panel open, locale switch or
    ///   `Edited` filter toggle.
    /// - `DataChanged`: refreshes silently in the background without flashing the preloader.
    pub(super) fn schedule_history_refresh(
        &mut self,
        reason: HistoryRefreshReason,
        cx: &mut Context<Self>,
    ) {
        if !self.show_history || self.is_database_missing() {
            self.history_refresh_task = None;
            self.history_load_more_task = None;
            return;
        }
        if reason == HistoryRefreshReason::Navigation
            && let Some((ref pinned_root, _, _)) = self.history_entry_key_filter
        {
            let still_in_context = if let Some(ws_ix) = self.model.active_workspace_summary_ix {
                self.model
                    .workspace_member_project_indices(ws_ix)
                    .into_iter()
                    .filter_map(|ix| self.model.projects.get(ix))
                    .any(|p| &p.root_dir == pinned_root)
            } else {
                self.model.active_project().is_some_and(|p| {
                    &p.root_dir == pinned_root
                        && !matches!(p.active_doc, Some(ActiveDocument::Glossary { .. }))
                })
            };
            if !still_in_context {
                self.history_entry_key_filter = None;
                self.history_panel
                    .update(cx, |p, cx| p.clear_pinned_entry_key(cx));
            }
        }
        let req = self.current_history_refresh_request();
        if matches!(req, HistoryRefreshRequest::Empty) {
            self.history_refresh_task = None;
            self.history_load_more_task = None;
            self.history_cursor = None;
            self.history_panel.update(cx, |p, cx| p.set_empty(cx));
            return;
        }
        let filter = self.history_filter;
        let edited_only = self.history_edited_only;
        let search_query = self.history_search_query.clone();
        let entry_key_filter = req.entry_key_filter().map(str::to_string);
        let target_scope = req.target_scope();
        let scope_changed = target_scope
            .as_ref()
            .is_some_and(|s| s != self.history_panel.read(cx).scope());

        // Navigation within the same workspace/project/glossary (e.g. opening a source file)
        // must not reload the History view.
        if reason == HistoryRefreshReason::Navigation && !scope_changed {
            return;
        }

        let use_cache = reason != HistoryRefreshReason::DataChanged;
        if use_cache
            && let Some(scope) = target_scope.as_ref()
            && let Some(cached) = self.lookup_cached_history_page(
                scope,
                filter,
                edited_only,
                entry_key_filter.as_deref(),
                &search_query,
            )
        {
            self.history_refresh_task = None;
            self.history_load_more_task = None;
            self.history_request_gen = self.history_request_gen.wrapping_add(1);
            self.apply_history_page(cached, false, cx);
            return;
        }

        self.history_request_gen = self.history_request_gen.wrapping_add(1);
        let req_gen = self.history_request_gen;
        self.history_load_more_task = None;
        if !matches!(
            reason,
            HistoryRefreshReason::DataChanged | HistoryRefreshReason::SearchQuery
        ) && let Some(scope) = target_scope
        {
            self.history_cursor = None;
            self.history_panel
                .update(cx, |p, cx| p.begin_loading_scope(scope, cx));
        }

        let debounce_ms = match reason {
            HistoryRefreshReason::Navigation => Some(HISTORY_SWITCH_DEBOUNCE_MS),
            HistoryRefreshReason::SearchQuery => Some(HISTORY_SEARCH_DEBOUNCE_MS),
            HistoryRefreshReason::ExplicitControl | HistoryRefreshReason::DataChanged => None,
        };
        let db_path = self.db_path.clone();
        self.history_refresh_task = Some(cx.spawn(async move |this, cx| {
            if let Some(ms) = debounce_ms {
                cx.background_executor()
                    .timer(Duration::from_millis(ms))
                    .await;
            }
            let search_bg = search_query.clone();
            let page = cx
                .background_spawn(async move {
                    load_history_page(
                        db_path.as_deref(),
                        req,
                        None,
                        HISTORY_PAGE_SIZE,
                        filter,
                        edited_only,
                        &search_bg,
                    )
                })
                .await;
            let _ = this.update(cx, |studio, cx| {
                if studio.history_request_gen != req_gen {
                    return;
                }
                studio.history_refresh_task = None;
                if studio.show_history && !studio.is_database_missing() {
                    studio.cache_history_page(
                        &page,
                        filter,
                        edited_only,
                        entry_key_filter.as_deref(),
                        &search_query,
                    );
                    studio.apply_history_page(page, false, cx);
                }
            });
        }));
    }

    pub(super) fn spawn_history_load_more(&mut self, cx: &mut Context<Self>) {
        if !self.show_history || self.is_database_missing() {
            self.history_panel
                .update(cx, |p, cx| p.set_loading_more(false, cx));
            return;
        }
        let Some(cursor) = self.history_cursor else {
            self.history_panel
                .update(cx, |p, cx| p.set_loading_more(false, cx));
            return;
        };
        let req = self.current_history_refresh_request();
        if matches!(req, HistoryRefreshRequest::Empty) {
            self.history_panel
                .update(cx, |p, cx| p.set_loading_more(false, cx));
            return;
        }
        let req_gen = self.history_request_gen;
        let filter = self.history_filter;
        let edited_only = self.history_edited_only;
        let search_query = self.history_search_query.clone();
        let db_path = self.db_path.clone();
        self.history_load_more_task = Some(cx.spawn(async move |this, cx| {
            let page = cx
                .background_spawn(async move {
                    load_history_page(
                        db_path.as_deref(),
                        req,
                        Some(cursor),
                        HISTORY_PAGE_SIZE,
                        filter,
                        edited_only,
                        &search_query,
                    )
                })
                .await;
            let _ = this.update(cx, |studio, cx| {
                if studio.history_request_gen != req_gen {
                    return;
                }
                studio.history_load_more_task = None;
                if studio.show_history && !studio.is_database_missing() {
                    studio.apply_history_page(page, true, cx);
                }
            });
        }));
    }

    pub(super) fn on_history_panel_event(
        &mut self,
        _panel: &Entity<HistoryPanelView>,
        event: &HistoryPanelEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            HistoryPanelEvent::Close => self.set_history_visible(false, cx),
            HistoryPanelEvent::SelectLocale(loc) => {
                self.remember_history_locale_for_current_scope(loc.clone());
                self.schedule_history_refresh(HistoryRefreshReason::ExplicitControl, cx);
            }
            HistoryPanelEvent::LoadMore => {
                self.spawn_history_load_more(cx);
            }
            HistoryPanelEvent::SetFilter(filter) => {
                self.history_filter = *filter;
                self.schedule_history_refresh(HistoryRefreshReason::ExplicitControl, cx);
                self.schedule_session_save(window, cx);
            }
            HistoryPanelEvent::SetSearchQuery(query) => {
                self.history_search_query = query.clone();
                if self.history_entry_key_filter.is_none() {
                    self.schedule_history_refresh(HistoryRefreshReason::SearchQuery, cx);
                }
            }
            HistoryPanelEvent::SetEditedOnly(edited_only) => {
                self.history_edited_only = *edited_only;
                self.schedule_history_refresh(HistoryRefreshReason::ExplicitControl, cx);
                self.schedule_session_save(window, cx);
            }
            HistoryPanelEvent::ClearEntryKeyFilter => {
                if self.history_entry_key_filter.take().is_some() {
                    self.history_search_query =
                        self.history_panel.read(cx).search_query().to_string();
                    self.schedule_history_refresh(HistoryRefreshReason::ExplicitControl, cx);
                }
            }
            HistoryPanelEvent::OpenFile {
                project_root,
                locale,
                rel_path,
                ..
            } => {
                self.open_history_source_file(
                    project_root.as_deref(),
                    Some(locale.as_str()),
                    rel_path,
                    window,
                    cx,
                );
            }
            HistoryPanelEvent::CopyRowValue {
                project_root,
                locale,
                entry_key,
                attribute_name,
                kind,
                change_hash_hex,
                restore_deleted_previous,
            } => {
                self.spawn_copy_historical_row_value(
                    project_root.clone(),
                    locale.clone(),
                    entry_key.clone(),
                    attribute_name.clone(),
                    *kind,
                    change_hash_hex.clone(),
                    *restore_deleted_previous,
                    cx,
                );
            }
            HistoryPanelEvent::CompareWithCurrent {
                project_root,
                locale,
                entry_key,
                attribute_name,
                kind,
                change_hash_hex,
                created_at,
                author_label,
                historical_value,
                is_truncated,
                restore_deleted_previous,
            } => {
                self.open_history_diff_modal(
                    project_root.clone(),
                    locale.clone(),
                    entry_key.clone(),
                    attribute_name.clone(),
                    *kind,
                    change_hash_hex.clone(),
                    *created_at,
                    author_label.clone(),
                    historical_value.clone(),
                    *is_truncated,
                    *restore_deleted_previous,
                    window,
                    cx,
                );
            }
            HistoryPanelEvent::RevertLocaleItem {
                project_root,
                locale,
                entry_key,
                attribute_name,
                kind,
                change_hash_hex,
                restore_deleted_previous,
            } => {
                self.spawn_locale_history_revert(
                    project_root.clone(),
                    locale.clone(),
                    entry_key.clone(),
                    attribute_name.clone(),
                    *kind,
                    change_hash_hex.clone(),
                    *restore_deleted_previous,
                    window,
                    cx,
                );
            }
            HistoryPanelEvent::RevertGlossaryItem {
                glossary_id,
                term_id,
                term_label,
                change_hash_hex,
                restore_deleted_previous,
            } => {
                self.spawn_glossary_history_revert(
                    glossary_id.clone(),
                    term_id.clone(),
                    term_label.clone(),
                    change_hash_hex.clone(),
                    *restore_deleted_previous,
                    window,
                    cx,
                );
            }
        }
    }

    /// Returns the history diff modal entity for inspection in tests.
    pub fn history_diff_modal(&self) -> Entity<HistoryDiffModal> {
        self.history_diff_modal.clone()
    }

    /// Returns `true` when the history diff comparison modal is open.
    pub fn is_history_diff_modal_open(&self) -> bool {
        self.overlays.is_open(&OverlayId::HistoryDiffModal)
    }

    pub(super) fn on_history_diff_modal_event(
        &mut self,
        _modal: &Entity<HistoryDiffModal>,
        event: &HistoryDiffModalEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            HistoryDiffModalEvent::Close => {
                self.close_overlay(&OverlayId::HistoryDiffModal, window, cx);
                self.history_diff_modal
                    .update(cx, |modal, _| modal.cancel_loading());
            }
            HistoryDiffModalEvent::Revert(target) => {
                self.close_overlay(&OverlayId::HistoryDiffModal, window, cx);
                self.spawn_locale_history_revert(
                    target.project_root.clone(),
                    target.locale.clone(),
                    target.entry_key.clone(),
                    target.attribute_name.clone(),
                    target.kind,
                    target.change_hash_hex.clone(),
                    target.restore_deleted_previous,
                    window,
                    cx,
                );
                cx.notify();
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn spawn_copy_historical_row_value(
        &mut self,
        project_root: Option<PathBuf>,
        locale: String,
        entry_key: String,
        attribute_name: Option<String>,
        kind: polyglot_lib::HistoryItemKind,
        change_hash_hex: String,
        restore_deleted_previous: bool,
        cx: &mut Context<Self>,
    ) {
        let proj_ix = project_root
            .as_deref()
            .and_then(|root| self.model.projects.iter().position(|p| p.root_dir == root))
            .or(self.model.active_project_ix);
        let Some(proj_ix) = proj_ix else {
            return;
        };
        let Some(proj) = self.model.projects.get(proj_ix) else {
            return;
        };
        let root = proj.root_dir.clone();
        let db_path = self.db_path.clone();
        cx.spawn(async move |_this, cx| {
            let full_text = cx
                .background_spawn(async move {
                    load_historical_item_text(
                        db_path.as_deref(),
                        &root,
                        &locale,
                        &entry_key,
                        attribute_name.as_deref(),
                        kind,
                        &change_hash_hex,
                        restore_deleted_previous,
                    )
                })
                .await;
            if let Some(text) = full_text {
                cx.update(|cx| {
                    cx.write_to_clipboard(gpui_kit::ClipboardItem::new_string(text));
                });
            }
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn open_history_diff_modal(
        &mut self,
        project_root: Option<PathBuf>,
        locale: String,
        entry_key: String,
        attribute_name: Option<String>,
        kind: polyglot_lib::HistoryItemKind,
        change_hash_hex: String,
        created_at: i64,
        author_label: String,
        historical_value: String,
        is_truncated: bool,
        restore_deleted_previous: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let proj_ix = project_root
            .as_deref()
            .and_then(|root| self.model.projects.iter().position(|p| p.root_dir == root))
            .or(self.model.active_project_ix);
        let Some(proj_ix) = proj_ix else {
            return;
        };
        let Some(proj) = self.model.projects.get(proj_ix) else {
            return;
        };
        let root = proj.root_dir.clone();
        let source_dir = proj.config.project.source_dir.clone();
        let db_path = self.db_path.clone();
        let readonly = self.is_active_project_ai_locked();

        // If comparing a document that is currently open with unsaved edits, compare against the
        // live unsaved buffer rather than the older DB snapshot.
        let unsaved_override = if kind == polyglot_lib::HistoryItemKind::Document {
            let expected_path = root.join(&source_dir).join(&locale).join(&entry_key);
            self.pending_source_save
                .as_ref()
                .filter(|(p, _, _)| p == &expected_path)
                .map(|(_, text, _)| text.clone())
        } else {
            None
        };

        let pending_target = HistoryDiffTarget {
            project_root,
            locale: locale.clone(),
            entry_key: entry_key.clone(),
            attribute_name: attribute_name.clone(),
            kind,
            change_hash_hex: change_hash_hex.clone(),
            created_at,
            author_label,
            restore_deleted_previous,
            historical_text: historical_value.clone(),
            current_text: String::new(),
            readonly,
        };
        self.open_overlay(OverlayId::HistoryDiffModal, window, cx);
        let load_gen = self.history_diff_modal.update(cx, |modal, cx| {
            modal.open_loading(pending_target, window, cx)
        });
        cx.notify();

        cx.spawn_in(window, async move |this, cx| {
            let (resolved_historical, current_text, diff_lines) = cx
                .background_spawn(async move {
                    let full_historical = if is_truncated {
                        load_historical_item_text(
                            db_path.as_deref(),
                            &root,
                            &locale,
                            &entry_key,
                            attribute_name.as_deref(),
                            kind,
                            &change_hash_hex,
                            restore_deleted_previous,
                        )
                        .unwrap_or(historical_value)
                    } else {
                        historical_value
                    };
                    let current_text = unsaved_override.unwrap_or_else(|| {
                        load_current_history_item_text_fast(
                            db_path.as_deref(),
                            &root,
                            &source_dir,
                            &locale,
                            &entry_key,
                            kind,
                        )
                    });
                    let diff_lines =
                        polyglot_lib::compute_line_diff(&full_historical, &current_text);
                    (full_historical, current_text, diff_lines)
                })
                .await;

            let _ = this.update_in(cx, |studio, _window, cx| {
                if !studio.is_history_diff_modal_open() {
                    return;
                }
                studio.history_diff_modal.update(cx, |modal, cx| {
                    modal.finish_loading_with_historical(
                        load_gen,
                        resolved_historical,
                        current_text,
                        diff_lines,
                        cx,
                    );
                });
                cx.notify();
            });
        })
        .detach();
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn spawn_locale_history_revert(
        &mut self,
        project_root: Option<PathBuf>,
        locale: String,
        entry_key: String,
        attribute_name: Option<String>,
        kind: polyglot_lib::HistoryItemKind,
        change_hash_hex: String,
        restore_deleted_previous: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_active_project_ai_locked() {
            return;
        }
        let proj_ix = project_root
            .as_deref()
            .and_then(|root| self.model.projects.iter().position(|p| p.root_dir == root))
            .or(self.model.active_project_ix);
        let Some(proj_ix) = proj_ix else {
            return;
        };
        let Some(proj) = self.model.projects.get(proj_ix) else {
            return;
        };
        let root = proj.root_dir.clone();
        let cfg = proj.config.clone();
        let db_path = self.db_path.clone();
        let refresh_req = self.current_history_refresh_request();
        let filter = self.history_filter;
        let edited_only = self.history_edited_only;
        let search_query = self.history_search_query.clone();
        self.invalidate_history_cache_for_locale(&root, &locale);
        self.history_request_gen = self.history_request_gen.wrapping_add(1);
        let req_gen = self.history_request_gen;
        self.history_panel.update(cx, |p, cx| p.set_busy(true, cx));

        self.history_revert_task = Some(cx.spawn_in(window, async move |this, cx| {
            let key_for_bg = entry_key.clone();
            let search_bg = search_query.clone();
            let outcome = cx
                .background_spawn(async move {
                    let mut store = open_store_for_path(db_path.as_deref())?;
                    let rev = store.revert_locale_history_item(
                        &root,
                        &cfg,
                        &locale,
                        &key_for_bg,
                        attribute_name.as_deref(),
                        kind,
                        &change_hash_hex,
                        restore_deleted_previous,
                    )?;
                    let page = load_history_page_from_store(
                        &store,
                        refresh_req,
                        None,
                        HISTORY_PAGE_SIZE,
                        filter,
                        edited_only,
                        &search_bg,
                    );
                    Ok::<_, polyglot_lib::PolyglotError>((rev, page))
                })
                .await;

            let _ = this.update_in(cx, |studio, window, cx| {
                studio.history_revert_task = None;
                studio
                    .history_panel
                    .update(cx, |p, cx| p.set_busy(false, cx));
                studio.finish_locale_history_revert(
                    proj_ix,
                    &entry_key,
                    req_gen,
                    filter,
                    edited_only,
                    &search_query,
                    outcome,
                    window,
                    cx,
                );
            });
        }));
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn finish_locale_history_revert(
        &mut self,
        proj_ix: usize,
        entry_key: &str,
        req_gen: u64,
        filter: crate::history_panel::HistoryFilter,
        edited_only: bool,
        search_query: &str,
        outcome: std::result::Result<
            (polyglot_lib::RevertResult, HistoryPageResult),
            polyglot_lib::PolyglotError,
        >,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok((rev, page)) => {
                self.reload_active_source_if_materialized(
                    proj_ix,
                    &rev.materialized_paths,
                    window,
                    cx,
                );
                self.schedule_compile(proj_ix, Duration::from_millis(10), window, cx);
                if self.show_history && self.history_request_gen == req_gen {
                    let filter_key = self
                        .history_entry_key_filter
                        .as_ref()
                        .map(|(_, k, _)| k.clone());
                    self.cache_history_page(
                        &page,
                        filter,
                        edited_only,
                        filter_key.as_deref(),
                        search_query,
                    );
                    self.apply_history_page(page, false, cx);
                }
                let msg = tf(
                    keys::HISTORY_NOTIFICATION_REVERTED,
                    &[("key", entry_key.to_string().into())],
                );
                window.push_notification(Notification::success(msg), cx);
            }
            Err(err) => {
                let msg = tf(
                    keys::HISTORY_NOTIFICATION_REVERT_FAILED,
                    &[
                        ("key", entry_key.to_string().into()),
                        ("error", err.to_string().into()),
                    ],
                );
                window.push_notification(Notification::error(msg), cx);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn spawn_glossary_history_revert(
        &mut self,
        glossary_id: String,
        term_id: String,
        term_label: String,
        change_hash_hex: String,
        restore_deleted_previous: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_active_project_ai_locked() {
            return;
        }
        let db_path = self.db_path.clone();
        let refresh_req = self.current_history_refresh_request();
        let filter = self.history_filter;
        let edited_only = self.history_edited_only;
        let search_query = self.history_search_query.clone();
        self.invalidate_history_cache_for_glossary(&glossary_id);
        self.history_request_gen = self.history_request_gen.wrapping_add(1);
        let req_gen = self.history_request_gen;
        self.history_panel.update(cx, |p, cx| p.set_busy(true, cx));

        self.history_revert_task = Some(cx.spawn_in(window, async move |this, cx| {
            let gid_for_bg = glossary_id.clone();
            let search_bg = search_query.clone();
            let outcome = cx
                .background_spawn(async move {
                    let mut store = open_store_for_path(db_path.as_deref())?;
                    store.revert_glossary_history_item(
                        &gid_for_bg,
                        &term_id,
                        &change_hash_hex,
                        restore_deleted_previous,
                    )?;
                    let page = load_history_page_from_store(
                        &store,
                        refresh_req,
                        None,
                        HISTORY_PAGE_SIZE,
                        filter,
                        edited_only,
                        &search_bg,
                    );
                    Ok::<_, polyglot_lib::PolyglotError>(page)
                })
                .await;

            let _ = this.update_in(cx, |studio, window, cx| {
                studio.history_revert_task = None;
                studio
                    .history_panel
                    .update(cx, |p, cx| p.set_busy(false, cx));
                studio.finish_glossary_history_revert(
                    &glossary_id,
                    &term_label,
                    req_gen,
                    filter,
                    edited_only,
                    &search_query,
                    outcome,
                    window,
                    cx,
                );
            });
        }));
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn finish_glossary_history_revert(
        &mut self,
        glossary_id: &str,
        term_label: &str,
        req_gen: u64,
        filter: crate::history_panel::HistoryFilter,
        edited_only: bool,
        search_query: &str,
        outcome: std::result::Result<HistoryPageResult, polyglot_lib::PolyglotError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match outcome {
            Ok(page) => {
                if let Some(proj_ix) = self.model.active_project_ix {
                    self.open_glossary_document(proj_ix, glossary_id, cx);
                }
                if self.show_history && self.history_request_gen == req_gen {
                    let filter_key = self
                        .history_entry_key_filter
                        .as_ref()
                        .map(|(_, k, _)| k.clone());
                    self.cache_history_page(
                        &page,
                        filter,
                        edited_only,
                        filter_key.as_deref(),
                        search_query,
                    );
                    self.apply_history_page(page, false, cx);
                }
                let msg = tf(
                    keys::HISTORY_NOTIFICATION_REVERTED,
                    &[("key", term_label.to_string().into())],
                );
                window.push_notification(Notification::success(msg), cx);
            }
            Err(err) => {
                let msg = tf(
                    keys::HISTORY_NOTIFICATION_REVERT_FAILED,
                    &[
                        ("key", term_label.to_string().into()),
                        ("error", err.to_string().into()),
                    ],
                );
                window.push_notification(Notification::error(msg), cx);
            }
        }
    }

    pub(super) fn open_history_source_file(
        &mut self,
        project_root: Option<&Path>,
        row_locale: Option<&str>,
        rel_path: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let proj_ix = project_root
            .and_then(|root| self.model.projects.iter().position(|p| p.root_dir == root))
            .or(self.model.active_project_ix);
        let Some(proj_ix) = proj_ix else {
            return;
        };
        let Some(proj) = self.model.projects.get(proj_ix) else {
            return;
        };
        let locale =
            row_locale
                .map(str::to_string)
                .or_else(|| match self.history_panel.read(cx).scope() {
                    crate::history_panel::HistoryScope::Locale { locale, .. }
                    | crate::history_panel::HistoryScope::Workspace { locale, .. } => {
                        locale.clone()
                    }
                    _ => None,
                });
        let base_dir = proj.root_dir.join(&proj.config.project.source_dir);
        let full_path = locale
            .as_deref()
            .map(|loc| base_dir.join(loc).join(rel_path))
            .filter(|p| p.exists())
            .unwrap_or_else(|| base_dir.join(rel_path));
        if full_path.exists() {
            if project_root.is_some() {
                self.focus_project_from_tree(proj_ix, false, window, cx);
                self.model.clear_workspace_summary();
            }
            let span = SpanInfo {
                file: Some(full_path),
                line: None,
                column: None,
                byte_range: None,
            };
            self.jump_to_span(&span, window, cx);
        }
    }

    pub(super) fn reload_active_source_if_materialized(
        &mut self,
        proj_ix: usize,
        materialized_paths: &[PathBuf],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ActiveDocument::Source { path, .. }) = self
            .model
            .projects
            .get(proj_ix)
            .and_then(|p| p.active_doc.as_ref())
        else {
            return;
        };
        if !materialized_paths.iter().any(|p| p == path) {
            return;
        }
        if let Ok(text) = std::fs::read_to_string(path) {
            self.source_editor.update(cx, |ed, cx| {
                ed.set_value(text, window, cx);
            });
        }
    }
}
