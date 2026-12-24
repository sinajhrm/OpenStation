//! The one place a sign-in request is built: a token endpoint, a server's
//! published settings, a device code, ending a sign-in, a server's keys,
//! a model list.
//!
//! Everything in `oauth/` that talks to a sign-in server gets its
//! [`HttpRequest`] from [`request`] (directly, or through [`get`], [`form`]
//! or [`json`]). So there is exactly one line where the network guard can
//! mark a request as part of a sign-in, and one place to look for what a
//! sign-in sends. A test below reads the sources of this folder and fails
//! when another file builds a request of its own.

use crate::http::HttpRequest;
use serde_json::Value;

/// A request of a sign-in: `method` to `url`, with no header and no body
/// yet. It carries [`netguard::Purpose::SignIn`], so every transport asks
/// the network guard about a sign-in (allowed only while the assistant is
/// on).
#[must_use]
pub fn request(method: &str, url: &str) -> HttpRequest {
    HttpRequest {
        method: method.to_owned(),
        url: url.to_owned(),
        headers: Vec::new(),
        body: Vec::new(),
        purpose: netguard::Purpose::SignIn,
        // The transport's default wait.
        timeout_ms: None,
    }
}

/// A `GET` that asks for JSON (a server's settings, its keys, a list).
#[must_use]
pub fn get(url: &str) -> HttpRequest {
    request("GET", url).header("Accept", "application/json")
}

/// A form `POST` that asks for JSON: how a token, device or revocation
/// endpoint is asked. The body and its content type are those of
/// [`HttpRequest::post_form`].
#[must_use]
pub fn form(url: &str, pairs: &[(&str, &str)]) -> HttpRequest {
    let posted = HttpRequest::post_form(url, pairs);
    HttpRequest {
        headers: posted.headers,
        body: posted.body,
        ..request("POST", url)
    }
    .header("Accept", "application/json")
}

/// A JSON `POST` that asks for JSON (an exchange that takes JSON, not a
/// form). The body and its content type are those of
/// [`HttpRequest::post_json`].
#[must_use]
pub fn json(url: &str, body: &Value) -> HttpRequest {
    let posted = HttpRequest::post_json(url, body);
    HttpRequest {
        headers: posted.headers,
        body: posted.body,
        ..request("POST", url)
    }
    .header("Accept", "application/json")
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    /// What a file of `oauth/` other than this one must not hold: a
    /// request written out field by field, or one of `HttpRequest`'s own
    /// constructors. (A function there that returns an `HttpRequest` trips
    /// the first one too: it belongs in this file.)
    const FORBIDDEN: [&str; 3] = ["HttpRequest {", "post_json(", "post_form("];

    /// The forbidden texts found in a source.
    fn offences(source: &str) -> Vec<&'static str> {
        FORBIDDEN
            .into_iter()
            .filter(|text| source.contains(text))
            .collect()
    }

    #[test]
    fn oauth_builds_requests_only_through_request_rs() {
        let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/oauth");
        let mut read = Vec::new();
        for entry in std::fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().is_none_or(|ext| ext != "rs") {
                continue;
            }
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if name != "request.rs" {
                let source = std::fs::read_to_string(&path).unwrap();
                assert_eq!(
                    offences(&source),
                    Vec::<&str>::new(),
                    "oauth/{name} builds a request itself: use oauth::request"
                );
            }
            read.push(name);
        }
        // The scan looked at the folder it means to: the files of this
        // package are all there, this one included.
        for name in [
            "browser.rs",
            "cache.rs",
            "discovery.rs",
            "flow.rs",
            "http1.rs",
            "jwt.rs",
            "loopback.rs",
            "mock.rs",
            "mod.rs",
            "pkce.rs",
            "profiles.rs",
            "random.rs",
            "request.rs",
            "rsa.rs",
            "store.rs",
            "token.rs",
        ] {
            assert!(read.iter().any(|n| n == name), "{name} was not scanned");
        }
        // The scan can fail: each forbidden form is found, in a source of
        // several lines where it sits deep inside real code, and in
        // one-line samples.
        let sample = "use crate::http::HttpRequest;\n\
                      \n\
                      /// Asks for a token.\n\
                      pub fn ask(url: &str) -> HttpRequest {\n\
                      \x20   let pairs = [(\"grant_type\", \"refresh_token\")];\n\
                      \x20   if url.is_empty() {\n\
                      \x20       return HttpRequest::post_form(url, &pairs);\n\
                      \x20   }\n\
                      \x20   let r = HttpRequest::post_json(url, &serde_json::json!({}));\n\
                      \x20   HttpRequest { headers: Vec::new(), ..r }\n\
                      }\n";
        assert_eq!(offences(sample), FORBIDDEN);
        assert_eq!(offences(sample.lines().next().unwrap()), [""; 0]);
        assert_eq!(
            offences("let r = HttpRequest { method, url, headers, body };"),
            ["HttpRequest {"]
        );
        assert_eq!(
            offences("HttpRequest::post_json(url, &body)"),
            ["post_json("]
        );
        assert_eq!(offences("let r = request::form(url, &pairs);"), [""; 0]);
    }

    #[test]
    fn requests_ask_for_json_and_carry_what_the_constructors_write() {
        let r = request("DELETE", "https://auth.example/x");
        assert_eq!(r.method, "DELETE");
        assert_eq!(r.url, "https://auth.example/x");
        assert!(r.headers.is_empty() && r.body.is_empty());

        let accept = ("Accept".to_owned(), "application/json".to_owned());

        let r = get("https://auth.example/.well-known/openid-configuration");
        assert_eq!(r.method, "GET");
        assert_eq!(r.headers, std::slice::from_ref(&accept));
        assert!(r.body.is_empty());

        // A form: exactly `post_form`'s content type and body, then the
        // Accept header.
        let pairs = [("grant_type", "refresh_token"), ("refresh_token", "a b/c")];
        let posted = HttpRequest::post_form("https://auth.example/token", &pairs);
        let r = form("https://auth.example/token", &pairs);
        assert_eq!(r.method, "POST");
        assert_eq!(r.url, "https://auth.example/token");
        assert_eq!(r.body, posted.body);
        assert_eq!(r.body, b"grant_type=refresh_token&refresh_token=a+b%2Fc");
        let mut headers = posted.headers;
        headers.push(accept.clone());
        assert_eq!(r.headers, headers);

        // JSON: exactly `post_json`'s content type and body, then Accept.
        let body = serde_json::json!({"code": "c", "code_challenge_method": "S256"});
        let posted = HttpRequest::post_json("https://keys.example/keys", &body);
        let r = json("https://keys.example/keys", &body);
        assert_eq!(r.method, "POST");
        assert_eq!(r.body, posted.body);
        let mut headers = posted.headers;
        headers.push(accept);
        assert_eq!(r.headers, headers);

        // Every one is a sign-in for the network guard, also when its body
        // came from a provider-call constructor.
        assert_eq!(posted.purpose, netguard::Purpose::AiProvider);
        for r in [
            request("GET", "https://auth.example/x"),
            get("https://auth.example/keys"),
            form("https://auth.example/token", &pairs),
            json("https://keys.example/keys", &body),
        ] {
            assert_eq!(r.purpose, netguard::Purpose::SignIn, "{}", r.url);
        }
    }
}
