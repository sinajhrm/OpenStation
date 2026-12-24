//! Controller configuration files (`SYSPAR/*.cfg`, RobotWare 6), read-only.
//!
//! The system-parameters manual (3HAC050948-001, decisions.md "Reference
//! log — System parameters") names the files and their instances' fields
//! (for I/O signals: name, signal type) but its text extraction on file
//! does not spell out the file syntax. The layout read here is the one
//! the user's RobotWare 6.10 backups contain — // ASSUMPTION: A33 (logged
//! in decisions.md):
//!
//! - a header line `<DOMAIN>:CFG_<version>:…::` (`EIO:CFG_1.0:6:1::`);
//! - `#` comment lines;
//! - a type line at column 0: `<TYPE>:` (`EIO_SIGNAL:`);
//! - instances: indented `-Attribute value` pairs, the value quoted or
//!   bare, an attribute without a value being a flag (`-Invert`); a line
//!   ending in `\` continues on the next; a blank line ends an instance.
//!
//! Anything else is kept as an unreadable line, never guessed at.

/// One instance of a configuration type: its attributes in file order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CfgInstance {
    /// `(attribute, value)`; `None` for a flag.
    pub attrs: Vec<(String, Option<String>)>,
    /// 1-based line of the instance's first line.
    pub line: usize,
}

impl CfgInstance {
    /// An attribute's value (attribute names compared without case).
    #[must_use]
    pub fn get(&self, attr: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(attr))
            .and_then(|(_, v)| v.as_deref())
    }

    /// True when the attribute is present (as a flag or with a value).
    #[must_use]
    pub fn has(&self, attr: &str) -> bool {
        self.attrs.iter().any(|(k, _)| k.eq_ignore_ascii_case(attr))
    }
}

/// One type section and its instances.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CfgType {
    /// The type's name (`EIO_SIGNAL`).
    pub name: String,
    /// Its instances in file order.
    pub instances: Vec<CfgInstance>,
}

/// A parsed configuration file.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CfgFile {
    /// The domain from the header line (`EIO`), when there is one.
    pub domain: Option<String>,
    /// Type sections in file order.
    pub types: Vec<CfgType>,
    /// 1-based numbers of lines that fit none of the shapes above.
    pub unreadable: Vec<usize>,
}

impl CfgFile {
    /// Parse a configuration file's text.
    #[must_use]
    pub fn parse(text: &str) -> Self {
        let mut out = Self::default();
        let mut current: Option<CfgInstance> = None;
        let mut continued = false;
        let mut header_seen = false;
        let flush = |out: &mut Self, current: &mut Option<CfgInstance>| {
            if let Some(inst) = current.take()
                && !inst.attrs.is_empty()
            {
                if let Some(t) = out.types.last_mut() {
                    t.instances.push(inst);
                } else {
                    out.unreadable.push(inst.line);
                }
            }
        };
        for (i, raw) in text.lines().enumerate() {
            let line_no = i + 1;
            let line = raw.trim_end();
            let was_continued = continued;
            continued = false;
            let trimmed = line.trim_start();
            if trimmed.is_empty() {
                flush(&mut out, &mut current);
                continue;
            }
            if !was_continued && trimmed.starts_with('#') {
                continue;
            }
            let indented = line.len() != trimmed.len();
            if !was_continued && !indented {
                flush(&mut out, &mut current);
                if !header_seen && trimmed.contains(":CFG_") {
                    header_seen = true;
                    out.domain = trimmed.split(':').next().map(str::to_owned);
                } else if let Some(name) = trimmed.strip_suffix(':')
                    && !name.is_empty()
                    && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                {
                    out.types.push(CfgType {
                        name: name.to_owned(),
                        instances: Vec::new(),
                    });
                } else {
                    out.unreadable.push(line_no);
                }
                continue;
            }
            let (body, more) = match trimmed.strip_suffix('\\') {
                Some(body) => (body, true),
                None => (trimmed, false),
            };
            continued = more;
            let inst = current.get_or_insert_with(|| CfgInstance {
                attrs: Vec::new(),
                line: line_no,
            });
            if !parse_attrs(body, &mut inst.attrs) {
                out.unreadable.push(line_no);
            }
        }
        flush(&mut out, &mut current);
        out
    }

    /// The instances of a type (type names compared without case).
    pub fn instances<'a>(&'a self, type_name: &'a str) -> impl Iterator<Item = &'a CfgInstance> {
        self.types
            .iter()
            .filter(move |t| t.name.eq_ignore_ascii_case(type_name))
            .flat_map(|t| &t.instances)
    }
}

/// Read `-Attr value` pairs from one physical line into `attrs`; false
/// when the line holds something else (it is then left unread).
fn parse_attrs(body: &str, attrs: &mut Vec<(String, Option<String>)>) -> bool {
    let mut rest = body.trim_start();
    let mut ok = true;
    while !rest.is_empty() {
        let Some(after_dash) = rest.strip_prefix('-') else {
            ok = false;
            break;
        };
        let key_len = after_dash
            .find(|c: char| c.is_whitespace())
            .unwrap_or(after_dash.len());
        let (key, tail) = after_dash.split_at(key_len);
        if key.is_empty() {
            ok = false;
            break;
        }
        rest = tail.trim_start();
        let value = if let Some(quoted) = rest.strip_prefix('"') {
            if let Some(end) = quoted.find('"') {
                let v = quoted.get(..end).unwrap_or_default().to_owned();
                rest = quoted.get(end + 1..).unwrap_or_default().trim_start();
                Some(v)
            } else {
                ok = false;
                break;
            }
        } else if rest.is_empty() || is_attr_start(rest) {
            None
        } else {
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            let v = rest.get(..end).unwrap_or_default().to_owned();
            rest = rest.get(end..).unwrap_or_default().trim_start();
            Some(v)
        };
        attrs.push((key.to_owned(), value));
    }
    ok
}

/// A `-` that starts an attribute, not a negative number.
fn is_attr_start(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next() == Some('-') && chars.next().is_some_and(|c| c.is_ascii_alphabetic())
}

mod moc;
pub use moc::{BaseFrame, BaseFrameError, robot_base_frames};

#[cfg(test)]
mod tests {
    use super::*;

    // Synthetic, in the layout of a RobotWare 6.10 EIO.cfg (invented names).
    const EIO: &str = "EIO:CFG_1.0:6:1::\r\n\
        #\r\n\
        INDUSTRIAL_NETWORK:\r\n\
        \r\n\
        \x20     -Name \"NetA\" -Connection \"LAN\"\\\r\n\
        \x20     -Label \"Net A\"\r\n\
        \r\n\
        EIO_SIGNAL:\r\n\
        \r\n\
        \x20     -Name \"doLamp\" -SignalType \"DO\" -Device \"Box1\"\\\r\n\
        \x20     -DeviceMap \"0\" -Access \"All\"\r\n\
        \r\n\
        \x20     -Name \"diReady\" -SignalType \"DI\" -Device \"Box1\" -Label \"ready\"\\\r\n\
        \x20     -DeviceMap \"1\" -Invert\r\n\
        \r\n\
        \x20     -Name \"aoFlow\" -SignalType \"AO\" -MinLog -10 -MaxLog 10\r\n";

    #[test]
    fn reads_types_instances_continuations_and_flags() {
        let f = CfgFile::parse(EIO);
        assert_eq!(f.domain.as_deref(), Some("EIO"));
        assert!(f.unreadable.is_empty(), "{:?}", f.unreadable);
        let names: Vec<&str> = f.types.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(names, ["INDUSTRIAL_NETWORK", "EIO_SIGNAL"]);
        let signals: Vec<&CfgInstance> = f.instances("eio_signal").collect();
        assert_eq!(signals.len(), 3);
        let lamp = signals[0];
        assert_eq!(lamp.get("Name"), Some("doLamp"));
        assert_eq!(lamp.get("signaltype"), Some("DO"));
        assert_eq!(lamp.get("Access"), Some("All"), "continued line read");
        assert_eq!(lamp.line, 10);
        let ready = signals[1];
        assert!(ready.has("Invert") && ready.get("Invert").is_none());
        assert_eq!(ready.get("Label"), Some("ready"));
        let flow = signals[2];
        assert_eq!(flow.get("MinLog"), Some("-10"), "negative bare value");
        assert_eq!(flow.get("MaxLog"), Some("10"));
        assert_eq!(f.instances("INDUSTRIAL_NETWORK").count(), 1);
    }

    #[test]
    fn odd_lines_are_kept_as_unreadable_not_guessed() {
        let f = CfgFile::parse(
            "EIO:CFG_1.0:6:1::\nEIO_SIGNAL:\n  -Name \"a\" -SignalType \"DO\"\n\
             what is this\n  stray text\n  -Name \"unterminated\n",
        );
        // Only the well-formed instance: the stray lines and the broken
        // quote yield no attributes.
        assert_eq!(f.instances("EIO_SIGNAL").count(), 1);
        assert_eq!(f.unreadable, [4, 5, 6]);
        assert_eq!(CfgFile::parse(""), CfgFile::default());
        // An instance before any type line has nowhere to go.
        let f = CfgFile::parse("  -Name \"x\"\n");
        assert_eq!(f.unreadable, [1]);
    }
}
