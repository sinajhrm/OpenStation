//! Target RobotWare profiles (ADR-009): the controller software a RAPID
//! program is written for, and what the manuals on file say it accepts.
//!
//! A [`Target`] is a RobotWare version, which fixes its [`RobotWareLine`]
//! and [`ControllerFamily`], plus the installed RobotWare options when they
//! are known. Every version-dependent fact is a cited table row in this
//! module. The lexer, parser, checker and formatter ask a [`Target`]; they
//! never branch on versions themselves. Without a target the toolchain
//! checks "any RobotWare": the union of the manuals on file, as before
//! ADR-009.
//!
//! # Manuals on file (`docs/references.md`)
//!
//! | Line | Kernel (language rules) | Instructions, functions and data types |
//! |---|---|---|
//! | RobotWare 5 (IRC5) | not on file (3HAC16585-1) | 3HAC16581-1 rev J (5.13): no tables built from it yet |
//! | RobotWare 6 (IRC5) | 3HAC050946-001 rev L (up to 6.16.03) | 3HAC050917-001 rev AC (up to 6.16.04) |
//! | RobotWare 7 (OmniCore) | not on file | not on file |
//! | RobotWare 8 (OmniCore) | 3HAC098388-001 rev C (8.0 to 8.3) | not on file (3HAC098387-001) |
//!
//! # Three answers, never a guess
//!
//! Every question gets an [`Answer`]: [`Answer::Available`],
//! [`Answer::NotAvailable`] (an error naming the release that adds or
//! removes it) or [`Answer::Unverified`] (a warning naming the manual that is
//! missing or unclear). [`diagnostic`] turns an answer into a diagnostic.
//!
//! # Coverage limits
//!
//! - **Builtins** are judged only where a row exists. For RobotWare 6 that is
//!   every section of 3HAC050917-001 rev AC (generated catalog, with the
//!   option its page footer names), the additions and removals its revision
//!   table names, and the RobotWare 8 kernel's `DebugBreak`. Any other name
//!   is not judged, just as A9 leaves names a single module does not declare.
//! - **Builtin arguments** are judged only for RobotWare 6 releases up to
//!   6.16.04, and only for the builtins whose formal Syntax block in
//!   3HAC050917-001 rev AC reads completely and agrees with the section's
//!   Arguments list ([`BuiltinSignature`], generated; the generated file
//!   lists the sections without a row). The blocks are read as holding for
//!   every RobotWare 6 release up to 6.16.04 (assumption A-sig,
//!   `docs/decisions.md`), apart from the arguments the revision table dates.
//! - **Revision tables** (assumption A13, `docs/decisions.md`): an entry
//!   "Added X" under "Released with RobotWare R" is read as "X first shipped
//!   in R", and "Removed X" as "X is gone from R on". Entries that only move
//!   or complete documentation (EGM, the Integrated Vision chapter, "added
//!   missing argument") get no row, and a plural entry ("added new
//!   instructions …, see X") gives a row to the named X only.
//! - **Options** are matched by name, and the manual's footer names a
//!   function group that need not be the option's name on the controller. A
//!   mismatch is therefore a warning, never an error.
//! - Releases newer than the manual on file for their line are unverified.

use crate::ast::{DataKind, Decl, Module};
use crate::diag::Diagnostic;
use crate::lexer::{Kw, ReservedWords, Span, Token, TokenKind};
use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};

pub mod palette;
mod rw6_catalog;
mod rw6_signatures;

// ---------------------------------------------------------------------------
// Versions, lines and controller families
// ---------------------------------------------------------------------------

/// The controller generation a RobotWare line runs on (`docs/references.md`:
/// RobotWare 5 and 6 are the IRC5 lines, RobotWare 7 and 8 the OmniCore
/// lines).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ControllerFamily {
    /// IRC5: RobotWare 5 and 6.
    Irc5,
    /// OmniCore: RobotWare 7 and 8.
    OmniCore,
}

impl fmt::Display for ControllerFamily {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Irc5 => "IRC5",
            Self::OmniCore => "OmniCore",
        })
    }
}

/// A RobotWare version: two to four dot-separated numbers, compared
/// numerically part by part, so `6.10.01` equals `6.10.1` and `6.10` equals
/// `6.10.00`. It remembers how many parts were written, for display only.
#[derive(Debug, Clone, Copy)]
pub struct RobotWareVersion {
    parts: [u16; 4],
    written: u8,
}

impl RobotWareVersion {
    /// `major.minor`, for example `RobotWareVersion::new(6, 10)`.
    #[must_use]
    pub const fn new(major: u16, minor: u16) -> Self {
        Self {
            parts: [major, minor, 0, 0],
            written: 2,
        }
    }

    /// This version with a third part: `6.10` becomes `6.10.01` for 1.
    #[must_use]
    pub const fn with_patch(self, patch: u16) -> Self {
        Self {
            parts: [self.parts[0], self.parts[1], patch, 0],
            written: 3,
        }
    }

    /// Parse `6.10.01`, `8.3` or `6.08.00.01`: two to four parts of decimal
    /// digits separated by dots.
    ///
    /// # Errors
    ///
    /// [`TargetError::BadVersion`] for any other text.
    pub fn parse(text: &str) -> Result<Self, TargetError> {
        let text = text.trim();
        let bad = || TargetError::BadVersion(text.to_owned());
        let mut parts = [0u16; 4];
        let mut written: u8 = 0;
        for piece in text.split('.') {
            let slot = parts.get_mut(usize::from(written)).ok_or_else(bad)?;
            if piece.is_empty() || !piece.bytes().all(|b| b.is_ascii_digit()) {
                return Err(bad());
            }
            *slot = piece.parse().map_err(|_| bad())?;
            written += 1;
        }
        if written < 2 {
            return Err(bad());
        }
        Ok(Self { parts, written })
    }

    /// The major version: 5, 6, 7 or 8 for the known lines.
    #[must_use]
    pub const fn major(self) -> u16 {
        self.parts[0]
    }
}

impl PartialEq for RobotWareVersion {
    fn eq(&self, other: &Self) -> bool {
        self.parts == other.parts
    }
}

impl Eq for RobotWareVersion {}

impl Hash for RobotWareVersion {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.parts.hash(state);
    }
}

impl PartialOrd for RobotWareVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for RobotWareVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        self.parts.cmp(&other.parts)
    }
}

impl fmt::Display for RobotWareVersion {
    /// As the manuals write releases: two-digit parts up to RobotWare 6
    /// ("6.10.01"), plain numbers from RobotWare 7 on ("8.3").
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [major, rest @ ..] = self.parts;
        write!(f, "{major}")?;
        for part in rest
            .iter()
            .take(usize::from(self.written).saturating_sub(1))
        {
            if major <= 6 {
                write!(f, ".{part:02}")?;
            } else {
                write!(f, ".{part}")?;
            }
        }
        Ok(())
    }
}

/// `major.minor`, for table rows.
const fn v2(major: u16, minor: u16) -> RobotWareVersion {
    RobotWareVersion::new(major, minor)
}

/// `major.minor.patch`, for table rows.
const fn v3(major: u16, minor: u16, patch: u16) -> RobotWareVersion {
    RobotWareVersion::new(major, minor).with_patch(patch)
}

/// A RobotWare major line. Each line has its own manual set
/// (`docs/references.md`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RobotWareLine {
    /// RobotWare 5, on IRC5.
    Rw5,
    /// RobotWare 6, on IRC5.
    Rw6,
    /// RobotWare 7, on OmniCore.
    Rw7,
    /// RobotWare 8, on OmniCore.
    Rw8,
}

impl RobotWareLine {
    /// The line a version belongs to, by its major number.
    #[must_use]
    pub const fn of(version: RobotWareVersion) -> Option<Self> {
        match version.major() {
            5 => Some(Self::Rw5),
            6 => Some(Self::Rw6),
            7 => Some(Self::Rw7),
            8 => Some(Self::Rw8),
            _ => None,
        }
    }

    /// The controller family the line runs on.
    #[must_use]
    pub const fn family(self) -> ControllerFamily {
        match self {
            Self::Rw5 | Self::Rw6 => ControllerFamily::Irc5,
            Self::Rw7 | Self::Rw8 => ControllerFamily::OmniCore,
        }
    }

    /// The reserved-word list the lexer applies for this line.
    ///
    /// - RobotWare 6: kernel 3HAC050946-001 rev L §2.4 (p. 22), without
    ///   `BREAK` and `CONTINUE`.
    /// - RobotWare 5: the same list. Its kernel is not on file, but its
    ///   instructions manual has the Break instruction (3HAC16581-1 rev J,
    ///   RobotWare 5.13, p. 32), so `BREAK` cannot be reserved there.
    /// - RobotWare 8: kernel 3HAC098388-001 rev C §2.4 (p. 24).
    /// - RobotWare 7: no manual on file. The RobotWare 8 list is used, and
    ///   every BREAK or CONTINUE statement is reported as unverified.
    #[must_use]
    pub const fn reserved_words(self) -> ReservedWords {
        match self {
            Self::Rw5 | Self::Rw6 => ReservedWords::Rw6,
            Self::Rw7 | Self::Rw8 => ReservedWords::Rw8,
        }
    }
}

impl fmt::Display for RobotWareLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Rw5 => "RobotWare 5",
            Self::Rw6 => "RobotWare 6",
            Self::Rw7 => "RobotWare 7",
            Self::Rw8 => "RobotWare 8",
        })
    }
}

/// Why a [`Target`] could not be built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetError {
    /// The text is not a RobotWare version.
    BadVersion(String),
    /// The version's major number names no known RobotWare line.
    UnknownLine(RobotWareVersion),
}

impl fmt::Display for TargetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadVersion(text) => write!(
                f,
                "'{text}' is not a RobotWare version — write two to four numbers separated by \
                 dots, such as 6.10.01 or 8.3"
            ),
            Self::UnknownLine(version) => write!(
                f,
                "RobotWare {version} is not a known RobotWare line — the known lines are 5 and 6 \
                 (IRC5) and 7 and 8 (OmniCore)"
            ),
        }
    }
}

impl std::error::Error for TargetError {}

// ---------------------------------------------------------------------------
// The target
// ---------------------------------------------------------------------------

/// A controller software profile (ADR-009): a RobotWare version and, when
/// known, the installed RobotWare options.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    version: RobotWareVersion,
    line: RobotWareLine,
    options: Option<Vec<String>>,
}

impl Target {
    /// The profile for `version`, with its options unknown.
    ///
    /// # Errors
    ///
    /// [`TargetError::UnknownLine`] when the major number is not 5 to 8.
    pub fn new(version: RobotWareVersion) -> Result<Self, TargetError> {
        let line = RobotWareLine::of(version).ok_or(TargetError::UnknownLine(version))?;
        Ok(Self {
            version,
            line,
            options: None,
        })
    }

    /// [`Target::new`] from text such as `6.10.01`.
    ///
    /// # Errors
    ///
    /// As [`RobotWareVersion::parse`] and [`Target::new`].
    pub fn parse(text: &str) -> Result<Self, TargetError> {
        Self::new(RobotWareVersion::parse(text)?)
    }

    /// This profile with its installed options listed as the controller
    /// names them, for example "623-1 Multitasking". An option the manual
    /// names matches an entry that contains it, ignoring case.
    #[must_use]
    pub fn with_options<I, S>(mut self, options: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.options = Some(options.into_iter().map(Into::into).collect());
        self
    }

    /// The RobotWare version.
    #[must_use]
    pub fn version(&self) -> RobotWareVersion {
        self.version
    }

    /// The RobotWare line.
    #[must_use]
    pub fn line(&self) -> RobotWareLine {
        self.line
    }

    /// The controller family.
    #[must_use]
    pub fn family(&self) -> ControllerFamily {
        self.line.family()
    }

    /// The installed options, when known.
    #[must_use]
    pub fn options(&self) -> Option<&[String]> {
        self.options.as_deref()
    }

    /// The reserved-word list the lexer applies for this target.
    #[must_use]
    pub fn reserved_words(&self) -> ReservedWords {
        self.line.reserved_words()
    }

    /// What can be verified for this target, one line per area, for display
    /// next to the target (ADR-009, user experience).
    #[must_use]
    pub fn notes(&self) -> Vec<String> {
        let language = match self.line {
            RobotWareLine::Rw6 if self.version < KERNEL_6_END => {
                "language rules: kernel 3HAC050946-001 rev L (RobotWare 6.0 to 6.16.03)".to_owned()
            }
            RobotWareLine::Rw8 if self.version < KERNEL_8_END => {
                "language rules: kernel 3HAC098388-001 rev C (RobotWare 8.0 to 8.3)".to_owned()
            }
            RobotWareLine::Rw7 => format!(
                "language rules: unverified — {}; RobotWare 8 rules are applied",
                self.kernel_gap()
            ),
            _ => format!("language rules: unverified — {}", self.kernel_gap()),
        };
        let builtins = match self.line {
            RobotWareLine::Rw6 if self.version < INSTRUCTIONS_6_END => format!(
                "builtins: instructions manual 3HAC050917-001 rev AC (RobotWare 6 up to 6.16.04): \
                 690 instructions, functions and data types with their options, the additions \
                 its revision table names (assumption A13), and the arguments of {} of its \
                 instructions and functions (their Syntax blocks, where those read reliably)",
                rw6_signatures().len()
            ),
            RobotWareLine::Rw6 => format!("builtins: unverified — {INSTRUCTIONS_6_GAP}"),
            RobotWareLine::Rw5 => {
                "builtins: not judged — no tables are built yet from the RobotWare 5.13 \
                 instructions manual (3HAC16581-1 rev J)"
                    .to_owned()
            }
            RobotWareLine::Rw7 | RobotWareLine::Rw8 => {
                "builtins: not judged, except what the kernel defines — the RobotWare 7/8 \
                 instructions manual (3HAC098387-001) is not on file"
                    .to_owned()
            }
        };
        let options = match &self.options {
            None => "options: unknown — builtins that need an option are reported as warnings"
                .to_owned(),
            Some(list) if list.is_empty() => "options: none listed".to_owned(),
            Some(list) => format!("options: {}", list.join(", ")),
        };
        vec![language, builtins, options]
    }

    /// Whether the target has a version-dependent language feature.
    #[must_use]
    pub fn language(&self, feature: LanguageFeature) -> Answer {
        FEATURE_ROWS
            .iter()
            .find(|row| row.feature == feature && (row.from..row.until).contains(&self.version))
            .map_or_else(
                || Answer::Unverified(self.kernel_gap()),
                |row| row.verdict.answer(row.why),
            )
    }

    /// What the manuals on file say about the builtin `name` of `kind`, or
    /// `None` when no table row judges it for this target.
    #[must_use]
    pub fn builtin(&self, name: &str, kind: BuiltinKind) -> Option<BuiltinAnswer> {
        match self.line {
            RobotWareLine::Rw6 => self.rw6_builtin(name, kind),
            RobotWareLine::Rw7 | RobotWareLine::Rw8 => {
                let row = RW8_ONLY
                    .iter()
                    .find(|row| row.kind == kind && row.name.eq_ignore_ascii_case(name))?;
                let version = if self.line == RobotWareLine::Rw7 {
                    Answer::Unverified(self.kernel_gap())
                } else {
                    self.within_kernel_8()
                };
                Some(BuiltinAnswer {
                    name: row.name,
                    version,
                    option: None,
                })
            }
            RobotWareLine::Rw5 => None,
        }
    }

    /// What the manuals on file say about the optional argument
    /// `\argument` of the builtin `routine`, or `None` when no table row
    /// judges it for this target.
    #[must_use]
    pub fn optional_argument(&self, routine: &str, argument: &str) -> Option<Answer> {
        let row = ARG_ROWS.iter().find(|row| {
            row.routines.iter().any(|r| r.eq_ignore_ascii_case(routine))
                && row.args.iter().any(|a| a.eq_ignore_ascii_case(argument))
        })?;
        match (row.since, self.line) {
            (ArgSince::Rw6(since, page), RobotWareLine::Rw6) => Some(self.rw6_since(since, page)),
            (ArgSince::Rw8Only { rw6, .. }, RobotWareLine::Rw6) => {
                Some(Answer::NotAvailable(rw6.to_owned()))
            }
            (ArgSince::Rw8Only { .. }, RobotWareLine::Rw8) => Some(self.within_kernel_8()),
            (ArgSince::Rw8Only { .. }, RobotWareLine::Rw7) => {
                Some(Answer::Unverified(self.kernel_gap()))
            }
            _ => None,
        }
    }

    /// The parameter list the manual on file gives the builtin `name` of
    /// `kind` for this target: a row only for RobotWare 6 releases the
    /// instructions manual describes (3HAC050917-001 rev AC, up to 6.16.04).
    /// `None` for every other target and for a builtin without a row; its
    /// arguments are then not judged. The rows are read as holding for the
    /// whole of RobotWare 6 up to that release, apart from the arguments the
    /// revision table dates ([`Target::optional_argument`]).
    #[must_use]
    pub fn builtin_signature(
        &self,
        name: &str,
        kind: BuiltinKind,
    ) -> Option<&'static BuiltinSignature> {
        // ASSUMPTION: A-sig (docs/decisions.md) — the rev AC Syntax blocks
        // describe every RobotWare 6 release up to 6.16.04; no older revision
        // of the manual is on file to compare with.
        if self.line == RobotWareLine::Rw6 && self.version < INSTRUCTIONS_6_END {
            rw6_signature(name, kind)
        } else {
            None
        }
    }

    fn rw6_builtin(&self, name: &str, kind: BuiltinKind) -> Option<BuiltinAnswer> {
        if let Some(row) = RW6_REMOVED
            .iter()
            .find(|row| row.kind == kind && row.name.eq_ignore_ascii_case(name))
        {
            let version = if self.version >= INSTRUCTIONS_6_END {
                Answer::Unverified(INSTRUCTIONS_6_GAP.to_owned())
            } else if self.version >= row.removed {
                Answer::NotAvailable(format!(
                    "RobotWare {} removes it (instructions manual 3HAC050917-001 rev AC, \
                     revision table p. {})",
                    row.removed, row.page
                ))
            } else {
                Answer::Available
            };
            return Some(BuiltinAnswer {
                name: row.name,
                version,
                option: None,
            });
        }
        if let Some(row) = RW8_ONLY
            .iter()
            .find(|row| row.kind == kind && row.name.eq_ignore_ascii_case(name))
        {
            return Some(BuiltinAnswer {
                name: row.name,
                version: Answer::NotAvailable(format!(
                    "it is a RobotWare 8 {} ({}) that the RobotWare 6 instructions manual \
                     (3HAC050917-001 rev AC) does not have; {}",
                    kind.word(),
                    row.source,
                    row.rw6
                )),
                option: None,
            });
        }
        let row = catalog_row(name).filter(|row| row.kind == kind)?;
        let version = RW6_ADDED
            .iter()
            .find(|(added, ..)| added.eq_ignore_ascii_case(row.name))
            .map_or_else(
                || self.within_instructions_6(),
                |&(_, since, page)| self.rw6_since(since, page),
            );
        Some(BuiltinAnswer {
            name: row.name,
            version,
            option: self.option_answer(row),
        })
    }

    /// A RobotWare 6 addition in release `since`, named on revision-table
    /// page `page` of the instructions manual.
    fn rw6_since(&self, since: RobotWareVersion, page: u16) -> Answer {
        if self.version >= INSTRUCTIONS_6_END {
            Answer::Unverified(INSTRUCTIONS_6_GAP.to_owned())
        } else if self.version < since {
            Answer::NotAvailable(format!(
                "RobotWare 6 adds it in {since} (instructions manual 3HAC050917-001 rev AC, \
                 revision table p. {page})"
            ))
        } else {
            Answer::Available
        }
    }

    fn within_instructions_6(&self) -> Answer {
        if self.version < INSTRUCTIONS_6_END {
            Answer::Available
        } else {
            Answer::Unverified(INSTRUCTIONS_6_GAP.to_owned())
        }
    }

    fn within_kernel_8(&self) -> Answer {
        if self.version < KERNEL_8_END {
            Answer::Available
        } else {
            Answer::Unverified(self.kernel_gap())
        }
    }

    /// Why language rules for this target cannot be settled.
    fn kernel_gap(&self) -> String {
        match self.line {
            RobotWareLine::Rw5 => {
                "the RobotWare 5 kernel manual (3HAC16585-1) is not on file".to_owned()
            }
            RobotWareLine::Rw6 => "the RobotWare 6 kernel on file (3HAC050946-001 rev L) \
                                   describes releases up to 6.16.03"
                .to_owned(),
            RobotWareLine::Rw7 => "no RobotWare 7 kernel manual is on file".to_owned(),
            RobotWareLine::Rw8 => "the RobotWare 8 kernel on file (3HAC098388-001 rev C) \
                                   describes releases up to 8.3"
                .to_owned(),
        }
    }

    /// Whether the listed options provide the option a catalog row names.
    /// `None` when the footer names no option.
    fn option_answer(&self, row: &CatalogRow) -> Option<Answer> {
        let label = row.option;
        if label.is_empty() {
            return None;
        }
        if label == "RobotWare Base" {
            return Some(Answer::Available);
        }
        let source = format!(
            "it belongs to the RobotWare option '{label}' (instructions manual 3HAC050917-001 \
             rev AC, p. {})",
            row.page
        );
        let Some(installed) = &self.options else {
            return Some(Answer::Unverified(format!(
                "{source}, and the target lists no options"
            )));
        };
        let (names, any_of) = option_names(label);
        let installed: Vec<String> = installed.iter().map(|o| o.to_lowercase()).collect();
        let present = names
            .iter()
            .filter(|name| installed.iter().any(|o| o.contains(name.as_str())))
            .count();
        if present == names.len() || (any_of && present > 0) {
            Some(Answer::Available)
        } else if present > 0 {
            Some(Answer::Unverified(format!(
                "{source}; the target lists some of these, and the manual does not say whether \
                 one or all of them are needed"
            )))
        } else {
            Some(Answer::Unverified(format!(
                "{source}, and no option in the target's list has that name — check the \
                 controller's options"
            )))
        }
    }
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RobotWare {} ({})", self.version, self.family())
    }
}

/// The option names in a footer label, lower-cased, and whether the label
/// offers them as alternatives ("A, B, or C"). A parenthesized abbreviation
/// is dropped: "Continuous Application Platform (CAP)".
fn option_names(label: &str) -> (Vec<String>, bool) {
    let mut text = label.to_lowercase();
    if let (Some(open), Some(close)) = (text.find('('), text.rfind(')'))
        && open < close
    {
        text.replace_range(open..=close, "");
    }
    let any_of = text.contains(" or ");
    let names = text
        .split(',')
        .flat_map(|part| part.split(" or "))
        .map(|part| part.trim().trim_start_matches("or ").trim().to_owned())
        .filter(|part| !part.is_empty())
        .collect();
    (names, any_of)
}

// ---------------------------------------------------------------------------
// Answers
// ---------------------------------------------------------------------------

/// What the manuals on file say about one construct under a target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// The target has it.
    Available,
    /// The target does not have it; the text says why, with its source.
    NotAvailable(String),
    /// The manuals on file cannot settle it; the text names what is missing
    /// or unclear.
    Unverified(String),
}

/// Turn an answer about `what` (a phrase such as "the BREAK statement")
/// into a diagnostic: none when available, an error when not available, a
/// warning when unverified.
#[must_use]
pub fn diagnostic(answer: &Answer, span: Span, what: &str, target: &Target) -> Option<Diagnostic> {
    match answer {
        Answer::Available => None,
        Answer::NotAvailable(why) => Some(Diagnostic::error(
            span,
            format!("{what} is not supported by {target}: {why}"),
        )),
        Answer::Unverified(why) => Some(Diagnostic::warning(
            span,
            format!("{what} is unverified for {target}: {why}"),
        )),
    }
}

// ---------------------------------------------------------------------------
// Language features
// ---------------------------------------------------------------------------

/// A language construct whose availability depends on the RobotWare
/// release.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum LanguageFeature {
    /// The BREAK and CONTINUE statements (RobotWare 8 kernel §4.8, §4.9).
    BreakContinue,
    /// Dividing a `pos` by a `num` ("scalar vector division").
    PosDivision,
    /// A comment on its own line inside a RECORD, other than on the line
    /// just before ENDRECORD.
    RecordOwnLineComment,
    /// A character above U+00FF in a comment or string literal.
    BeyondLatin1Text,
    /// A PERS declaration that shares its line with other code.
    PersistentSharesLine,
}

#[derive(Debug, Clone, Copy)]
enum Verdict {
    Yes,
    No,
    Unclear,
}

impl Verdict {
    fn answer(self, why: &str) -> Answer {
        match self {
            Self::Yes => Answer::Available,
            Self::No => Answer::NotAvailable(why.to_owned()),
            Self::Unclear => Answer::Unverified(why.to_owned()),
        }
    }
}

/// One cited fact: `feature` has `verdict` for releases in `from..until`.
struct FeatureRow {
    feature: LanguageFeature,
    from: RobotWareVersion,
    until: RobotWareVersion,
    verdict: Verdict,
    why: &'static str,
}

/// First release after the RobotWare 6 kernel on file (rev L: 6.16.03).
const KERNEL_6_END: RobotWareVersion = v3(6, 16, 4);
/// First release after the RobotWare 6 instructions manual on file (rev
/// AC: 6.16.04).
const INSTRUCTIONS_6_END: RobotWareVersion = v3(6, 16, 5);
/// First release after the RobotWare 8 kernel on file (rev C: 8.3).
const KERNEL_8_END: RobotWareVersion = v2(8, 4);

const INSTRUCTIONS_6_GAP: &str = "the RobotWare 6 instructions manual on file (3HAC050917-001 \
                                  rev AC) describes releases up to 6.16.04";

const FEATURE_ROWS: &[FeatureRow] = &[
    FeatureRow {
        feature: LanguageFeature::BreakContinue,
        from: v2(6, 0),
        until: KERNEL_6_END,
        verdict: Verdict::No,
        why: "the RobotWare 6 kernel reserves neither BREAK nor CONTINUE and has no such \
              statements (kernel 3HAC050946-001 rev L §2.4, p. 22); there, Break is the \
              instruction that stops program execution (instructions manual 3HAC050917-001 rev \
              AC, p. 53)",
    },
    FeatureRow {
        feature: LanguageFeature::BreakContinue,
        from: v2(8, 0),
        until: KERNEL_8_END,
        verdict: Verdict::Yes,
        why: "kernel 3HAC098388-001 rev C §4.8 p. 75, §4.9 p. 76",
    },
    FeatureRow {
        feature: LanguageFeature::PosDivision,
        from: v2(6, 0),
        until: v2(6, 13),
        verdict: Verdict::No,
        why: "the RobotWare 6 kernel adds division of pos in RobotWare 6.13 and scalar vector \
              division of pos in 6.14 (kernel 3HAC050946-001 rev L, revision table pp. 7–8)",
    },
    FeatureRow {
        feature: LanguageFeature::PosDivision,
        from: v2(6, 13),
        until: v2(6, 14),
        verdict: Verdict::Unclear,
        why: "the RobotWare 6 kernel adds 'division of pos' in RobotWare 6.13, but 'scalar \
              vector division of pos', the name its operator table gives pos / num (p. 63), only \
              in 6.14 (kernel 3HAC050946-001 rev L, revision table pp. 7–8)",
    },
    FeatureRow {
        feature: LanguageFeature::PosDivision,
        from: v2(6, 14),
        until: KERNEL_6_END,
        verdict: Verdict::Yes,
        why: "kernel 3HAC050946-001 rev L, multiplication operators, p. 63",
    },
    FeatureRow {
        feature: LanguageFeature::PosDivision,
        from: v2(8, 0),
        until: KERNEL_8_END,
        verdict: Verdict::Yes,
        why: "kernel 3HAC098388-001 rev C, multiplication operators, p. 65",
    },
    FeatureRow {
        feature: LanguageFeature::RecordOwnLineComment,
        from: v2(6, 0),
        until: v2(6, 7),
        verdict: Verdict::Unclear,
        why: "the RobotWare 6 kernel documents this limitation from RobotWare 6.07 on (kernel \
              3HAC050946-001 rev L, revision table p. 7); earlier releases are not covered",
    },
    FeatureRow {
        feature: LanguageFeature::RecordOwnLineComment,
        from: v2(6, 7),
        until: KERNEL_6_END,
        verdict: Verdict::No,
        why: "\"In a record definition, it is not allowed to have a comment in a separate line \
              unless it is the last line\" (kernel 3HAC050946-001 rev L §2.10 p. 28, §2.14 p. 33)",
    },
    FeatureRow {
        feature: LanguageFeature::RecordOwnLineComment,
        from: v2(8, 0),
        until: v2(8, 3),
        verdict: Verdict::No,
        why: "the RobotWare 8 kernel lifts this limitation only in RobotWare 8.3 (kernel \
              3HAC098388-001 rev C, revision table p. 9; the rule: §2.14 p. 35)",
    },
    FeatureRow {
        feature: LanguageFeature::RecordOwnLineComment,
        from: v2(8, 3),
        until: KERNEL_8_END,
        verdict: Verdict::Unclear,
        why: "the RobotWare 8.3 kernel contradicts itself: its revision table removes the \
              limitation (p. 9) and §2.10 (p. 30) no longer states it, but §2.14 (p. 35) still \
              does (kernel 3HAC098388-001 rev C)",
    },
    FeatureRow {
        feature: LanguageFeature::BeyondLatin1Text,
        from: v2(6, 0),
        until: KERNEL_6_END,
        verdict: Verdict::No,
        why: "RobotWare 6 RAPID uses the ISO 8859-1 (Latin-1) character set (kernel \
              3HAC050946-001 rev L §2.1, p. 19)",
    },
    FeatureRow {
        feature: LanguageFeature::BeyondLatin1Text,
        from: v2(8, 0),
        until: KERNEL_8_END,
        verdict: Verdict::Yes,
        why: "UTF-8 is allowed in comments and strings (kernel 3HAC098388-001 rev C §2.1, p. 21)",
    },
    FeatureRow {
        feature: LanguageFeature::PersistentSharesLine,
        from: v2(6, 0),
        until: KERNEL_6_END,
        verdict: Verdict::Yes,
        why: "the RobotWare 6 kernel states no line rule for persistent declarations (kernel \
              3HAC050946-001 rev L §2.23, p. 46)",
    },
    FeatureRow {
        feature: LanguageFeature::PersistentSharesLine,
        from: v2(8, 0),
        until: KERNEL_8_END,
        verdict: Verdict::No,
        why: "\"Each persistent declaration must stand alone on its line, with no additional \
              statements following it\" (kernel 3HAC098388-001 rev C §2.23, p. 48)",
    },
];

// ---------------------------------------------------------------------------
// Builtins and optional arguments
// ---------------------------------------------------------------------------

/// The three chapters of a RAPID instructions manual.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BuiltinKind {
    /// Chapter 1: instructions, called as statements.
    Instruction,
    /// Chapter 2: functions, called inside expressions.
    Function,
    /// Chapter 3: data types.
    DataType,
}

impl BuiltinKind {
    /// "instruction", "function" or "data type", for messages.
    #[must_use]
    pub fn word(self) -> &'static str {
        match self {
            Self::Instruction => "instruction",
            Self::Function => "function",
            Self::DataType => "data type",
        }
    }
}

/// The answers for one builtin under a target.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltinAnswer {
    /// The name as the manual spells it.
    pub name: &'static str,
    /// Whether the target's release has it.
    pub version: Answer,
    /// Whether the target's options provide it; `None` when the manual names
    /// no option for it.
    pub option: Option<Answer>,
}

/// One section of the RobotWare 6 instructions manual (generated:
/// `target/rw6_catalog.rs`).
struct CatalogRow {
    /// Lower-cased name: the lookup key (names are case-insensitive, kernel
    /// §2.3).
    key: &'static str,
    /// The name as the manual spells it.
    name: &'static str,
    kind: BuiltinKind,
    /// First page of the section in 3HAC050917-001 rev AC.
    page: u16,
    /// The option the section's page footer names; "" when none.
    option: &'static str,
}

/// One builtin of the RobotWare 6 instructions manual, for completion
/// lists and help.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CatalogEntry {
    /// The name as the manual spells it.
    pub name: &'static str,
    /// Instruction, function or data type.
    pub kind: BuiltinKind,
    /// First page of its section in 3HAC050917-001 rev AC.
    pub page: u16,
    /// The RobotWare option its page names; "" when none.
    pub option: &'static str,
}

/// Every section of the RobotWare 6 instructions manual (3HAC050917-001
/// rev AC, chapters 1–3), sorted by lower-cased name.
pub fn rw6_catalog() -> impl Iterator<Item = CatalogEntry> {
    rw6_catalog::CATALOG.iter().map(|row| CatalogEntry {
        name: row.name,
        kind: row.kind,
        page: row.page,
        option: row.option,
    })
}
fn catalog_row(name: &str) -> Option<&'static CatalogRow> {
    let key = name.to_ascii_lowercase();
    rw6_catalog::CATALOG
        .binary_search_by(|row| row.key.cmp(key.as_str()))
        .ok()
        .and_then(|i| rw6_catalog::CATALOG.get(i))
}

// ---------------------------------------------------------------------------
// Builtin signatures: the parameter lists of the manual's Syntax blocks
// ---------------------------------------------------------------------------

/// How a builtin's parameter takes its argument, as the manual's Syntax
/// block states it (`<expression (IN) of num>`, `<variable (VAR) of
/// signaldo>`, …).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SigMode {
    /// `expression (IN)`: any value.
    In,
    /// `variable (VAR)`.
    Var,
    /// `persistent (PERS)`.
    Pers,
    /// `variable or persistent (INOUT)`.
    Inout,
    /// `reference (REF)`: a name, not a value (`Present`, `IsPers`, …).
    Ref,
    /// A switch: an optional parameter that carries no value.
    Switch,
    /// The manual's words and mode letters disagree (`variable (IN)`,
    /// `expression (PERS)`, …): the access mode is not judged.
    Unknown,
}

/// One parameter of a builtin, from its Syntax block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SignatureParam {
    /// The name as the Syntax block spells it.
    pub name: &'static str,
    /// The spelling the section's Arguments list uses where it differs
    /// from the Syntax block's (`TPWrite`: `TPText` and `String`); ""
    /// otherwise. The manual gives both, so both are accepted.
    pub alias: &'static str,
    /// Written with `\`: an optional parameter.
    pub optional: bool,
    /// Position in the parameter list; `|` alternatives share one.
    pub group: u8,
    /// How the parameter takes its argument.
    pub mode: SigMode,
    /// Lower-cased data type; "" for a switch.
    pub ty: &'static str,
    /// Array dimensions: 0 for a scalar, 1 to 3 for `{*}`, `{*}{*}`, ….
    pub dims: u8,
}

impl SignatureParam {
    /// Whether `name` is this parameter: its Syntax-block spelling or its
    /// Arguments-list spelling, ignoring case (names are case-insensitive,
    /// kernel §2.3).
    #[must_use]
    pub fn is_named(&self, name: &str) -> bool {
        self.name.eq_ignore_ascii_case(name)
            || (!self.alias.is_empty() && self.alias.eq_ignore_ascii_case(name))
    }
}

/// The parameter list of one RobotWare 6 instruction or function, read
/// from its Syntax block in 3HAC050917-001 rev AC (generated:
/// `target/rw6_signatures.rs`). This table is the only builtin-signature
/// data in the crate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BuiltinSignature {
    /// The name as the manual spells it.
    pub name: &'static str,
    /// Lower-cased name: the lookup key, as in the catalog.
    pub key: &'static str,
    /// Instruction or function.
    pub kind: BuiltinKind,
    /// The page its Syntax block starts on.
    pub page: u16,
    /// The parameters in the manual's order.
    pub params: &'static [SignatureParam],
}

/// The signature of the RobotWare 6 builtin `name` of `kind`, whatever the
/// target: for display, parameter hints and palettes. Names compare without
/// case. `None` for a builtin whose Syntax block gave no row (the generated
/// file lists them); checks must ask [`Target::builtin_signature`] instead.
#[must_use]
pub fn rw6_signature(name: &str, kind: BuiltinKind) -> Option<&'static BuiltinSignature> {
    let key = name.to_ascii_lowercase();
    let rows = rw6_signatures::RW6_SIGNATURES;
    let start = rows.partition_point(|row| row.key < key.as_str());
    rows.iter()
        .skip(start)
        .take_while(|row| row.key == key)
        .find(|row| row.kind == kind)
}

/// Every signature row, sorted by lower-cased name, then kind.
#[must_use]
pub fn rw6_signatures() -> &'static [BuiltinSignature] {
    rw6_signatures::RW6_SIGNATURES
}

/// Builtins the RobotWare 6 instructions manual's revision table names as
/// added after RobotWare 6.0 (3HAC050917-001 rev AC, pp. 20–25; read under
/// assumption A13): name, release, revision-table page. Their kinds come
/// from the catalog.
const RW6_ADDED: &[(&str, RobotWareVersion, u16)] = &[
    ("AliasIOReset", v2(6, 1), 20),
    ("TriggJIOs", v2(6, 1), 20),
    ("SaveCfgData", v2(6, 2), 20),
    ("cfgdomain", v2(6, 2), 20),
    ("TriggDataCopy", v2(6, 2), 20),
    ("TriggDataReset", v2(6, 2), 20),
    ("TriggDataValid", v2(6, 2), 20),
    ("AInput", v2(6, 2), 20),
    ("DInput", v2(6, 2), 20),
    ("GInput", v2(6, 2), 20),
    ("ACosDnum", v2(6, 2), 20),
    ("ASinDnum", v2(6, 2), 20),
    ("ATanDnum", v2(6, 2), 20),
    ("ATan2Dnum", v2(6, 2), 20),
    ("CosDnum", v2(6, 2), 20),
    ("TanDnum", v2(6, 2), 20),
    ("SinDnum", v2(6, 2), 20),
    ("SafetyControllerGetOpModePinCode", v2(6, 4), 20),
    ("UIMsgWrite", v2(6, 4), 20),
    ("SetLeadThrough", v2(6, 4), 20),
    ("IsLeadThrough", v2(6, 4), 20),
    ("AliasCamera", v2(6, 5), 21),
    ("MatrixSolve", v2(6, 5), 21),
    ("ResetAxisDistance", v2(6, 5), 21),
    ("WriteVarArr", v2(6, 5), 21),
    ("FitCircle", v2(6, 6), 21),
    ("GetJointData", v2(6, 6), 21),
    ("GetTSPStatus", v2(6, 6), 21),
    ("tsp_status", v2(6, 6), 21),
    ("IsBrakeCheckActive", v2(6, 6), 21),
    ("TaskIsActive", v2(6, 6), 21),
    ("TaskIsExecuting", v2(6, 6), 21),
    ("MaxExtLinearSpeed", v2(6, 7), 21),
    ("MaxExtReorientSpeed", v2(6, 7), 21),
    ("MaxRobReorientSpeed", v2(6, 7), 21),
    ("CrossProd", v2(6, 7), 21),
    ("CapAPTrSetupAI", v2(6, 7), 21),
    ("CapAPTrSetupAO", v2(6, 7), 21),
    ("CapAPTrSetupPERS", v2(6, 7), 21),
    ("capaptrreferencedata", v2(6, 7), 21),
    ("MovePnP", v2(6, 8), 22),
    ("pnpdata", v2(6, 8), 22),
    ("SoftElbow", v2(6, 8), 22),
    ("GetUASUserName", v2(6, 8), 22),
    ("CAPSetStopMode", v2(6, 9), 22),
    ("GetTorqueMargin", v2(6, 9), 22),
    ("PathLengthReset", v2(6, 9), 22),
    ("PathLengthStart", v2(6, 9), 22),
    ("PathLengthStop", v2(6, 9), 22),
    ("ResetTorqueMargin", v2(6, 9), 22),
    ("PathLengthGet", v2(6, 9), 22),
    ("capstopmode", v2(6, 9), 22),
    ("SimCollision", v2(6, 11), 23),
    ("StrFormat", v2(6, 11), 23),
    ("CamGetMode", v2(6, 11), 23),
    ("camerastatus", v2(6, 11), 23),
    ("IOEventMessage", v2(6, 11), 23),
    ("IsCollFree", v2(6, 11), 23),
    ("CamStartSetParameter", v2(6, 12), 23),
    ("CamWaitSetParameter", v2(6, 12), 23),
    ("Rand", v2(6, 12), 23),
    ("GetNextOption", v3(6, 15, 3), 24),
    ("TriggAbsJ", v3(6, 15, 3), 24),
    ("MatrixAdd", v3(6, 15, 4), 24),
    ("MatrixInverse", v3(6, 15, 4), 24),
    ("MatrixMult", v3(6, 15, 4), 24),
    ("MatrixReset", v3(6, 15, 4), 24),
    ("MatrixSub", v3(6, 15, 4), 24),
    ("MatrixTranspose", v3(6, 15, 4), 24),
    ("FitLine", v3(6, 15, 6), 24),
    ("FitPlane", v3(6, 15, 6), 24),
    ("FitSphere", v3(6, 15, 6), 24),
    ("ReadDnum", v2(6, 16), 25),
];

/// A builtin the RobotWare 6 revision table names as removed.
struct RemovedRow {
    name: &'static str,
    kind: BuiltinKind,
    removed: RobotWareVersion,
    page: u16,
}

/// "Removed the instructions DitherAct and DitherDeact" (3HAC050917-001 rev
/// AC, revision table p. 21, RobotWare 6.05; assumption A13).
const RW6_REMOVED: &[RemovedRow] = &[
    RemovedRow {
        name: "DitherAct",
        kind: BuiltinKind::Instruction,
        removed: v2(6, 5),
        page: 21,
    },
    RemovedRow {
        name: "DitherDeact",
        kind: BuiltinKind::Instruction,
        removed: v2(6, 5),
        page: 21,
    },
];

/// A builtin the RobotWare 8 kernel defines and no RobotWare 6 manual on
/// file has.
struct Rw8OnlyRow {
    name: &'static str,
    kind: BuiltinKind,
    /// Where the RobotWare 8 kernel defines it.
    source: &'static str,
    /// What RobotWare 6 has instead.
    rw6: &'static str,
}

const RW8_ONLY: &[Rw8OnlyRow] = &[Rw8OnlyRow {
    name: "DebugBreak",
    kind: BuiltinKind::Instruction,
    source: "kernel 3HAC098388-001 rev C §11, p. 141",
    rw6: "RobotWare 6 has the Break instruction for this (p. 53)",
}];

/// When an optional argument arrived.
#[derive(Clone, Copy)]
enum ArgSince {
    /// In this RobotWare 6 release, named on this revision-table page of
    /// 3HAC050917-001 rev AC (assumption A13).
    Rw6(RobotWareVersion, u16),
    /// Only in RobotWare 8; `rw6` says what RobotWare 6 has instead.
    Rw8Only { rw6: &'static str },
}

/// Optional arguments that not every release has.
struct ArgRow {
    routines: &'static [&'static str],
    args: &'static [&'static str],
    since: ArgSince,
}

const ARG_ROWS: &[ArgRow] = &[
    ArgRow {
        routines: &["StrFormat", "TextGet"],
        args: &["Arg3", "Arg4", "Arg5", "Arg6"],
        since: ArgSince::Rw6(v2(6, 12), 23),
    },
    ArgRow {
        routines: &["DnumToStr", "NumToStr"],
        args: &["Compact"],
        since: ArgSince::Rw6(v2(6, 14), 23),
    },
    ArgRow {
        routines: &["GetTime"],
        args: &["MSec"],
        since: ArgSince::Rw6(v2(6, 14), 24),
    },
    ArgRow {
        routines: &["WaitUntil"],
        args: &["ErrorNumber"],
        since: ArgSince::Rw6(v2(6, 14), 24),
    },
    ArgRow {
        routines: &[
            "WaitUntil",
            "WaitDI",
            "WaitDO",
            "WaitGI",
            "WaitGO",
            "WaitAI",
            "WaitAO",
        ],
        args: &["TimeOutSignal", "TimeOutGOSignal", "TimeOutGOValue"],
        since: ArgSince::Rw6(v2(6, 14), 24),
    },
    ArgRow {
        routines: &["MoveL", "TriggL"],
        args: &["FollowConveyor"],
        since: ArgSince::Rw6(v3(6, 15, 7), 24),
    },
    ArgRow {
        routines: &["ReadStr"],
        args: &["Status"],
        since: ArgSince::Rw6(v3(6, 15, 8), 25),
    },
    ArgRow {
        routines: &["RaiseToUser"],
        args: &["Resume"],
        // RobotWare 8: kernel 3HAC098388-001 rev C §7.3, p. 107.
        since: ArgSince::Rw8Only {
            rw6: "\\Resume is the RobotWare 8 spelling (kernel 3HAC098388-001 rev C §7.3, p. \
                  107); in RobotWare 6 RaiseToUser takes [\\Continue] | [\\BreakOff] \
                  [\\ErrorNumber] (instructions manual 3HAC050917-001 rev AC, pp. 584–585)",
        },
    },
];

// ---------------------------------------------------------------------------
// Text-level conformance: rules the syntax tree cannot see
// ---------------------------------------------------------------------------

/// Target rules that need the source text and tokens: the character set of
/// comments and strings, comments inside records, and persistent
/// declarations on lines of their own. `tokens` must come from lexing
/// `source`; `module` is its parse, when one was recovered.
pub(crate) fn check_text(
    source: &str,
    tokens: &[Token],
    module: Option<&Module>,
    target: &Target,
) -> Vec<Diagnostic> {
    let mut diags = Vec::new();
    check_charset(source, tokens, target, &mut diags);
    check_record_comments(tokens, target, &mut diags);
    if let Some(module) = module {
        check_persistent_lines(tokens, module, target, &mut diags);
    }
    diags
}

/// `\Break` or `\Continue` lexed with RobotWare 8 reserved words: RobotWare
/// 5 or 6 code such as `RaiseToUser \Continue` read by the union, or by a
/// RobotWare 7 or 8 target. The parser reports the bare syntax error; this
/// says why. `target` is `None` for the union.
pub(crate) fn check_reserved_switches(
    tokens: &[Token],
    target: Option<&Target>,
) -> Vec<Diagnostic> {
    let mut diags = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        if token.kind != TokenKind::Backslash {
            continue;
        }
        let Some(next) = tokens
            .iter()
            .skip(i + 1)
            .find(|t| t.kind != TokenKind::Whitespace)
        else {
            continue;
        };
        let TokenKind::Keyword(kw @ (Kw::Break | Kw::Continue)) = next.kind else {
            continue;
        };
        // The word is named, not quoted as written: the formatter upper-cases
        // reserved words, and a parse message must read the same before and
        // after formatting (the round-trip property, tests/format_roundtrip.rs).
        // The caret snippet shows the letters as written.
        let word = if kw == Kw::Break { "Break" } else { "Continue" };
        let mut message = format!(
            "'\\{word}' cannot name an argument: {} is a reserved word in RobotWare 8 (kernel \
             3HAC098388-001 rev C §2.4, p. 24)",
            word.to_ascii_uppercase()
        );
        if kw == Kw::Continue {
            message
                .push_str(" — RobotWare 8 spells the RaiseToUser switch \\Resume (§7.3, p. 107)");
        }
        if target.is_none() {
            message.push_str(
                "; for RobotWare 5 or 6 code, check the program against such a target, where \
                 \\Continue is a RaiseToUser switch (3HAC050917-001 rev AC, pp. 584–585)",
            );
        }
        diags.push(Diagnostic::error(
            Span {
                start: token.span.start,
                end: next.span.end,
            },
            message,
        ));
    }
    diags
}

/// One diagnostic per offending token when the answer is "not available";
/// one per file when it is "unverified".
fn check_charset(source: &str, tokens: &[Token], target: &Target, diags: &mut Vec<Diagnostic>) {
    let answer = target.language(LanguageFeature::BeyondLatin1Text);
    if answer == Answer::Available {
        return;
    }
    for token in tokens {
        if !matches!(token.kind, TokenKind::Comment | TokenKind::String) {
            continue;
        }
        let Some((offset, ch)) = token
            .text(source)
            .char_indices()
            .find(|&(_, c)| u32::from(c) > 0xFF)
        else {
            continue;
        };
        let start = token.span.start + offset;
        let span = Span {
            start,
            end: start + ch.len_utf8(),
        };
        let what = format!("the character '{ch}' (U+{:04X})", u32::from(ch));
        if let Some(d) = diagnostic(&answer, span, &what, target) {
            diags.push(d);
        }
        if matches!(answer, Answer::Unverified(_)) {
            return;
        }
    }
}

fn check_record_comments(tokens: &[Token], target: &Target, diags: &mut Vec<Diagnostic>) {
    let answer = target.language(LanguageFeature::RecordOwnLineComment);
    if answer == Answer::Available {
        return;
    }
    let mut in_record = false;
    for (i, token) in tokens.iter().enumerate() {
        match token.kind {
            TokenKind::Keyword(Kw::Record) => in_record = true,
            TokenKind::Keyword(Kw::Endrecord | Kw::Endmodule | Kw::Proc | Kw::Func | Kw::Trap) => {
                in_record = false
            }
            TokenKind::Comment if in_record => {
                let own_line = tokens
                    .iter()
                    .take(i)
                    .rev()
                    .find(|t| t.kind != TokenKind::Whitespace)
                    .is_none_or(|t| t.kind == TokenKind::Newline);
                let last_line = tokens
                    .iter()
                    .skip(i + 1)
                    .find(|t| !matches!(t.kind, TokenKind::Whitespace | TokenKind::Newline))
                    .is_some_and(|t| t.kind == TokenKind::Keyword(Kw::Endrecord));
                if !own_line || last_line {
                    continue;
                }
                let what = "a comment on its own line inside a RECORD, other than just before \
                            ENDRECORD,";
                if let Some(d) = diagnostic(&answer, token.span, what, target) {
                    diags.push(d);
                }
                if matches!(answer, Answer::Unverified(_)) {
                    return;
                }
            }
            _ => {}
        }
    }
}

fn check_persistent_lines(
    tokens: &[Token],
    module: &Module,
    target: &Target,
    diags: &mut Vec<Diagnostic>,
) {
    let answer = target.language(LanguageFeature::PersistentSharesLine);
    if answer == Answer::Available {
        return;
    }
    for decl in &module.decls {
        let Decl::Data(data) = decl else {
            continue;
        };
        if !matches!(data.kind, DataKind::Pers) {
            continue;
        }
        let first = tokens.partition_point(|t| t.span.start < data.span.start);
        let after = tokens.partition_point(|t| t.span.start < data.span.end);
        let shares_before = tokens
            .iter()
            .take(first)
            .rev()
            .take_while(|t| t.kind != TokenKind::Newline)
            .any(|t| t.kind != TokenKind::Whitespace);
        let shares_after = tokens
            .iter()
            .skip(after)
            .take_while(|t| t.kind != TokenKind::Newline)
            .any(|t| !t.kind.is_trivia());
        if !(shares_before || shares_after) {
            continue;
        }
        let what = format!(
            "the PERS declaration of '{}' sharing its line with other code",
            data.name.text
        );
        if let Some(d) = diagnostic(&answer, data.span, &what, target) {
            diags.push(d);
        }
        if matches!(answer, Answer::Unverified(_)) {
            return;
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::lexer::lex_with;
    use crate::parser::parse_module;

    fn t(text: &str) -> Target {
        Target::parse(text).unwrap()
    }

    fn is_error(answer: &Answer) -> bool {
        matches!(answer, Answer::NotAvailable(_))
    }

    fn is_warning(answer: &Answer) -> bool {
        matches!(answer, Answer::Unverified(_))
    }

    #[test]
    fn versions_parse_compare_and_display() {
        let v = |s: &str| RobotWareVersion::parse(s).unwrap();
        assert_eq!(v("6.10.01"), v("6.10.1"));
        assert_eq!(v("6.10"), v("6.10.00"));
        assert!(v("6.9") < v("6.10"));
        assert!(v("6.10") < v("6.10.01"));
        assert!(v("6.15.07") < v("6.15.08"));
        assert!(v("6.16.03.9") < KERNEL_6_END);
        assert_eq!(v("6.10.01").to_string(), "6.10.01");
        assert_eq!(v("6.1").to_string(), "6.01");
        assert_eq!(v("6.08.00.01").to_string(), "6.08.00.01");
        assert_eq!(v(" 8.3 ").to_string(), "8.3");
        assert_eq!(v3(6, 15, 7).to_string(), "6.15.07");
        for bad in [
            "",
            "6",
            "6.",
            ".6",
            "6..1",
            "a.b",
            "6.1.2.3.4",
            "6.-1",
            "6.70000",
        ] {
            assert!(
                matches!(
                    RobotWareVersion::parse(bad),
                    Err(TargetError::BadVersion(_))
                ),
                "{bad:?} must be rejected"
            );
        }
    }

    #[test]
    fn lines_families_and_reserved_words() {
        assert_eq!(t("5.16").family(), ControllerFamily::Irc5);
        assert_eq!(t("6.10.01").family(), ControllerFamily::Irc5);
        assert_eq!(t("7.10").family(), ControllerFamily::OmniCore);
        assert_eq!(t("8.3").line(), RobotWareLine::Rw8);
        assert_eq!(t("5.13").reserved_words(), ReservedWords::Rw6);
        assert_eq!(t("6.10.01").reserved_words(), ReservedWords::Rw6);
        assert_eq!(t("7.10").reserved_words(), ReservedWords::Rw8);
        assert_eq!(t("8.3").reserved_words(), ReservedWords::Rw8);
        assert!(matches!(
            Target::parse("9.1"),
            Err(TargetError::UnknownLine(_))
        ));
        assert_eq!(t("6.10.01").to_string(), "RobotWare 6.10.01 (IRC5)");
        assert_eq!(t("8.3").to_string(), "RobotWare 8.3 (OmniCore)");
        assert_eq!(t("6.10.01").notes().len(), 3);
    }

    #[test]
    fn language_answers_follow_the_rows() {
        use LanguageFeature as F;
        assert!(is_error(&t("6.10.01").language(F::BreakContinue)));
        assert_eq!(t("8.3").language(F::BreakContinue), Answer::Available);
        assert!(is_warning(&t("7.10").language(F::BreakContinue)));
        assert!(is_warning(&t("8.4").language(F::BreakContinue)));

        assert!(is_error(&t("6.10.01").language(F::PosDivision)));
        assert!(is_warning(&t("6.13").language(F::PosDivision)));
        assert!(is_warning(&t("6.13.02").language(F::PosDivision)));
        assert_eq!(t("6.14").language(F::PosDivision), Answer::Available);
        assert_eq!(t("6.16.03").language(F::PosDivision), Answer::Available);
        assert!(is_warning(&t("6.16.04").language(F::PosDivision)));
        assert_eq!(t("8.3").language(F::PosDivision), Answer::Available);

        assert!(is_warning(&t("6.05").language(F::RecordOwnLineComment)));
        assert!(is_error(&t("6.07").language(F::RecordOwnLineComment)));
        assert!(is_error(&t("6.10.01").language(F::RecordOwnLineComment)));
        assert!(is_error(&t("8.1").language(F::RecordOwnLineComment)));
        assert!(is_warning(&t("8.3").language(F::RecordOwnLineComment)));

        assert!(is_error(&t("6.10.01").language(F::BeyondLatin1Text)));
        assert_eq!(t("8.3").language(F::BeyondLatin1Text), Answer::Available);
        assert!(is_warning(&t("5.16").language(F::BeyondLatin1Text)));

        assert_eq!(
            t("6.10.01").language(F::PersistentSharesLine),
            Answer::Available
        );
        assert!(is_error(&t("8.0").language(F::PersistentSharesLine)));
    }

    #[test]
    fn catalog_is_sorted_unique_and_complete() {
        let rows = rw6_catalog::CATALOG;
        assert_eq!(rows.len(), 690);
        for pair in rows.windows(2) {
            assert!(
                pair[0].key < pair[1].key,
                "{} / {}",
                pair[0].key,
                pair[1].key
            );
        }
        for row in rows {
            assert_eq!(row.key, row.name.to_ascii_lowercase());
        }
        let count = |kind| rows.iter().filter(|r| r.kind == kind).count();
        assert_eq!(count(BuiltinKind::Instruction), 366);
        assert_eq!(count(BuiltinKind::Function), 223);
        assert_eq!(count(BuiltinKind::DataType), 101);
    }

    #[test]
    fn every_table_name_is_where_it_should_be() {
        for (name, ..) in RW6_ADDED {
            assert!(catalog_row(name).is_some(), "{name} is not in the catalog");
        }
        for row in RW6_REMOVED {
            assert!(
                catalog_row(row.name).is_none(),
                "{} is in the catalog",
                row.name
            );
        }
        for row in RW8_ONLY {
            assert!(
                catalog_row(row.name).is_none(),
                "{} is in the catalog",
                row.name
            );
        }
        for row in ARG_ROWS {
            for routine in row.routines {
                assert!(
                    catalog_row(routine).is_some(),
                    "{routine} is not in the catalog"
                );
            }
        }
    }

    #[test]
    fn builtin_versions() {
        use BuiltinKind as K;
        let old = t("6.10.01");
        let strformat = old.builtin("strformat", K::Function).unwrap();
        assert_eq!(strformat.name, "StrFormat");
        assert!(is_error(&strformat.version));
        assert_eq!(
            t("6.11").builtin("StrFormat", K::Function).unwrap().version,
            Answer::Available
        );
        assert!(old.builtin("StrFormat", K::Instruction).is_none());
        assert!(old.builtin("NoSuchThing", K::Instruction).is_none());

        let movel = old.builtin("MoveL", K::Instruction).unwrap();
        assert_eq!(movel.version, Answer::Available);
        assert_eq!(movel.option, Some(Answer::Available));
        assert!(is_warning(
            &t("6.16.05")
                .builtin("MoveL", K::Instruction)
                .unwrap()
                .version
        ));

        assert_eq!(
            t("6.04")
                .builtin("DitherAct", K::Instruction)
                .unwrap()
                .version,
            Answer::Available
        );
        assert!(is_error(
            &old.builtin("DitherAct", K::Instruction).unwrap().version
        ));

        assert!(is_error(
            &old.builtin("DebugBreak", K::Instruction).unwrap().version
        ));
        assert_eq!(
            t("8.3")
                .builtin("DebugBreak", K::Instruction)
                .unwrap()
                .version,
            Answer::Available
        );
        assert!(is_warning(
            &t("7.10")
                .builtin("DebugBreak", K::Instruction)
                .unwrap()
                .version
        ));
        assert!(t("8.3").builtin("MoveL", K::Instruction).is_none());
        assert!(t("5.13").builtin("MoveL", K::Instruction).is_none());
        assert_eq!(
            old.builtin("robtarget", K::DataType).unwrap().version,
            Answer::Available
        );
    }

    #[test]
    fn builtin_options() {
        use BuiltinKind as K;
        let unknown = t("6.10.01");
        let zones = unknown.builtin("WZBoxDef", K::Instruction).unwrap();
        assert!(is_warning(zones.option.as_ref().unwrap()));
        let cell = t("6.10.01").with_options(["608-1 World Zones", "623-1 Multitasking"]);
        assert_eq!(
            cell.builtin("WZBoxDef", K::Instruction).unwrap().option,
            Some(Answer::Available)
        );
        assert_eq!(
            cell.builtin("WaitSyncTask", K::Instruction).unwrap().option,
            Some(Answer::Available)
        );
        let socket = cell.builtin("SocketCreate", K::Instruction).unwrap();
        assert!(is_warning(socket.option.as_ref().unwrap()));
        assert_eq!(
            cell.builtin("SiClose", K::Instruction).unwrap().option,
            None
        );

        assert_eq!(
            option_names("FlexPendant Interface, PC Interface, or Multitasking"),
            (
                vec![
                    "flexpendant interface".to_owned(),
                    "pc interface".to_owned(),
                    "multitasking".to_owned()
                ],
                true
            )
        );
        assert_eq!(
            option_names("Continuous Application Platform (CAP)"),
            (vec!["continuous application platform".to_owned()], false)
        );
        let safety = t("6.10.01").with_options(["1125-2 SafeMove Pro"]);
        let pin = safety
            .builtin("SafetyControllerGetOpModePinCode", K::Function)
            .unwrap();
        assert!(is_warning(pin.option.as_ref().unwrap()));
    }

    #[test]
    fn optional_arguments() {
        let old = t("6.10.01");
        assert!(is_error(
            &old.optional_argument("MoveL", "FollowConveyor").unwrap()
        ));
        assert_eq!(
            t("6.15.07").optional_argument("movel", "followconveyor"),
            Some(Answer::Available)
        );
        assert!(is_error(
            &old.optional_argument("StrFormat", "Arg3").unwrap()
        ));
        assert_eq!(
            t("6.12").optional_argument("StrFormat", "Arg3"),
            Some(Answer::Available)
        );
        assert_eq!(old.optional_argument("StrFormat", "Arg1"), None);
        assert!(is_error(
            &old.optional_argument("WaitDI", "TimeOutSignal").unwrap()
        ));
        assert!(is_error(
            &old.optional_argument("RaiseToUser", "Resume").unwrap()
        ));
        assert_eq!(old.optional_argument("RaiseToUser", "Continue"), None);
        assert_eq!(
            t("8.3").optional_argument("RaiseToUser", "Resume"),
            Some(Answer::Available)
        );
        assert_eq!(t("8.3").optional_argument("MoveL", "FollowConveyor"), None);
    }

    fn text_messages(source: &str, target: &Target) -> Vec<String> {
        let tokens = lex_with(source, target.reserved_words());
        let module = parse_module(source).module;
        check_text(source, &tokens, module.as_ref(), target)
            .into_iter()
            .map(|d| format!("{}: {}", d.severity, d.message))
            .collect()
    }

    #[test]
    fn charset_is_checked_in_comments_and_strings() {
        let src = "MODULE m\n  ! Grüße Ω\n  VAR string s := \"π\";\nENDMODULE\n";
        let rw6 = text_messages(src, &t("6.10.01"));
        assert_eq!(rw6.len(), 2, "{rw6:?}");
        assert!(
            rw6[0].starts_with("error: the character 'Ω' (U+03A9)"),
            "{rw6:?}"
        );
        assert!(rw6[1].contains("'π' (U+03C0)"), "{rw6:?}");
        assert!(text_messages(src, &t("8.3")).is_empty());
        assert!(text_messages("MODULE m\n  ! Grüße\nENDMODULE\n", &t("6.10.01")).is_empty());
        let rw5 = text_messages(src, &t("5.16"));
        assert_eq!(rw5.len(), 1, "{rw5:?}");
        assert!(rw5[0].starts_with("warning:"), "{rw5:?}");
    }

    #[test]
    fn record_comments_follow_the_kernel_example() {
        let src = "MODULE m\nRECORD my_rec ! on the RECORD line\n! DISALLOWED COMMENT\n  num \
                   mynum; ! allowed comment (not separate line)\n  string mystring;\n! allowed \
                   comment on last line\nENDRECORD\nENDMODULE\n";
        let rw6 = text_messages(src, &t("6.10.01"));
        assert_eq!(rw6.len(), 1, "{rw6:?}");
        assert!(rw6[0].starts_with("error: a comment on its own line inside a RECORD"));
        assert!(rw6[0].contains("§2.10 p. 28"), "{rw6:?}");
        let rw83 = text_messages(src, &t("8.3"));
        assert_eq!(rw83.len(), 1, "{rw83:?}");
        assert!(rw83[0].starts_with("warning:"), "{rw83:?}");
    }

    #[test]
    fn reserved_switch_message_does_not_depend_on_letter_case() {
        let messages = |switch: &str| -> Vec<String> {
            let src = format!("MODULE m\nPROC p()\nRaiseToUser {switch};\nENDPROC\nENDMODULE\n");
            parse_module(&src)
                .diagnostics
                .iter()
                .map(|d| d.message.clone())
                .filter(|m| m.contains("cannot name an argument"))
                .collect()
        };
        let written = messages("\\Continue");
        assert_eq!(written.len(), 1, "{written:?}");
        assert!(
            written[0].starts_with("'\\Continue' cannot name an argument: CONTINUE is a reserved"),
            "{written:?}"
        );
        // The formatter writes `\CONTINUE`; the message stays the same.
        assert_eq!(messages("\\CONTINUE"), written);
        assert_eq!(messages("\\continue"), written);
        let other = messages("\\BREAK");
        assert_eq!(other, messages("\\break"));
        assert!(
            other[0].starts_with("'\\Break' cannot name an argument: BREAK is a reserved"),
            "{other:?}"
        );
    }

    #[test]
    fn persistent_declarations_stand_alone_in_robotware_8() {
        let src = "MODULE m\nPERS num a := 1; PERS num b := 2;\nPERS num c := 3; ! note\nVAR \
                   num d := 0; PERS num e := 4;\nENDMODULE\n";
        let rw8 = text_messages(src, &t("8.3"));
        assert_eq!(rw8.len(), 3, "{rw8:?}");
        assert!(rw8[0].contains("'a'") && rw8[1].contains("'b'") && rw8[2].contains("'e'"));
        assert!(rw8[0].contains("must stand alone on its line"), "{rw8:?}");
        assert!(text_messages(src, &t("6.10.01")).is_empty());
    }

    #[test]
    fn the_rw6_catalog_lists_every_section_once() {
        let all: Vec<CatalogEntry> = rw6_catalog().collect();
        assert_eq!(all.len(), 690);
        let movel = all.iter().find(|e| e.name == "MoveL").unwrap();
        assert_eq!(movel.kind, BuiltinKind::Instruction);
        assert!(
            all.iter()
                .any(|e| e.name == "robtarget" && e.kind == BuiltinKind::DataType)
        );
    }

    // -- builtin signatures (3HAC050917-001 rev AC, Syntax blocks) ------------

    /// A row as `\Conc; ToPoint:In robtarget; \V:In num | \T:In num; …`: one
    /// entry per position, alternatives joined by " | ", `{*}` per array
    /// dimension, `(=Other)` for a second spelling.
    fn shape(sig: &BuiltinSignature) -> String {
        let mut out = String::new();
        let mut last_group = None;
        for p in sig.params {
            if last_group.is_some() {
                out.push_str(if last_group == Some(p.group) {
                    " | "
                } else {
                    "; "
                });
            }
            last_group = Some(p.group);
            if p.optional {
                out.push('\\');
            }
            out.push_str(p.name);
            if !p.alias.is_empty() {
                out.push_str(&format!("(={})", p.alias));
            }
            if p.mode != SigMode::Switch {
                out.push_str(&format!(
                    ":{:?} {}{}",
                    p.mode,
                    p.ty,
                    "{*}".repeat(p.dims.into())
                ));
            }
        }
        out
    }

    fn instruction(name: &str) -> &'static BuiltinSignature {
        rw6_signature(name, BuiltinKind::Instruction).unwrap_or_else(|| panic!("no row: {name}"))
    }

    fn function(name: &str) -> &'static BuiltinSignature {
        rw6_signature(name, BuiltinKind::Function).unwrap_or_else(|| panic!("no row: {name}"))
    }

    #[test]
    fn movel_signature_matches_page_466() {
        let movel = instruction("MoveL");
        assert_eq!(movel.name, "MoveL");
        assert_eq!(movel.key, "movel");
        assert_eq!(movel.page, 466);
        assert_eq!(
            shape(movel),
            "\\Conc; ToPoint:In robtarget; \\ID:In identno; Speed:In speeddata; \\V:In num | \
             \\T:In num; Zone:In zonedata; \\Z:In num; \\Inpos:In stoppointdata; Tool:Pers \
             tooldata; \\WObj:Pers wobjdata; \\Corr; \\TLoad:Pers loaddata; \\FollowConveyor"
        );
        let groups: Vec<u8> = movel.params.iter().map(|p| p.group).collect();
        assert_eq!(groups, [0, 1, 2, 3, 4, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
        let conc = &movel.params[0];
        assert!(conc.optional && conc.ty.is_empty() && conc.dims == 0);
    }

    #[test]
    fn incr_has_alternative_required_parameters() {
        let incr = instruction("Incr");
        assert_eq!(incr.page, 264);
        assert_eq!(shape(incr), "Name:Inout num | Dname:Inout dnum");
        assert!(incr.params.iter().all(|p| !p.optional && p.group == 0));
    }

    #[test]
    fn eulerzyx_switches_come_first() {
        let euler = function("EulerZYX");
        // The block starts on p. 1271 and ends on p. 1272.
        assert_eq!(euler.page, 1271);
        assert_eq!(shape(euler), "\\X | \\Y | \\Z; Rotation:In orient");
        assert!(rw6_signature("EulerZYX", BuiltinKind::Instruction).is_none());
    }

    #[test]
    fn waitdi_time_out_arguments_survive_the_typos() {
        // pp. 1040-1041: "' ,'", "'\'MaxTime' :='", a stray "]]" after
        // \Header, a page break, and "'='" for "':='" in the last three.
        let waitdi = instruction("WaitDI");
        assert_eq!(waitdi.page, 1040);
        assert_eq!(
            shape(waitdi),
            "Signal:Var signaldi; Value:In dionum; \\MaxTime:In num; \\TimeFlag:Var bool; \
             \\Visualize; \\Header:In string; \\Message:In string | \\MsgArray:In string{*}; \
             \\Wrap; \\Icon:In icondata; \\Image:In string; \\VisualizeTime:In num; \
             \\UIActiveSignal:Var signaldo; \\ErrorNumber:Inout errnum; \\TimeOutSignal:Var \
             signaldo; \\TimeOutGOSignal:Var signalgo; \\TimeOutGOValue:In dnum"
        );
    }

    /// The rows checked by hand against the PDF pages (the `--tsv` dump of
    /// the generator beside the page text), besides the four above.
    #[test]
    fn hand_checked_rows_match_the_manual() {
        let move_tail = "Speed:In speeddata; \\V:In num | \\T:In num; Zone:In zonedata; \\Z:In \
                         num; \\Inpos:In stoppointdata; Tool:Pers tooldata; \\WObj:Pers wobjdata";
        let rows: [(&BuiltinSignature, u16, String); 13] = [
            (
                instruction("MoveJ"),
                442,
                format!(
                    "\\Conc; ToPoint:In robtarget; \\ID:In identno; {move_tail}; \\TLoad:Pers \
                     loaddata"
                ),
            ),
            (
                instruction("MoveC"),
                412,
                format!(
                    "\\Conc; CirPoint:In robtarget; ToPoint:In robtarget; \\ID:In identno; \
                     {move_tail}; \\Corr; \\TLoad:Pers loaddata"
                ),
            ),
            (
                // p. 404 closes the bracket of \Z before its type.
                instruction("MoveAbsJ"),
                404,
                format!(
                    "\\Conc; ToJointPos:In jointtarget; \\ID:In identno; \\NoEoffs; \
                     {move_tail}; \\TLoad:Pers loaddata"
                ),
            ),
            (
                // The Arguments list (p. 884) calls the first parameter String.
                instruction("TPWrite"),
                885,
                "TPText(=String):In string; \\Num:In num | \\Bool:In bool | \\Pos:In pos | \
                 \\Orient:In orient | \\Dnum:In dnum"
                    .to_owned(),
            ),
            (
                instruction("WaitTime"),
                1081,
                "\\InPos; Time:In num".to_owned(),
            ),
            (
                instruction("SetDO"),
                709,
                "\\SDelay:In num | \\Sync; Signal:Var signaldo; Value:In dionum".to_owned(),
            ),
            (instruction("ConfJ"), 159, "\\On | \\Off".to_owned()),
            (
                // p. 585 prints a quoted bar and closes \ErrorNumber's bracket
                // before its type.
                instruction("RaiseToUser"),
                585,
                "\\Continue | \\BreakOff; \\ErrorNumber:In errnum".to_owned(),
            ),
            (
                // p. 317 nests "[['\'DPos] | ['\' DNeg] ',']".
                instruction("ISignalAI"),
                317,
                "\\Single | \\SingleSafe; Signal:Var signalai; Condition:In aiotrigg; \
                 HighValue:In num; LowValue:In num; DeltaValue:In num; \\DPos | \\DNeg; \
                 Interrupt:Var intnum"
                    .to_owned(),
            ),
            (
                function("Offs"),
                1388,
                "Point:In robtarget; XOffset:In num; YOffset:In num; ZOffset:In num".to_owned(),
            ),
            (
                function("RelTool"),
                1453,
                "Point:In robtarget; Dx:In num; Dy:In num; Dz:In num; \\Rx:In num; \\Ry:In \
                 num; \\Rz:In num"
                    .to_owned(),
            ),
            (
                // p. 1461 prints a bare backslash before Dec.
                function("Round"),
                1461,
                "Val:In num; \\Dec:In num".to_owned(),
            ),
            (
                function("StrPart"),
                1509,
                "Str:In string; ChPos:In num; Len:In num".to_owned(),
            ),
        ];
        for (sig, page, want) in rows {
            assert_eq!(sig.page, page, "{}", sig.name);
            assert_eq!(shape(sig), want, "{}", sig.name);
        }
    }

    /// Sections the generator leaves without a row keep their arguments
    /// unjudged; each is listed with its reason at the top of the generated
    /// file.
    #[test]
    fn contradicted_sections_have_no_row() {
        use BuiltinKind as K;
        // StrFormat's block (p. 1498) reads cleanly, but the examples on the
        // same page use \Remaining and \SmartTruncate, which it lacks.
        assert!(rw6_signature("StrFormat", K::Function).is_none());
        // ContactL's block (p. 169) prints \DesiredTorque as a switch; its
        // description gives it the data type num.
        assert!(rw6_signature("ContactL", K::Instruction).is_none());
        // WZBoxDef's block (p. 1120) and its Arguments list order LowPoint
        // and Shape differently.
        assert!(rw6_signature("WZBoxDef", K::Instruction).is_none());
        // The MoveXDO family prints "Speed | \T" (p. 476): a required
        // parameter with an optional alternative.
        assert!(rw6_signature("MoveLDO", K::Instruction).is_none());
        // CapAPTrSetupAO's block and short form print \MaxIncrCorr (pp.
        // 88-89), the argument's own entry and the prose MaxIncCorr; the
        // same in CapAPTrSetupAI (pp. 85-86). CamLoadJob's block prints
        // JobName (p. 62), the entry Name (p. 61). A described argument the
        // block lacks leaves the section without a row.
        assert!(rw6_signature("CapAPTrSetupAO", K::Instruction).is_none());
        assert!(rw6_signature("CapAPTrSetupAI", K::Instruction).is_none());
        assert!(rw6_signature("CamLoadJob", K::Instruction).is_none());
        // A placeholder is no stranger: TPReadFK describes TPFK1 … TPFK5 in
        // one entry named TPFKx (p. 874) and keeps its row (p. 877).
        let keys = instruction("TPReadFK");
        assert_eq!(keys.page, 877);
        assert_eq!(keys.params[2].name, "TPFK1");
        // They are still builtins of the release.
        for (name, kind) in [
            ("ContactL", K::Instruction),
            ("WZBoxDef", K::Instruction),
            ("MoveLDO", K::Instruction),
            ("CapAPTrSetupAO", K::Instruction),
            ("CapAPTrSetupAI", K::Instruction),
            ("CamLoadJob", K::Instruction),
        ] {
            assert!(t("6.10.01").builtin(name, kind).is_some(), "{name}");
        }
        // An example passes a literal where the block prints VAR (p. 615
        // against p. 616): the row stays, that mode is not judged.
        let axis = &instruction("ResetAxisDistance").params[1];
        assert_eq!((axis.name, axis.mode), ("AxisNo", SigMode::Unknown));
    }

    #[test]
    fn signatures_only_for_robotware_6_up_to_6_16_04() {
        use BuiltinKind as K;
        for version in ["6.0", "6.10.01", "6.16.04"] {
            let row = t(version).builtin_signature("MoveL", K::Instruction);
            assert_eq!(row.map(|r| r.page), Some(466), "{version}");
        }
        for version in ["5.16", "6.16.05", "6.17", "7.10", "8.3"] {
            assert!(
                t(version)
                    .builtin_signature("MoveL", K::Instruction)
                    .is_none(),
                "{version}"
            );
        }
        // Whatever the target, the row itself can be read.
        assert!(rw6_signature("MoveL", K::Instruction).is_some());
        // The note shown beside a target says so only where it holds.
        let said = |version: &str| {
            let notes = t(version).notes().join("\n");
            notes.contains("the arguments of 500 of its instructions and functions")
        };
        assert!(said("6.10.01") && said("6.16.04"));
        assert!(!said("6.16.05") && !said("8.3") && !said("5.16"));
        // CONNECT is a statement: its Syntax block (p. 164) is no parameter
        // list, so it has no row under any target.
        assert!(
            t("6.10.01")
                .builtin_signature("CONNECT", K::Instruction)
                .is_none()
        );
    }

    #[test]
    fn rw6_signature_is_case_insensitive() {
        use BuiltinKind as K;
        let row = rw6_signature("MoveL", K::Instruction).unwrap();
        for spelling in ["movel", "MOVEL", "mOvEl"] {
            assert!(std::ptr::eq(
                rw6_signature(spelling, K::Instruction).unwrap(),
                row
            ));
        }
        assert!(rw6_signature("MoveL", K::Function).is_none());
        assert!(rw6_signature("MoveL", K::DataType).is_none());
        assert!(rw6_signature("NoSuchInstruction", K::Instruction).is_none());
        assert!(rw6_signature("", K::Instruction).is_none());
        let tpwrite = &rw6_signature("TPWrite", K::Instruction).unwrap().params[0];
        assert!(tpwrite.is_named("tptext") && tpwrite.is_named("STRING"));
        assert!(!tpwrite.is_named("Num") && !tpwrite.is_named(""));
    }

    #[test]
    fn every_signature_name_is_in_the_catalog() {
        for sig in rw6_signatures() {
            let row = catalog_row(sig.name)
                .unwrap_or_else(|| panic!("{} is not in the catalog", sig.name));
            assert_eq!(row.key, sig.key);
            assert_eq!(row.name, sig.name);
            assert_eq!(row.kind, sig.kind, "{}", sig.name);
            assert_ne!(sig.kind, BuiltinKind::DataType, "{}", sig.name);
            // The Syntax block ends its section, so it is never before the
            // section's first page.
            assert!(sig.page >= row.page, "{}", sig.name);
        }
    }

    #[test]
    fn signatures_are_sorted_and_well_formed() {
        let rows = rw6_signatures();
        // What gen_rw6_signatures.py printed for rev AC ("rows: 500").
        assert_eq!(rows.len(), 500);
        for pair in rows.windows(2) {
            assert!(
                pair[0].key < pair[1].key,
                "{} / {}",
                pair[0].key,
                pair[1].key
            );
        }
        for sig in rows {
            assert_eq!(sig.key, sig.name.to_ascii_lowercase());
            let mut names: Vec<String> = Vec::new();
            let mut last: Option<&SignatureParam> = None;
            for p in sig.params {
                let at = format!("{} {}", sig.name, p.name);
                match last {
                    None => assert_eq!(p.group, 0, "{at}"),
                    Some(l) if l.group == p.group => {
                        // Alternatives are all optional or all required.
                        assert_eq!(l.optional, p.optional, "{at}");
                    }
                    Some(l) => assert_eq!(p.group, l.group + 1, "{at}"),
                }
                last = Some(p);
                assert_eq!(p.mode == SigMode::Switch, p.ty.is_empty(), "{at}");
                assert_eq!(p.ty, p.ty.to_ascii_lowercase(), "{at}");
                assert!(p.dims <= 3, "{at}");
                assert!(
                    p.mode != SigMode::Switch || (p.optional && p.dims == 0),
                    "{at}"
                );
                for name in [p.name, p.alias] {
                    if name.is_empty() {
                        continue;
                    }
                    let folded = name.to_ascii_lowercase();
                    assert!(!names.contains(&folded), "{at}: {name} twice");
                    names.push(folded);
                }
                assert!(!p.name.is_empty(), "{at}");
            }
        }
    }

    /// The revision table dates some optional arguments (`ARG_ROWS`); the
    /// Syntax blocks of rev AC, which describe 6.16.04, must have them.
    #[test]
    fn dated_arguments_are_in_their_signatures() {
        let mut checked = 0;
        for row in ARG_ROWS {
            if !matches!(row.since, ArgSince::Rw6(..)) {
                continue;
            }
            for routine in row.routines {
                let kind = catalog_row(routine).unwrap().kind;
                let Some(sig) = rw6_signature(routine, kind) else {
                    continue;
                };
                for arg in row.args {
                    assert!(
                        sig.params.iter().any(|p| p.optional && p.is_named(arg)),
                        "{routine} has no \\{arg} in its Syntax block (p. {})",
                        sig.page
                    );
                    checked += 1;
                }
            }
        }
        assert!(checked >= 20, "only {checked} dated arguments were found");
        // RobotWare 8's \Resume is not a RobotWare 6 argument (pp. 584-585).
        let raise = instruction("RaiseToUser");
        assert!(!raise.params.iter().any(|p| p.is_named("Resume")));
    }
}
