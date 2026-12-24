//! Keys in the macOS Keychain, through the system's `security` program
//! (decision D8: the system's own tool, no added crate). Compiled and its
//! logic tested on every system; [`super::system`] uses it on macOS only.
//!
//! Each key is a generic password of the service `OpenStation` whose
//! account is the key's name (`OpenStation/ai/<provider id>`). What
//! `security`'s manual page says, and what this store does with it:
//!
//! - `find-generic-password ... -w` "Display the password(only) for the item
//!   found": [`SecretStore::get`] reads that one line.
//! - `-i`: "security will enter interactive mode and allow the user to enter
//!   multiple commands on stdin. When EOF is read from stdin security will
//!   exit." [`SecretStore::set`] runs `security -i` and writes one
//!   `add-generic-password` command to its input, with `-U` ("Update item
//!   if it already exists") and the key as `-X` ("password data to be added
//!   as a hexadecimal string"). So the key is never on a command line, and
//!   the line needs no quoting. How `-i` reports a failed command is not
//!   documented, so the key is read back afterwards and compared.
//! - `delete-generic-password` removes it.
//!
//! The account goes into that line unquoted, so a name with a character
//! outside `A-Z a-z 0-9 . _ / -` (or starting with `-`) is refused; so is a
//! key that is not printable ASCII, because what `-w` prints for other
//! bytes is not documented.
//!
//! An item made by `/usr/bin/security` is readable again by it without a
//! prompt ("By default, the application which creates an item is trusted to
//! access its data without warning"), so any program of the same user can
//! read it through `security`: the same exposure as a Windows generic
//! credential. The full story: docs/decisions.md, package REL-c3a.

use super::child::{Failure, Output, Run, Runner};
use super::{Redactor, SecretStore};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// The Keychain service every OpenStation key is kept under.
pub const SERVICE: &str = "OpenStation";

/// The program [`Keychain::system`] starts.
// ASSUMPTION (A-X15): an absolute path, so that no folder on PATH can put
// another program in its place; macOS's own tool lives there.
pub const PROGRAM: &str = "/usr/bin/security";

/// Why a name is refused.
const NAME_REFUSED: &str =
    "this provider id cannot be used as a Keychain name; use letters, digits, '.', '_', '-'";

/// Why a key is refused.
const VALUE_REFUSED: &str = "the Keychain keeps keys of printable ASCII only here";

/// What a key that did not read back as written says.
const NOT_KEPT: &str = "the Keychain did not keep the key";

/// The macOS Keychain through `security`.
#[derive(Debug, Clone)]
pub struct Keychain {
    program: PathBuf,
    runner: Arc<dyn Run>,
}

impl Keychain {
    /// The system's `security` ([`PROGRAM`]), with a time limit of 60 s per
    /// run (an unlock dialog may wait for a person). Starts nothing.
    #[must_use]
    pub fn system() -> Self {
        Self::with_program(PROGRAM)
    }

    /// A `security` at `program` (tests; another copy of the tool).
    #[must_use]
    pub fn with_program(program: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            runner: Arc::new(Runner::default()),
        }
    }

    /// The same store with another time limit per run.
    #[must_use]
    pub fn with_limit(mut self, limit: Duration) -> Self {
        self.runner = Arc::new(Runner { limit });
        self
    }

    /// The program this store starts.
    #[must_use]
    pub fn program(&self) -> &Path {
        &self.program
    }

    /// The same store with a scripted runner (tests).
    #[cfg(test)]
    fn with_runner(mut self, runner: Arc<dyn Run>) -> Self {
        self.runner = runner;
        self
    }

    fn run(&self, args: &[&str], input: &[u8]) -> Result<Output, String> {
        self.runner
            .run(&self.program, args, input)
            .map_err(|f| self.failure(&f))
    }

    /// A run that gave no answer, as a sentence.
    fn failure(&self, f: &Failure) -> String {
        match f {
            Failure::NotFound => format!(
                "the Keychain cannot be reached: {} was not found; use an environment \
                 variable or a token command",
                self.program.display()
            ),
            other => other.sentence(&self.program),
        }
    }
}

/// `name` can be the account of an `add-generic-password` line as it is:
/// not empty, not starting with `-`, and only `A-Z a-z 0-9 . _ / -`.
pub(crate) fn account_ok(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'/' | b'-'))
}

/// `value` is a key this store keeps: not empty, printable ASCII without
/// spaces (0x21 to 0x7E).
// ASSUMPTION (A-X8): what `find-generic-password -w` prints for bytes
// outside 0x21-0x7E is not documented; such keys are refused.
pub(crate) fn value_ok(value: &str) -> bool {
    !value.is_empty() && value.bytes().all(|b| (0x21..=0x7e).contains(&b))
}

/// The one line `security -i` is given to keep `value` under `name`: the
/// key as lowercase hex, two digits per byte, and a line end.
pub(crate) fn interactive_add_line(name: &str, value: &str) -> Result<String, String> {
    if !account_ok(name) {
        return Err(NAME_REFUSED.to_owned());
    }
    if !value_ok(value) {
        return Err(VALUE_REFUSED.to_owned());
    }
    Ok(format!(
        "add-generic-password -U -s {SERVICE} -a {name} -X {}\n",
        crate::crypto::hex(value.as_bytes())
    ))
}

/// The key in what `find-generic-password -w` printed: one line, its line
/// end left out (a kept key never ends in white space).
pub(crate) fn read_password(stdout: &[u8]) -> Result<String, String> {
    let text = std::str::from_utf8(stdout)
        .map_err(|_| "the Keychain answered with something that is not text".to_owned())?;
    let line = text.strip_suffix('\n').unwrap_or(text);
    if line.contains(['\n', '\r']) {
        return Err("the Keychain answered with more than one line".to_owned());
    }
    Ok(line.to_owned())
}

/// What `security` prints when there is no such item.
// ASSUMPTION (A-X7): not documented; the message seen is "The specified
// item could not be found in the keychain." Any failure whose error output
// holds "could not be found" counts as no key, anything else as an error.
pub(crate) fn is_not_found(stderr: &str) -> bool {
    stderr.contains("could not be found")
}

/// The first line of the program's error output, with every registered
/// secret, `value` and its hex form taken out; or what its exit code says.
fn told(out: &Output, value: Option<&str>) -> String {
    let line = out.err_line();
    if line.is_empty() {
        return match out.code {
            Some(code) => format!("security ended with exit code {code}"),
            None => "security was ended from outside".to_owned(),
        };
    }
    let mut shown = Redactor::scrub(&line).into_owned();
    if let Some(v) = value.filter(|v| !v.is_empty()) {
        let hex = crate::crypto::hex(v.as_bytes());
        for hidden in [v.to_owned(), hex.to_ascii_uppercase(), hex] {
            shown = shown.replace(&hidden, Redactor::MASK);
        }
    }
    shown
}

impl SecretStore for Keychain {
    fn get(&self, name: &str) -> Result<Option<String>, String> {
        if !account_ok(name) {
            return Err(NAME_REFUSED.to_owned());
        }
        let out = self.run(
            &["find-generic-password", "-s", SERVICE, "-a", name, "-w"],
            b"",
        )?;
        if out.ok {
            return read_password(&out.stdout).map(Some);
        }
        if is_not_found(&String::from_utf8_lossy(&out.stderr)) {
            return Ok(None);
        }
        Err(format!("Keychain: {}", told(&out, None)))
    }

    fn set(&self, name: &str, value: &str) -> Result<(), String> {
        let line = interactive_add_line(name, value)?;
        let out = self.run(&["-i"], line.as_bytes())?;
        // ASSUMPTION (A-X6): that `security -i` reads its commands from a
        // pipe, and its exit status when a command fails, are not
        // documented; reading the key back is what decides.
        match self.get(name) {
            Ok(Some(kept)) if kept == value => Ok(()),
            Ok(_) if out.ok || out.err_line().is_empty() => Err(NOT_KEPT.to_owned()),
            Ok(_) => Err(format!(
                "{NOT_KEPT} (security: {})",
                told(&out, Some(value))
            )),
            Err(e) => Err(format!("{NOT_KEPT}: {e}")),
        }
    }

    fn delete(&self, name: &str) -> Result<(), String> {
        if !account_ok(name) {
            return Err(NAME_REFUSED.to_owned());
        }
        let out = self.run(&["delete-generic-password", "-s", SERVICE, "-a", name], b"")?;
        if out.ok || is_not_found(&String::from_utf8_lossy(&out.stderr)) {
            Ok(())
        } else {
            Err(format!("Keychain: {}", told(&out, None)))
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::super::child::script::{Script, ended};
    use super::*;

    /// The not-found message of assumption A-X7, as the brief gives it.
    const NOT_FOUND_TEXT: &str = "The specified item could not be found in the keychain.";

    fn scripted(
        answers: impl IntoIterator<Item = Result<Output, Failure>>,
    ) -> (Keychain, Arc<Script>) {
        let script = Arc::new(Script::new(answers));
        let store = Keychain::with_program("/test/security").with_runner(script.clone());
        (store, script)
    }

    #[test]
    fn keychain_add_line_is_hex_and_refuses_odd_values() {
        assert_eq!(
            interactive_add_line("OpenStation/ai/x", "sk-AB").unwrap(),
            "add-generic-password -U -s OpenStation -a OpenStation/ai/x -X 736b2d4142\n"
        );
        // Every printable character but the space is kept, as hex.
        let all: String = (0x21u8..=0x7e).map(char::from).collect();
        let line = interactive_add_line("OpenStation/ai/x", &all).unwrap();
        assert!(line.ends_with(&format!("{}\n", crate::crypto::hex(all.as_bytes()))));
        assert!(!line.contains('"'), "the key never shows as itself");
        for odd in [
            "sk A",
            "sk\nA",
            "sk\rA",
            "sk\tA",
            "sk-\u{e9}",
            "",
            "sk\u{7f}",
        ] {
            assert_eq!(
                interactive_add_line("OpenStation/ai/x", odd).unwrap_err(),
                VALUE_REFUSED,
                "{odd:?}"
            );
        }
        for name in [
            "OpenStation/ai/my provider",
            "OpenStation/ai/x;y",
            "OpenStation/ai/\"x\"",
            "-U",
            "",
            "OpenStation/ai/\u{e9}",
        ] {
            assert_eq!(
                interactive_add_line(name, "sk-AB").unwrap_err(),
                NAME_REFUSED,
                "{name:?}"
            );
        }
        // The names OpenStation makes pass: a key, an OAuth record and its
        // parts.
        for name in [
            "OpenStation/ai/anthropic",
            "OpenStation/ai/azure-openai/oauth",
            "OpenStation/ai/a_b.c/oauth.p12",
        ] {
            assert!(account_ok(name), "{name}");
        }
    }

    #[test]
    fn keychain_not_found_is_none() {
        assert!(is_not_found(NOT_FOUND_TEXT));
        assert!(!is_not_found("some other failure"));
        let (store, script) = scripted([ended(44, b"", NOT_FOUND_TEXT)]);
        assert_eq!(store.get("OpenStation/ai/x"), Ok(None));
        let calls = script.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].program, Path::new("/test/security"));
        assert_eq!(
            calls[0].args,
            [
                "find-generic-password",
                "-s",
                "OpenStation",
                "-a",
                "OpenStation/ai/x",
                "-w"
            ]
        );
        assert!(calls[0].input.is_empty());
        // Deleting what is not there is fine too.
        let (store, script) = scripted([ended(44, b"", NOT_FOUND_TEXT)]);
        assert_eq!(store.delete("OpenStation/ai/x"), Ok(()));
        assert_eq!(
            script.calls()[0].args,
            [
                "delete-generic-password",
                "-s",
                "OpenStation",
                "-a",
                "OpenStation/ai/x"
            ]
        );
        // Any other failure is an error (the exit code of this fake is made
        // up), scrubbed of registered secrets.
        let planted = "osk-keychain-err-5c4b3a29";
        Redactor::register(planted);
        let (store, _) = scripted([ended(51, b"", &format!("some other failure {planted}\n"))]);
        assert_eq!(
            store.get("OpenStation/ai/x"),
            Err("Keychain: some other failure ••••".to_owned())
        );
        let (store, _) = scripted([ended(51, b"", "")]);
        assert_eq!(
            store.delete("OpenStation/ai/x"),
            Err("Keychain: security ended with exit code 51".to_owned())
        );
    }

    #[test]
    fn keychain_password_reads_one_line() {
        assert_eq!(read_password(b"sk-AB\n").unwrap(), "sk-AB");
        assert_eq!(read_password(b"sk-AB").unwrap(), "sk-AB");
        assert!(read_password(b"sk-AB\nmore\n").is_err());
        assert!(read_password(b"sk-AB\r\n").is_err());
        assert!(read_password(&[0x73, 0xff, 0x0a]).is_err());
        let (store, _) = scripted([ended(0, b"fake-key-a1_b2.C3\n", "")]);
        assert_eq!(
            store.get("OpenStation/ai/x").unwrap().as_deref(),
            Some("fake-key-a1_b2.C3")
        );
    }

    #[test]
    fn keychain_set_hands_the_key_over_on_stdin_and_reads_it_back() {
        let (store, script) = scripted([ended(0, b"", ""), ended(0, b"sk-AB\n", "")]);
        store.set("OpenStation/ai/x", "sk-AB").unwrap();
        let calls = script.calls();
        assert_eq!(calls.len(), 2, "the write, then the read back");
        assert_eq!(calls[0].args, ["-i"]);
        assert_eq!(
            calls[0].input,
            b"add-generic-password -U -s OpenStation -a OpenStation/ai/x -X 736b2d4142\n"
        );
        for call in &calls {
            assert!(!call.args.iter().any(|a| a.contains("sk-AB")), "{call:?}");
        }
        assert_eq!(calls[1].args.last().map(String::as_str), Some("-w"));
        // A key that does not read back as written was not kept, whatever
        // `security -i` said.
        let (store, _) = scripted([ended(0, b"", ""), ended(44, b"", NOT_FOUND_TEXT)]);
        assert_eq!(
            store.set("OpenStation/ai/x", "sk-AB"),
            Err(NOT_KEPT.to_owned())
        );
        let (store, _) = scripted([ended(0, b"", ""), ended(0, b"sk-old\n", "")]);
        assert_eq!(
            store.set("OpenStation/ai/x", "sk-AB"),
            Err(NOT_KEPT.to_owned())
        );
        // Whether `security` repeats a failed command in its error output is
        // not documented; if it does, the line is shown without the key, as
        // itself or as hex (this fake's text is made up).
        let (store, _) = scripted([
            ended(
                1,
                b"",
                "add-generic-password -X 736B2D4142ffff: sk-ABff failed (736b2d4142)",
            ),
            ended(44, b"", NOT_FOUND_TEXT),
        ]);
        let e = store.set("OpenStation/ai/x", "sk-AB").unwrap_err();
        assert_eq!(
            e,
            "the Keychain did not keep the key (security: add-generic-password -X ••••ffff: \
             ••••ff failed (••••))"
        );
        // Refused values start nothing.
        let (store, script) = scripted([]);
        assert_eq!(
            store.set("OpenStation/ai/x", "sk A"),
            Err(VALUE_REFUSED.to_owned())
        );
        assert_eq!(store.get("bad name"), Err(NAME_REFUSED.to_owned()));
        assert_eq!(store.delete("bad name"), Err(NAME_REFUSED.to_owned()));
        assert!(script.calls().is_empty());
    }

    #[test]
    fn keychain_failures_read_as_sentences() {
        let (store, _) = scripted([Err(Failure::NotFound)]);
        assert_eq!(
            store.get("OpenStation/ai/x").unwrap_err(),
            "the Keychain cannot be reached: /test/security was not found; use an environment \
             variable or a token command"
        );
        let (store, _) = scripted([Err(Failure::TimedOut(Duration::from_secs(60)))]);
        assert_eq!(
            store.set("OpenStation/ai/x", "sk-AB").unwrap_err(),
            "the key store did not answer in 60 s (is it locked?)"
        );
        assert_eq!(Keychain::system().program(), Path::new(PROGRAM));
    }

    /// The real Keychain (macOS only): keeps, reads, replaces and deletes
    /// one test item. Only when OPENSTATION_TEST_CREDENTIALS=1, so ordinary
    /// runs leave the user's Keychain alone; a CI job on macOS sets it.
    #[cfg(target_os = "macos")]
    #[test]
    fn keychain_round_trip_when_asked() {
        if std::env::var("OPENSTATION_TEST_CREDENTIALS").as_deref() != Ok("1") {
            return;
        }
        let s = Keychain::system();
        let name = format!("OpenStation/test/{}", std::process::id());
        s.set(&name, "fake-key-a1_b2.C3").unwrap();
        assert_eq!(s.get(&name).unwrap().as_deref(), Some("fake-key-a1_b2.C3"));
        s.set(&name, "fake-key-replaced").unwrap();
        assert_eq!(s.get(&name).unwrap().as_deref(), Some("fake-key-replaced"));
        s.delete(&name).unwrap();
        assert_eq!(s.get(&name).unwrap(), None);
        s.delete(&name).unwrap();
    }
}
