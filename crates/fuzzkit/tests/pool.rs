//! The process pool against a real worker: `fuzzkit-selftest`.
//!
//! Every pool here is dropped (or shut down) at the end of its test, which
//! closes, kills if needed, and waits for every worker it started; the tests
//! check `live_workers()` to show no worker is left running.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use fuzzkit::pool::{Pool, Verdict};

fn selftest() -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_fuzzkit-selftest"));
    c.stderr(Stdio::null());
    c
}

fn pool(jobs: usize, timeout: Duration) -> Pool {
    Pool::new(selftest, jobs, timeout)
}

#[test]
fn pool_passes_ok_answers() {
    let mut p = pool(2, Duration::from_secs(20));
    assert_eq!(p.jobs(), 2);
    assert_eq!(p.run(b"ok", 0).unwrap(), Verdict::Clean);
    assert_eq!(p.run(b"new", 0).unwrap(), Verdict::Novel);
    assert_eq!(
        p.run(b"", 0).unwrap(),
        Verdict::Clean,
        "the empty input is a request too"
    );
    let batch: Vec<(Vec<u8>, u8)> = vec![
        (b"o1".to_vec(), 0),
        (b"n2".to_vec(), 1),
        (b"o3".to_vec(), 2),
        (b"n4".to_vec(), 0),
        (b"o5".to_vec(), 0),
    ];
    let verdicts = p.run_batch(&batch).unwrap();
    assert_eq!(
        verdicts,
        [
            Verdict::Clean,
            Verdict::Novel,
            Verdict::Clean,
            Verdict::Novel,
            Verdict::Clean
        ],
        "verdicts in the order of the batch"
    );
    // Clean answers keep the workers: two started, none restarted.
    assert_eq!(p.starts(), 2);
    assert_eq!(p.live_workers(), 2);
    p.shutdown();
    assert_eq!(p.live_workers(), 0);
}

#[test]
fn pool_reports_a_failure_record() {
    let mut p = pool(1, Duration::from_secs(20));
    assert_eq!(
        p.run(b"fI3: span 4..2 is out of order", 0).unwrap(),
        Verdict::Failed("I3: span 4..2 is out of order".to_owned())
    );
    // The tag travels with the input.
    assert_eq!(
        p.run(b"t", 42).unwrap(),
        Verdict::Failed("tag=42".to_owned())
    );
    // A failing worker is replaced: three starts for the three inputs.
    assert_eq!(p.run(b"o", 0).unwrap(), Verdict::Clean);
    assert_eq!(p.starts(), 3);
}

#[test]
fn pool_reports_a_panicking_child_as_failed_or_died() {
    let mut p = pool(1, Duration::from_secs(20));
    match p.run(b"p", 0).unwrap() {
        // `serve` catches the panic and sends it as a failure record.
        Verdict::Failed(record) => {
            assert_eq!(record, "panic: selftest panic on request");
        }
        // A worker whose panic is not caught ends instead; that is reported too.
        Verdict::Died(how) => assert!(!how.is_empty()),
        other => panic!("a panicking worker gave {other:?}"),
    }
    assert_eq!(
        p.run(b"o", 0).unwrap(),
        Verdict::Clean,
        "a fresh worker serves the next input"
    );
}

#[test]
fn pool_reports_an_exiting_child_as_died_and_restarts_it() {
    let mut p = pool(1, Duration::from_secs(20));
    assert_eq!(p.run(b"o", 0).unwrap(), Verdict::Clean);
    match p.run(b"x", 0).unwrap() {
        Verdict::Died(how) => assert!(how.contains("101"), "the exit code is reported: {how}"),
        other => panic!("an exiting worker gave {other:?}"),
    }
    assert_eq!(p.live_workers(), 0, "the dead worker was reaped");
    assert_eq!(p.run(b"o", 0).unwrap(), Verdict::Clean);
    assert_eq!(p.starts(), 2, "one restart after the exit");
}

#[test]
fn pool_kills_a_sleeping_child_as_a_hang() {
    let mut p = pool(2, Duration::from_millis(500));
    let started = Instant::now();
    let verdicts = p.run_batch(&[(&b"s"[..], 0), (&b"o"[..], 0)]).unwrap();
    let waited = started.elapsed();
    assert_eq!(verdicts, [Verdict::Hang, Verdict::Clean]);
    // The sleeper sleeps 60 s; the pool gave up after its time-out.
    assert!(waited < Duration::from_secs(15), "waited {waited:?}");
    assert_eq!(
        p.live_workers(),
        1,
        "the hung worker was killed, the other kept"
    );
    // Its slot gets a fresh worker.
    assert_eq!(p.run_batch(&[(&b"o"[..], 0)]).unwrap(), [Verdict::Clean]);
    assert_eq!(p.starts(), 3);
}

#[test]
fn pool_times_out_a_worker_that_never_reads_its_input() {
    // The worker sleeps before it reads; 1 MiB is far more than any pipe
    // buffer, so a blocking write in the pool would never return.
    let mut p = Pool::new(
        || {
            let mut c = selftest();
            c.arg("--stall");
            c
        },
        1,
        Duration::from_millis(500),
    );
    let big = vec![b'o'; 1 << 20];
    let started = Instant::now();
    assert_eq!(p.run(&big, 0).unwrap(), Verdict::Hang);
    let waited = started.elapsed();
    assert!(waited < Duration::from_secs(15), "waited {waited:?}");
    assert_eq!(p.live_workers(), 0, "the stalled worker was killed");
    // The same in a batch, beside a worker that answers.
    let mut p = Pool::new(
        {
            let mut n = 0_usize;
            move || {
                n += 1;
                let mut c = selftest();
                if n == 1 {
                    c.arg("--stall");
                }
                c
            }
        },
        2,
        Duration::from_millis(500),
    );
    let started = Instant::now();
    let verdicts = p.run_batch(&[(&big[..], 0), (&big[..], 0)]).unwrap();
    assert_eq!(verdicts, [Verdict::Hang, Verdict::Clean]);
    assert!(started.elapsed() < Duration::from_secs(15));
    assert_eq!(p.live_workers(), 1, "the answering worker was kept");
}

#[test]
fn pool_refuses_an_input_longer_than_a_frame_without_touching_workers() {
    let mut p = pool(2, Duration::from_secs(20));
    assert_eq!(p.run(b"o", 0).unwrap(), Verdict::Clean);
    let too_long = vec![0_u8; fuzzkit::pool::MAX_FRAME + 1];
    let err = p.run(&too_long, 0).unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput, "{err}");
    // In a batch the long input is found before anything is sent.
    let err = p
        .run_batch(&[(&b"o"[..], 0), (&too_long[..], 0)])
        .unwrap_err();
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput, "{err}");
    // The healthy worker was neither reported dead nor stopped.
    assert_eq!(p.live_workers(), 1);
    assert_eq!(p.starts(), 1);
    assert_eq!(p.run(b"o", 0).unwrap(), Verdict::Clean);
}

#[test]
fn pool_reports_a_worker_that_cannot_start() {
    let mut p = Pool::new(
        || Command::new("fuzzkit-no-such-program-for-the-pool-test"),
        1,
        Duration::from_secs(5),
    );
    let err = p.run(b"o", 0).unwrap_err();
    let text = err.to_string();
    assert!(
        text.starts_with(
            "cannot start the fuzz worker 'fuzzkit-no-such-program-for-the-pool-test'"
        ),
        "{text}"
    );
    assert_eq!(p.starts(), 0);
}
