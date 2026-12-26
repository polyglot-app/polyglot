//! Deep-link URL (`polyglot://`) parsing and stub dispatch for desktop OS protocol handling.
//!
//! macOS delivers `polyglot://` URLs via GPUI's `Application::on_open_urls` callback on both cold
//! and warm launches. Windows and Linux pass invoked URLs as CLI arguments on launch (future
//! single-instance IPC will forward warm-start invocations to the primary window).

use std::sync::{Mutex, OnceLock};
use tracing::{info, warn};

/// Registered custom URL scheme name (`polyglot`).
pub const URL_SCHEME: &str = "polyglot";

/// Canonical lowercase scheme prefix (`polyglot://`).
pub const URL_SCHEME_PREFIX: &str = "polyglot://";

/// Parsed intent of an incoming `polyglot://` deep link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DeepLinkAction {
    /// Post-checkout license activation link (e.g. `polyglot://activate?key=...`).
    Activate {
        /// Optional license key supplied via the `key` query parameter.
        key: Option<String>,
    },
    /// Peer-to-peer collaboration invite link (e.g. `polyglot://join/<token>` or `polyglot://join?token=...`).
    Join {
        /// Optional invite token extracted from the path or `token` query parameter.
        token: Option<String>,
    },
    /// Any other valid `polyglot://` URL not mapped to a built-in CE handler (forwarded verbatim
    /// to [`crate::extension::StudioExtension`] via `StudioEvent::DeepLink`).
    Unknown {
        /// Normalized lowercase host/action segment.
        host: String,
        /// Optional path segment(s) after the host without leading `/`.
        path: String,
    },
}

/// Parsed `polyglot://` deep-link invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeepLink {
    /// Original raw URL string as received from the OS or CLI.
    pub raw: String,
    /// Structured action extracted from the URL.
    pub action: DeepLinkAction,
}

fn pending_queue() -> &'static Mutex<Vec<DeepLink>> {
    static PENDING: OnceLock<Mutex<Vec<DeepLink>>> = OnceLock::new();
    PENDING.get_or_init(|| Mutex::new(Vec::new()))
}

/// Returns `true` if `value` starts with the `polyglot://` scheme (case-insensitive).
pub fn is_deep_link_url(value: &str) -> bool {
    let trimmed = value.trim();
    trimmed
        .get(..URL_SCHEME_PREFIX.len())
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case(URL_SCHEME_PREFIX))
}

/// Parses a `polyglot://` URL into a [`DeepLink`], returning `None` for non-matching schemes
/// or empty hosts.
pub fn parse_deep_link(raw: &str) -> Option<DeepLink> {
    let trimmed = raw.trim();
    if !is_deep_link_url(trimmed) {
        return None;
    }

    let without_scheme = trimmed.get(URL_SCHEME_PREFIX.len()..)?;
    let before_fragment = without_scheme.split('#').next().unwrap_or(without_scheme);
    let (authority_and_path, query) = match before_fragment.split_once('?') {
        Some((left, right)) => (left, Some(right)),
        None => (before_fragment, None),
    };

    let (raw_host, raw_path) = match authority_and_path.split_once('/') {
        Some((h, p)) => (h, p.trim_matches('/')),
        None => (authority_and_path, ""),
    };

    let host = raw_host.trim().to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }

    let action = match host.as_str() {
        "activate" => DeepLinkAction::Activate {
            key: query_param(query, "key"),
        },
        "join" => {
            let path_token = (!raw_path.is_empty()).then(|| percent_decode(raw_path));
            let token = path_token.or_else(|| query_param(query, "token"));
            DeepLinkAction::Join { token }
        }
        _ => DeepLinkAction::Unknown {
            host,
            path: percent_decode(raw_path),
        },
    };

    Some(DeepLink {
        raw: trimmed.to_string(),
        action,
    })
}

/// Stub handler invoked when the OS or CLI delivers one or more `polyglot://` URLs.
///
/// Logs each parsed deep link and queues it so the UI or a future Pro extension can drain it
/// via [`take_pending_deep_links`].
pub fn handle_deep_links(urls: &[String]) -> Vec<DeepLink> {
    let mut parsed = Vec::new();
    for raw in urls {
        match parse_deep_link(raw) {
            Some(link) => {
                log_stub_deep_link(&link);
                parsed.push(link);
            }
            None => {
                warn!(url = %raw, "ignoring unrecognized deep-link URL");
            }
        }
    }

    if !parsed.is_empty() {
        let mut queue = pending_queue()
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        queue.extend(parsed.iter().cloned());
    }

    parsed
}

/// Drains and returns all queued deep links received since the last call.
pub fn take_pending_deep_links() -> Vec<DeepLink> {
    let mut queue = pending_queue()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    std::mem::take(&mut *queue)
}

fn log_stub_deep_link(link: &DeepLink) {
    match &link.action {
        DeepLinkAction::Activate { key } => {
            info!(
                has_key = key.is_some(),
                "received polyglot://activate deep link (stub handler)"
            );
        }
        DeepLinkAction::Join { token } => {
            info!(
                has_token = token.is_some(),
                "received polyglot://join deep link (stub handler)"
            );
        }
        DeepLinkAction::Unknown { host, path } => {
            info!(
                host = %host,
                path = %path,
                "received unhandled polyglot:// deep link (stub handler)"
            );
        }
    }
}

fn query_param(query: Option<&str>, name: &str) -> Option<String> {
    let query = query?;
    for pair in query.split('&') {
        let (k, v) = pair.split_once('=')?;
        if k == name && !v.is_empty() {
            return Some(percent_decode(v));
        }
    }
    None
}

fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }

    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}
