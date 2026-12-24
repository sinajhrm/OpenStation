//! AWS Signature Version 4 against the published test suite of
//! `aws-c-auth` (`tests/aws-signing-test-suite/v4`, Apache-2.0; the cases,
//! their source and licence are in `fixtures/sigv4/`).
//!
//! Each case is a request (`request.txt`), how to sign it (`context.json`)
//! and what the signer must make of it: the canonical request, the string
//! to sign, the signature and the signed request's `Authorization` header.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use ai_core::auth::sigv4::{AwsCredentials, SignOptions, sign};
use ai_core::http::HttpRequest;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// The 16 cases copied (brief M8-3b-2). `get-header-value-multiline` is not
/// among them: it tests folded header lines, which OpenStation never sends.
const CASES: [&str; 16] = [
    "get-vanilla",
    "get-vanilla-query",
    "get-vanilla-query-order-encoded",
    "get-vanilla-empty-query-key",
    "get-vanilla-query-unreserved",
    "get-unreserved",
    "get-utf8",
    "get-space-normalized",
    "get-slashes-normalized",
    "get-slashes-unnormalized",
    "get-header-value-trim",
    "get-header-key-duplicate",
    "get-vanilla-with-session-token",
    "post-vanilla",
    "post-sts-header-before",
    "post-x-www-form-urlencoded",
];

fn folder(case: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("sigv4")
        .join(case)
}

fn read(case: &str, file: &str) -> String {
    let path = folder(case).join(file);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
}

/// `request.txt`: the request line (the path may hold spaces), `Name:value`
/// header lines (no space after the colon unless the value has one), an
/// empty line, the body.
fn parse_request(text: &str) -> HttpRequest {
    let (head, body) = text.split_once("\n\n").unwrap_or((text, ""));
    let mut lines = head.lines();
    let line = lines.next().unwrap();
    let (method, rest) = line.split_once(' ').unwrap();
    let path = rest.strip_suffix(" HTTP/1.1").unwrap();
    let headers: Vec<(String, String)> = lines
        .map(|l| {
            let (k, v) = l.split_once(':').unwrap();
            (k.to_owned(), v.to_owned())
        })
        .collect();
    let host = headers
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("host"))
        .map(|(_, v)| v.trim().to_owned())
        .unwrap();
    HttpRequest {
        method: method.to_owned(),
        url: format!("https://{host}{path}"),
        headers,
        body: body.as_bytes().to_vec(),
        ..HttpRequest::default()
    }
}

struct Context {
    creds: AwsCredentials,
    region: String,
    service: String,
    unix_s: u64,
    options: SignOptions,
}

fn parse_context(text: &str) -> Context {
    let v: Value = serde_json::from_str(text).unwrap();
    let s = |v: &Value| v.as_str().unwrap().to_owned();
    let c = &v["credentials"];
    assert_ne!(
        v.get("omit_session_token").and_then(Value::as_bool),
        Some(true),
        "OpenStation signs the session token: no case that leaves it out is copied"
    );
    Context {
        creds: AwsCredentials {
            access_key_id: s(&c["access_key_id"]),
            secret_access_key: s(&c["secret_access_key"]),
            session_token: c.get("token").map(s),
            expires_at: None,
        },
        region: s(&v["region"]),
        service: s(&v["service"]),
        unix_s: ai_core::timefmt::parse_rfc3339(v["timestamp"].as_str().unwrap()).unwrap(),
        options: SignOptions {
            sign_body_header: v["sign_body"].as_bool().unwrap(),
            normalize_path: v["normalize"].as_bool().unwrap(),
        },
    }
}

/// The `Authorization` line of `header-signed-request.txt`.
fn expected_authorization(case: &str) -> String {
    read(case, "header-signed-request.txt")
        .lines()
        .find_map(|l| l.strip_prefix("Authorization:"))
        .unwrap()
        .to_owned()
}

#[test]
fn sigv4_official_vectors() {
    let mut checked = 0;
    for case in CASES {
        let mut req = parse_request(&read(case, "request.txt"));
        let cx = parse_context(&read(case, "context.json"));
        let signed = sign(
            &mut req,
            &cx.creds,
            &cx.region,
            &cx.service,
            cx.unix_s,
            cx.options,
        )
        .unwrap_or_else(|e| panic!("{case}: {e}"));
        assert_eq!(
            signed.canonical_request,
            read(case, "header-canonical-request.txt"),
            "{case}: canonical request"
        );
        assert_eq!(
            signed.string_to_sign,
            read(case, "header-string-to-sign.txt"),
            "{case}: string to sign"
        );
        assert_eq!(
            signed.signature,
            read(case, "header-signature.txt"),
            "{case}: signature"
        );
        let auth: Vec<&str> = req
            .headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case("authorization"))
            .map(|(_, v)| v.as_str())
            .collect();
        assert_eq!(
            auth,
            [expected_authorization(case)],
            "{case}: Authorization"
        );
        let has = |name: &str| {
            req.headers
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case(name))
        };
        assert!(has("x-amz-date"), "{case}");
        assert_eq!(
            has("x-amz-security-token"),
            cx.creds.session_token.is_some(),
            "{case}"
        );
        assert_eq!(
            has("x-amz-content-sha256"),
            cx.options.sign_body_header,
            "{case}"
        );
        checked += 1;
    }
    assert_eq!(checked, CASES.len());
}

#[test]
fn the_fixtures_are_the_copied_cases() {
    // Every case folder holds the files the harness reads, and no other
    // case folder is there unnoticed.
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("sigv4");
    let mut found: Vec<String> = std::fs::read_dir(&root)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    found.sort();
    let mut want: Vec<String> = CASES.iter().map(|c| (*c).to_owned()).collect();
    want.sort();
    assert_eq!(found, want);
    assert!(root.join("README.md").is_file());
}
