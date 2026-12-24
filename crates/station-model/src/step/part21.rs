//! ISO 10303-21 ("Part 21") exchange-structure reader: the clear-text
//! file form of STEP, turned into a map of entity instances.
//!
//! Handled: the `ISO-10303-21;` … `END-ISO-10303-21;` frame, the `HEADER`
//! section (only `FILE_SCHEMA` is kept), one or more `DATA` sections,
//! simple instances `#1=NAME(…);`, complex instances `#1=(A(…)B(…));`,
//! and every parameter form: instance references `#n`, integers and reals,
//! strings, enumerations `.X.`, `$` (unset), `*` (derived), lists, typed
//! parameters such as `LENGTH_MEASURE(25.4)`, and binaries `"…"`.
//! Comments `/* … */` are skipped. Other sections (anchor, reference,
//! signature — edition 3) are skipped whole.
//!
//! ASSUMPTION (A35): inside a string, `''` stands for one apostrophe; other
//! control directives (`\X2\…\X0\` and the like) are kept as written.
//! Strings are only names here, never geometry, so a wrong decoding can at
//! worst garble a label.
//!
//! The reader never panics: malformed input is a [`Part21Error`] naming
//! the line.

use std::collections::BTreeMap;
use std::fmt;

/// Deepest list nesting accepted; real files nest three or four levels.
const MAX_DEPTH: usize = 64;

/// One parameter of an entity record.
#[derive(Debug, Clone, PartialEq)]
pub enum Param {
    /// A reference to another instance, `#n`.
    Ref(u64),
    /// An integer or real.
    Num(f64),
    /// A string (apostrophes unescaped).
    Str(String),
    /// An enumeration or boolean/logical value, without the dots
    /// (`.T.` → `T`).
    Enum(String),
    /// A binary, as written between the quotes.
    Binary(String),
    /// A list (aggregate).
    List(Vec<Param>),
    /// A typed parameter such as `LENGTH_MEASURE(25.4)`.
    Typed(String, Vec<Param>),
    /// `$`: the attribute is not set.
    Unset,
    /// `*`: the attribute is derived (re-declared in a subtype).
    Derived,
}

impl Param {
    /// The referenced instance id.
    #[must_use]
    pub fn as_ref_id(&self) -> Option<u64> {
        match self {
            Self::Ref(id) => Some(*id),
            _ => None,
        }
    }

    /// The number, also through a typed parameter (`LENGTH_MEASURE(2.0)`).
    #[must_use]
    pub fn as_num(&self) -> Option<f64> {
        match self {
            Self::Num(v) => Some(*v),
            Self::Typed(_, inner) => inner.first()?.as_num(),
            _ => None,
        }
    }

    /// The list items.
    #[must_use]
    pub fn as_list(&self) -> Option<&[Param]> {
        match self {
            Self::List(items) => Some(items),
            _ => None,
        }
    }

    /// The enumeration value (without dots).
    #[must_use]
    pub fn as_enum(&self) -> Option<&str> {
        match self {
            Self::Enum(e) => Some(e),
            _ => None,
        }
    }

    /// A BOOLEAN/LOGICAL: `.T.` → true, `.F.` → false.
    #[must_use]
    pub fn as_bool(&self) -> Option<bool> {
        match self.as_enum()? {
            "T" | "TRUE" => Some(true),
            "F" | "FALSE" => Some(false),
            _ => None,
        }
    }
}

/// One entity record: its upper-case type name and parameters.
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    /// Entity type name, upper case.
    pub name: String,
    /// Parameters in file order.
    pub params: Vec<Param>,
}

impl Record {
    /// Parameter `i`.
    #[must_use]
    pub fn param(&self, i: usize) -> Option<&Param> {
        self.params.get(i)
    }
}

/// An entity instance: one record, or several for a complex instance.
#[derive(Debug, Clone, PartialEq)]
pub enum Instance {
    /// `#n=NAME(…);`
    Simple(Record),
    /// `#n=(A(…)B(…));` — the partial records in file order.
    Complex(Vec<Record>),
}

impl Instance {
    /// The record of type `name`: the simple record if it has that name,
    /// or that part of a complex instance.
    #[must_use]
    pub fn part(&self, name: &str) -> Option<&Record> {
        match self {
            Self::Simple(r) => (r.name == name).then_some(r),
            Self::Complex(parts) => parts.iter().find(|r| r.name == name),
        }
    }

    /// The simple record, whatever its name.
    #[must_use]
    pub fn simple(&self) -> Option<&Record> {
        match self {
            Self::Simple(r) => Some(r),
            Self::Complex(_) => None,
        }
    }

    /// Every record name of the instance.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        let parts: &[Record] = match self {
            Self::Simple(r) => std::slice::from_ref(r),
            Self::Complex(parts) => parts,
        };
        parts.iter().map(|r| r.name.as_str())
    }
}

/// A parsed exchange structure.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Exchange {
    /// The schema names from `FILE_SCHEMA`.
    pub schemas: Vec<String>,
    /// Every instance of the data sections, by id.
    pub instances: BTreeMap<u64, Instance>,
}

impl Exchange {
    /// The instance `#id`.
    #[must_use]
    pub fn get(&self, id: u64) -> Option<&Instance> {
        self.instances.get(&id)
    }

    /// The simple record `#id`, whatever its type.
    #[must_use]
    pub fn record(&self, id: u64) -> Option<&Record> {
        self.get(id)?.simple()
    }

    /// Ids of every simple instance of type `name`, in id order.
    pub fn ids_of<'a>(&'a self, name: &'a str) -> impl Iterator<Item = u64> + 'a {
        self.instances
            .iter()
            .filter(move |(_, inst)| inst.simple().is_some_and(|r| r.name == name))
            .map(|(id, _)| *id)
    }

    /// Ids of every instance, simple or complex, that has a record of
    /// type `name`, in id order. A complex instance is found under each
    /// of its partial records' names, whatever their order in the file.
    pub fn ids_with<'a>(&'a self, name: &'a str) -> impl Iterator<Item = u64> + 'a {
        self.instances
            .iter()
            .filter(move |(_, inst)| inst.part(name).is_some())
            .map(|(id, _)| *id)
    }
}

/// Why a file is not a readable exchange structure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Part21Error {
    /// 1-based line of the problem.
    pub line: usize,
    /// What is wrong.
    pub message: String,
}

impl fmt::Display for Part21Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for Part21Error {}

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Keyword(String),
    Inst(u64),
    Num(f64),
    Str(String),
    Enum(String),
    Binary(String),
    Dollar,
    Star,
    Open,
    Close,
    Comma,
    Equals,
    Semi,
}

/// A token as an error message shows it: what the file holds, not how the
/// parser stores it.
impl fmt::Display for Tok {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            // Words longer than a message quotes are described instead.
            Tok::Keyword(k) => match super::shown::quotable(k) {
                Some(k) => write!(f, "'{k}'"),
                None => f.write_str(&super::shown::quoted(k, "keyword")),
            },
            Tok::Inst(id) => write!(f, "'#{id}'"),
            Tok::Num(v) => write!(f, "the number {}", super::shown::number(*v)),
            Tok::Str(_) => f.write_str("a string"),
            Tok::Enum(e) => match super::shown::quotable(e) {
                Some(e) => write!(f, "'.{e}.'"),
                None => f.write_str(&super::shown::quoted(e, "enumeration")),
            },
            Tok::Binary(_) => f.write_str("a binary value"),
            Tok::Dollar => f.write_str("'$'"),
            Tok::Star => f.write_str("'*'"),
            Tok::Open => f.write_str("'('"),
            Tok::Close => f.write_str("')'"),
            Tok::Comma => f.write_str("','"),
            Tok::Equals => f.write_str("'='"),
            Tok::Semi => f.write_str("';'"),
        }
    }
}

struct Lexer<'a> {
    src: &'a [u8],
    pos: usize,
    line: usize,
}

impl<'a> Lexer<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            src: text.as_bytes(),
            pos: 0,
            line: 1,
        }
    }

    fn err(&self, message: impl Into<String>) -> Part21Error {
        Part21Error {
            line: self.line,
            message: message.into(),
        }
    }

    fn peek_byte(&self) -> Option<u8> {
        self.src.get(self.pos).copied()
    }

    fn bump(&mut self) -> Option<u8> {
        let b = self.peek_byte()?;
        self.pos += 1;
        if b == b'\n' {
            self.line += 1;
        }
        Some(b)
    }

    fn skip_space(&mut self) -> Result<(), Part21Error> {
        loop {
            match self.peek_byte() {
                Some(b) if b.is_ascii_whitespace() => {
                    self.bump();
                }
                Some(b'/') if self.src.get(self.pos + 1) == Some(&b'*') => {
                    let start = self.line;
                    self.bump();
                    self.bump();
                    loop {
                        match self.bump() {
                            Some(b'*') if self.peek_byte() == Some(b'/') => {
                                self.bump();
                                break;
                            }
                            Some(_) => {}
                            None => {
                                return Err(Part21Error {
                                    line: start,
                                    message: "comment is never closed".to_owned(),
                                });
                            }
                        }
                    }
                }
                _ => return Ok(()),
            }
        }
    }

    fn slice(&self, from: usize) -> String {
        String::from_utf8_lossy(self.src.get(from..self.pos).unwrap_or_default()).into_owned()
    }

    /// The next token, `None` at the end of input.
    fn next(&mut self) -> Result<Option<Tok>, Part21Error> {
        self.skip_space()?;
        let Some(b) = self.peek_byte() else {
            return Ok(None);
        };
        let tok = match b {
            b'(' => {
                self.bump();
                Tok::Open
            }
            b')' => {
                self.bump();
                Tok::Close
            }
            b',' => {
                self.bump();
                Tok::Comma
            }
            b'=' => {
                self.bump();
                Tok::Equals
            }
            b';' => {
                self.bump();
                Tok::Semi
            }
            b'$' => {
                self.bump();
                Tok::Dollar
            }
            b'*' => {
                self.bump();
                Tok::Star
            }
            b'#' => {
                self.bump();
                let start = self.pos;
                while self.peek_byte().is_some_and(|c| c.is_ascii_digit()) {
                    self.bump();
                }
                let digits = self.slice(start);
                let id = digits
                    .parse::<u64>()
                    .map_err(|_| self.err(format!("bad instance name '#{digits}'")))?;
                Tok::Inst(id)
            }
            b'\'' => {
                self.bump();
                let mut bytes = Vec::new();
                loop {
                    match self.bump() {
                        Some(b'\'') if self.peek_byte() == Some(b'\'') => {
                            self.bump();
                            bytes.push(b'\'');
                        }
                        Some(b'\'') => break,
                        Some(c) => bytes.push(c),
                        None => return Err(self.err("string is never closed")),
                    }
                }
                Tok::Str(String::from_utf8_lossy(&bytes).into_owned())
            }
            b'<' => {
                // Edition 3 anchor names and URIs (`<name>`): only ever
                // skipped here, so kept as a string.
                self.bump();
                let start = self.pos;
                loop {
                    match self.bump() {
                        Some(b'>') => break,
                        Some(_) => {}
                        None => return Err(self.err("'<' is never closed by '>'")),
                    }
                }
                let s = self.slice(start);
                Tok::Str(s.trim_end_matches('>').to_owned())
            }
            b'"' => {
                self.bump();
                let start = self.pos;
                loop {
                    match self.bump() {
                        Some(b'"') => break,
                        Some(_) => {}
                        None => return Err(self.err("binary is never closed")),
                    }
                }
                let s = self.slice(start);
                Tok::Binary(s.trim_end_matches('"').to_owned())
            }
            b'.' if self
                .src
                .get(self.pos + 1)
                .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_') =>
            {
                self.bump();
                let start = self.pos;
                while self
                    .peek_byte()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_')
                {
                    self.bump();
                }
                let name = self.slice(start).to_ascii_uppercase();
                if self.bump() != Some(b'.') {
                    return Err(self.err(format!("enumeration .{name} is not closed by '.'")));
                }
                Tok::Enum(name)
            }
            b'+' | b'-' | b'.' | b'0'..=b'9' => {
                let start = self.pos;
                self.bump();
                while self.peek_byte().is_some_and(|c| {
                    c.is_ascii_digit() || matches!(c, b'.' | b'E' | b'e' | b'+' | b'-')
                }) {
                    self.bump();
                }
                let text = self.slice(start);
                let value = text
                    .parse::<f64>()
                    .ok()
                    .filter(|v| v.is_finite())
                    .ok_or_else(|| self.err(format!("bad number '{text}'")))?;
                Tok::Num(value)
            }
            c if c.is_ascii_alphabetic() || c == b'!' || c == b'_' => {
                let start = self.pos;
                self.bump();
                while self
                    .peek_byte()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
                {
                    self.bump();
                }
                Tok::Keyword(self.slice(start).to_ascii_uppercase())
            }
            other => {
                return Err(self.err(format!("unexpected character '{}'", other as char)));
            }
        };
        Ok(Some(tok))
    }
}

struct Parser<'a> {
    lex: Lexer<'a>,
    peeked: Option<Tok>,
}

impl<'a> Parser<'a> {
    fn peek(&mut self) -> Result<Option<&Tok>, Part21Error> {
        if self.peeked.is_none() {
            self.peeked = self.lex.next()?;
        }
        Ok(self.peeked.as_ref())
    }

    fn next(&mut self) -> Result<Option<Tok>, Part21Error> {
        match self.peeked.take() {
            Some(t) => Ok(Some(t)),
            None => self.lex.next(),
        }
    }

    fn expect(&mut self, want: &Tok, what: &str) -> Result<(), Part21Error> {
        match self.next()? {
            Some(t) if &t == want => Ok(()),
            Some(t) => Err(self.lex.err(format!("expected {what}, found {t}"))),
            None => Err(self
                .lex
                .err(format!("expected {what}, found the end of the file"))),
        }
    }

    fn keyword(&mut self, what: &str) -> Result<String, Part21Error> {
        match self.next()? {
            Some(Tok::Keyword(k)) => Ok(k),
            Some(t) => Err(self.lex.err(format!("expected {what}, found {t}"))),
            None => Err(self
                .lex
                .err(format!("expected {what}, found the end of the file"))),
        }
    }

    /// `( p, p, … )` — the opening parenthesis not yet consumed.
    fn param_list(&mut self, depth: usize) -> Result<Vec<Param>, Part21Error> {
        if depth > MAX_DEPTH {
            return Err(self.lex.err("lists are nested too deeply"));
        }
        self.expect(&Tok::Open, "'('")?;
        let mut out = Vec::new();
        if self.peek()? == Some(&Tok::Close) {
            self.next()?;
            return Ok(out);
        }
        loop {
            out.push(self.param(depth)?);
            match self.next()? {
                Some(Tok::Comma) => {}
                Some(Tok::Close) => return Ok(out),
                Some(t) => return Err(self.lex.err(format!("expected ',' or ')', found {t}"))),
                None => return Err(self.lex.err("parameter list is never closed")),
            }
        }
    }

    fn param(&mut self, depth: usize) -> Result<Param, Part21Error> {
        if self.peek()? == Some(&Tok::Open) {
            return Ok(Param::List(self.param_list(depth + 1)?));
        }
        match self.next()? {
            Some(Tok::Inst(id)) => Ok(Param::Ref(id)),
            Some(Tok::Num(v)) => Ok(Param::Num(v)),
            Some(Tok::Str(s)) => Ok(Param::Str(s)),
            Some(Tok::Enum(e)) => Ok(Param::Enum(e)),
            Some(Tok::Binary(b)) => Ok(Param::Binary(b)),
            Some(Tok::Dollar) => Ok(Param::Unset),
            Some(Tok::Star) => Ok(Param::Derived),
            Some(Tok::Keyword(k)) => Ok(Param::Typed(k, self.param_list(depth + 1)?)),
            Some(t) => Err(self.lex.err(format!("unexpected {t} in a parameter list"))),
            None => Err(self.lex.err("the file ends inside a parameter list")),
        }
    }

    fn record(&mut self, name: String) -> Result<Record, Part21Error> {
        let params = self.param_list(0)?;
        Ok(Record { name, params })
    }

    /// Skip tokens up to and including `ENDSEC;`.
    fn skip_section(&mut self) -> Result<(), Part21Error> {
        loop {
            match self.next()? {
                Some(Tok::Keyword(k)) if k == "ENDSEC" => {
                    return self.expect(&Tok::Semi, "';' after ENDSEC");
                }
                Some(_) => {}
                None => return Err(self.lex.err("a section is never closed by ENDSEC")),
            }
        }
    }

    fn header(&mut self, out: &mut Exchange) -> Result<(), Part21Error> {
        loop {
            let name = self.keyword("a header entity or ENDSEC")?;
            if name == "ENDSEC" {
                return self.expect(&Tok::Semi, "';' after ENDSEC");
            }
            let rec = self.record(name)?;
            self.expect(&Tok::Semi, "';' after a header entity")?;
            if rec.name == "FILE_SCHEMA"
                && let Some(list) = rec.param(0).and_then(Param::as_list)
            {
                out.schemas.extend(list.iter().filter_map(|p| match p {
                    Param::Str(s) => Some(s.clone()),
                    _ => None,
                }));
            }
        }
    }

    fn data(&mut self, out: &mut Exchange) -> Result<(), Part21Error> {
        // Edition 3 allows `DATA('name',('schema'));`.
        if self.peek()? == Some(&Tok::Open) {
            self.param_list(0)?;
        }
        self.expect(&Tok::Semi, "';' after DATA")?;
        loop {
            match self.next()? {
                Some(Tok::Keyword(k)) if k == "ENDSEC" => {
                    return self.expect(&Tok::Semi, "';' after ENDSEC");
                }
                Some(Tok::Inst(id)) => {
                    self.expect(&Tok::Equals, "'=' after an instance name")?;
                    let inst = if self.peek()? == Some(&Tok::Open) {
                        self.next()?;
                        let mut parts = Vec::new();
                        loop {
                            match self.next()? {
                                Some(Tok::Close) => break,
                                Some(Tok::Keyword(k)) => parts.push(self.record(k)?),
                                Some(t) => {
                                    return Err(self.lex.err(format!(
                                        "expected an entity name in a complex instance, \
                                         found {t}"
                                    )));
                                }
                                None => return Err(self.lex.err("complex instance never closed")),
                            }
                        }
                        Instance::Complex(parts)
                    } else {
                        let name = self.keyword("an entity name")?;
                        Instance::Simple(self.record(name)?)
                    };
                    self.expect(&Tok::Semi, "';' after an instance")?;
                    if out.instances.insert(id, inst).is_some() {
                        return Err(self.lex.err(format!("instance #{id} is defined twice")));
                    }
                }
                Some(t) => {
                    return Err(self
                        .lex
                        .err(format!("expected an instance or ENDSEC, found {t}")));
                }
                None => return Err(self.lex.err("the DATA section is never closed")),
            }
        }
    }
}

/// Parse a Part 21 file.
///
/// # Errors
/// [`Part21Error`] when the text is not a well-formed exchange structure.
pub fn parse(text: &str) -> Result<Exchange, Part21Error> {
    let mut p = Parser {
        lex: Lexer::new(text),
        peeked: None,
    };
    match p.next()? {
        Some(Tok::Keyword(k)) if k == "ISO-10303-21" => {}
        _ => {
            return Err(Part21Error {
                line: 1,
                message: "not a STEP file: it does not start with ISO-10303-21;".to_owned(),
            });
        }
    }
    p.expect(&Tok::Semi, "';' after ISO-10303-21")?;
    let mut out = Exchange::default();
    loop {
        let k = p.keyword("a section or END-ISO-10303-21")?;
        match k.as_str() {
            "HEADER" => {
                p.expect(&Tok::Semi, "';' after HEADER")?;
                p.header(&mut out)?;
            }
            "DATA" => p.data(&mut out)?,
            "END-ISO-10303-21" => {
                p.expect(&Tok::Semi, "';' after END-ISO-10303-21")?;
                return Ok(out);
            }
            _ => {
                if p.peek()? == Some(&Tok::Open) {
                    p.param_list(0)?;
                }
                p.skip_section()?;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    const SMALL: &str = "ISO-10303-21;
HEADER;
/* a comment; with a semicolon */
FILE_DESCRIPTION(('a test'),'2;1');
FILE_NAME('it''s.stp','2026-12-04T00:00:00',(''),(''),'','','');
FILE_SCHEMA(('AUTOMOTIVE_DESIGN { 1 0 10303 214 1 1 1 1 }'));
ENDSEC;
DATA;
#1=CARTESIAN_POINT('',(0.,-1.5,2.E+01));
#2=DIRECTION('dir',(0.,0.,1.));
#3=AXIS2_PLACEMENT_3D('',#1,#2,$);
#4=ORIENTED_EDGE('',*,*,#9,.T.);
#5=(LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));
#6=LENGTH_MEASURE_WITH_UNIT(LENGTH_MEASURE(25.4),#5);
#7=B('x',\"0F\",3);
ENDSEC;
END-ISO-10303-21;
";

    #[test]
    fn parses_header_simple_complex_and_typed_parameters() {
        let ex = parse(SMALL).unwrap();
        assert_eq!(
            ex.schemas,
            vec!["AUTOMOTIVE_DESIGN { 1 0 10303 214 1 1 1 1 }"]
        );
        assert_eq!(ex.instances.len(), 7);
        let p = ex.record(1).unwrap();
        assert_eq!(p.name, "CARTESIAN_POINT");
        let coords: Vec<f64> = p.params[1]
            .as_list()
            .unwrap()
            .iter()
            .map(|c| c.as_num().unwrap())
            .collect();
        assert_eq!(coords, vec![0.0, -1.5, 20.0]);
        let a = ex.record(3).unwrap();
        assert_eq!(a.params[1].as_ref_id(), Some(1));
        assert_eq!(a.params[3], Param::Unset);
        let e = ex.record(4).unwrap();
        assert_eq!(e.params[1], Param::Derived);
        assert_eq!(e.params[4].as_bool(), Some(true));
        let unit = ex.get(5).unwrap();
        assert!(ex.record(5).is_none());
        assert_eq!(
            unit.names().collect::<Vec<_>>(),
            vec!["LENGTH_UNIT", "NAMED_UNIT", "SI_UNIT"]
        );
        let si = unit.part("SI_UNIT").unwrap();
        assert_eq!(si.params[0].as_enum(), Some("MILLI"));
        let m = ex.record(6).unwrap();
        assert_eq!(m.params[0].as_num(), Some(25.4));
        assert_eq!(
            ex.record(7).unwrap().params[1],
            Param::Binary("0F".to_owned())
        );
        assert_eq!(ex.ids_of("DIRECTION").collect::<Vec<_>>(), vec![2]);
    }

    #[test]
    fn ids_with_finds_complex_instances() {
        // #2 is the shape a public exporter file writes for a rational
        // spline surface; #4 lists the same records in another order.
        let text = "ISO-10303-21;HEADER;ENDSEC;DATA;
#1=B_SPLINE_SURFACE_WITH_KNOTS('',1,1,((#7,#8),(#9,#10)),.UNSPECIFIED.,.F.,.F.,.F.,(2,2),(2,2),
(0.,1.),(0.,1.),.UNSPECIFIED.);
#2=(BOUNDED_SURFACE()B_SPLINE_SURFACE(1,1,((#7,#8),(#9,#10)),.UNSPECIFIED.,.F.,.F.,.F.)
B_SPLINE_SURFACE_WITH_KNOTS((2,2),(2,2),(0.,1.),(0.,1.),.UNSPECIFIED.)
GEOMETRIC_REPRESENTATION_ITEM()RATIONAL_B_SPLINE_SURFACE(((1.,1.),(1.,1.)))
REPRESENTATION_ITEM('')SURFACE());
#3=PLANE('',#11);
#4=(SURFACE()RATIONAL_B_SPLINE_SURFACE(((1.,1.),(1.,1.)))REPRESENTATION_ITEM('')
B_SPLINE_SURFACE(1,1,((#7,#8),(#9,#10)),.UNSPECIFIED.,.F.,.F.,.F.)QUASI_UNIFORM_SURFACE()
BOUNDED_SURFACE()GEOMETRIC_REPRESENTATION_ITEM());
ENDSEC;END-ISO-10303-21;";
        let ex = parse(text).unwrap();
        let with = |name: &str| ex.ids_with(name).collect::<Vec<_>>();
        assert_eq!(with("B_SPLINE_SURFACE_WITH_KNOTS"), vec![1, 2]);
        assert_eq!(with("RATIONAL_B_SPLINE_SURFACE"), vec![2, 4]);
        assert_eq!(with("B_SPLINE_SURFACE"), vec![2, 4]);
        assert_eq!(with("QUASI_UNIFORM_SURFACE"), vec![4]);
        assert_eq!(with("PLANE"), vec![3]);
        assert!(with("CIRCLE").is_empty());
        // A name is matched whole, not as a prefix of another record.
        assert!(with("B_SPLINE").is_empty());
        // `ids_of` keeps listing simple instances only.
        assert_eq!(
            ex.ids_of("B_SPLINE_SURFACE_WITH_KNOTS").collect::<Vec<_>>(),
            vec![1]
        );
        assert!(ex.ids_of("RATIONAL_B_SPLINE_SURFACE").next().is_none());
    }

    #[test]
    fn errors_name_the_line_and_never_panic() {
        let err =
            parse("ISO-10303-21;\nHEADER;\nENDSEC;\nDATA;\n#1=POINT('',(1.,2.);\n").unwrap_err();
        assert_eq!(err.line, 5);
        assert!(parse("solid ascii stl").is_err());
        assert!(parse("").is_err());
        let dup = "ISO-10303-21;DATA;#1=A();#1=B();ENDSEC;END-ISO-10303-21;";
        assert!(parse(dup).unwrap_err().message.contains("twice"));
        let deep = format!(
            "ISO-10303-21;DATA;#1=A({}{});ENDSEC;END-ISO-10303-21;",
            "(".repeat(100),
            ")".repeat(100)
        );
        assert!(parse(&deep).unwrap_err().message.contains("deeply"));
        assert!(parse("ISO-10303-21;DATA;#1=A('open);").is_err());
        assert!(parse("ISO-10303-21;DATA;/* never closed").is_err());
        // Every prefix of a valid file fails cleanly (no panic, no hang).
        for cut in 0..SMALL.len() {
            if SMALL.is_char_boundary(cut) {
                let _ = parse(&SMALL[..cut]);
            }
        }
    }

    #[test]
    fn unknown_sections_are_skipped() {
        let text = "ISO-10303-21;HEADER;ENDSEC;ANCHOR;<x>=#1;ENDSEC;\
                    DATA;#1=A(1);ENDSEC;END-ISO-10303-21;";
        assert_eq!(parse(text).unwrap().instances.len(), 1);
        assert!(parse("ISO-10303-21;ANCHOR;<x=#1;").is_err());
        let ok = "ISO-10303-21;HEADER;ENDSEC;SIGNATURE;ABC;ENDSEC;\
                  DATA;#1=A(1);ENDSEC;END-ISO-10303-21;";
        assert_eq!(parse(ok).unwrap().instances.len(), 1);
    }
}
