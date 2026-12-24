//! Reader for the XHTML that Robot Web Services answers and events use.
//!
//! Every answer has the same small shape (Application manual - Robot Web
//! Services, 3HAC050973-001 rev M, "Representation"): an optional
//! `<div class="status">` with the controller's error code and message,
//! and a `<div class="state">` holding links (`<a href rel>`) and list
//! items (`<li class title>`) whose properties are `<span class>` texts.
//! An event on the WebSocket is the same, sometimes as a bare `<li>`.
//!
//! This is a scanner for that shape, not an XML parser. It follows the
//! manual's guideline "Skip elements you don't understand", and it reads
//! the manual's own examples as printed, slips included: `href= ""`,
//! `< a href`, an `<a>` that is never closed, `simulated></span>`.
//!
//! The input comes from the network. It is bounded in size, in items, in
//! properties and links, and in nesting; the work is linear in its length;
//! and a document that stops half way is an error, never a shorter list.

use crate::error::RwsError;

/// The largest document read, in bytes (8 MiB).
pub const MAX_BYTES: usize = 8 * 1024 * 1024;

/// The most list items one document may hold.
pub const MAX_ITEMS: usize = 20_000;

/// The most properties and links (`<span>` and `<a>` tags, counted
/// together) one document may hold. An OpenStation limit: without it a
/// document of nothing but short tags would take many times its own size
/// in memory.
pub const MAX_PARTS: usize = 200_000;

/// The deepest nesting of the elements the reader tracks. The manual's
/// deepest example (the system options list) is eight deep.
const MAX_DEPTH: usize = 64;

/// A link: `<a href="..." rel="...">`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Link {
    /// Where it points, as written (often relative to the document).
    pub href: String,
    /// What it means: `self`, `action`, `next`, `group`, ...
    pub rel: String,
}

/// A list item: `<li class="..." title="...">` with its properties and
/// links.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Item {
    /// The item's class, which names its kind (`rap-task-li`).
    pub class: String,
    /// The item's title, when it has one.
    pub title: Option<String>,
    /// The properties in document order: span class and text.
    pub spans: Vec<(String, String)>,
    /// The links directly inside the item.
    pub links: Vec<Link>,
}

impl Item {
    /// The text of the first property of this class.
    #[must_use]
    pub fn span(&self, class: &str) -> Option<&str> {
        self.spans
            .iter()
            .find(|(name, _)| name == class)
            .map(|(_, text)| text.as_str())
    }

    /// The target of the item's first link with this `rel`.
    #[must_use]
    pub fn link(&self, rel: &str) -> Option<&str> {
        self.links
            .iter()
            .find(|l| l.rel == rel)
            .map(|l| l.href.as_str())
    }
}

/// The error status block: `<div class="status">`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Status {
    /// The controller's return code, when the block has a number.
    pub code: Option<i64>,
    /// The controller's message, when the block has one.
    pub msg: Option<String>,
}

/// One answer or event.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Doc {
    /// The status block, when the document has one.
    pub status: Option<Status>,
    /// The links outside any item (the document's own).
    pub links: Vec<Link>,
    /// Every list item in document order. Items inside items are listed
    /// after their parent, each with only its own properties.
    pub items: Vec<Item>,
}

impl Doc {
    /// The first item of this class.
    #[must_use]
    pub fn item(&self, class: &str) -> Option<&Item> {
        self.items.iter().find(|i| i.class == class)
    }

    /// Every item of this class, in order.
    pub fn items_of<'a>(&'a self, class: &'a str) -> impl Iterator<Item = &'a Item> {
        self.items.iter().filter(move |i| i.class == class)
    }

    /// The target of the document's first own link with this `rel`
    /// (`next` for the following page of a list).
    #[must_use]
    pub fn link(&self, rel: &str) -> Option<&str> {
        self.links
            .iter()
            .find(|l| l.rel == rel)
            .map(|l| l.href.as_str())
    }
}

/// Reads one answer or event.
///
/// # Errors
///
/// [`RwsError::Protocol`] when the document is larger than [`MAX_BYTES`],
/// holds more than [`MAX_ITEMS`] items or more than [`MAX_PARTS`]
/// properties and links, nests too deep, or stops before it is complete.
pub fn parse(bytes: &[u8]) -> Result<Doc, RwsError> {
    if bytes.len() > MAX_BYTES {
        return Err(wrong(format!(
            "the document is {} bytes; OpenStation reads at most 8 MiB of Robot Web Services \
             XHTML.",
            bytes.len()
        )));
    }
    // Answers are read as UTF-8: the manual's example documents declare
    // `encoding="UTF-8"`, and its note on characters speaks of encoding
    // "from UTF-8 to Latin1" (docs/plan/m6-rws.md, Fact 10). A stray byte
    // becomes U+FFFD so that an error message still arrives; that is an
    // OpenStation choice.
    let text = String::from_utf8_lossy(bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let mut reader = Reader {
        doc: Doc::default(),
        open: Vec::new(),
        parts: 0,
    };
    reader.run(text)?;
    Ok(reader.doc)
}

fn wrong(what: String) -> RwsError {
    RwsError::Protocol(what)
}

fn cut_short() -> RwsError {
    wrong("the document stops in the middle of a tag, so part of it is missing.".to_string())
}

/// The elements the reader acts on. Every other element is skipped: its
/// tags are ignored and its content is read as if the tags were not there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tag {
    Html,
    Head,
    Body,
    Div,
    Ul,
    Li,
    Span,
    A,
}

impl Tag {
    const ALL: [(Tag, &'static str); 8] = [
        (Tag::Html, "html"),
        (Tag::Head, "head"),
        (Tag::Body, "body"),
        (Tag::Div, "div"),
        (Tag::Ul, "ul"),
        (Tag::Li, "li"),
        (Tag::Span, "span"),
        (Tag::A, "a"),
    ];

    fn named(name: &str) -> Option<Tag> {
        Self::ALL
            .iter()
            .find(|(_, known)| known.eq_ignore_ascii_case(name))
            .map(|(tag, _)| *tag)
    }

    fn name(self) -> &'static str {
        Self::ALL
            .iter()
            .find(|(tag, _)| *tag == self)
            .map_or("", |(_, name)| name)
    }
}

/// An element that is open at the reader's position.
#[derive(Debug)]
enum Open {
    /// `html`, `head`, `body`, `ul`, or a `div` that is not the status.
    Plain(Tag),
    /// `<div class="status">`.
    StatusDiv,
    /// A list item; the index into `Doc::items`.
    Li(usize),
    /// A property being read.
    Span {
        class: String,
        text: String,
        /// The text so far ends in a `>` that was written as itself, not
        /// as `&gt;`.
        ends_in_raw_gt: bool,
    },
}

impl Open {
    fn tag(&self) -> Tag {
        match self {
            Self::Plain(tag) => *tag,
            Self::StatusDiv => Tag::Div,
            Self::Li(_) => Tag::Li,
            Self::Span { .. } => Tag::Span,
        }
    }
}

/// Who a property or a link belongs to.
enum Owner {
    Item(usize),
    Status,
}

/// The four attributes the reader uses; all others are skipped.
#[derive(Default)]
struct Attrs {
    class: Option<String>,
    title: Option<String>,
    href: Option<String>,
    rel: Option<String>,
}

impl Attrs {
    fn set(&mut self, key: &str, value: &str) {
        let slot = if key.eq_ignore_ascii_case("class") {
            &mut self.class
        } else if key.eq_ignore_ascii_case("title") {
            &mut self.title
        } else if key.eq_ignore_ascii_case("href") {
            &mut self.href
        } else if key.eq_ignore_ascii_case("rel") {
            &mut self.rel
        } else {
            return;
        };
        *slot = Some(unescape(value));
    }
}

struct Reader {
    doc: Doc,
    open: Vec<Open>,
    /// The `<span>` and `<a>` tags read so far, against [`MAX_PARTS`].
    parts: usize,
}

impl Reader {
    fn run(&mut self, mut rest: &str) -> Result<(), RwsError> {
        while let Some(lt) = rest.find('<') {
            let (text, tail) = rest.split_at(lt);
            self.text(text);
            let after = &tail[1..];
            rest = if let Some(body) = after.strip_prefix("!--") {
                skip_past(body, "-->")?
            } else if let Some(body) = after.strip_prefix("![CDATA[") {
                let end = body.find("]]>").ok_or_else(cut_short)?;
                self.cdata(&body[..end]);
                &body[end + 3..]
            } else if let Some(body) = after.strip_prefix('?') {
                skip_past(body, "?>")?
            } else if let Some(body) = after.strip_prefix('!') {
                skip_past(body, ">")?
            } else if after.starts_with(|c: char| c == '/' || c.is_ascii_alphabetic()) {
                self.tag(after)?
            } else if let Some(name_at) = spaced_tag(after) {
                self.tag(name_at)?
            } else {
                // A `<` that starts no tag is text.
                self.text("<");
                after
            };
        }
        self.text(rest);
        match self.open.last() {
            None => Ok(()),
            Some(open) => Err(wrong(format!(
                "the document ends before </{}> is closed, so part of it is missing.",
                open.tag().name()
            ))),
        }
    }

    /// Reads one tag, from its name (or the `/` of a closing tag) to its
    /// `>`, and returns what follows it.
    fn tag<'s>(&mut self, at: &'s str) -> Result<&'s str, RwsError> {
        let (closing, at) = match at.strip_prefix('/') {
            Some(name_at) => (true, name_at.trim_start()),
            None => (false, at),
        };
        let name_len = at
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.')))
            .unwrap_or(at.len());
        let tag = Tag::named(&at[..name_len]);
        let mut rest = &at[name_len..];
        let mut attrs = Attrs::default();
        let self_closing = loop {
            rest = rest.trim_start();
            if let Some(after) = rest.strip_prefix("/>") {
                rest = after;
                break true;
            }
            if let Some(after) = rest.strip_prefix('>') {
                rest = after;
                break false;
            }
            if rest.is_empty() {
                return Err(cut_short());
            }
            // An attribute name runs up to white space, `=`, `/` or `>`.
            let key_len = rest
                .find(|c: char| c.is_whitespace() || matches!(c, '=' | '/' | '>'))
                .unwrap_or(rest.len());
            if key_len == 0 {
                // A stray `=` or `/` (one byte each): step over it.
                rest = &rest[1..];
                continue;
            }
            let key = &rest[..key_len];
            rest = rest[key_len..].trim_start();
            let mut value = "";
            // The manual writes `href= ""`: white space may follow the `=`.
            if let Some(after) = rest.strip_prefix('=') {
                let after = after.trim_start();
                if let Some(quote) = after.chars().next().filter(|c| matches!(c, '"' | '\'')) {
                    let body = &after[1..];
                    let end = body.find(quote).ok_or_else(cut_short)?;
                    value = &body[..end];
                    rest = &body[end + 1..];
                } else {
                    let mut end = after
                        .find(|c: char| c.is_whitespace() || c == '>')
                        .unwrap_or(after.len());
                    // `<a href=x/>`: that slash closes the tag.
                    if after[..end].ends_with('/') && after[end..].starts_with('>') {
                        end -= 1;
                    }
                    value = &after[..end];
                    rest = &after[end..];
                }
            }
            attrs.set(key, value);
        };
        match tag {
            Some(tag) if closing => self.close(tag),
            Some(tag) => self.start(tag, attrs, self_closing)?,
            None => {}
        }
        Ok(rest)
    }

    fn start(&mut self, tag: Tag, attrs: Attrs, self_closing: bool) -> Result<(), RwsError> {
        let open = match tag {
            Tag::A => {
                // A link is complete at its opening tag, so one that is
                // never closed (as in the manual's event example) is fine.
                self.count_part()?;
                self.link(attrs);
                return Ok(());
            }
            Tag::Li => {
                if self.doc.items.len() >= MAX_ITEMS {
                    return Err(wrong(format!(
                        "the document lists more than {MAX_ITEMS} items."
                    )));
                }
                self.doc.items.push(Item {
                    class: attrs.class.unwrap_or_default(),
                    title: attrs.title,
                    ..Item::default()
                });
                Open::Li(self.doc.items.len() - 1)
            }
            Tag::Span => {
                self.count_part()?;
                Open::Span {
                    class: attrs.class.unwrap_or_default(),
                    text: String::new(),
                    ends_in_raw_gt: false,
                }
            }
            Tag::Div if attrs.class.as_deref() == Some("status") => {
                self.doc.status.get_or_insert_with(Status::default);
                Open::StatusDiv
            }
            Tag::Html | Tag::Head | Tag::Body | Tag::Div | Tag::Ul => Open::Plain(tag),
        };
        if self_closing {
            self.finish(open);
        } else if self.open.len() >= MAX_DEPTH {
            return Err(wrong(format!(
                "the document nests its elements more than {MAX_DEPTH} deep."
            )));
        } else {
            self.open.push(open);
        }
        Ok(())
    }

    /// Counts one `<span>` or `<a>` tag against [`MAX_PARTS`], whether or
    /// not it ends up stored.
    fn count_part(&mut self) -> Result<(), RwsError> {
        if self.parts >= MAX_PARTS {
            return Err(wrong(format!(
                "the document holds more than {MAX_PARTS} properties and links."
            )));
        }
        self.parts += 1;
        Ok(())
    }

    /// Closes the innermost open element of this kind and everything
    /// opened inside it. A closing tag with nothing to close is ignored.
    fn close(&mut self, tag: Tag) {
        let Some(at) = self.open.iter().rposition(|open| open.tag() == tag) else {
            return;
        };
        while self.open.len() > at {
            if let Some(closed) = self.open.pop() {
                self.finish(closed);
            }
        }
    }

    /// Stores a property when the element that just closed is one.
    fn finish(&mut self, closed: Open) {
        let Open::Span {
            class,
            text,
            ends_in_raw_gt,
        } = closed
        else {
            return;
        };
        let mut value = text.trim();
        if ends_in_raw_gt {
            // The manual's only WebSocket event example prints
            // `<span class="lstate">simulated></span>`. A `>` written as
            // itself right before the closing tag is taken for that slip
            // and dropped; one written as `&gt;` is kept.
            value = value.strip_suffix('>').unwrap_or(value).trim_end();
        }
        match self.owner() {
            Some(Owner::Item(index)) => {
                if let Some(item) = self.doc.items.get_mut(index) {
                    item.spans.push((class, value.to_string()));
                }
            }
            Some(Owner::Status) => {
                let status = self.doc.status.get_or_insert_with(Status::default);
                match class.as_str() {
                    "code" => status.code = value.parse().ok(),
                    "msg" => status.msg = (!value.is_empty()).then(|| value.to_string()),
                    _ => {}
                }
            }
            // A property outside any item and outside the status block
            // belongs to nothing the manual describes.
            None => {}
        }
    }

    fn link(&mut self, attrs: Attrs) {
        if attrs.href.is_none() && attrs.rel.is_none() {
            return;
        }
        let link = Link {
            href: attrs.href.unwrap_or_default(),
            rel: attrs.rel.unwrap_or_default(),
        };
        match self.owner() {
            Some(Owner::Item(index)) => {
                if let Some(item) = self.doc.items.get_mut(index) {
                    item.links.push(link);
                }
            }
            _ => self.doc.links.push(link),
        }
    }

    /// The innermost open item or status block.
    fn owner(&self) -> Option<Owner> {
        self.open.iter().rev().find_map(|open| match open {
            Open::Li(index) => Some(Owner::Item(*index)),
            Open::StatusDiv => Some(Owner::Status),
            _ => None,
        })
    }

    /// Text between tags: kept only while a property is being read.
    fn text(&mut self, raw: &str) {
        if let Some(Open::Span {
            text,
            ends_in_raw_gt,
            ..
        }) = self.open.last_mut()
        {
            text.push_str(&unescape(raw));
            let shown = raw.trim_end();
            if !shown.is_empty() {
                *ends_in_raw_gt = shown.ends_with('>');
            }
        }
    }

    /// A CDATA section: its content is text as it stands.
    fn cdata(&mut self, raw: &str) {
        if let Some(Open::Span {
            text,
            ends_in_raw_gt,
            ..
        }) = self.open.last_mut()
        {
            text.push_str(raw);
            if !raw.trim_end().is_empty() {
                *ends_in_raw_gt = false;
            }
        }
    }
}

/// The tag name's place when what follows a `<` is the manual's slip
/// `< a href="..." rel="self">`: white space, then the name of an element
/// the reader knows, then white space and at least one `name=`, and the
/// closing `>` before any other `<`.
///
/// Anything else that starts with white space is text, so `value < limit`
/// in a property stays a value. (A `<` directly before a letter is still
/// read as a tag, as XML has it.)
fn spaced_tag(after: &str) -> Option<&str> {
    let name_at = after.trim_start();
    if name_at.len() == after.len() {
        return None;
    }
    let name_len = name_at
        .find(|c: char| !c.is_ascii_alphanumeric())
        .unwrap_or(name_at.len());
    Tag::named(&name_at[..name_len])?;
    let rest = &name_at[name_len..];
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    // One look ahead to the tag's end. It stops at the next `<` at the
    // latest, so the whole document is still read in linear time.
    let end = rest.find(['<', '>'])?;
    let closed = rest[end..].starts_with('>');
    (closed && rest[..end].contains('=')).then_some(name_at)
}

/// What follows the first `end` in `text`.
fn skip_past<'s>(text: &'s str, end: &str) -> Result<&'s str, RwsError> {
    let at = text.find(end).ok_or_else(cut_short)?;
    Ok(&text[at + end.len()..])
}

/// The longest entity read, `&#x10FFFF;`, is nine bytes after its `&`.
const ENTITY_WINDOW: usize = 12;

/// Text with `&amp; &lt; &gt; &quot; &apos; &#N; &#xH;` replaced. Anything
/// else that starts with `&` stays as written.
fn unescape(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let tail = &rest[amp + 1..];
        // Look for the `;` only close by, so a text full of `&` costs no
        // more than its length.
        let window = &tail.as_bytes()[..tail.len().min(ENTITY_WINDOW)];
        let found = window
            .iter()
            .position(|b| *b == b';')
            .and_then(|semi| Some((entity(&tail[..semi])?, semi)));
        match found {
            Some((character, semi)) => {
                out.push(character);
                rest = &tail[semi + 1..];
            }
            None => {
                out.push('&');
                rest = tail;
            }
        }
    }
    out.push_str(rest);
    out
}

fn entity(name: &str) -> Option<char> {
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        _ => {
            let number = name.strip_prefix('#')?;
            let value = match number.strip_prefix(['x', 'X']) {
                Some(hex) if hex.bytes().all(|b| b.is_ascii_hexdigit()) => {
                    u32::from_str_radix(hex, 16).ok()?
                }
                Some(_) => return None,
                None if number.bytes().all(|b| b.is_ascii_digit()) => number.parse().ok()?,
                None => return None,
            };
            // A number that is no character (0, a surrogate, past
            // U+10FFFF) becomes the replacement character.
            char::from_u32(value)
                .filter(|c| *c != '\0')
                .unwrap_or('\u{fffd}')
        }
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
pub(crate) mod tests {
    use super::*;
    use crate::error::{CtrlState, OpMode};

    // The fixtures are the example documents of the Application manual -
    // Robot Web Services, 3HAC050973-001 rev M (released with RobotWare
    // 6.16), read on 2026-12-23 at
    // https://developercenter.robotstudio.com/api/rwsApi/<page>.html. The
    // page is named at each one. They are kept as printed, slips included
    // (blanks at the ends of lines aside).
    // Three are changed, and say so: the identity values are placeholders,
    // the option list is shortened, and the signal list (printed with a
    // trailing "...") is closed.

    /// `ctrl_identity_get_page`. The name, id and MAC address of the
    /// printed example are replaced by placeholders.
    const IDENTITY: &str = r#"<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml">  <head>  <title>controller</title>  <base href="http://localhost/ctrl/identity/" />  </head>  <body>  <div class="state">    <a href="" rel="self"></a>    <ul>      <li class="ctrl-identity-info" title="identity">         <span class="ctrl-name">CTRL-NAME</span>        <span class="ctrl-id">CTRL-ID</span>        <span class="ctrl-type">Real Controller</span>        <span class="ctrl-mac">00:00:00:00:00:00</span>        <span class="ctrl-level">System Level</span>      </li>    </ul>  </div>  </body></html>"#;

    /// `rwsystem_get_system`. Options 3 to 12 of the printed example are
    /// left out; the nesting is as printed (the last three items sit
    /// inside the options list).
    const SYSTEM: &str = r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>system</title><base href="http://localhost/rw/system/"/></head><body><div class="state"><a href="" rel="self"/><ul><li class="sys-system-li" title="system"><span class="major">6</span><span class="minor">05</span><span class="build">0047</span><span class="revision">00</span><span class="sub-revision">00</span><span class="buildtag">Internal build 0047</span><span class="robapi-compatibility-revision">0</span><span class="title">RobotWare</span><span class="type">RobotWare</span><span class="description">Controller Software</span><span class="date">2016-11-25</span><span class="mctimestamp">#20:14:43/nov 24 2016#</span><span class="name">6.05.0047</span><span class="rwversion">6.05.0047</span><span class="sysid">{14C798C8-3C47-4E4C-8CD4-040EC9483A10}</span><span class="starttm">2016-12-09 T 17:47:42</span><span class="rwversionname">6.05.00.00 Internal build 0047</span></li><li class="sys-options-li" title="options"><a href="options" rel="self" /><ul><li class="sys-option-li" title="0"><span class="option">RobotWare Base</span></li><li class="sys-option-li" title="1"><span class="option">English</span></li><li class="sys-option-li" title="2"><span class="option">614-1 FTP and NFS client</span></li><li class="sys-energy-li" title="energy"><a href="energy" rel="self"/></li><li class="sys-license-li" title="license"><a href="license" rel="self"/></li><li class="sys-products-li" title="products"><a href="products" rel="self"/></li></ul></li></ul></div></body></html>"#;

    /// `panel_ctrlstate_get_page`.
    const CTRLSTATE: &str = r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml">        <head>            <title>panel</title><base href= "http://localhost/rw/panel/ctrlstate/" />        </head>        <body>            <div class="state">                <a href= "" rel="self"/>                <a href= "?action=show" rel="action"/>                <ul>                   <li class="pnl-ctrlstate" title="ctrlstate">                       <span class="ctrlstate">motoron</span>                   </li>                </ul>            </div>        </body>    </html>"#;

    /// `panel_opmode_get_page`.
    const OPMODE: &str = r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml">        <head>            <title>panel</title><base href= "http://localhost/rw/panel/opmode/" />        </head>        <body>            <div class="state">                <a href= "" rel="self"/>                <a href= "?action=show" rel="action"/>                <ul>                    <li class="pnl-opmode" title="opmode">                    <span class="opmode">MANR</span>                </li>                </ul>            </div>        </body>    </html>"#;

    /// `panel_speedratio_get_page`.
    const SPEEDRATIO: &str = r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml">        <head>            <title>panel</title><base href= "http://localhost/rw/panel/speedratio/" />        </head>        <body>            <div class="state">                <a href= "" rel="self"/>                <a href= "?action=show" rel="action"/>                <ul>                    <li class="pnl-speedratio" title="speedratio">                        <span class="speedratio">100</span>                    </li>                </ul>            </div>        </body>    </html>"#;

    /// `rapid_execution_get_page`.
    const EXECUTION: &str = r#"    <?xml version="1.0" encoding="UTF-8"?>
    <html xmlns="http://www.w3.org/1999/xhtml">
    <head>
        <title>rapid</title>
        <base href="http://localhost/rw/rapid/"/>
    </head>
    <body>
        <div class="state">
            <a href="execution" rel="self"></a>
            <a href="execution?action=show" rel="action"></a>
            <ul>
                <li class="rap-execution" title="execution">
                    <span class="ctrlexecstate">stopped</span>
                    <span class="cycle">forever</span>
                </li>
            </ul>
        </div>
    </body>
    </html>
"#;

    /// `rapid_tasks_get_page`.
    const TASKS: &str = r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>rapid</title><base href="http://127.0.0.1/rw/rapid/"/></head><body><div class="state"><a href="tasks" rel="self"/><a href= "tasks?action=show" rel="action"/><ul><li class="rap-task-li" title="T_ROB1"><a href= "tasks/T_ROB1" rel="self"/><span class="name">T_ROB1</span><span class="type">norm</span><span class="taskstate">link</span><span class="excstate">read</span><span class="active">On</span><span class="motiontask">TRUE</span></li><li class="rap-task-li" title="T_ROB2"><a href= "tasks/T_ROB2" rel="self"/><span class="name">T_ROB2</span><span class="type">norm</span><span class="taskstate">link</span><span class="excstate">read</span><span class="active">On</span><span class="motiontask">TRUE</span></li></ul></div></body></html>"#;

    /// `rapid_task_pcp_get_page` (with its `modulemame` and `begposition`).
    const PCP: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
<head>
<title>rapid</title>
<base href="http://localhost:7777/rw/rapid/"/>
</head>
<body>
<div class="state">
<a href="tasks/T_ROB1/pcp" rel="self">
</a> <a href="tasks/T_ROB1/pcp?action=show" rel="action">
</a>
<ul>
<li class="pcp-info" title="progpointer">
<span class="beginposition">9,8</span>
<span class="endposition">9,20</span>
<span class="modulemame">module_test</span>
<span class="routinename">main</span>
<span class="changecount">-1</span>
<span class="executiontype">normal</span>
</li>
<li class="pcp-info" title="motionpointer">
<span class="beginposition">9,8</span>
<span class="begposition">9,20</span>
<span class="modulemame">module_test</span>
<span class="routinename">main</span>
<span class="executiontype">-1</span>
</li>
</ul>
</div>
</body>
</html>
"#;

    /// `rapid_modules_get_page`.
    const MODULES: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
<head><title>rapid</title>
<base href="http://127.0.0.1/rw/rapid/"/>
</head>
<body>
<div class="state">
<a href="modules?task=T_ROB1" rel="self"></a>
<ul>
    <li class="rap-module-info-li" title="T_ROB1/user">
        <span class="name">user</span>
        <span class="type">SysMod</span>
    </li>
    <li class="rap-module-info-li" title="T_ROB1/BASE">
        <span class="name">BASE</span>
        <span class="type">SysMod</span>
    </li>
    <li class="rap-module-info-li" title="T_ROB1/MainModule">
        <span class="name">MainModule</span>
        <span class="type">ProgMod</span>
    </li>
    </ul>
</div>
</body></html>
"#;

    /// `user_rmmp_poll_page` (with its `tile=` for `title=`).
    const RMMP_POLL: &str = r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head><title>ROBAPI2 User</title><base href="http://localhost/users/rmmp/poll/" /></head><body><div class="state"><a href="" rel="self" /><a href="?action=show" rel="action" /><ul><li class="user-rmmp-poll" tile="state"><span class="code">-1073445870</span><span class="status">NO SUCH REQUEST</span></li></ul></div></body></html>"#;

    /// `user_rmmp_resource_page`.
    const RMMP: &str = r#"<?xml version="1.0" encoding="utf-8"?><html xmlns="http://www.w3.org/1999/xhtml"> <head><title>ROBAPI2 User</title> <base href="http://localhost/users/rmmp/" /> </head><body> <div class="state"> <a href= "" rel="self"/><a href= "?action=show" rel="action"/><ul><li class="user-rmmp-poll-li" title="rmmp-poll"><a href= "poll" rel="poll"/></li><li class="user-rmmp" title="state"><span class="userid">0</span><span class="alias"/><span class="location"/><span class="application"/><span class="privilege">none</span><span class="rmmpheldbyme">true</span></li></ul></div></body></html>"#;

    /// `ios_signal_get_page`.
    const SIGNAL: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<html
  xmlns="http://www.w3.org/1999/xhtml">
  <head>
    <title>io</title>
    <base href="http://localhost/rw/iosystem/"/>
  </head>
  <body>
    <div class="state">
      <a href="signals/Local/DRV_1/DRV1CHAIN2" rel="self"></a>
      <a href="signals/Local/DRV_1/DRV1CHAIN2?action=show" rel="action"></a>
      <ul>
        <li class="ios-signal" title="Local/DRV_1/DRV1CHAIN2">
          <a href="devices/DRV_1" rel="device"></a>
          <span class="name">DRV1CHAIN2</span>
          <span class="type">DO</span>
          <span class="category">safety</span>
          <span class="lvalue">0</span>
          <span class="lstate">not simulated</span>
          <span class="unitnm">DRV_1</span>
          <span class="phstate">valid</span>
          <span class="pvalue">0</span>
          <span class="ltime-sec">0</span>
          <span class="ltime-microsec">0</span>
          <span class="ptime-sec">0</span>
          <span class="ptime-microsec">0</span>
          <span class="quality">1</span>
        </li>
      </ul>
    </div>
  </body>
</html>
"#;

    /// The index page, "Representation": the first page of the signal
    /// list. The printed example ends in "..." after its first item; the
    /// closing tags are added here. The note after the `next` link is as
    /// printed.
    const SIGNALS_PAGE: &str = r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml"><head>    <title>io</title>    <base href="http://127.0.0.1/rw/iosystem/"/></head><body>    <div class="state">        <a href="signals" rel="self"/>        <a href="signals?start=200&amp;limit=200" rel="next"/> Shall be used when retrieving next 200 items        <ul>            <li class="ios-signal-li" title="Local/DRV_1/DRV1TESTE2">                <a href="signals/Local/DRV_1/DRV1TESTE2" rel="self"/>                <span class="name">DRV1TESTE2</span>                <span class="type">DO</span>                <span class="category">safety</span>                <span class="lvalue">0</span>                <span class="lstate">blocked</span>            </li>        </ul>    </div></body></html>"#;

    /// `elog_domain_get_page` (the type is spelled `msgtype` and
    /// `msg-type`).
    const ELOG: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
  <head>
    <title>Elog</title>
    <base href="http://localhost/rw/elog/"/>
  </head>
  <body>
<div class="state">
      <a href="0" rel="self"></a>
      <a href= "0?action=show" rel="action"/>
      <ul>
        <li class="elog-message-li" title="/rw/elog/0/5">
            <a href="0/5" rel="self"></a>
            <span class="msgtype">1</span>
            <span class="code">10015</span>
            <span class="src-name">MC0</span>
            <span class="tstamp">2013-09-08 T 11:22:09</span>
            <span class="argc">0</span>
        </li>
        <li class="elog-message-li" title="/rw/elog/0/4">
            <a href="0/4" rel="self"></a>
            <span class="msgtype">1</span>
            <span class="code">10013</span>
            <span class="src-name">MC0</span>
            <span class="tstamp">2013-09-08 T 11:22:09</span>
            <span class="argc">0</span>
        </li>
        <li class="elog-message-li" title="/rw/elog/0/3">
            <a href="0/3" rel="self"></a>
            <span class="msg-type">1</span>
            <span class="code">10002</span>
            <span class="src-name">MC0</span>
            <span class="tstamp">2013-09-08 T 11:22:07</span>
            <span class="argc">2</span>
            <span class="arg1" type="string">TRAFO</span>
            <span class="arg2" type="string">trafo_dm1</span>
        </li>
      </ul>
    </div>
  </body>
</html>
"#;

    /// `msh_resources_page`.
    const MASTERSHIP: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<html
xmlns="http://www.w3.org/1999/xhtml">
<head>
<title>MasterShip</title>
<base href="http://localhost/rw/mastership/"/>
</head>
<body>
<div class="state">
<a href="" rel="self"></a>
<a href="?action=show" rel="action"></a>
<ul>
<li class="msh-resource-li" title="cfg">
<a href="cfg" rel="self"></a>
</li>
<li class="msh-resource-li" title="motion">
<a href="motion" rel="self"></a>
</li>
<li class="msh-resource-li" title="rapid">
<a href="rapid" rel="self"></a>
</li>
</ul>
</div>
</body>
</html>
"#;

    /// `rapid_execution_subscribe_page`: the answer to a subscription.
    const SUBSCRIBED: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
<head>
    <title>Event</title>
    <base href="http://localhost/"/>
</head>
<body>
    <div class="state">
    <a href="subscription/4" rel="group"/>
    <a href="ws://localhost/poll/4" rel="self"/>
    <a href="subscription/4?action=show" rel="action"/>
    <ul>
        <li class="rap-ctrlexecstate-ev" title="ctrlexecstate">
            <a href="/rw/rapid/execution;ctrlexecstate" rel="self"/>
            <span class="ctrlexecstate">stopped</span>
        </li>
    </ul>
    </div>
</body>
</html>
"#;

    /// `rapid_pcp_subscribe_page`: the answer to a program pointer
    /// subscription, which has no event yet.
    const SUBSCRIBED_EMPTY: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
<head>
<title>Event</title>
<base href="http://localhost/"/>
</head>
<body>
<div class="state">
<a href="subscription/4" rel="group"/>
<a href="ws://localhost/poll/4" rel="self"/>
<a href="subscription/4?action=show" rel="action"/>
</div>
</body>
</html>
"#;

    /// `rapid_pcp_subscribe_page`: a program pointer event.
    const PP_EVENT: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<html xmlns="http://www.w3.org/1999/xhtml">
<head>
<title>Event</title>
<base href="http://localhost/"/>
</head>
<body>
<div class="state">
<a href="subscription/4" rel="group"/>
<a href="ws://localhost/poll/4" rel="self"/>
<a href="subscription/4?action=show" rel="action"/>
<ul>
<li class="rap-pp-ev" title="pp">
<a href="/rw/rapid/tasks/T_ROB1/pcp;programpointerchange" rel="self"/>
<span class="module-name">MainModule</span>
<span class="routine-name">routine1</span>
<span class="BegPosLine">3</span>
<span class="BegPosCol">3</span>
<span class="EndPosLine">3</span>
<span class="EndPosCol">122</span>
</li>
</ul>
</div>
</body>
</html>
"#;

    /// The index page, "Subscriptions": "an example of a single event
    /// returned by the controller". Printed with `< a`, an `<a>` that is
    /// never closed, and `simulated>`.
    const SIGNAL_EVENT: &str = r#"<li class="ios-signalstate-ev">    < a href="/rw/iosystem/signals/Virtual/Board1/do1;state" rel="self">    <span class="lvalue">0</span>    <span class="lstate">simulated></span></li>"#;

    /// The index page, "Error handling": the answer to a request for a
    /// signal that does not exist (HTTP 400).
    const ERROR_ANSWER: &str = r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml">    <head>        <title>rw</title>        <base href="http://localhost//"/>    </head>    <body>        <div class="status">            <span class="code">-1073445879</span>            <span class="msg">rws_resource_iosystem.cpp[645] ERROR: rws_component_iosystem.cpp[113]: code: 0xc0048409 eio_signal_open_by_name failed with status = -60;  code:-1073445879 icode:-1</span>        </div>    </body></html>"#;

    /// The index page, "Representation": the pattern every resource
    /// follows.
    const PATTERN: &str = r#"<?xml version="1.0" encoding="UTF-8"?><html xmlns="http://www.w3.org/1999/xhtml">    <head>        <title>abc </title>        <base href="http:// "/>    </head>    <body>        <div class="status">            <span class="code"></span>        </div>        <div class="state">            <a href="" rel="self"></a>            <ul>                <li class="xyz-li">                    <a href="abc/def" class="xyz-zdf" rel="abc"></a>                    <span class="nn">abc</span>                </li>            </ul>        </div>    </body></html>"#;

    /// The manual's example documents by name, also for the tests of the
    /// typed client, which decodes the same documents.
    pub(crate) const FIXTURES: [(&str, &str); 19] = [
        ("identity", IDENTITY),
        ("system", SYSTEM),
        ("ctrlstate", CTRLSTATE),
        ("opmode", OPMODE),
        ("speedratio", SPEEDRATIO),
        ("execution", EXECUTION),
        ("tasks", TASKS),
        ("pcp", PCP),
        ("modules", MODULES),
        ("rmmp poll", RMMP_POLL),
        ("rmmp", RMMP),
        ("signal", SIGNAL),
        ("signals page", SIGNALS_PAGE),
        ("elog", ELOG),
        ("mastership", MASTERSHIP),
        ("subscribed", SUBSCRIBED),
        ("subscribed, no event", SUBSCRIBED_EMPTY),
        ("pp event", PP_EVENT),
        ("signal event", SIGNAL_EVENT),
    ];

    fn read(text: &str) -> Doc {
        parse(text.as_bytes()).unwrap()
    }

    fn link(href: &str, rel: &str) -> Link {
        Link {
            href: href.to_string(),
            rel: rel.to_string(),
        }
    }

    fn spans(item: &Item) -> Vec<(&str, &str)> {
        item.spans
            .iter()
            .map(|(class, text)| (class.as_str(), text.as_str()))
            .collect()
    }

    fn classes(doc: &Doc) -> Vec<&str> {
        doc.items.iter().map(|i| i.class.as_str()).collect()
    }

    #[test]
    fn xhtml_reads_documented_examples() {
        // Identity.
        let doc = read(IDENTITY);
        assert_eq!(doc.status, None);
        assert_eq!(doc.links, vec![link("", "self")]);
        assert_eq!(classes(&doc), ["ctrl-identity-info"]);
        let item = &doc.items[0];
        assert_eq!(item.title.as_deref(), Some("identity"));
        assert_eq!(
            spans(item),
            [
                ("ctrl-name", "CTRL-NAME"),
                ("ctrl-id", "CTRL-ID"),
                ("ctrl-type", "Real Controller"),
                ("ctrl-mac", "00:00:00:00:00:00"),
                ("ctrl-level", "System Level"),
            ]
        );
        assert!(item.links.is_empty());

        // System: items inside an item come after it, each with its own
        // properties and links only.
        let doc = read(SYSTEM);
        assert_eq!(
            classes(&doc),
            [
                "sys-system-li",
                "sys-options-li",
                "sys-option-li",
                "sys-option-li",
                "sys-option-li",
                "sys-energy-li",
                "sys-license-li",
                "sys-products-li",
            ]
        );
        let system = doc.item("sys-system-li").unwrap();
        assert_eq!(system.spans.len(), 17);
        assert_eq!(system.span("rwversion"), Some("6.05.0047"));
        assert_eq!(
            system.span("rwversionname"),
            Some("6.05.00.00 Internal build 0047")
        );
        assert_eq!(
            system.span("sysid"),
            Some("{14C798C8-3C47-4E4C-8CD4-040EC9483A10}")
        );
        assert_eq!(system.span("mctimestamp"), Some("#20:14:43/nov 24 2016#"));
        assert_eq!(system.span("no-such-property"), None);
        let options = doc.item("sys-options-li").unwrap();
        assert!(options.spans.is_empty());
        assert_eq!(options.links, vec![link("options", "self")]);
        let option_texts: Vec<_> = doc
            .items_of("sys-option-li")
            .map(|i| (i.title.as_deref(), i.span("option")))
            .collect();
        assert_eq!(
            option_texts,
            [
                (Some("0"), Some("RobotWare Base")),
                (Some("1"), Some("English")),
                (Some("2"), Some("614-1 FTP and NFS client")),
            ]
        );
        assert_eq!(
            doc.item("sys-energy-li").unwrap().link("self"),
            Some("energy")
        );
        assert_eq!(doc.links, vec![link("", "self")]);

        // Panel: controller state, operating mode, speed ratio.
        let doc = read(CTRLSTATE);
        assert_eq!(
            doc.links,
            vec![link("", "self"), link("?action=show", "action")]
        );
        let state = doc.item("pnl-ctrlstate").unwrap();
        assert_eq!(state.title.as_deref(), Some("ctrlstate"));
        assert_eq!(spans(state), [("ctrlstate", "motoron")]);
        assert_eq!(
            CtrlState::from_wire(state.span("ctrlstate").unwrap()),
            CtrlState::MotorOn
        );
        let doc = read(OPMODE);
        let mode = doc.item("pnl-opmode").unwrap().span("opmode").unwrap();
        assert_eq!(OpMode::from_wire(mode), OpMode::ManR);
        let doc = read(SPEEDRATIO);
        assert_eq!(
            spans(doc.item("pnl-speedratio").unwrap()),
            [("speedratio", "100")]
        );

        // Execution.
        let doc = read(EXECUTION);
        assert_eq!(
            doc.links,
            vec![
                link("execution", "self"),
                link("execution?action=show", "action")
            ]
        );
        assert_eq!(
            spans(doc.item("rap-execution").unwrap()),
            [("ctrlexecstate", "stopped"), ("cycle", "forever")]
        );

        // Tasks.
        let doc = read(TASKS);
        assert_eq!(classes(&doc), ["rap-task-li", "rap-task-li"]);
        let second = &doc.items[1];
        assert_eq!(second.title.as_deref(), Some("T_ROB2"));
        assert_eq!(second.links, vec![link("tasks/T_ROB2", "self")]);
        assert_eq!(
            spans(second),
            [
                ("name", "T_ROB2"),
                ("type", "norm"),
                ("taskstate", "link"),
                ("excstate", "read"),
                ("active", "On"),
                ("motiontask", "TRUE"),
            ]
        );
        assert_eq!(doc.links.len(), 2);

        // Program and motion pointers.
        let doc = read(PCP);
        assert_eq!(
            doc.links,
            vec![
                link("tasks/T_ROB1/pcp", "self"),
                link("tasks/T_ROB1/pcp?action=show", "action")
            ]
        );
        assert_eq!(classes(&doc), ["pcp-info", "pcp-info"]);
        assert_eq!(doc.items[0].title.as_deref(), Some("progpointer"));
        assert_eq!(
            spans(&doc.items[0]),
            [
                ("beginposition", "9,8"),
                ("endposition", "9,20"),
                ("modulemame", "module_test"),
                ("routinename", "main"),
                ("changecount", "-1"),
                ("executiontype", "normal"),
            ]
        );
        assert_eq!(doc.items[1].title.as_deref(), Some("motionpointer"));
        assert_eq!(doc.items[1].span("begposition"), Some("9,20"));
        assert_eq!(doc.items[1].span("endposition"), None);

        // Modules.
        let doc = read(MODULES);
        assert_eq!(doc.links, vec![link("modules?task=T_ROB1", "self")]);
        let modules: Vec<_> = doc
            .items_of("rap-module-info-li")
            .map(|i| (i.title.as_deref(), i.span("name"), i.span("type")))
            .collect();
        assert_eq!(
            modules,
            [
                (Some("T_ROB1/user"), Some("user"), Some("SysMod")),
                (Some("T_ROB1/BASE"), Some("BASE"), Some("SysMod")),
                (
                    Some("T_ROB1/MainModule"),
                    Some("MainModule"),
                    Some("ProgMod")
                ),
            ]
        );

        // RMMP state: properties written as empty elements are empty
        // texts, and stay in their place.
        let doc = read(RMMP);
        assert_eq!(classes(&doc), ["user-rmmp-poll-li", "user-rmmp"]);
        assert_eq!(doc.items[0].links, vec![link("poll", "poll")]);
        assert_eq!(
            spans(&doc.items[1]),
            [
                ("userid", "0"),
                ("alias", ""),
                ("location", ""),
                ("application", ""),
                ("privilege", "none"),
                ("rmmpheldbyme", "true"),
            ]
        );

        // One signal.
        let doc = read(SIGNAL);
        let signal = doc.item("ios-signal").unwrap();
        assert_eq!(signal.title.as_deref(), Some("Local/DRV_1/DRV1CHAIN2"));
        assert_eq!(signal.links, vec![link("devices/DRV_1", "device")]);
        let names: Vec<_> = signal.spans.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(
            names,
            [
                "name",
                "type",
                "category",
                "lvalue",
                "lstate",
                "unitnm",
                "phstate",
                "pvalue",
                "ltime-sec",
                "ltime-microsec",
                "ptime-sec",
                "ptime-microsec",
                "quality",
            ]
        );
        assert_eq!(signal.span("type"), Some("DO"));
        assert_eq!(signal.span("lvalue"), Some("0"));
        assert_eq!(signal.span("lstate"), Some("not simulated"));
        assert_eq!(signal.span("quality"), Some("1"));

        // A page of the signal list: the `next` link, with its `&amp;`
        // read as `&`; the note printed after it belongs to nothing.
        let doc = read(SIGNALS_PAGE);
        assert_eq!(doc.link("next"), Some("signals?start=200&limit=200"));
        assert_eq!(doc.link("self"), Some("signals"));
        assert_eq!(doc.link("prev"), None);
        let signal = doc.item("ios-signal-li").unwrap();
        assert_eq!(signal.link("self"), Some("signals/Local/DRV_1/DRV1TESTE2"));
        assert_eq!(
            spans(signal),
            [
                ("name", "DRV1TESTE2"),
                ("type", "DO"),
                ("category", "safety"),
                ("lvalue", "0"),
                ("lstate", "blocked"),
            ]
        );

        // Event log: a property's other attributes are skipped.
        let doc = read(ELOG);
        assert_eq!(doc.items.len(), 3);
        assert_eq!(doc.items[0].title.as_deref(), Some("/rw/elog/0/5"));
        assert_eq!(doc.items[0].span("msgtype"), Some("1"));
        assert_eq!(doc.items[0].span("code"), Some("10015"));
        assert_eq!(doc.items[0].span("tstamp"), Some("2013-09-08 T 11:22:09"));
        assert_eq!(doc.items[2].span("msgtype"), None);
        assert_eq!(doc.items[2].span("msg-type"), Some("1"));
        assert_eq!(doc.items[2].span("arg1"), Some("TRAFO"));
        assert_eq!(doc.items[2].span("arg2"), Some("trafo_dm1"));
        assert_eq!(doc.items[2].links, vec![link("0/3", "self")]);
        // An item's `code` property is not the document's error status.
        assert_eq!(doc.status, None);

        // Mastership domains: items with a link and no property.
        let doc = read(MASTERSHIP);
        let domains: Vec<_> = doc
            .items_of("msh-resource-li")
            .map(|i| (i.title.as_deref(), i.link("self"), i.spans.len()))
            .collect();
        assert_eq!(
            domains,
            [
                (Some("cfg"), Some("cfg"), 0),
                (Some("motion"), Some("motion"), 0),
                (Some("rapid"), Some("rapid"), 0),
            ]
        );

        // The answer to a subscription: the group, the WebSocket address
        // and the first event.
        let doc = read(SUBSCRIBED);
        assert_eq!(doc.link("group"), Some("subscription/4"));
        assert_eq!(doc.link("self"), Some("ws://localhost/poll/4"));
        let event = doc.item("rap-ctrlexecstate-ev").unwrap();
        assert_eq!(
            event.link("self"),
            Some("/rw/rapid/execution;ctrlexecstate")
        );
        assert_eq!(spans(event), [("ctrlexecstate", "stopped")]);
        let doc = read(SUBSCRIBED_EMPTY);
        assert!(doc.items.is_empty());
        assert_eq!(doc.links.len(), 3);

        // A program pointer event: class names keep their capitals.
        let doc = read(PP_EVENT);
        let event = doc.item("rap-pp-ev").unwrap();
        assert_eq!(event.title.as_deref(), Some("pp"));
        assert_eq!(
            event.link("self"),
            Some("/rw/rapid/tasks/T_ROB1/pcp;programpointerchange")
        );
        assert_eq!(
            spans(event),
            [
                ("module-name", "MainModule"),
                ("routine-name", "routine1"),
                ("BegPosLine", "3"),
                ("BegPosCol", "3"),
                ("EndPosLine", "3"),
                ("EndPosCol", "122"),
            ]
        );
        assert_eq!(event.span("begposline"), None);
    }

    #[test]
    fn xhtml_tolerates_doc_typos() {
        // The only WebSocket event the manual prints: a bare item, `< a`
        // with a space, an <a> that is never closed, and `simulated>`.
        let doc = read(SIGNAL_EVENT);
        assert_eq!(doc.status, None);
        assert!(doc.links.is_empty());
        assert_eq!(classes(&doc), ["ios-signalstate-ev"]);
        let event = &doc.items[0];
        assert_eq!(event.title, None);
        assert_eq!(
            event.links,
            vec![link(
                "/rw/iosystem/signals/Virtual/Board1/do1;state",
                "self"
            )]
        );
        assert_eq!(spans(event), [("lvalue", "0"), ("lstate", "simulated")]);
        // Only a `>` written as itself at the very end is taken for the
        // slip: `&gt;` stays, and so does a `>` inside the text.
        let doc = read(
            r#"<li class="x"><span class="a">1 &gt;</span><span class="b">a > b</span><span class="c">x> </span></li>"#,
        );
        assert_eq!(
            spans(&doc.items[0]),
            [("a", "1 >"), ("b", "a > b"), ("c", "x")]
        );

        // `href= ""` and `href= "?action=show"` (white space after `=`),
        // as the panel pages print them; also around the `=` and in
        // single quotes.
        let doc = read(CTRLSTATE);
        assert_eq!(
            doc.links,
            vec![link("", "self"), link("?action=show", "action")]
        );
        let doc = read("<div class='state'><a rel = 'next' href\n=\n'p?a=1&amp;b=2'></a></div>");
        assert_eq!(doc.links, vec![link("p?a=1&b=2", "next")]);

        // `tile="state"` for `title`: the item is read, without a title.
        let doc = read(RMMP_POLL);
        let poll = doc.item("user-rmmp-poll").unwrap();
        assert_eq!(poll.title, None);
        assert_eq!(
            spans(poll),
            [("code", "-1073445870"), ("status", "NO SUCH REQUEST")]
        );
        assert_eq!(doc.status, None);

        // Elements and attributes the reader does not know are skipped,
        // and their content is read ("Skip elements you don't understand").
        let doc = read(
            r#"<html><body><div class="state"><table><tr><td><ul>
               <li class="x" data-n="1" title="t"><em><span class="a" lang="en">one <b>two</b> three</span></em><br/></li>
               </ul></td></tr></table></div></body></html>"#,
        );
        assert_eq!(doc.items.len(), 1);
        assert_eq!(doc.items[0].title.as_deref(), Some("t"));
        assert_eq!(spans(&doc.items[0]), [("a", "one two three")]);

        // Tag and attribute names in capitals, a comment, a doctype, a
        // byte order mark, and an item written as an empty element.
        let doc = read(
            "\u{feff}<!DOCTYPE html><!-- <li class=\"no\"> --><HTML><BODY><DIV CLASS=\"state\">\
             <UL><LI CLASS=\"x\" TITLE=\"T\"/><LI class=\"y\"><SPAN CLASS=\"a\">1</SPAN></LI></UL>\
             </DIV></BODY></HTML>",
        );
        assert_eq!(classes(&doc), ["x", "y"]);
        assert_eq!(doc.items[0].title.as_deref(), Some("T"));
        assert!(doc.items[0].spans.is_empty());
        assert_eq!(spans(&doc.items[1]), [("a", "1")]);

        // A property left open is closed by its item, and a closing tag
        // with nothing to close is ignored.
        let doc = read(r#"</ul><li class="x"><span class="a">1</li></span></p>"#);
        assert_eq!(spans(&doc.items[0]), [("a", "1")]);

        // A `<` that starts no tag is text.
        let doc = read(r#"<li class="x"><span class="a">1 < 2 <= 3</span></li>"#);
        assert_eq!(spans(&doc.items[0]), [("a", "1 < 2 <= 3")]);

        // So is a `<` with a space and a letter after it. White space
        // before a tag name is read only in the shape of the manual's
        // slip (a known element with an attribute, closed before the next
        // `<`), so a comparison never swallows the closing tag after it.
        let doc = read(
            r#"<li class="x"><span class="msg">value < limit</span><span class="b">2</span></li>"#,
        );
        assert_eq!(spans(&doc.items[0]), [("msg", "value < limit"), ("b", "2")]);
        let doc = read(
            r#"<li class="x"><span class="a">a < b</span><span class="b">i < a > 0</span><span class="c">x < li</span><span class="d">< span class=</span><span class="e">n < a</span><span class="f">< /span></span></li>"#,
        );
        assert_eq!(
            spans(&doc.items[0]),
            [
                ("a", "a < b"),
                ("b", "i < a > 0"),
                ("c", "x < li"),
                ("d", "< span class="),
                ("e", "n < a"),
                ("f", "< /span"),
            ]
        );
        assert!(doc.items[0].links.is_empty());
        // The slip's shape with other known elements and spacing.
        let doc =
            read("<  li class=\"x\">\n<\tspan class=\"a\">1</span><\na rel='r' href='h'/></li>");
        assert_eq!(classes(&doc), ["x"]);
        assert_eq!(spans(&doc.items[0]), [("a", "1")]);
        assert_eq!(doc.items[0].links, vec![link("h", "r")]);
    }

    #[test]
    fn xhtml_status_code_and_msg() {
        // The manual's error answer.
        let doc = read(ERROR_ANSWER);
        assert_eq!(
            doc.status,
            Some(Status {
                code: Some(-1_073_445_879),
                msg: Some(
                    "rws_resource_iosystem.cpp[645] ERROR: rws_component_iosystem.cpp[113]: \
                     code: 0xc0048409 eio_signal_open_by_name failed with status = -60;  \
                     code:-1073445879 icode:-1"
                        .to_string()
                ),
            })
        );
        assert!(doc.items.is_empty());
        assert!(doc.links.is_empty());

        // The manual's pattern: a status block with an empty code, then
        // the state.
        let doc = read(PATTERN);
        assert_eq!(
            doc.status,
            Some(Status {
                code: None,
                msg: None
            })
        );
        assert_eq!(doc.links, vec![link("", "self")]);
        assert_eq!(classes(&doc), ["xyz-li"]);
        assert_eq!(doc.items[0].title, None);
        assert_eq!(doc.items[0].links, vec![link("abc/def", "abc")]);
        assert_eq!(spans(&doc.items[0]), [("nn", "abc")]);

        // No status block is `None`, not an empty status.
        assert_eq!(read(EXECUTION).status, None);
        assert_eq!(read("").status, None);

        // A code that is not a number is no code; the message is kept.
        let doc = read(
            r#"<div class="status"><span class="code">0xc0048409</span><span class="msg">m</span></div>"#,
        );
        assert_eq!(
            doc.status,
            Some(Status {
                code: None,
                msg: Some("m".to_string())
            })
        );

        // Entities, characters outside ASCII, CDATA and line breaks in a
        // message; a property of another class in the block is skipped.
        let doc = read(
            "<div class=\"status\">\n<span class=\"code\"> 294912 </span>\n<span class=\"msg\">\n  a &lt;b&gt; &amp; &quot;c&quot; &apos;d&apos; &#233;&#xE9;\u{e9} &#x20AC; <![CDATA[<raw> &amp;]]> &nbsp; &; &#; &#xZZ; &#0; &#xD800; &#1114112;\n</span><span class=\"other\">x</span></div>",
        );
        assert_eq!(
            doc.status,
            Some(Status {
                code: Some(294_912),
                msg: Some(
                    "a <b> & \"c\" 'd' \u{e9}\u{e9}\u{e9} \u{20ac} <raw> &amp; &nbsp; &; &#; \
                     &#xZZ; \u{fffd} \u{fffd} \u{fffd}"
                        .to_string()
                ),
            })
        );

        // A byte that is not UTF-8 does not lose the answer.
        let mut bytes =
            br#"<div class="status"><span class="code">-1</span><span class="msg">caf"#.to_vec();
        bytes.push(0xe9); // Latin-1 e-acute, not UTF-8
        bytes.extend_from_slice(b"</span></div>");
        let doc = parse(&bytes).unwrap();
        assert_eq!(
            doc.status,
            Some(Status {
                code: Some(-1),
                msg: Some("caf\u{fffd}".to_string())
            })
        );

        // A status block and a state in one answer; properties of the
        // state's items stay with the items.
        let doc = read(
            r#"<div class="status"><span class="code">5</span></div><div class="state"><ul><li class="x"><span class="code">7</span><span class="msg">item</span></li></ul></div>"#,
        );
        assert_eq!(
            doc.status,
            Some(Status {
                code: Some(5),
                msg: None
            })
        );
        assert_eq!(spans(&doc.items[0]), [("code", "7"), ("msg", "item")]);
    }

    /// Every cut of every example gives a document or an error, and a cut
    /// that loses content is never a shorter document: it is an error, an
    /// empty document (the cut came before anything), or the whole one
    /// (only white space was cut).
    #[test]
    fn xhtml_every_prefix_is_a_doc_or_an_error() {
        let extra = [
            ("error answer", ERROR_ANSWER),
            ("pattern", PATTERN),
            (
                "entities and cdata",
                "<li class=\"x\" title='a&amp;b'><span class=\"a\">\u{e9}&#233;<![CDATA[x]]>&lt;</span><!-- c --></li>",
            ),
        ];
        let mut errors = 0;
        let mut cuts = 0;
        for (name, text) in FIXTURES.iter().chain(&extra) {
            let whole = parse(text.as_bytes()).unwrap_or_else(|e| panic!("{name}: {e}"));
            assert_ne!(whole, Doc::default(), "{name} reads as nothing");
            let bytes = text.as_bytes();
            cuts += bytes.len();
            for cut in 0..bytes.len() {
                match parse(&bytes[..cut]) {
                    Ok(doc) => assert!(
                        doc == Doc::default() || doc == whole,
                        "{name}: the first {cut} bytes read as a shorter document"
                    ),
                    Err(RwsError::Protocol(what)) => {
                        assert!(
                            what.ends_with("so part of it is missing."),
                            "{name}: {what}"
                        );
                        errors += 1;
                    }
                    Err(other) => panic!("{name}: the first {cut} bytes gave {other:?}"),
                }
            }
        }
        // Nearly every cut loses content and so must be an error (the rest
        // fall in leading or trailing white space, or in the XML
        // declaration's first byte).
        assert!(
            errors * 10 > cuts * 9,
            "only {errors} of {cuts} cuts were errors"
        );
    }

    /// Damaged examples (one byte replaced or removed, at every place)
    /// give a document or a protocol error, never a panic.
    #[test]
    fn xhtml_survives_damaged_examples() {
        let mut read_ok = 0usize;
        let mut refused = 0usize;
        for (name, text) in FIXTURES {
            let bytes = text.as_bytes();
            let mut damaged = Vec::with_capacity(bytes.len());
            for at in 0..bytes.len() {
                for with in [
                    Some(b'<'),
                    Some(b'>'),
                    Some(b'"'),
                    Some(b'&'),
                    Some(0xff),
                    None,
                ] {
                    damaged.clear();
                    damaged.extend_from_slice(&bytes[..at]);
                    damaged.extend(with);
                    damaged.extend_from_slice(&bytes[at + 1..]);
                    match parse(&damaged) {
                        Ok(_) => read_ok += 1,
                        Err(RwsError::Protocol(_)) => refused += 1,
                        Err(other) => panic!("{name}: damage at {at} gave {other:?}"),
                    }
                }
            }
        }
        assert!(
            read_ok > 0 && refused > 0,
            "{read_ok} read, {refused} refused"
        );
    }

    #[test]
    fn xhtml_limits() {
        // Size: one byte over the limit is refused before any reading.
        let big = vec![b' '; MAX_BYTES + 1];
        let Err(RwsError::Protocol(what)) = parse(&big) else {
            panic!("an oversize document was read");
        };
        assert_eq!(
            what,
            "the document is 8388609 bytes; OpenStation reads at most 8 MiB of Robot Web \
             Services XHTML."
        );
        assert_eq!(parse(&big[..MAX_BYTES]).unwrap(), Doc::default());

        // Items: the limit itself is read, one more is refused.
        let mut list = "<ul>".to_string();
        list.push_str(&"<li class=\"x\"/>".repeat(MAX_ITEMS));
        let closed = format!("{list}</ul>");
        assert_eq!(read(&closed).items.len(), MAX_ITEMS);
        let over = format!("{list}<li class=\"x\"/></ul>");
        assert_eq!(
            parse(over.as_bytes()),
            Err(RwsError::Protocol(
                "the document lists more than 20000 items.".to_string()
            ))
        );

        // Properties and links, counted together: the limit itself is
        // read, one more of either kind is refused, in an item or not.
        let half = MAX_PARTS / 2;
        let full = format!(
            "<li class=\"x\">{}{}",
            "<span class=\"a\"/>".repeat(half),
            "<a rel=x>".repeat(half)
        );
        let doc = read(&format!("{full}</li>"));
        assert_eq!(doc.items[0].spans.len(), half);
        assert_eq!(doc.items[0].links.len(), half);
        let too_many: Result<Doc, RwsError> = Err(RwsError::Protocol(
            "the document holds more than 200000 properties and links.".to_string(),
        ));
        assert_eq!(
            parse(format!("{full}<span class=\"a\"/></li>").as_bytes()),
            too_many
        );
        assert_eq!(parse(format!("{full}<a rel=x></li>").as_bytes()), too_many);
        assert_eq!(
            parse(format!("{full}</li><span>1</span>").as_bytes()),
            too_many
        );
        assert_eq!(
            parse("<a rel=x>".repeat(MAX_PARTS + 1).as_bytes()),
            too_many
        );
        assert_eq!(read(&"<a rel=x>".repeat(MAX_PARTS)).links.len(), MAX_PARTS);

        // Nesting: 64 deep is read, 65 is refused.
        let nested = |depth: usize| format!("{}{}", "<ul>".repeat(depth), "</ul>".repeat(depth));
        assert_eq!(read(&nested(MAX_DEPTH)), Doc::default());
        assert_eq!(
            parse(nested(MAX_DEPTH + 1).as_bytes()),
            Err(RwsError::Protocol(
                "the document nests its elements more than 64 deep.".to_string()
            ))
        );

        // An unfinished document names what is still open.
        assert_eq!(
            parse(b"<html><body><ul><li class=\"x\"><span class=\"a\">1"),
            Err(RwsError::Protocol(
                "the document ends before </span> is closed, so part of it is missing.".to_string()
            ))
        );
        assert_eq!(
            parse(b"<li class=\"x\"><span class=\"a\">1</span"),
            Err(RwsError::Protocol(
                "the document stops in the middle of a tag, so part of it is missing.".to_string()
            ))
        );
    }

    /// Input built to cost more than its length does not: each of these
    /// would take minutes if a step looked ahead through the whole rest.
    #[test]
    fn xhtml_hostile_input_is_linear() {
        let n = 400_000;
        let cases = [
            format!(
                "<li class=\"x\"><span class=\"a\">{}</span></li>",
                "&".repeat(n)
            ),
            format!(
                "<li class=\"x\"><span class=\"a\">{}</span></li>",
                "< ".repeat(n)
            ),
            format!("<ul>{}</ul>", "</li></span></div>".repeat(n / 4)),
            format!("<li class=\"x\" {}/>", "a=b ".repeat(n / 2)),
            format!("<li class=\"x\">{}</li>", "<span/>".repeat(n / 4)),
            format!("<div class=\"state\">{}</div>", "<a rel=x>".repeat(n / 4)),
            format!(
                "<li class=\"x\"><span class=\"a\">{}</span></li>",
                "< a b=c ".repeat(n / 8)
            ),
            format!(
                "<li class=\"x\"><span class=\"a\">{}</span></li>",
                "< a b ".repeat(n / 8)
            ),
        ];
        let started = std::time::Instant::now();
        let docs: Vec<Doc> = cases.iter().map(|text| read(text)).collect();
        assert_eq!(docs[0].items[0].span("a").map(str::len), Some(n));
        assert_eq!(docs[1].items[0].span("a").map(str::len), Some(2 * n - 1));
        assert_eq!(docs[2], Doc::default());
        assert_eq!(docs[3].items[0].class, "x");
        assert_eq!(docs[4].items[0].spans.len(), n / 4);
        assert_eq!(docs[5].links.len(), n / 4);
        assert_eq!(docs[6].items[0].span("a").map(str::len), Some(n - 1));
        assert_eq!(
            docs[7].items[0].span("a").map(str::len),
            Some(n * 6 / 8 - 1)
        );
        assert!(
            started.elapsed() < std::time::Duration::from_secs(20),
            "reading took {:?}",
            started.elapsed()
        );
    }
}
