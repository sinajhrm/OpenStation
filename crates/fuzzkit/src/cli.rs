//! The flags every OpenStation fuzzer takes, and its final summary line.
//!
//! ```text
//! --secs N         run for N seconds (default 60)
//! --seed N         start the random numbers from N (default: from the clock;
//!                  always printed, so the run can be repeated)
//! --jobs N         worker processes (default 2)
//! --timeout-ms N   time one input may take before it counts as a hang
//!                  (default 1000)
//! --out DIR        where crash files go (default target/<name>)
//! --max-crashes N  stop after N different crashes (default 1)
//! --replay PATH    run one file, or every file of a folder, once each
//! --worker         serve inputs from standard input (started by the fuzzer
//!                  itself, not by hand)
//! ```
//!
//! Both `--flag value` and `--flag=value` are accepted. Arguments this module
//! does not know are kept, in order, in [`Options::extra`] for the fuzzer to
//! read (for example a test-only flag of one fuzzer).
//!
//! Exit codes: [`EXIT_CLEAN`] 0 nothing found, [`EXIT_FAILURE`] 1 a crash or
//! hang found, [`EXIT_USAGE`] 2 the command line or the set-up is wrong.

use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::rng::time_seed;

/// Exit code: the run found nothing.
pub const EXIT_CLEAN: u8 = 0;
/// Exit code: the run found a crash or a hang.
pub const EXIT_FAILURE: u8 = 1;
/// Exit code: the command line is wrong or the run could not be set up.
pub const EXIT_USAGE: u8 = 2;

/// The parsed common flags.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Options {
    /// How long to run.
    pub secs: u64,
    /// The seed the run starts from.
    pub seed: u64,
    /// Whether `--seed` was given (otherwise [`Options::seed`] came from the
    /// clock).
    pub seed_given: bool,
    /// Number of worker processes, at least 1.
    pub jobs: usize,
    /// Time one input may take, in milliseconds, at least 1.
    pub timeout_ms: u64,
    /// Folder for crash files.
    pub out: PathBuf,
    /// Stop after this many different crashes, at least 1.
    pub max_crashes: usize,
    /// A file or folder to replay instead of fuzzing.
    pub replay: Option<PathBuf>,
    /// Serve inputs from standard input (worker mode).
    pub worker: bool,
    /// Arguments not recognised here, in order, for the fuzzer itself.
    pub extra: Vec<String>,
}

impl Options {
    /// The defaults for the fuzzer called `name` (seed from the clock).
    pub fn defaults(name: &str) -> Self {
        Self {
            secs: 60,
            seed: time_seed(),
            seed_given: false,
            jobs: 2,
            timeout_ms: 1000,
            out: Path::new("target").join(name),
            max_crashes: 1,
            replay: None,
            worker: false,
            extra: Vec::new(),
        }
    }

    /// [`Options::timeout_ms`] as a duration.
    pub fn timeout(&self) -> Duration {
        Duration::from_millis(self.timeout_ms)
    }

    /// [`Options::secs`] as a duration.
    pub fn duration(&self) -> Duration {
        Duration::from_secs(self.secs)
    }
}

/// What the command line asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cli {
    /// Run (fuzz, replay or serve) with these options.
    Run(Options),
    /// Print this help text and exit with [`EXIT_CLEAN`].
    Help(String),
}

/// A command-line mistake; print it and exit with [`EXIT_USAGE`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageError(pub String);

impl fmt::Display for UsageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (run with --help for the flags)", self.0)
    }
}

impl std::error::Error for UsageError {}

/// The help text of the fuzzer called `name`.
pub fn usage(name: &str) -> String {
    format!(
        "{name}: a fuzzer built on fuzzkit\n\
         \n\
         flags:\n  \
         --secs N         run for N seconds (default 60)\n  \
         --seed N         start from seed N (default: from the clock, always printed)\n  \
         --jobs N         worker processes (default 2)\n  \
         --timeout-ms N   time one input may take before it counts as a hang (default 1000)\n  \
         --out DIR        folder for crash files (default target/{name})\n  \
         --max-crashes N  stop after N different crashes (default 1)\n  \
         --replay PATH    run one file, or every file of a folder, once each\n  \
         --worker         serve inputs on standard input (used by the fuzzer itself)\n\
         \n\
         exit codes: 0 nothing found, 1 a crash or hang found, 2 usage or set-up error\n"
    )
}

/// Parse the arguments after the program name for the fuzzer called `name`.
pub fn parse<I, S>(name: &str, args: I) -> Result<Cli, UsageError>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut opts = Options::defaults(name);
    let mut args = args.into_iter().map(Into::into);
    while let Some(arg) = args.next() {
        if arg == "--help" || arg == "-h" {
            return Ok(Cli::Help(usage(name)));
        }
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f.to_owned(), Some(v.to_owned())),
            _ => (arg.clone(), None),
        };
        let known = matches!(
            flag.as_str(),
            "--secs"
                | "--seed"
                | "--jobs"
                | "--timeout-ms"
                | "--out"
                | "--max-crashes"
                | "--replay"
                | "--worker"
        );
        if !known {
            opts.extra.push(arg);
            continue;
        }
        if flag == "--worker" {
            if inline.is_some() {
                return Err(UsageError("--worker takes no value".to_owned()));
            }
            opts.worker = true;
            continue;
        }
        let value = match inline {
            Some(v) => v,
            None => args
                .next()
                .ok_or_else(|| UsageError(format!("{flag} needs a value")))?,
        };
        match flag.as_str() {
            "--secs" => opts.secs = number(&flag, &value, "a number of seconds", 0)?,
            "--seed" => {
                opts.seed = number(&flag, &value, "a whole number", 0)?;
                opts.seed_given = true;
            }
            "--jobs" => opts.jobs = count(&flag, &value, "a number of worker processes")?,
            "--timeout-ms" => {
                opts.timeout_ms = number(&flag, &value, "a number of milliseconds", 1)?
            }
            "--out" => opts.out = non_empty_path(&flag, value)?,
            "--max-crashes" => opts.max_crashes = count(&flag, &value, "a number of crashes")?,
            _ => opts.replay = Some(non_empty_path(&flag, value)?),
        }
    }
    Ok(Cli::Run(opts))
}

fn number(flag: &str, value: &str, what: &str, min: u64) -> Result<u64, UsageError> {
    match value.trim().parse::<u64>() {
        Ok(n) if n >= min => Ok(n),
        Ok(n) => Err(UsageError(format!(
            "{flag} must be at least {min}, got {n}"
        ))),
        Err(_) => Err(UsageError(format!("{flag} needs {what}, got '{value}'"))),
    }
}

fn count(flag: &str, value: &str, what: &str) -> Result<usize, UsageError> {
    let n = number(flag, value, what, 1)?;
    usize::try_from(n).map_err(|_| UsageError(format!("{flag} is too large: {n}")))
}

fn non_empty_path(flag: &str, value: String) -> Result<PathBuf, UsageError> {
    if value.trim().is_empty() {
        Err(UsageError(format!("{flag} needs a path")))
    } else {
        Ok(PathBuf::from(value))
    }
}

/// The files `--replay PATH` names: the file itself, or every file directly
/// inside the folder, sorted by name.
pub fn replay_files(path: &Path) -> io::Result<Vec<PathBuf>> {
    let context = |e: io::Error| {
        io::Error::new(
            e.kind(),
            format!("cannot read --replay {}: {e}", path.display()),
        )
    };
    let meta = fs::metadata(path).map_err(context)?;
    if meta.is_file() {
        return Ok(vec![path.to_path_buf()]);
    }
    let mut files = Vec::new();
    for entry in fs::read_dir(path).map_err(context)? {
        let entry = entry.map_err(context)?;
        if entry.file_type().map_err(context)?.is_file() {
            files.push(entry.path());
        }
    }
    files.sort();
    Ok(files)
}

/// The numbers of a finished run; its [`fmt::Display`] is the common final
/// line `<name>: seed=<s> secs=<t> execs=<n> (<n/s>/s) jobs=<j> corpus=<c>
/// crashes=<k> hangs=<h> max_len=<bytes>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    /// The fuzzer's name.
    pub name: String,
    /// The seed the run started from.
    pub seed: u64,
    /// How long it ran.
    pub elapsed: Duration,
    /// Inputs run.
    pub execs: u64,
    /// Worker processes (0 for an in-process run).
    pub jobs: usize,
    /// Inputs in the corpus at the end.
    pub corpus: usize,
    /// Different crashes found (hangs not counted).
    pub crashes: usize,
    /// Hangs found.
    pub hangs: usize,
    /// Length of the longest input run, in bytes.
    pub max_len: usize,
}

impl Summary {
    /// Inputs per second, rounded; 0 when no time passed.
    pub fn rate(&self) -> u64 {
        let secs = self.elapsed.as_secs_f64();
        if secs > 0.0 {
            (self.execs as f64 / secs).round() as u64
        } else {
            0
        }
    }

    /// [`EXIT_FAILURE`] when the run found a crash or a hang, else
    /// [`EXIT_CLEAN`].
    pub fn exit_code(&self) -> u8 {
        if self.crashes > 0 || self.hangs > 0 {
            EXIT_FAILURE
        } else {
            EXIT_CLEAN
        }
    }
}

impl fmt::Display for Summary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}: seed={} secs={:.1} execs={} ({}/s) jobs={} corpus={} crashes={} hangs={} max_len={}",
            self.name,
            self.seed,
            self.elapsed.as_secs_f64(),
            self.execs,
            self.rate(),
            self.jobs,
            self.corpus,
            self.crashes,
            self.hangs,
            self.max_len
        )
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    fn run(args: &[&str]) -> Options {
        match parse("rapid_fuzz", args.iter().copied()) {
            Ok(Cli::Run(o)) => o,
            other => panic!("expected options, got {other:?}"),
        }
    }

    fn error(args: &[&str]) -> String {
        match parse("rapid_fuzz", args.iter().copied()) {
            Err(e) => e.to_string(),
            other => panic!("expected an error, got {other:?}"),
        }
    }

    #[test]
    fn defaults_are_the_documented_ones() {
        let o = run(&[]);
        assert_eq!(o.secs, 60);
        assert!(!o.seed_given);
        assert_eq!(o.jobs, 2);
        assert_eq!(o.timeout_ms, 1000);
        assert_eq!(o.timeout(), Duration::from_secs(1));
        assert_eq!(o.out, Path::new("target").join("rapid_fuzz"));
        assert_eq!(o.max_crashes, 1);
        assert_eq!(o.replay, None);
        assert!(!o.worker);
        assert!(o.extra.is_empty());
    }

    #[test]
    fn every_flag_is_read_in_both_forms() {
        let o = run(&[
            "--secs",
            "5",
            "--seed=77",
            "--jobs",
            "4",
            "--timeout-ms=250",
            "--out",
            "crashes",
            "--max-crashes=3",
            "--replay",
            "case.mod",
            "--worker",
        ]);
        assert_eq!(o.secs, 5);
        assert_eq!(o.duration(), Duration::from_secs(5));
        assert_eq!((o.seed, o.seed_given), (77, true));
        assert_eq!(o.jobs, 4);
        assert_eq!(o.timeout_ms, 250);
        assert_eq!(o.out, PathBuf::from("crashes"));
        assert_eq!(o.max_crashes, 3);
        assert_eq!(o.replay, Some(PathBuf::from("case.mod")));
        assert!(o.worker);
    }

    #[test]
    fn unknown_arguments_are_kept_for_the_fuzzer() {
        let o = run(&["--worker-sleep", "--secs", "1", "--depth=600", "stray"]);
        assert_eq!(o.extra, ["--worker-sleep", "--depth=600", "stray"]);
        assert_eq!(o.secs, 1);
    }

    #[test]
    fn mistakes_are_explained() {
        assert_eq!(
            error(&["--secs"]),
            "--secs needs a value (run with --help for the flags)"
        );
        assert!(
            error(&["--secs", "ten"]).starts_with("--secs needs a number of seconds, got 'ten'")
        );
        assert!(error(&["--jobs", "0"]).starts_with("--jobs must be at least 1, got 0"));
        assert!(error(&["--timeout-ms=0"]).starts_with("--timeout-ms must be at least 1"));
        assert!(error(&["--seed", "-3"]).starts_with("--seed needs a whole number, got '-3'"));
        assert!(error(&["--out="]).starts_with("--out needs a path"));
        assert!(error(&["--worker=yes"]).starts_with("--worker takes no value"));
        // --secs 0 is allowed: run the seeds only.
        assert_eq!(run(&["--secs", "0"]).secs, 0);
    }

    #[test]
    fn help_is_offered() {
        for flag in ["--help", "-h"] {
            match parse("rapid_fuzz", ["--secs", "1", flag]) {
                Ok(Cli::Help(text)) => {
                    assert!(text.starts_with("rapid_fuzz: "));
                    assert!(text.contains("--max-crashes N"));
                    assert!(text.contains("target/rapid_fuzz"));
                }
                other => panic!("expected help, got {other:?}"),
            }
        }
    }

    #[test]
    fn summary_line_has_the_common_shape() {
        let s = Summary {
            name: "rapid_fuzz".to_owned(),
            seed: 1,
            elapsed: Duration::from_millis(60_000),
            execs: 120_500,
            jobs: 2,
            corpus: 312,
            crashes: 0,
            hangs: 0,
            max_len: 65_536,
        };
        assert_eq!(
            s.to_string(),
            "rapid_fuzz: seed=1 secs=60.0 execs=120500 (2008/s) jobs=2 corpus=312 crashes=0 hangs=0 max_len=65536"
        );
        assert_eq!(s.exit_code(), EXIT_CLEAN);
        assert_eq!(
            Summary {
                hangs: 1,
                ..s.clone()
            }
            .exit_code(),
            EXIT_FAILURE
        );
        assert_eq!(
            Summary {
                crashes: 2,
                ..s.clone()
            }
            .exit_code(),
            EXIT_FAILURE
        );
        assert_eq!(
            Summary {
                elapsed: Duration::ZERO,
                ..s
            }
            .rate(),
            0
        );
    }

    #[test]
    fn replay_reads_a_file_or_a_folder() {
        let dir = std::env::temp_dir().join(format!("fuzzkit-replay-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("b.mod"), "b").unwrap();
        fs::write(dir.join("a.mod"), "a").unwrap();
        assert_eq!(
            replay_files(&dir).unwrap(),
            [dir.join("a.mod"), dir.join("b.mod")]
        );
        assert_eq!(
            replay_files(&dir.join("a.mod")).unwrap(),
            [dir.join("a.mod")]
        );
        let err = replay_files(&dir.join("missing.mod")).unwrap_err();
        assert!(err.to_string().starts_with("cannot read --replay"), "{err}");
        fs::remove_dir_all(&dir).unwrap();
    }
}
