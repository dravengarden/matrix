//! Pattern validation rules for configuration `Kind::Patterns` fields.

use super::{MAX_PATTERN_LEN, MAX_PATTERN_SPANS};

#[derive(Clone, Copy, Debug)]
pub enum PatternSyntax {
    Glob,
    ProjectId,
    CapabilitySelector,
    CacheOptionSelector,
}

fn valid_provider_id_or_wildcard(provider: &str) -> bool {
    provider == "*"
        || ((1..=64).contains(&provider.len())
            && !provider.starts_with('-')
            && provider
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'))
}

impl PatternSyntax {
    pub(super) fn describe(self) -> String {
        match self {
            Self::Glob => {
                format!("glob strings (`*`, `**`, `?`), each up to {MAX_PATTERN_LEN} characters")
            }
            Self::ProjectId => {
                "exact project IDs or ID prefixes ending in a single `*` (A-Z, a-z, 0-9, ., _, -)"
                    .to_owned()
            }
            Self::CapabilitySelector => {
                "selectors `<provider>:<mode>` with a lowercase Provider ID (1-64 ASCII characters, digits and hyphens allowed, starting with a letter or digit) or `*`, and mode `native`, `remote` or `*`".to_owned()
            }
            Self::CacheOptionSelector => {
                "selectors `<provider>:<option_id>` or `<provider>:<option_id>@<model_glob>` with a lowercase Provider ID (1-64 ASCII characters, digits and hyphens allowed, starting with a letter or digit) or `*`, an option ID (A-Z, a-z, 0-9, ., _, -, 1-64 characters) or `*`, and an optional printable ASCII model glob without whitespace (1-128 characters, supporting `*`)".to_owned()
            }
        }
    }

    pub(super) fn accepts(self, pattern: &str) -> bool {
        match self {
            Self::Glob => {
                !pattern.is_empty()
                    && pattern.chars().count() <= MAX_PATTERN_LEN
                    && !pattern.chars().any(char::is_control)
                    && pattern.matches("**").count() <= MAX_PATTERN_SPANS
            }
            Self::ProjectId => {
                let id = pattern.strip_suffix('*').unwrap_or(pattern);
                !id.is_empty()
                    && id
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
            }
            Self::CapabilitySelector => {
                let Some((provider, mode)) = pattern.split_once(':') else {
                    return false;
                };
                matches!(mode, "*" | "remote" | "native") && valid_provider_id_or_wildcard(provider)
            }
            Self::CacheOptionSelector => {
                let Some((provider, rest)) = pattern.split_once(':') else {
                    return false;
                };
                if !valid_provider_id_or_wildcard(provider) {
                    return false;
                }
                let (option_id, model_glob) = match rest.split_once('@') {
                    Some((option, model)) => (option, Some(model)),
                    None => (rest, None),
                };
                let valid_option = option_id == "*"
                    || ((1..=64).contains(&option_id.len())
                        && option_id
                            .bytes()
                            .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte)));
                if !valid_option {
                    return false;
                }
                match model_glob {
                    None => true,
                    Some(glob) => {
                        !glob.is_empty()
                            && glob.len() <= 128
                            && !glob.contains('@')
                            && glob.bytes().all(|byte| byte.is_ascii_graphic())
                    }
                }
            }
        }
    }

    pub(super) fn invalid_pattern(self, pattern: &str) -> String {
        match self {
            Self::Glob => format!(
                "{pattern:?} must be a non-empty pattern of at most {MAX_PATTERN_LEN} printable characters with at most {MAX_PATTERN_SPANS} `**`"
            ),
            Self::ProjectId | Self::CapabilitySelector | Self::CacheOptionSelector => {
                format!("invalid pattern {pattern:?}; expected {}", self.describe())
            }
        }
    }
}
