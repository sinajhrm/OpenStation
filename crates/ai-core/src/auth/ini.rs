//! The INI files of the AWS tools: the shared `config` and `credentials`
//! files (AWS SDKs and Tools Reference Guide, "The shared config and
//! credentials files", file-format page).
//!
//! What the page documents, and how it is read here:
//! - every entry is `setting-name=value`: split at the first `=`, both
//!   sides trimmed;
//! - a line that starts with `#` is a comment;
//! - `[default]`, `[profile name]` and `[sso-session name]` head sections
//!   of `config`; in `credentials` a profile section is the bare name
//!   (`[name]`), which [`SectionKind::Plain`] carries;
//! - sub-settings are indented by one or more spaces under a setting with
//!   no value; they are kept as `setting.sub-setting`.
//!
//! Nothing in this module reads a file: it parses text it is given.

/// What a section heads, by its `[...]` line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SectionKind {
    /// `[default]`.
    Default,
    /// `[profile name]` (the `config` file's profiles).
    Profile,
    /// `[sso-session name]`.
    SsoSession,
    /// `[services name]`.
    Services,
    /// Any other name, `[name]`: a profile of the `credentials` file.
    Plain,
}

/// One `[...]` section and its settings in file order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Section {
    /// What the heading says it is.
    pub kind: SectionKind,
    /// Its name: the profile, session or services name (`default` for
    /// `[default]`; the whole bracketed text for [`SectionKind::Plain`]).
    pub name: String,
    /// `(setting, value)` in file order; sub-settings as `parent.sub`.
    pub entries: Vec<(String, String)>,
}

impl Section {
    /// The value of a setting (the last one when it is given twice).
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&str> {
        self.entries
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
}

/// The sections of an AWS `config` or `credentials` file, in file order.
///
/// Lenient where the page says nothing: a line starting with `;` is skipped
/// as a comment too, a line with no `=` and lines before the first section
/// are ignored, and a leading byte-order mark is dropped.
#[must_use]
pub fn parse(text: &str) -> Vec<Section> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut sections: Vec<Section> = Vec::new();
    // The setting with no value that indented lines below it belong to.
    let mut parent: Option<String> = None;
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';') {
            continue;
        }
        if let Some(inner) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            sections.push(heading(inner));
            parent = None;
            continue;
        }
        let Some(section) = sections.last_mut() else {
            continue;
        };
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let (key, value) = (key.trim(), value.trim());
        if key.is_empty() {
            continue;
        }
        let indented = raw.starts_with([' ', '\t']);
        match (&parent, indented) {
            (Some(p), true) => section
                .entries
                .push((format!("{p}.{key}"), value.to_owned())),
            _ => {
                // ASSUMPTION: an indented line under a setting that has a
                // value is read as a setting of its own; the page documents
                // indentation only for sub-settings under an empty value.
                parent = value.is_empty().then(|| key.to_owned());
                section.entries.push((key.to_owned(), value.to_owned()));
            }
        }
    }
    sections
}

/// The section a `[...]` heading opens.
fn heading(inner: &str) -> Section {
    let inner = inner.trim();
    let named = |prefix: &str| {
        inner
            .strip_prefix(prefix)
            .filter(|rest| rest.starts_with([' ', '\t']))
            .map(|rest| rest.trim().to_owned())
            .filter(|rest| !rest.is_empty())
    };
    let (kind, name) = if inner == "default" {
        (SectionKind::Default, inner.to_owned())
    } else if let Some(n) = named("profile") {
        (SectionKind::Profile, n)
    } else if let Some(n) = named("sso-session") {
        (SectionKind::SsoSession, n)
    } else if let Some(n) = named("services") {
        (SectionKind::Services, n)
    } else {
        (SectionKind::Plain, inner.to_owned())
    };
    Section {
        kind,
        name,
        entries: Vec::new(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn ini_sections_comments_and_nested_settings() {
        let text = "\u{feff}stray = before any section\n\
                    # a comment\n\
                    [default]\n\
                    region = us-west-2\n\
                    ; also skipped\n\
                    \n\
                    [profile dev]\n\
                    aws_access_key_id=AKIDDEV\n\
                    credential_process = \"C:\\Tools\\creds.cmd\" a=b\n\
                    s3 =\n  \
                      max_concurrent_requests = 20\n\t\
                      addressing_style=path\n\
                    region = eu-west-1\n\
                    not a setting\n\
                    =no key\n\
                    [sso-session my-sso]\n\
                    sso_region = us-east-1\n\
                    [services my-services]\n\
                    [ dev ]\n\
                    aws_secret_access_key = x\n\
                    [profilex]\n\
                    [profile]\n";
        let s = parse(text);
        let kinds: Vec<_> = s
            .iter()
            .map(|s| (s.kind.clone(), s.name.as_str()))
            .collect();
        assert_eq!(
            kinds,
            vec![
                (SectionKind::Default, "default"),
                (SectionKind::Profile, "dev"),
                (SectionKind::SsoSession, "my-sso"),
                (SectionKind::Services, "my-services"),
                (SectionKind::Plain, "dev"),
                (SectionKind::Plain, "profilex"),
                (SectionKind::Plain, "profile"),
            ]
        );
        assert_eq!(
            s[0].entries,
            vec![("region".to_owned(), "us-west-2".to_owned())]
        );
        let dev = &s[1];
        let keys: Vec<_> = dev.entries.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            keys,
            vec![
                "aws_access_key_id",
                "credential_process",
                "s3",
                "s3.max_concurrent_requests",
                "s3.addressing_style",
                "region",
            ]
        );
        // Split at the first `=` only: the value keeps its own `=` and
        // quotation marks.
        assert_eq!(
            dev.get("credential_process"),
            Some("\"C:\\Tools\\creds.cmd\" a=b")
        );
        assert_eq!(dev.get("s3.max_concurrent_requests"), Some("20"));
        assert_eq!(dev.get("s3.addressing_style"), Some("path"));
        // A top-level line ends the sub-settings.
        assert_eq!(dev.get("region"), Some("eu-west-1"));
        assert_eq!(dev.get("aws_access_key_id"), Some("AKIDDEV"));
        assert_eq!(dev.get("missing"), None);
        assert_eq!(s[2].get("sso_region"), Some("us-east-1"));
        assert_eq!(s[4].get("aws_secret_access_key"), Some("x"));
    }

    #[test]
    fn a_setting_given_twice_reads_as_the_last_and_windows_line_ends_work() {
        let s = parse("[default]\r\nregion = a\r\nregion = b\r\n");
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].get("region"), Some("b"));
        assert!(parse("").is_empty());
        assert!(parse("# only a comment").is_empty());
    }
}
