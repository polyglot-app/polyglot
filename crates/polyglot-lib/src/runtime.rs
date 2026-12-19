//! Runtime Fluent message formatting helper backed by `fluent-bundle`.

use fluent_bundle::concurrent::FluentBundle;
use fluent_bundle::{FluentArgs, FluentResource, FluentValue};
use unic_langid::LanguageIdentifier;

/// Argument passed when formatting a localized Fluent message.
#[derive(Debug, Clone)]
pub enum MessageArg {
    /// String argument value.
    Text(String),
    /// Signed 64-bit integer argument value.
    Number(i64),
}

impl From<&str> for MessageArg {
    fn from(value: &str) -> Self {
        Self::Text(value.to_string())
    }
}

impl From<String> for MessageArg {
    fn from(value: String) -> Self {
        Self::Text(value)
    }
}

impl From<usize> for MessageArg {
    fn from(value: usize) -> Self {
        Self::Number(value as i64)
    }
}

impl From<i64> for MessageArg {
    fn from(value: i64) -> Self {
        Self::Number(value)
    }
}

impl From<MessageArg> for FluentValue<'static> {
    fn from(arg: MessageArg) -> Self {
        match arg {
            MessageArg::Text(s) => FluentValue::from(s),
            MessageArg::Number(n) => FluentValue::from(n),
        }
    }
}

/// Thread-safe runtime Fluent localizer backed by compiled `.ftl` output.
pub struct FluentLocalizer {
    bundle: FluentBundle<FluentResource>,
}

impl FluentLocalizer {
    /// Builds a `FluentLocalizer` for `locale` from generated `.ftl` source text.
    pub fn from_ftl(locale: &str, ftl_source: &str) -> Result<Self, String> {
        let langid: LanguageIdentifier = locale
            .parse()
            .map_err(|err| format!("invalid locale '{locale}': {err}"))?;
        let resource = FluentResource::try_new(ftl_source.to_string())
            .map_err(|(_, errs)| format!("failed to parse Fluent resource: {errs:?}"))?;
        let mut bundle = FluentBundle::new_concurrent(vec![langid]);
        // Avoid invisible FSI/PDI isolation marks in native menu items, buttons, and labels.
        bundle.set_use_isolating(false);
        // Register the standard Fluent `NUMBER` built-in used by compiled MF2/Fluent selectors.
        bundle
            .add_function("NUMBER", |positional, _named| match positional.first() {
                Some(FluentValue::Number(n)) => FluentValue::Number(n.clone()),
                Some(FluentValue::String(s)) => s
                    .parse::<f64>()
                    .map(FluentValue::from)
                    .unwrap_or_else(|_| FluentValue::String(s.clone())),
                Some(other) => other.clone(),
                None => FluentValue::Error,
            })
            .map_err(|err| format!("failed to register NUMBER function: {err}"))?;
        bundle
            .add_resource(resource)
            .map_err(|errs| format!("failed to add Fluent resource to bundle: {errs:?}"))?;
        Ok(Self { bundle })
    }

    /// Returns true if `id` exists as a message in the loaded Fluent bundle.
    pub fn has_message(&self, id: &str) -> bool {
        self.bundle.has_message(id)
    }

    /// Formats message `id` without arguments, returning `Err` if missing or formatting fails.
    pub fn try_text(&self, id: &str) -> Result<String, String> {
        self.try_format(id, &[])
    }

    /// Formats message `id` with optional arguments, returning `Err` if missing or formatting fails.
    pub fn try_format(&self, id: &str, args: &[(&str, MessageArg)]) -> Result<String, String> {
        let msg = self
            .bundle
            .get_message(id)
            .ok_or_else(|| format!("missing Fluent message '{id}'"))?;
        let pattern = msg
            .value()
            .ok_or_else(|| format!("Fluent message '{id}' has no value pattern"))?;

        let mut fluent_args = FluentArgs::with_capacity(args.len());
        for (k, v) in args {
            fluent_args.set(*k, FluentValue::from(v.clone()));
        }

        let mut errors = Vec::new();
        let rendered = self
            .bundle
            .format_pattern(pattern, Some(&fluent_args), &mut errors);
        if !errors.is_empty() {
            return Err(format!("Fluent formatting errors for '{id}': {errors:?}"));
        }
        Ok(rendered.into_owned())
    }

    /// Formats message `id` without arguments, falling back to `id` if missing.
    pub fn text(&self, id: &str) -> String {
        self.try_text(id).unwrap_or_else(|_| id.to_string())
    }

    /// Formats message `id` with arguments, falling back to `id` if missing.
    pub fn format(&self, id: &str, args: &[(&str, MessageArg)]) -> String {
        self.try_format(id, args).unwrap_or_else(|_| id.to_string())
    }
}
