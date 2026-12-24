//! The error model from RAPID text to a run (M4-a1).
//!
//! The unit tests in `exec.rs` build their programs as IR by hand. These
//! go through the frontend (parse, check, lower), so they also prove that
//! `ERR_*` names, `BookErrNo`, `ResetRetryCount`, `ERROR (...)` filters,
//! `RAISE` and `TPWrite \Num` arrive at the engine in the shape it reads.
//!
//! Run: `cargo test -p virtual-controller --test error_model`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use kine::model::RobotModel;
use program_ir::ir::ModuleIr;
use rapid_core::diag::Severity;
use virtual_controller::exec::{ExecOptions, RunReport, execute};

/// Parse, check and lower RAPID text the way a program is built.
fn build(source: &str) -> ModuleIr {
    let parsed = rapid_core::parser::parse_module(source);
    let ast = parsed
        .module
        .unwrap_or_else(|| panic!("does not parse: {:?}", parsed.diagnostics));
    let problems: Vec<_> = rapid_core::check::check_module(&ast)
        .into_iter()
        .filter(|d| d.severity == Severity::Error)
        .collect();
    assert!(problems.is_empty(), "{problems:?}");
    let lowered = rapid_core::lower::lower_module(&ast);
    lowered
        .module
        .unwrap_or_else(|| panic!("does not lower: {:?}", lowered.diagnostics))
}

fn run(source: &str) -> RunReport {
    let robot = RobotModel::irb4600_40_255();
    execute(&build(source), &robot, &ExecOptions::default())
}

fn tp_lines(report: &RunReport) -> Vec<&str> {
    report
        .log
        .iter()
        .filter(|l| l.starts_with("TPWrite"))
        .map(String::as_str)
        .collect()
}

fn handled(report: &RunReport) -> Vec<&str> {
    report
        .log
        .iter()
        .filter(|l| l.starts_with("error ") && l.contains(" handled in "))
        .map(String::as_str)
        .collect()
}

#[track_caller]
fn assert_clean(report: &RunReport) {
    assert!(
        report.error.is_none(),
        "run failed: {:?}\nlog: {:#?}",
        report.error,
        report.log
    );
}

#[test]
fn a_division_by_zero_is_retried_and_a_booked_error_passes_up() {
    let report = run(r#"MODULE ErrModel
  VAR num d := 0;
  VAR num n := 0;
  VAR errnum ERR_MINE := -1;
  PROC main()
    BookErrNo ERR_MINE;
    n := 10 / d;
    TPWrite "n="\Num:=n;
    Risky;
    TPWrite "done";
  ERROR
    IF ERRNO = ERR_DIVZERO THEN
      d := 4;
      RETRY;
    ELSEIF ERRNO = ERR_MINE THEN
      TPWrite "mine "\Num:=ERRNO;
      TRYNEXT;
    ENDIF
    RAISE;
  ENDPROC
  PROC Risky()
    RAISE ERR_MINE;
  ERROR
    RAISE;
  ENDPROC
ENDMODULE
"#);
    assert_clean(&report);
    assert_eq!(
        tp_lines(&report),
        vec!["TPWrite: n=2.5", "TPWrite: mine 20001", "TPWrite: done"]
    );
    assert_eq!(
        handled(&report),
        vec![
            "error ERR_DIVZERO handled in main (t=0.000 s)",
            "error 20001 handled in Risky (t=0.000 s)",
            "error 20001 handled in main (t=0.000 s)",
        ]
    );
}

#[test]
fn a_filter_with_err_names_and_the_retry_limit() {
    // ERROR (ERR_OUTOFBND) does not catch a division by zero; main's
    // ERROR (ERR_DIVZERO, ERR_EXCRTYMAX) does, RETRYs until the limit and
    // then gives up with TRYNEXT.
    let report = run(r#"MODULE Limits
  VAR num tries := 0;
  VAR num zero := 0;
  VAR num x := 0;
  PROC main()
    Divide;
    TPWrite "tries "\Num:=tries;
  ERROR (ERR_DIVZERO, ERR_EXCRTYMAX)
    IF ERRNO = ERR_EXCRTYMAX THEN
      TPWrite "limit";
      TRYNEXT;
    ENDIF
    tries := tries + 1;
    RETRY;
  ENDPROC
  PROC Divide()
    x := 1 / zero;
  ERROR (ERR_OUTOFBND)
    TPWrite "wrong handler";
    TRYNEXT;
  ENDPROC
ENDMODULE
"#);
    assert_clean(&report);
    assert_eq!(
        tp_lines(&report),
        vec!["TPWrite: limit", "TPWrite: tries 5"]
    );
    let lines = handled(&report);
    assert_eq!(lines.len(), 6, "{lines:#?}");
    assert_eq!(lines[5], "error ERR_EXCRTYMAX handled in main (t=0.000 s)");
}

#[test]
fn reset_retry_count_and_the_handler_rules_from_text() {
    let report = run(r#"MODULE Reset
  VAR num tries := 0;
  VAR num zero := 0;
  VAR num x := 0;
  PROC main()
    x := 1 / zero;
    TPWrite "tries "\Num:=tries;
  ERROR
    IF ERRNO = ERR_EXCRTYMAX THEN
      TPWrite "limit";
      TRYNEXT;
    ENDIF
    tries := tries + 1;
    IF tries = 4 THEN
      ResetRetryCount;
    ENDIF
    IF tries < 8 THEN
      RETRY;
    ENDIF
    TRYNEXT;
  ENDPROC
ENDMODULE
"#);
    assert_clean(&report);
    assert_eq!(tp_lines(&report), vec!["TPWrite: tries 8"]);

    // An error inside a handler reaches the system error handler.
    let report = run(r#"MODULE Inside
  VAR num zero := 0;
  VAR num x := 0;
  PROC main()
    RAISE 12;
  ERROR
    x := 1 / zero;
    TRYNEXT;
  ENDPROC
ENDMODULE
"#);
    let err = report.error.expect("the run must stop");
    assert!(
        err.message
            .starts_with("error ERR_DIVZERO (division by zero) inside the error handler of main"),
        "{}",
        err.message
    );
}

/// The message of a TRYNEXT after a failed condition (kept equal to
/// `rapid_sys::TRYNEXT_IN_CONDITION`).
const TRYNEXT_IN_CONDITION: &str = "TRYNEXT after an error in the condition of an IF, WHILE, \
     FOR or TEST statement is not supported yet (the next instruction would run a branch \
     whose condition was never evaluated)";

#[test]
fn trynext_never_takes_a_branch_whose_condition_failed() {
    let programs = [
        // IF: the THEN body must not run.
        r#"MODULE CondIf
  VAR num total := 10;
  VAR num count := 0;
  PROC main()
    IF total / count > 1 THEN
      TPWrite "reject";
    ENDIF
    TPWrite "after";
  ERROR
    TRYNEXT;
  ENDPROC
ENDMODULE
"#,
        // WHILE: the body must not run (before, it looped until the
        // instruction budget ran out).
        r#"MODULE CondWhile
  VAR num a{3} := [1, 2, 3];
  VAR num i := 1;
  PROC main()
    WHILE a{i} <> 0 DO
      i := i + 1;
    ENDWHILE
    TPWrite "after";
  ERROR
    TRYNEXT;
  ENDPROC
ENDMODULE
"#,
        // FOR: a bound that cannot be computed.
        r#"MODULE CondFor
  VAR num zero := 0;
  PROC main()
    FOR k FROM 1 TO 4 DIV zero DO
      TPWrite "body";
    ENDFOR
    TPWrite "after";
  ERROR
    TRYNEXT;
  ENDPROC
ENDMODULE
"#,
        // TEST: a subject that cannot be computed.
        r#"MODULE CondTest
  VAR num zero := 0;
  PROC main()
    TEST 4 DIV zero
    CASE 0:
      TPWrite "case";
    DEFAULT:
      TPWrite "default";
    ENDTEST
    TPWrite "after";
  ERROR
    TRYNEXT;
  ENDPROC
ENDMODULE
"#,
    ];
    for source in programs {
        let report = run(source);
        let err = report.error.as_ref().expect("the run must stop");
        assert_eq!(err.message, TRYNEXT_IN_CONDITION, "{source}");
        assert!(
            tp_lines(&report).is_empty(),
            "{source}: {:?}",
            tp_lines(&report)
        );
        assert_eq!(handled(&report).len(), 1, "{source}");
    }
}

#[test]
fn errnum_and_dionum_data_without_a_value_read_zero() {
    let report = run(r#"MODULE Aliases
  VAR errnum lastErr;
  VAR dionum trig;
  VAR errnum many{3};
  PROC main()
    VAR errnum inRoutine;
    TPWrite "e="\Num:=lastErr;
    IF trig = low THEN
      TPWrite "low";
    ENDIF
    TPWrite "m="\Num:=many{3};
    TPWrite "l="\Num:=inRoutine;
  ENDPROC
ENDMODULE
"#);
    assert_clean(&report);
    assert_eq!(
        tp_lines(&report),
        vec![
            "TPWrite: e=0",
            "TPWrite: low",
            "TPWrite: m=0",
            "TPWrite: l=0"
        ]
    );
}

#[test]
fn assigning_an_absent_optional_parameter_is_err_notpres() {
    let report = run(r#"MODULE Opt
  PROC main()
    p;
    TPWrite "done";
  ENDPROC
  PROC p(\num opt)
    opt := 5;
    IF Present(opt) THEN
      TPWrite "present";
    ENDIF
  ERROR
    IF ERRNO = ERR_NOTPRES THEN
      TPWrite "not present";
      TRYNEXT;
    ENDIF
  ENDPROC
ENDMODULE
"#);
    assert_clean(&report);
    assert_eq!(
        tp_lines(&report),
        vec!["TPWrite: not present", "TPWrite: done"]
    );
}

#[test]
fn a_return_from_a_handler_starts_the_retry_count_again() {
    // Three RETRYs per call, then RETURN; called three times. Without the
    // reset at RETURN the second call would reach ERR_EXCRTYMAX.
    let report = run(r#"MODULE Again
  VAR num k := 0;
  VAR num zero := 0;
  VAR num x := 0;
  PROC main()
    FOR pass FROM 1 TO 3 DO
      k := 0;
      Sub;
    ENDFOR
    TPWrite "end";
  ENDPROC
  PROC Sub()
    x := 1 / zero;
  ERROR
    k := k + 1;
    IF k < 4 THEN
      RETRY;
    ENDIF
    RETURN;
  ENDPROC
ENDMODULE
"#);
    assert_clean(&report);
    assert_eq!(tp_lines(&report), vec!["TPWrite: end"]);
    let lines = handled(&report);
    assert_eq!(lines.len(), 12, "{lines:#?}");
    assert!(
        lines.iter().all(|l| l.starts_with("error ERR_DIVZERO ")),
        "{lines:#?}"
    );
}
