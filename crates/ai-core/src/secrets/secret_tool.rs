//! Keys in the Secret Service (GNOME Keyring, KWallet), through the
//! `secret-tool` program of libsecret (decision D8: the system's own tool,
//! no added crate). Compiled and its logic tested on every system;
//! [`super::system`] uses it on Linux and the other Unix systems but macOS.
//!
//! Each key is an item with the attributes `application openstation` and
//! `name <key name>`, labelled `OpenStation <key name>`. What `secret-tool`'s
//! manual page says, and what this store does with it:
//!
//! - `store --label=... {attribute} {value} ...`: "A password to store can
//!   also be piped in via stdin. The password will be the contents of stdin
//!   until EOF. If you provide a newline via stdin it will be stored as part
//!   of the password." [`SecretStore::set`] writes the key, and nothing
//!   more, to its input; a key holding a line break is refused. "If the
//!   attributes match an already existing item, it will be updated".
//! - `lookup {attribute} {value} ...`: "When printing the password to a
//!   terminal or tty, an extra newline will be added": through a pipe none
//!   is, so [`SecretStore::get`] takes the output as it is. "If necessary an
//!   item will be unlocked": a read may wait for the desktop's unlock
//!   dialog, which the runner's time limit allows for.
//! - `clear {attribute} {value} ...`: "All unlocked items that match the
//!   attributes will be removed."
//! - "On success 0 is returned, a non-zero failure code otherwise."
//!
//! Every attribute is one argument of its own (no shell); the key is never
//! on the command line. The full story: docs/decisions.md, package
//! REL-c3a.

use super::child::{Failure, Output, Run, Runner};
use super::{Redactor, SecretStore};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// The program [`SecretTool::system`] starts.
// ASSUMPTION (A-X15): looked for on PATH, because distributions put it in
// different places.
pub const PROGRAM: &str = "secret-tool";

/// The value of the `application` attribute of every OpenStation item.
pub const APPLICATION: &str = "openstation";

/// What a missing `secret-tool` says.
pub const NOT_FOUND: &str = "secret-tool was not found: install it (on Ubuntu: sudo apt install \
                             libsecret-tools), or use an environment variable or a token command";

/// Why a name is refused.
const NAME_REFUSED: &str = "this provider id cannot be used as a Secret Service name";

/// Why a key is refused.
const VALUE_REFUSED: &str = "the Secret Service keeps keys without line breaks here";

/// The Secret Service through `secret-tool`.
#[derive(Debug, Clone)]
pub struct SecretTool {
    program: PathBuf,
    runner: Arc<dyn Run>,
}

impl SecretTool {
    /// The system's `secret-tool` ([`PROGRAM`], through PATH), with a time
    /// limit of 60 s per run (an unlock dialog may wait for a person).
    /// Starts nothing.
    #[must_use]
    pub fn system() -> Self {
        Self::with_program(PROGRAM)
    }

    /// A `secret-tool` at `program` (tests; another copy of the tool).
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
            .map_err(|f| match f {
                Failure::NotFound => NOT_FOUND.to_owned(),
                other => other.sentence(&self.program),
            })
    }
}

/// `name` can be an attribute value on the command line: not empty and
/// not starting with `-` (it would read as an option).
fn name_ok(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('-')
}

/// The arguments of `lookup` or `clear` (`verb`) for `name`.
fn find_args<'a>(verb: &'a str, name: &'a str) -> [&'a str; 5] {
    [verb, "application", APPLICATION, "name", name]
}

/// The arguments of `store` for `name`, given its `label`: never the key.
fn store_args<'a>(name: &'a str, label: &'a str) -> [&'a str; 6] {
    ["store", label, "application", APPLICATION, "name", name]
}

/// The `--label=` argument for `name`.
fn label_of(name: &str) -> String {
    format!("--label=OpenStation {name}")
}

/// The key in what `lookup` printed through a pipe: all of it, nothing
/// trimmed (no line end is added there).
pub(crate) fn read_secret(stdout: &[u8]) -> Result<String, String> {
    String::from_utf8(stdout.to_vec())
        .map_err(|_| "the Secret Service answered with something that is not text".to_owned())
}

/// The first line of the program's error output, with every registered
/// secret and `value` taken out; or what its exit code says.
fn told(out: &Output, value: Option<&str>) -> String {
    let line = out.err_line();
    if line.is_empty() {
        return match out.code {
            Some(code) => format!("secret-tool ended with exit code {code}"),
            None => "secret-tool was ended from outside".to_owned(),
        };
    }
    let shown = Redactor::scrub(&line).into_owned();
    match value.filter(|v| !v.is_empty()) {
        Some(v) => shown.replace(v, Redactor::MASK),
        None => shown,
    }
}

impl SecretStore for SecretTool {
    fn get(&self, name: &str) -> Result<Option<String>, String> {
        if !name_ok(name) {
            return Err(NAME_REFUSED.to_owned());
        }
        let out = self.run(&find_args("lookup", name), b"")?;
        if out.ok {
            return read_secret(&out.stdout).map(Some);
        }
        // ASSUMPTION (A-X9): the manual page says only "a non-zero failure
        // code"; nothing found is taken to be a failure that prints nothing
        // on standard output.
        if out.stdout.is_empty() {
            return Ok(None);
        }
        Err(format!("Secret Service: {}", told(&out, None)))
    }

    fn set(&self, name: &str, value: &str) -> Result<(), String> {
        if !name_ok(name) {
            return Err(NAME_REFUSED.to_owned());
        }
        if value.contains(['\n', '\r']) {
            return Err(VALUE_REFUSED.to_owned());
        }
        let label = label_of(name);
        let out = self.run(&store_args(name, &label), value.as_bytes())?;
        if out.ok {
            return Ok(());
        }
        // ASSUMPTION (A-X10): without a running Secret Service the tool
        // fails; the sentence says what to use instead.
        Err(format!(
            "the Secret Service did not keep the key (secret-tool: {}); without a running \
             Secret Service, use an environment variable or a token command",
            told(&out, Some(value))
        ))
    }

    fn delete(&self, name: &str) -> Result<(), String> {
        if !name_ok(name) {
            return Err(NAME_REFUSED.to_owned());
        }
        let out = self.run(&find_args("clear", name), b"")?;
        // ASSUMPTION: what `clear` returns when nothing matches is not
        // documented; a failure that prints no error is taken as "nothing
        // to remove" (none kept is fine), one with an error as an error.
        if out.ok || out.err_line().is_empty() {
            Ok(())
        } else {
            Err(format!("Secret Service: {}", told(&out, None)))
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::super::child::script::{Script, ended};
    use super::*;

    fn scripted(
        answers: impl IntoIterator<Item = Result<Output, Failure>>,
    ) -> (SecretTool, Arc<Script>) {
        let script = Arc::new(Script::new(answers));
        let store = SecretTool::with_program("/test/secret-tool").with_runner(script.clone());
        (store, script)
    }

    #[test]
    fn secret_tool_args_carry_no_secret() {
        let value = "a b\"c\\d sk-secret-tool-value";
        let (store, script) = scripted([ended(0, b"", "")]);
        store.set("OpenStation/ai/x", value).unwrap();
        let calls = script.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].program, Path::new("/test/secret-tool"));
        assert_eq!(
            calls[0].args,
            [
                "store",
                "--label=OpenStation OpenStation/ai/x",
                "application",
                "openstation",
                "name",
                "OpenStation/ai/x"
            ]
        );
        assert!(
            !calls[0]
                .args
                .iter()
                .any(|a| a.contains("sk-secret-tool-value")),
            "{:?}",
            calls[0].args
        );
        // The key is the input, byte for byte: no line end added.
        assert_eq!(calls[0].input, value.as_bytes());
        // Line breaks are refused before anything starts.
        let (store, script) = scripted([]);
        for odd in ["sk\nA", "sk\rA", "sk\r\n"] {
            assert_eq!(
                store.set("OpenStation/ai/x", odd),
                Err(VALUE_REFUSED.to_owned())
            );
        }
        assert_eq!(store.get("-x"), Err(NAME_REFUSED.to_owned()));
        assert_eq!(store.set("", "v"), Err(NAME_REFUSED.to_owned()));
        assert!(script.calls().is_empty());
    }

    #[test]
    fn secret_tool_output_is_not_trimmed() {
        assert_eq!(read_secret(b"abc").unwrap(), "abc");
        assert_eq!(read_secret(b" abc \n").unwrap(), " abc \n");
        assert!(read_secret(&[0xff]).is_err());
        let (store, script) = scripted([ended(0, b"a b\"c\\d", "")]);
        assert_eq!(
            store.get("OpenStation/ai/x").unwrap().as_deref(),
            Some("a b\"c\\d")
        );
        assert_eq!(
            script.calls()[0].args,
            [
                "lookup",
                "application",
                "openstation",
                "name",
                "OpenStation/ai/x"
            ]
        );
        assert!(script.calls()[0].input.is_empty());
    }

    #[test]
    fn secret_tool_failures_are_none_or_scrubbed_errors() {
        // A failure with nothing on standard output: no key (A-X9).
        let (store, _) = scripted([ended(1, b"", "")]);
        assert_eq!(store.get("OpenStation/ai/x"), Ok(None));
        // A failure that printed something is an error; what it printed on
        // standard output is never shown, its error line is scrubbed.
        let planted = "osk-secret-tool-err-77aa66bb";
        Redactor::register(planted);
        let (store, _) = scripted([ended(
            1,
            b"half-printed-output",
            &format!("cannot unlock {planted}\n"),
        )]);
        let e = store.get("OpenStation/ai/x").unwrap_err();
        assert_eq!(e, "Secret Service: cannot unlock ••••");
        assert!(!e.contains("half-printed"));
        // A store that fails says what to use instead, without the key.
        let (store, _) = scripted([ended(1, b"", "no Secret Service for sk-plain-value-here")]);
        assert_eq!(
            store
                .set("OpenStation/ai/x", "sk-plain-value-here")
                .unwrap_err(),
            "the Secret Service did not keep the key (secret-tool: no Secret Service for ••••); \
             without a running Secret Service, use an environment variable or a token command"
        );
        // Clearing what is not there is fine; a clear that reports an error
        // is an error.
        let (store, script) = scripted([ended(1, b"", ""), ended(1, b"", "locked")]);
        assert_eq!(store.delete("OpenStation/ai/x"), Ok(()));
        assert_eq!(
            store.delete("OpenStation/ai/x"),
            Err("Secret Service: locked".to_owned())
        );
        assert_eq!(script.calls()[0].args[0], "clear");
        // The time limit, as every store says it.
        let (store, _) = scripted([Err(Failure::TimedOut(Duration::from_secs(60)))]);
        assert_eq!(
            store.get("OpenStation/ai/x").unwrap_err(),
            "the key store did not answer in 60 s (is it locked?)"
        );
    }

    /// For real, through the runner: a program that is not there starts
    /// nothing and says how to install the tool.
    #[test]
    fn secret_tool_missing_program_explains() {
        crate::assistant_on();
        let store = SecretTool::with_program("openstation-no-such-secret-tool");
        assert_eq!(store.get("OpenStation/ai/x"), Err(NOT_FOUND.to_owned()));
        assert_eq!(
            store.set("OpenStation/ai/x", "v"),
            Err(NOT_FOUND.to_owned())
        );
        assert!(NOT_FOUND.contains("sudo apt install libsecret-tools"));
        assert_eq!(SecretTool::system().program(), Path::new(PROGRAM));
    }

    /// The real Secret Service (Linux and the other Unix systems but
    /// macOS): keeps, reads, replaces and clears one test item. Only when
    /// OPENSTATION_TEST_CREDENTIALS=1, so ordinary runs leave the user's
    /// key ring alone; a CI job sets it.
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn secret_tool_round_trip_when_asked() {
        if std::env::var("OPENSTATION_TEST_CREDENTIALS").as_deref() != Ok("1") {
            return;
        }
        let s = SecretTool::system();
        let name = format!("OpenStation/test/{}", std::process::id());
        s.set(&name, "a b\"c\\d").unwrap();
        assert_eq!(s.get(&name).unwrap().as_deref(), Some("a b\"c\\d"));
        s.set(&name, "a b\"c\\d-replaced").unwrap();
        assert_eq!(s.get(&name).unwrap().as_deref(), Some("a b\"c\\d-replaced"));
        s.delete(&name).unwrap();
        assert_eq!(s.get(&name).unwrap(), None);
        s.delete(&name).unwrap();
    }
}
