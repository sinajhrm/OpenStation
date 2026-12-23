//! JSON-RPC 2.0 messages (one object each; batches are not part of the
//! MCP specs since 2025-06-18 and are refused).

use crate::code;
use serde_json::{Map, Value, json};

/// One message received.
#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    /// A request: it gets a response with the same id.
    Request {
        /// Its id (a string or a number, never null).
        id: Value,
        /// The method.
        method: String,
        /// Its parameters (`null` when none).
        params: Value,
    },
    /// A notification: no response.
    Notification {
        /// The method.
        method: String,
        /// Its parameters.
        params: Value,
    },
    /// The answer to a request this side sent.
    Response {
        /// The id of that request.
        id: Value,
        /// Its result, or its error object.
        outcome: Result<Value, Value>,
    },
}

/// Read one message from its text.
///
/// # Errors
/// The error response to send back: not JSON, or not a JSON-RPC message.
pub fn parse(text: &str) -> Result<Incoming, Value> {
    let v: Value = serde_json::from_str(text).map_err(|e| {
        error(
            &Value::Null,
            code::PARSE,
            &format!("the message is not JSON: {e}"),
            None,
        )
    })?;
    from_value(v)
}

/// Read one message.
///
/// # Errors
/// The error response to send back when it is not a JSON-RPC message.
pub fn from_value(v: Value) -> Result<Incoming, Value> {
    let invalid = |why: &str| error(&Value::Null, code::INVALID_REQUEST, why, None);
    let Value::Object(mut m) = v else {
        return Err(invalid(
            "a message is one JSON object (batches are not supported)",
        ));
    };
    if m.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(invalid("jsonrpc must be \"2.0\""));
    }
    let id = m.remove("id");
    if let Some(method) = m.get("method").and_then(Value::as_str).map(str::to_owned) {
        let params = m.remove("params").unwrap_or(Value::Null);
        return match id {
            None => Ok(Incoming::Notification { method, params }),
            Some(id) if id.is_string() || id.is_number() => {
                Ok(Incoming::Request { id, method, params })
            }
            Some(_) => Err(invalid("a request id is a string or a number")),
        };
    }
    let Some(id) = id else {
        return Err(invalid("a message has a method or an id"));
    };
    if let Some(r) = m.remove("result") {
        Ok(Incoming::Response { id, outcome: Ok(r) })
    } else if let Some(e) = m.remove("error") {
        Ok(Incoming::Response {
            id,
            outcome: Err(e),
        })
    } else {
        Err(invalid("a response has a result or an error"))
    }
}

/// A result response.
#[must_use]
pub fn result(id: &Value, result: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "result": result})
}

/// An error response.
#[must_use]
pub fn error(id: &Value, code: i64, message: &str, data: Option<Value>) -> Value {
    let mut e = Map::new();
    e.insert("code".to_owned(), json!(code));
    e.insert("message".to_owned(), json!(message));
    if let Some(d) = data {
        e.insert("data".to_owned(), d);
    }
    json!({"jsonrpc": "2.0", "id": id, "error": Value::Object(e)})
}

/// A request this side sends.
#[must_use]
pub fn request(id: &Value, method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})
}

/// A notification this side sends.
#[must_use]
pub fn notification(method: &str, params: Value) -> Value {
    json!({"jsonrpc": "2.0", "method": method, "params": params})
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn requests_notifications_responses_and_bad_messages() {
        let r = parse(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#).unwrap();
        assert!(
            matches!(r, Incoming::Request { ref method, ref params, .. } if method == "tools/list" && params.is_null())
        );
        let n = parse(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#).unwrap();
        assert!(matches!(n, Incoming::Notification { .. }));
        let ok = parse(r#"{"jsonrpc":"2.0","id":"a","result":{"action":"accept"}}"#).unwrap();
        assert!(matches!(ok, Incoming::Response { outcome: Ok(_), .. }));
        let e = parse(r#"{"jsonrpc":"2.0","id":"a","error":{"code":-1,"message":"x"}}"#).unwrap();
        assert!(matches!(
            e,
            Incoming::Response {
                outcome: Err(_),
                ..
            }
        ));
        for bad in [
            "nope",
            "[1,2]",
            r#"{"id":1,"method":"x"}"#,
            r#"{"jsonrpc":"2.0","id":null,"method":"x"}"#,
            r#"{"jsonrpc":"2.0"}"#,
        ] {
            let err = parse(bad).unwrap_err();
            let c = err["error"]["code"].as_i64().unwrap();
            assert!(c == code::PARSE || c == code::INVALID_REQUEST, "{bad}");
        }
        let resp = error(&json!(3), -32601, "no", Some(json!({"x": 1})));
        assert_eq!(resp["error"]["data"]["x"], 1);
        assert_eq!(result(&json!(3), json!({}))["id"], 3);
    }
}
