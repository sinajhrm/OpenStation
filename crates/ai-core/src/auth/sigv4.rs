//! AWS Signature Version 4: the signed `Authorization` header of a request
//! to an AWS service (Amazon Bedrock and the other AWS routes of M8 stage
//! 3).
//!
//! Written from AWS's "Create a signed AWS API request" page
//! (<https://docs.aws.amazon.com/IAM/latest/UserGuide/create-signed-request.html>,
//! brief `docs/plan/m8-s3-clouds.md` facts 1 to 7) and checked against the
//! published test suite of `aws-c-auth` (fact 10; the cases are in
//! `tests/fixtures/sigv4/`):
//!
//! 1. the canonical request: method, canonical path, canonical query,
//!    canonical headers (each line ends with a newline, the last too), the
//!    names of the signed headers, the SHA-256 of the body in hex;
//! 2. the string to sign: `AWS4-HMAC-SHA256`, the request time, the
//!    credential scope `YYYYMMDD/region/service/aws4_request` and the SHA-256
//!    of the canonical request, joined by newlines, no newline at the end;
//! 3. the signing key: HMAC-SHA-256 of the date under `"AWS4" + secret`,
//!    then of the region, the service and `aws4_request`;
//! 4. the signature in lowercase hex, and the header
//!    `AWS4-HMAC-SHA256 Credential=…, SignedHeaders=…, Signature=…`.
//!
//! The path of a request is encoded once more for the signature (botocore's
//! `SigV4Auth`, fact 8): a model id `a.b-v1:0` goes on the wire as
//! `a.b-v1%3A0` and is signed as `a.b-v1%253A0`. The caller must therefore
//! put only paths that are already percent-encoded into a signed address:
//! WinHTTP sends `%` unchanged but would escape a raw unsafe character after
//! the signature was made (fact 48).

use crate::crypto;
use crate::http::{HttpRequest, Url};

/// The algorithm's name in the string to sign and the header.
const ALGORITHM: &str = "AWS4-HMAC-SHA256";

/// Headers that are never signed: the hop-by-hop headers AWS's page lists
/// (fact 4) together with botocore's `SIGNED_HEADERS_BLACKLIST` (fact 49).
/// A proxy or the HTTP library may change or drop them on the way.
const UNSIGNED: [&str; 14] = [
    "baggage",
    "connection",
    "expect",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "te",
    "traceparent",
    "tracestate",
    "trailer",
    "transfer-encoding",
    "upgrade",
    "user-agent",
    "x-amzn-trace-id",
];

/// Access keys for AWS.
#[derive(Clone, PartialEq, Eq)]
pub struct AwsCredentials {
    /// The access key id (`AKIA…`, `ASIA…`): not a secret.
    pub access_key_id: String,
    /// The secret access key.
    pub secret_access_key: String,
    /// The session token of temporary credentials.
    pub session_token: Option<String>,
    /// When temporary credentials run out (seconds since 1970).
    pub expires_at: Option<u64>,
}

impl std::fmt::Debug for AwsCredentials {
    /// The access key id only: the secret and the token never reach a log.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AwsCredentials")
            .field("access_key_id", &self.access_key_id)
            .field("secret_access_key", &"••••")
            .field(
                "session_token",
                &self.session_token.as_ref().map(|_| "••••"),
            )
            .field("expires_at", &self.expires_at)
            .finish()
    }
}

/// How a request is signed (the two switches of the test suite's
/// `context.json`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SignOptions {
    /// Add the header `x-amz-content-sha256` (the hash of the body) and
    /// sign it (the suite's `sign_body`).
    pub sign_body_header: bool,
    /// Remove `.` and `..` segments and repeated slashes from the path and
    /// encode it once more (the suite's `normalize`). True for every
    /// service OpenStation calls; false is Amazon S3's rule, where the path
    /// is signed as it is on the wire.
    pub normalize_path: bool,
}

impl Default for SignOptions {
    fn default() -> Self {
        Self {
            sign_body_header: false,
            normalize_path: true,
        }
    }
}

/// What a signature was made from (for tests and for finding out why a
/// service refused one).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signed {
    /// The canonical request (step 1).
    pub canonical_request: String,
    /// The string to sign (step 2).
    pub string_to_sign: String,
    /// The signature, lowercase hex (step 4).
    pub signature: String,
}

/// Sign `req` for `service` in `region` at the time `unix_s`.
///
/// Sets `X-Amz-Date`, `X-Amz-Security-Token` when the credentials have a
/// session token (signed, as botocore and the AWS cURL examples send it:
/// fact 7), `x-amz-content-sha256` when asked, and `Authorization`; any
/// earlier header of these names is replaced. Every other header the
/// request has is signed, apart from the hop-by-hop ones, so custom headers
/// must already be in place.
///
/// # Errors
/// The address cannot be read, or a header holds a line break (it could
/// not be signed as it would be sent).
pub fn sign(
    req: &mut HttpRequest,
    creds: &AwsCredentials,
    region: &str,
    service: &str,
    unix_s: u64,
    o: SignOptions,
) -> Result<Signed, String> {
    let url = Url::parse(&req.url).map_err(|e| e.to_string())?;
    if region.is_empty() || service.is_empty() {
        return Err("an AWS signature needs a region and a service name".to_owned());
    }
    let (date_time, date) = crate::timefmt::amz_date(unix_s);
    let payload_hash = crypto::hex(&crypto::sha256(&req.body));
    req.headers.retain(|(k, _)| {
        !(k.eq_ignore_ascii_case("authorization")
            || k.eq_ignore_ascii_case("x-amz-date")
            || k.eq_ignore_ascii_case("x-amz-security-token")
            || (o.sign_body_header && k.eq_ignore_ascii_case("x-amz-content-sha256")))
    });
    req.headers
        .push(("X-Amz-Date".to_owned(), date_time.clone()));
    if let Some(token) = &creds.session_token {
        req.headers
            .push(("X-Amz-Security-Token".to_owned(), token.clone()));
    }
    if o.sign_body_header {
        req.headers
            .push(("x-amz-content-sha256".to_owned(), payload_hash.clone()));
    }
    if let Some((name, _)) = req
        .headers
        .iter()
        .find(|(k, v)| has_line_break(k) || has_line_break(v))
    {
        return Err(format!(
            "the header {} holds a line break and cannot be signed",
            name.trim()
        ));
    }
    let (canonical_request, signed_headers) =
        canonical_request(&req.method, &url, &req.headers, &payload_hash, o);
    let scope = format!("{date}/{region}/{service}/aws4_request");
    let string_to_sign = format!(
        "{ALGORITHM}\n{date_time}\n{scope}\n{}",
        crypto::hex(&crypto::sha256(canonical_request.as_bytes()))
    );
    let key = signing_key(&creds.secret_access_key, &date, region, service);
    let signature = crypto::hex(&crypto::hmac_sha256(&key, string_to_sign.as_bytes()));
    req.headers.push((
        "Authorization".to_owned(),
        format!(
            "{ALGORITHM} Credential={}/{scope}, SignedHeaders={signed_headers}, Signature={signature}",
            creds.access_key_id
        ),
    ));
    Ok(Signed {
        canonical_request,
        string_to_sign,
        signature,
    })
}

fn has_line_break(s: &str) -> bool {
    s.contains(['\r', '\n'])
}

/// The signing key: the date, region, service and `aws4_request`, each
/// signed under the key before it, starting from `"AWS4" + secret` (fact 5).
fn signing_key(secret: &str, date: &str, region: &str, service: &str) -> [u8; 32] {
    let k_date = crypto::hmac_sha256(format!("AWS4{secret}").as_bytes(), date.as_bytes());
    let k_region = crypto::hmac_sha256(&k_date, region.as_bytes());
    let k_service = crypto::hmac_sha256(&k_region, service.as_bytes());
    crypto::hmac_sha256(&k_service, b"aws4_request")
}

/// The canonical request of a request and the names of its signed headers
/// (`host;x-amz-date`).
///
/// `headers` are the headers as they will be sent: `Authorization` and the
/// hop-by-hop headers are left out, `host` is added from the address when
/// the request does not name one (WinHTTP adds it on the wire).
#[must_use]
pub fn canonical_request(
    method: &str,
    url: &Url,
    headers: &[(String, String)],
    payload_hash: &str,
    o: SignOptions,
) -> (String, String) {
    let (path, query) = url.path.split_once('?').unwrap_or((&url.path, ""));
    let path = path.split_once('#').map_or(path, |(p, _)| p);
    let canonical_path = if o.normalize_path {
        uri_encode(normalize(path).as_bytes(), true)
    } else {
        path.to_owned()
    };
    let canonical_path = if canonical_path.is_empty() {
        "/".to_owned()
    } else {
        canonical_path
    };
    let headers = canonical_headers(url, headers);
    let mut canonical_headers = String::new();
    for (k, v) in &headers {
        canonical_headers.push_str(k);
        canonical_headers.push(':');
        canonical_headers.push_str(v);
        canonical_headers.push('\n');
    }
    let signed = headers
        .iter()
        .map(|(k, _)| k.as_str())
        .collect::<Vec<_>>()
        .join(";");
    (
        format!(
            "{}\n{canonical_path}\n{}\n{canonical_headers}\n{signed}\n{payload_hash}",
            method.to_ascii_uppercase(),
            canonical_query(query.split_once('#').map_or(query, |(q, _)| q))
        ),
        signed,
    )
}

/// The headers to sign: lowercase names in order, values trimmed with runs
/// of spaces made one, the values of a name that comes more than once
/// joined by commas in the order sent (fact 4).
fn canonical_headers(url: &Url, headers: &[(String, String)]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for (k, v) in headers {
        let name = k.trim().to_ascii_lowercase();
        if name == "authorization" || UNSIGNED.contains(&name.as_str()) {
            continue;
        }
        let value = collapse_spaces(v.trim());
        match out.iter_mut().find(|(n, _)| *n == name) {
            Some((_, joined)) => {
                joined.push(',');
                joined.push_str(&value);
            }
            None => out.push((name, value)),
        }
    }
    if !out.iter().any(|(n, _)| n == "host") {
        out.push(("host".to_owned(), host_header(url)));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

/// The `Host` header the request will carry: the port only when it is not
/// the scheme's own (A-c8).
fn host_header(url: &Url) -> String {
    let host = if url.host.contains(':') {
        format!("[{}]", url.host)
    } else {
        url.host.clone()
    };
    let default_port = if url.secure { 443 } else { 80 };
    if url.port == default_port {
        host
    } else {
        format!("{host}:{}", url.port)
    }
}

fn collapse_spaces(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_space = false;
    for c in s.chars() {
        if c == ' ' {
            if !last_space {
                out.push(c);
            }
            last_space = true;
        } else {
            out.push(c);
            last_space = false;
        }
    }
    out
}

/// The path without `.` and `..` segments and without empty segments
/// (repeated slashes); a trailing slash is kept.
fn normalize(path: &str) -> String {
    let mut segments: Vec<&str> = Vec::new();
    for s in path.split('/') {
        match s {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            s => segments.push(s),
        }
    }
    let mut out = format!("/{}", segments.join("/"));
    let trailing = path.ends_with('/') || path.ends_with("/.") || path.ends_with("/..");
    if trailing && !segments.is_empty() {
        out.push('/');
    }
    out
}

/// The canonical query: each name and value decoded, then encoded again,
/// sorted by name (then value) after encoding, joined by `&`; a parameter
/// without `=` has an empty value (fact 3).
fn canonical_query(query: &str) -> String {
    let mut pairs: Vec<(String, String)> = query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (
                uri_encode(&pct_decode_bytes(k), false),
                uri_encode(&pct_decode_bytes(v), false),
            )
        })
        .collect();
    pairs.sort();
    pairs
        .iter()
        .map(|(k, v)| format!("{k}={v}"))
        .collect::<Vec<_>>()
        .join("&")
}

/// The bytes of text with every `%XX` decoded (a `%` without two hex
/// digits stays as it is).
fn pct_decode_bytes(text: &str) -> Vec<u8> {
    let hex = |b: u8| {
        char::from(b)
            .to_digit(16)
            .and_then(|d| u8::try_from(d).ok())
    };
    let mut out = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [first, tail @ ..] = rest {
        if *first == b'%'
            && let [h, l, after @ ..] = tail
            && let (Some(h), Some(l)) = (hex(*h), hex(*l))
        {
            out.push((h << 4) | l);
            rest = after;
        } else {
            out.push(*first);
            rest = tail;
        }
    }
    out
}

/// AWS's `UriEncode`: every byte but the unreserved characters `A`-`Z`,
/// `a`-`z`, `0`-`9`, `-`, `.`, `_`, `~` as `%XX` with uppercase hex digits;
/// a space is `%20`, never `+` (fact 2). `/` stays when `keep_slash` (the
/// path) and is encoded otherwise (the query).
#[must_use]
pub fn uri_encode(bytes: &[u8], keep_slash: bool) -> String {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(bytes.len());
    for &b in bytes {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(char::from(b));
            }
            b'/' if keep_slash => out.push('/'),
            _ => {
                out.push('%');
                out.push(char::from(DIGITS[usize::from(b >> 4)]));
                out.push(char::from(DIGITS[usize::from(b & 0x0f)]));
            }
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn creds() -> AwsCredentials {
        // The test suite's example key (fact 10).
        AwsCredentials {
            access_key_id: "AKIDEXAMPLE".to_owned(),
            secret_access_key: "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY".to_owned(),
            session_token: None,
            expires_at: None,
        }
    }

    fn get(url: &str) -> HttpRequest {
        HttpRequest {
            method: "GET".to_owned(),
            url: url.to_owned(),
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    fn header<'a>(r: &'a HttpRequest, name: &str) -> Vec<&'a str> {
        r.headers
            .iter()
            .filter(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
            .collect()
    }

    #[test]
    fn encoded_path_is_encoded_again() {
        let mut r = HttpRequest::post_json(
            "https://bedrock-runtime.us-east-1.amazonaws.com/model/a.b-v1%3A0/converse-stream",
            &serde_json::json!({}),
        );
        let s = sign(
            &mut r,
            &creds(),
            "us-east-1",
            "bedrock",
            1_440_938_160,
            SignOptions::default(),
        )
        .unwrap();
        let mut lines = s.canonical_request.lines();
        assert_eq!(lines.next(), Some("POST"));
        assert_eq!(lines.next(), Some("/model/a.b-v1%253A0/converse-stream"));
        // The address itself is not touched.
        assert!(r.url.ends_with("/model/a.b-v1%3A0/converse-stream"));
        // A raw character outside the unreserved set is encoded once.
        assert_eq!(uri_encode("/a b:c/".as_bytes(), true), "/a%20b%3Ac/");
        assert_eq!(uri_encode(b"a/b", false), "a%2Fb");
    }

    #[test]
    fn host_with_port_is_signed() {
        let mut r = get("http://127.0.0.1:8123/x");
        assert!(header(&r, "host").is_empty());
        let s = sign(
            &mut r,
            &creds(),
            "us-east-1",
            "service",
            0,
            SignOptions::default(),
        )
        .unwrap();
        assert!(
            s.canonical_request
                .contains("\nhost:127.0.0.1:8123\nx-amz-date:19700101T000000Z\n"),
            "{}",
            s.canonical_request
        );
        // The scheme's own port is left out.
        let mut r = get("https://example.amazonaws.com:443/");
        let s = sign(
            &mut r,
            &creds(),
            "us-east-1",
            "service",
            0,
            SignOptions::default(),
        )
        .unwrap();
        assert!(
            s.canonical_request
                .contains("\nhost:example.amazonaws.com\n")
        );
        let mut r = get("http://[::1]:9000/");
        let s = sign(
            &mut r,
            &creds(),
            "us-east-1",
            "service",
            0,
            SignOptions::default(),
        )
        .unwrap();
        assert!(s.canonical_request.contains("\nhost:[::1]:9000\n"));
        // The host header is computed for the signature, not added to the
        // request (WinHTTP adds its own).
        assert!(header(&r, "host").is_empty());
    }

    #[test]
    fn hop_by_hop_headers_are_not_signed() {
        let mut r = get("https://example.amazonaws.com/");
        for (k, v) in [
            ("User-Agent", "OpenStation"),
            ("Connection", "keep-alive"),
            ("Expect", "100-continue"),
            (
                "traceparent",
                "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01",
            ),
            ("X-Custom", "  kept   and   trimmed "),
        ] {
            r.headers.push((k.to_owned(), v.to_owned()));
        }
        let s = sign(
            &mut r,
            &creds(),
            "us-east-1",
            "service",
            0,
            SignOptions::default(),
        )
        .unwrap();
        let auth = header(&r, "authorization");
        assert_eq!(auth.len(), 1);
        assert!(
            auth[0].contains("SignedHeaders=host;x-amz-date;x-custom,"),
            "{}",
            auth[0]
        );
        assert!(
            s.canonical_request
                .contains("\nx-custom:kept and trimmed\n")
        );
        for name in ["user-agent", "connection", "expect", "traceparent"] {
            assert!(!s.canonical_request.contains(name), "{name} was signed");
        }
    }

    #[test]
    fn signing_again_replaces_the_earlier_signature() {
        let mut r = get("https://example.amazonaws.com/");
        let first = sign(
            &mut r,
            &creds(),
            "us-east-1",
            "service",
            0,
            SignOptions::default(),
        )
        .unwrap();
        let mut c = creds();
        c.session_token = Some("tok".to_owned());
        let second = sign(
            &mut r,
            &c,
            "us-east-1",
            "service",
            60,
            SignOptions::default(),
        )
        .unwrap();
        assert_ne!(first.signature, second.signature);
        assert_eq!(header(&r, "authorization").len(), 1);
        assert_eq!(header(&r, "x-amz-date"), ["19700101T000100Z"]);
        assert_eq!(header(&r, "x-amz-security-token"), ["tok"]);
        // The old Authorization was not signed into the new signature.
        assert!(!second.canonical_request.contains("authorization"));
    }

    #[test]
    fn headers_with_line_breaks_and_unreadable_addresses_are_refused() {
        let mut r = get("https://example.amazonaws.com/");
        r.headers
            .push(("X-Bad".to_owned(), "a\r\nInjected: b".to_owned()));
        let e = sign(
            &mut r,
            &creds(),
            "us-east-1",
            "service",
            0,
            SignOptions::default(),
        )
        .unwrap_err();
        assert!(e.contains("X-Bad") && e.contains("line break"), "{e}");
        let mut r = get("ftp://example.amazonaws.com/");
        assert!(
            sign(
                &mut r,
                &creds(),
                "us-east-1",
                "service",
                0,
                SignOptions::default()
            )
            .is_err()
        );
        let mut r = get("https://example.amazonaws.com/");
        assert!(sign(&mut r, &creds(), "", "service", 0, SignOptions::default()).is_err());
    }

    #[test]
    fn paths_and_queries_are_made_canonical() {
        assert_eq!(normalize("//example//"), "/example/");
        assert_eq!(normalize("/"), "/");
        assert_eq!(normalize(""), "/");
        assert_eq!(normalize("/a/./b/../c"), "/a/c");
        assert_eq!(normalize("/a/b/.."), "/a/");
        assert_eq!(normalize("/a/b/../.."), "/");
        assert_eq!(
            canonical_query("Param-3=Value3&Param=Value2&%E1%88%B4=Value1"),
            "%E1%88%B4=Value1&Param=Value2&Param-3=Value3"
        );
        // No "=": an empty value; a space and "/" encoded; "+" is a plus.
        assert_eq!(canonical_query("b&a=x y/z+"), "a=x%20y%2Fz%2B&b=");
        // Same name: sorted by value.
        assert_eq!(canonical_query("a=2&a=1"), "a=1&a=2");
        assert_eq!(canonical_query(""), "");
        assert_eq!(pct_decode_bytes("%4"), b"%4");
        assert_eq!(pct_decode_bytes("%41%zz"), b"A%zz");
    }

    #[test]
    fn secrets_stay_out_of_debug_text() {
        let mut c = creds();
        c.session_token = Some("TOKEN-VALUE".to_owned());
        let text = format!("{c:?}");
        assert!(text.contains("AKIDEXAMPLE"));
        assert!(
            !text.contains("EXAMPLEKEY") && !text.contains("TOKEN-VALUE"),
            "{text}"
        );
    }
}
