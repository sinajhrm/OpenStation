//! The 20 % regression gate of the parse benchmark (docs/quality.md).
//!
//! criterion compares a run with a saved baseline and prints the change, but
//! nothing documents that it fails the run on a regression. This tool reads
//! the comparison criterion left behind and fails when the code got slower:
//!
//! ```text
//! cargo bench -p rapid-core --bench parse_bench -- --save-baseline base   # the old code
//! cargo bench -p rapid-core --bench parse_bench -- --baseline base        # the new code
//! cargo run --release -p rapid-core --example bench_gate -- <target dir>/criterion
//! ```
//!
//! It prints one line,
//!
//! ```text
//! bench_gate: parse/module_5023_lines mean=+6.22% lower_bound=-2.06% confidence=95% limit=+20% result=ok
//! ```
//!
//! and exits 0 (ok), 1 (regression: the lower bound of the confidence
//! interval of the change in mean time is above +20 %, so the code is at
//! least 20 % slower with that confidence) or 2 (nothing was judged: wrong
//! arguments, no comparison, several, a stale one, or a file it does not
//! recognise).
//!
//! The file it reads, `parse/module_*_lines/change/estimates.json`, is
//! private to criterion and may change shape with a new criterion version.
//! That is why an unknown shape is exit 2 and never "ok": update
//! `read_change` when it happens.

// CLI output is this example's user interface (same rule as openstation-app).
#![allow(clippy::print_stdout)]

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

const USAGE: &str = "usage: bench_gate <criterion directory>   (the `criterion` folder inside \
                     cargo's target directory)";

/// A change in mean time above this fraction is a regression.
const LIMIT: f64 = 0.20;

/// criterion writes `new/` and then `change/` within one run. A comparison
/// this much older than the latest measurement belongs to an earlier run.
const STALE_AFTER: Duration = Duration::from_secs(2);

/// Deepest nesting the reader follows; criterion's file is three deep.
const MAX_DEPTH: usize = 32;

/// How to produce the comparison this tool reads.
const HOW_TO_COMPARE: &str = "run `cargo bench -p rapid-core --bench parse_bench -- \
                              --save-baseline base` on the old code, then `cargo bench -p \
                              rapid-core --bench parse_bench -- --baseline base` on the new code";

// ---------------------------------------------------------------- JSON --

/// What the gate keeps of a JSON document. rapid-core has no JSON crate and
/// the gate needs four numbers from one small file, so the reader checks the
/// whole grammar but keeps only objects and numbers.
#[derive(Debug, PartialEq)]
enum Json {
    Number(f64),
    Object(Vec<(String, Json)>),
    /// A string, a list, `true`, `false` or `null`.
    Other,
}

impl Json {
    /// The member `key` of an object.
    fn member(&self, key: &str) -> Option<&Json> {
        match self {
            Json::Object(members) => members.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
}

/// Reads one JSON document; every error names the byte it stopped at.
struct Reader<'a> {
    text: &'a str,
    at: usize,
}

impl Reader<'_> {
    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    fn skip_space(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.at += 1;
        }
    }

    fn problem(&self, what: &str) -> String {
        format!("{what} at byte {}", self.at)
    }

    fn expect(&mut self, byte: u8) -> Result<(), String> {
        if self.peek() == Some(byte) {
            self.at += 1;
            Ok(())
        } else {
            Err(self.problem(&format!("expected '{}'", char::from(byte))))
        }
    }

    fn word(&mut self, word: &str) -> Result<Json, String> {
        if self
            .text
            .get(self.at..)
            .is_some_and(|rest| rest.starts_with(word))
        {
            self.at += word.len();
            Ok(Json::Other)
        } else {
            Err(self.problem("unknown word"))
        }
    }

    fn value(&mut self, depth: usize) -> Result<Json, String> {
        if depth > MAX_DEPTH {
            return Err(self.problem("nested too deep"));
        }
        self.skip_space();
        match self.peek() {
            Some(b'{') => self.object(depth),
            Some(b'[') => self.list(depth),
            Some(b'"') => self.string().map(|_| Json::Other),
            Some(b't') => self.word("true"),
            Some(b'f') => self.word("false"),
            Some(b'n') => self.word("null"),
            Some(b'-' | b'0'..=b'9') => self.number(),
            Some(_) => Err(self.problem("unexpected character")),
            None => Err(self.problem("the text ends")),
        }
    }

    fn object(&mut self, depth: usize) -> Result<Json, String> {
        self.expect(b'{')?;
        let mut members = Vec::new();
        self.skip_space();
        if self.peek() == Some(b'}') {
            self.at += 1;
            return Ok(Json::Object(members));
        }
        loop {
            self.skip_space();
            let key = self.string()?;
            self.skip_space();
            self.expect(b':')?;
            members.push((key, self.value(depth + 1)?));
            self.skip_space();
            match self.peek() {
                Some(b',') => self.at += 1,
                Some(b'}') => {
                    self.at += 1;
                    return Ok(Json::Object(members));
                }
                _ => return Err(self.problem("expected ',' or '}'")),
            }
        }
    }

    fn list(&mut self, depth: usize) -> Result<Json, String> {
        self.expect(b'[')?;
        self.skip_space();
        if self.peek() == Some(b']') {
            self.at += 1;
            return Ok(Json::Other);
        }
        loop {
            self.value(depth + 1)?;
            self.skip_space();
            match self.peek() {
                Some(b',') => self.at += 1,
                Some(b']') => {
                    self.at += 1;
                    return Ok(Json::Other);
                }
                _ => return Err(self.problem("expected ',' or ']'")),
            }
        }
    }

    fn string(&mut self) -> Result<String, String> {
        self.expect(b'"')?;
        let mut out = String::new();
        loop {
            // Plain text up to the next quote or backslash. Both are ASCII,
            // so the slice ends on a character boundary.
            let start = self.at;
            while !matches!(self.peek(), Some(b'"' | b'\\') | None) {
                self.at += 1;
            }
            out.push_str(self.text.get(start..self.at).unwrap_or_default());
            match self.peek() {
                Some(b'"') => {
                    self.at += 1;
                    return Ok(out);
                }
                Some(b'\\') => {
                    self.at += 1;
                    out.push(self.escape()?);
                }
                _ => return Err(self.problem("the text ends inside a string")),
            }
        }
    }

    /// The character an escape stands for; `at` is behind the backslash.
    fn escape(&mut self) -> Result<char, String> {
        let escaped = self
            .peek()
            .ok_or_else(|| self.problem("the text ends inside a string"))?;
        self.at += 1;
        Ok(match escaped {
            b'"' => '"',
            b'\\' => '\\',
            b'/' => '/',
            b'b' => '\u{8}',
            b'f' => '\u{c}',
            b'n' => '\n',
            b'r' => '\r',
            b't' => '\t',
            b'u' => {
                let code = self
                    .text
                    .get(self.at..self.at + 4)
                    .filter(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
                    .and_then(|hex| u32::from_str_radix(hex, 16).ok())
                    .ok_or_else(|| self.problem("expected four hex digits"))?;
                self.at += 4;
                // Half of a surrogate pair is not a character; no name the
                // gate looks for has one.
                char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER)
            }
            _ => return Err(self.problem("unknown escape")),
        })
    }

    fn number(&mut self) -> Result<Json, String> {
        let start = self.at;
        while matches!(
            self.peek(),
            Some(b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
        ) {
            self.at += 1;
        }
        self.text
            .get(start..self.at)
            .and_then(|digits| digits.parse::<f64>().ok())
            .filter(|n| n.is_finite())
            .map(Json::Number)
            .ok_or_else(|| format!("not a number at byte {start}"))
    }
}

fn parse_json(text: &str) -> Result<Json, String> {
    let mut reader = Reader { text, at: 0 };
    let value = reader.value(0)?;
    reader.skip_space();
    if reader.at == text.len() {
        Ok(value)
    } else {
        Err(reader.problem("text after the value"))
    }
}

// ---------------------------------------------------------------- gate --

/// The change in mean time between the baseline and the new code, as
/// fractions (0.05 is 5 % slower), with its bootstrap confidence interval.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Change {
    mean: f64,
    lower_bound: f64,
    upper_bound: f64,
    confidence_level: f64,
}

/// The number at a path of member names.
fn number_at(root: &Json, path: &[&str]) -> Result<f64, String> {
    let name = path.join(".");
    let mut value = root;
    for key in path {
        value = value
            .member(key)
            .ok_or_else(|| format!("`{name}` is missing"))?;
    }
    match value {
        Json::Number(n) => Ok(*n),
        _ => Err(format!("`{name}` is not a number")),
    }
}

/// Read criterion's `change/estimates.json` (criterion 0.7):
/// `{"mean":{"confidence_interval":{"confidence_level":0.95,"lower_bound":…,
/// "upper_bound":…},"point_estimate":…,"standard_error":…},"median":{…}}`.
///
/// Anything else is an error: an unrecognised file must never pass the gate.
fn read_change(text: &str) -> Result<Change, String> {
    let root = parse_json(text).map_err(|e| format!("not JSON ({e})"))?;
    let change = Change {
        mean: number_at(&root, &["mean", "point_estimate"])?,
        lower_bound: number_at(&root, &["mean", "confidence_interval", "lower_bound"])?,
        upper_bound: number_at(&root, &["mean", "confidence_interval", "upper_bound"])?,
        confidence_level: number_at(&root, &["mean", "confidence_interval", "confidence_level"])?,
    };
    // Fractions of a time: a run cannot get more than 100 % faster, and the
    // interval has to be one.
    if change.lower_bound > change.upper_bound || change.lower_bound < -1.0 || change.mean < -1.0 {
        return Err(format!(
            "the numbers do not read as a change in time (mean {}, interval {} to {})",
            change.mean, change.lower_bound, change.upper_bound
        ));
    }
    if !(change.confidence_level > 0.0 && change.confidence_level < 1.0) {
        return Err(format!(
            "`mean.confidence_interval.confidence_level` is {}, not a level between 0 and 1",
            change.confidence_level
        ));
    }
    Ok(change)
}

/// A regression is certain enough when even the low end of the interval is
/// above the limit.
fn is_regression(change: &Change) -> bool {
    change.lower_bound > LIMIT
}

/// `+6.22%`.
fn percent(fraction: f64) -> String {
    format!("{:+.2}%", fraction * 100.0)
}

/// `95%`, `99.5%`.
fn level(fraction: f64) -> String {
    let text = format!("{:.1}", fraction * 100.0);
    format!("{}%", text.strip_suffix(".0").unwrap_or(&text))
}

/// The one line CI quotes.
fn report_line(benchmark: &str, change: &Change) -> String {
    format!(
        "bench_gate: {benchmark} mean={} lower_bound={} confidence={} limit={:+.0}% result={}",
        percent(change.mean),
        percent(change.lower_bound),
        level(change.confidence_level),
        LIMIT * 100.0,
        if is_regression(change) {
            "REGRESSION"
        } else {
            "ok"
        }
    )
}

/// The single comparison under `<criterion directory>/parse`: the benchmark's
/// name (`parse/module_5023_lines`) and its `change/estimates.json`.
fn find_comparison(criterion_dir: &Path) -> Result<(String, PathBuf), String> {
    let group = criterion_dir.join("parse");
    let entries = fs::read_dir(&group).map_err(|e| {
        format!(
            "no parse benchmark results in {} ({e}); {HOW_TO_COMPARE}",
            criterion_dir.display()
        )
    })?;
    let mut found = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !(name.starts_with("module_") && name.ends_with("_lines")) {
            continue;
        }
        let dir = entry.path();
        let change = dir.join("change").join("estimates.json");
        if !change.is_file() {
            continue;
        }
        if is_stale(&change, &dir.join("new").join("estimates.json")) {
            return Err(format!(
                "the comparison of parse/{name} is older than its latest measurement, so it \
                 belongs to an earlier run; {HOW_TO_COMPARE}"
            ));
        }
        found.push((format!("parse/{name}"), change));
    }
    found.sort();
    if found.len() > 1 {
        let names: Vec<&str> = found.iter().map(|(name, _)| name.as_str()).collect();
        return Err(format!(
            "{} comparisons in {} ({}); the gate judges exactly one. Delete the `criterion` \
             folder and measure again",
            found.len(),
            criterion_dir.display(),
            names.join(", ")
        ));
    }
    found.pop().ok_or_else(|| {
        format!(
            "no comparison in {} (no parse/module_*_lines/change/estimates.json); \
             {HOW_TO_COMPARE}",
            criterion_dir.display()
        )
    })
}

/// Whether `change` was written by an earlier run than `new`. Unknown file
/// times do not make a comparison stale.
fn is_stale(change: &Path, new: &Path) -> bool {
    let modified = |path: &Path| fs::metadata(path).and_then(|m| m.modified()).ok();
    match (modified(change), modified(new)) {
        (Some(compared), Some(measured)) => measured
            .duration_since(compared)
            .is_ok_and(|gap| gap > STALE_AFTER),
        _ => false,
    }
}

/// Judge the comparison in a criterion directory: the report line and
/// whether it is a regression. `Err` means nothing was judged.
fn judge(criterion_dir: &Path) -> Result<(String, bool), String> {
    let (benchmark, file) = find_comparison(criterion_dir)?;
    let text =
        fs::read_to_string(&file).map_err(|e| format!("cannot read {}: {e}", file.display()))?;
    let change = read_change(&text).map_err(|problem| {
        format!(
            "{} is not the comparison file this tool knows: {problem}. criterion's files are \
             private to it and may change with its version; update `read_change` in \
             crates/rapid-core/examples/bench_gate.rs",
            file.display()
        )
    })?;
    Ok((report_line(&benchmark, &change), is_regression(&change)))
}

/// The criterion directory from the command line: exactly one argument.
fn criterion_dir(mut args: impl Iterator<Item = OsString>) -> Result<PathBuf, String> {
    match (args.next(), args.next()) {
        (Some(dir), None) if !dir.to_string_lossy().starts_with("--") => Ok(PathBuf::from(dir)),
        _ => Err(USAGE.to_owned()),
    }
}

fn main() -> ExitCode {
    let judged = criterion_dir(std::env::args_os().skip(1)).and_then(|dir| judge(&dir));
    match judged {
        Ok((line, false)) => {
            println!("{line}");
            ExitCode::SUCCESS
        }
        Ok((line, true)) => {
            println!("{line}");
            println!(
                "bench_gate: the parse benchmark is at least {:.0} % slower than its baseline \
                 (the low end of the confidence interval of the change in mean time is above \
                 the limit). Find what slowed the parser down, or say in the change why the \
                 cost is accepted.",
                LIMIT * 100.0
            );
            ExitCode::FAILURE
        }
        Err(problem) => {
            println!("bench_gate: not judged - {problem}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::time::SystemTime;

    /// A file as criterion 0.7.0 writes it, with the mean's interval set.
    fn estimates(lower: f64, point: f64, upper: f64) -> String {
        format!(
            "{{\"mean\":{{\"confidence_interval\":{{\"confidence_level\":0.95,\
             \"lower_bound\":{lower},\"upper_bound\":{upper}}},\"point_estimate\":{point},\
             \"standard_error\":0.04488}},\"median\":{{\"confidence_interval\":\
             {{\"confidence_level\":0.95,\"lower_bound\":-0.01,\"upper_bound\":0.9}},\
             \"point_estimate\":0.5,\"standard_error\":0.03}}}}"
        )
    }

    /// A fresh folder under the system's temporary folder, removed on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(test: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "openstation-bench-gate-{}-{test}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }

        /// Write `parse/<benchmark>/<kind>/estimates.json`.
        fn write(&self, benchmark: &str, kind: &str, text: &str) -> PathBuf {
            let dir = self.0.join("parse").join(benchmark).join(kind);
            fs::create_dir_all(&dir).unwrap();
            let file = dir.join("estimates.json");
            fs::write(&file, text).unwrap();
            file
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn set_age(file: &Path, seconds_ago: u64) {
        let when = SystemTime::now() - Duration::from_secs(seconds_ago);
        fs::File::options()
            .write(true)
            .open(file)
            .unwrap()
            .set_modified(when)
            .unwrap();
    }

    #[test]
    fn gate_passes_on_no_change() {
        // An unchanged-code comparison: -2.1 % .. +15.9 % around +6.2 %.
        let change = read_change(&estimates(-0.020607, 0.062211, 0.15884)).unwrap();
        assert_eq!(
            change,
            Change {
                mean: 0.062211,
                lower_bound: -0.020607,
                upper_bound: 0.15884,
                confidence_level: 0.95
            }
        );
        assert!(!is_regression(&change));
        assert_eq!(
            report_line("parse/module_5023_lines", &change),
            "bench_gate: parse/module_5023_lines mean=+6.22% lower_bound=-2.06% \
             confidence=95% limit=+20% result=ok"
        );
    }

    #[test]
    fn gate_fails_on_a_clear_regression() {
        let change = read_change(&estimates(0.271, 0.35, 0.44)).unwrap();
        assert!(is_regression(&change));
        assert_eq!(
            report_line("parse/module_5023_lines", &change),
            "bench_gate: parse/module_5023_lines mean=+35.00% lower_bound=+27.10% \
             confidence=95% limit=+20% result=REGRESSION"
        );
    }

    #[test]
    fn gate_judges_the_lower_bound_not_the_mean() {
        let regression = |lower, mean, upper| {
            is_regression(&read_change(&estimates(lower, mean, upper)).unwrap())
        };
        // 30 % slower on average, but the interval reaches down to +12 %:
        // not certain enough.
        assert!(!regression(0.12, 0.30, 0.50));
        // Exactly +20 % is not above the limit; a hair more is.
        assert!(!regression(0.20, 0.30, 0.50));
        assert!(regression(0.2001, 0.30, 0.50));
        // A clear speed-up passes.
        assert!(!regression(-0.45, -0.40, -0.35));
    }

    #[test]
    fn gate_refuses_an_unknown_shape() {
        let refused = |text: &str, expect: &str| {
            let problem = read_change(text).unwrap_err();
            assert!(
                problem.contains(expect),
                "for {text}: {problem:?} does not contain {expect:?}"
            );
        };
        let good = estimates(0.0, 0.1, 0.2);
        assert!(read_change(&good).is_ok());

        refused("", "not JSON");
        refused("criterion 0.9 binary", "not JSON");
        refused(&format!("{good} extra"), "not JSON");
        refused("{}", "`mean.point_estimate` is missing");
        refused(
            r#"{"Mean":{"point_estimate":0.1}}"#,
            "`mean.point_estimate` is missing",
        );
        refused(
            r#"{"mean":{"point_estimate":0.1,"confidence_interval":[0.0,0.2]}}"#,
            "`mean.confidence_interval.lower_bound` is missing",
        );
        refused(
            r#"{"mean":{"point_estimate":"0.1","confidence_interval":{}}}"#,
            "`mean.point_estimate` is not a number",
        );
        // Renamed members, as a later criterion might write them.
        refused(
            &good.replace("lower_bound", "lower"),
            "`mean.confidence_interval.lower_bound` is missing",
        );
        refused(
            &good.replace("confidence_level", "level"),
            "`mean.confidence_interval.confidence_level` is missing",
        );
        // Bounds the wrong way round, a change below -100 %, a level of 95.
        refused(&estimates(0.3, 0.1, 0.2), "do not read as a change");
        refused(&estimates(-1.5, -1.2, 0.2), "do not read as a change");
        refused(&good.replace("0.95", "95"), "not a level between 0 and 1");
        // "1e999" does not fit a number; it must not read as infinity.
        refused(&good.replace("0.04488", "1e999"), "not JSON");
    }

    #[test]
    fn json_reader_checks_the_whole_grammar() {
        let value = parse_json(
            " { \"k\\n\\u00e9\\\"\" : [ 1 , -2.5e-3 , true , false , null , \"x\" , [ ] ] , \
             \"b\" : { } , \"c\" : -2.5e-3 } ",
        )
        .unwrap();
        assert_eq!(
            value,
            Json::Object(vec![
                ("k\n\u{e9}\"".to_owned(), Json::Other),
                ("b".to_owned(), Json::Object(Vec::new())),
                ("c".to_owned(), Json::Number(-0.0025)),
            ])
        );
        for broken in [
            "{",
            "{\"a\"}",
            "{\"a\":1,}",
            "[1 2]",
            "[1,]",
            "\"open",
            "\"open\\",
            "\"\\q\"",
            "\"\\u12\"",
            "\"\\u+123\"",
            "nul",
            "--1",
            "1 1",
        ] {
            assert!(parse_json(broken).is_err(), "{broken:?} was accepted");
        }
        // Deep nesting is refused, not followed down the stack.
        assert!(parse_json(&"[".repeat(10_000)).is_err());
    }

    #[test]
    fn the_single_comparison_is_found_and_judged() {
        let scratch = Scratch::new("single");
        scratch.write("module_5023_lines", "new", "{}");
        scratch.write("module_5023_lines", "base", "{}");
        let change = scratch.write("module_5023_lines", "change", &estimates(-0.02, 0.06, 0.16));
        // A benchmark of another name, and one never compared, do not count.
        scratch.write("other_bench", "change", &estimates(0.5, 0.6, 0.7));
        scratch.write("module_9_lines", "new", "{}");

        assert_eq!(
            find_comparison(&scratch.0).unwrap(),
            ("parse/module_5023_lines".to_owned(), change.clone())
        );
        let (line, regression) = judge(&scratch.0).unwrap();
        assert!(
            line.starts_with("bench_gate: parse/module_5023_lines mean=+6.00% ")
                && line.ends_with("result=ok"),
            "{line}"
        );
        assert!(!regression);

        fs::write(&change, estimates(0.31, 0.4, 0.5)).unwrap();
        let (line, regression) = judge(&scratch.0).unwrap();
        assert!(line.ends_with("result=REGRESSION"), "{line}");
        assert!(regression);

        fs::write(&change, "{\"mean\":{}}").unwrap();
        let problem = judge(&scratch.0).unwrap_err();
        assert!(
            problem.contains("is not the comparison file this tool knows")
                && problem.contains("`mean.point_estimate` is missing")
                && problem.contains("update `read_change`"),
            "{problem}"
        );
    }

    #[test]
    fn no_comparison_and_several_are_refused() {
        let scratch = Scratch::new("count");
        let problem = find_comparison(&scratch.0).unwrap_err();
        assert!(
            problem.contains("no parse benchmark results") && problem.contains("--baseline base"),
            "{problem}"
        );

        // Measured, never compared.
        scratch.write("module_5023_lines", "new", "{}");
        let problem = find_comparison(&scratch.0).unwrap_err();
        assert!(
            problem.contains("no comparison in") && problem.contains("--save-baseline base"),
            "{problem}"
        );

        scratch.write("module_5023_lines", "change", &estimates(0.0, 0.1, 0.2));
        assert!(find_comparison(&scratch.0).is_ok());
        scratch.write("module_6001_lines", "change", &estimates(0.0, 0.1, 0.2));
        let problem = find_comparison(&scratch.0).unwrap_err();
        assert!(
            problem.contains("2 comparisons")
                && problem.contains("(parse/module_5023_lines, parse/module_6001_lines)"),
            "{problem}"
        );
    }

    #[test]
    fn a_comparison_older_than_the_measurement_is_refused() {
        let scratch = Scratch::new("stale");
        let new = scratch.write("module_5023_lines", "new", "{}");
        let change = scratch.write("module_5023_lines", "change", &estimates(0.0, 0.1, 0.2));

        // One run: the comparison is written a moment after the measurement.
        set_age(&new, 60);
        set_age(&change, 59);
        assert!(find_comparison(&scratch.0).is_ok());

        // The measurement was repeated later without a comparison.
        set_age(&change, 600);
        let problem = find_comparison(&scratch.0).unwrap_err();
        assert!(
            problem.contains("older than its latest measurement"),
            "{problem}"
        );
    }

    #[test]
    fn exactly_one_argument_is_the_directory() {
        let args = |list: &[&str]| criterion_dir(list.iter().map(OsString::from));
        assert_eq!(
            args(&["target/criterion"]).unwrap(),
            PathBuf::from("target/criterion")
        );
        assert_eq!(args(&[]).unwrap_err(), USAGE);
        assert_eq!(args(&["a", "b"]).unwrap_err(), USAGE);
        assert_eq!(args(&["--help"]).unwrap_err(), USAGE);
    }
}
