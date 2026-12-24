//! A sign-in kept in the computer's credential store: values longer than
//! one entry may hold, and the [`Record`] of a provider's sign-in.
//!
//! - Windows' Credential Manager keeps at most 2560 bytes in one
//!   credential (`CRED_MAX_CREDENTIAL_BLOB_SIZE`, 5*512; Microsoft's
//!   `CREDENTIALW` page), and the tokens of a sign-in are longer. A value of
//!   up to [`PART_MAX`] bytes is kept as it is; a longer one is cut into
//!   parts of [`PART_MAX`] bytes: the first entry holds
//!   `osparts:<N>:<part 0>`, the entries `<name>.p1` to `<name>.p<N-1>` the
//!   rest ([`put_long`], [`get_long`], [`delete_long`]). The part names
//!   hold no `#`, which the planned macOS store refuses in a name.
//! - A [`Record`] is kept as JSON written in base64url (RFC 4648 §5), under
//!   `OpenStation/ai/<provider id>/oauth` ([`record_name`]). So what reaches
//!   the store is printable ASCII without a space, a line break or a `:`,
//!   which every planned store accepts (Credential Manager; the macOS
//!   store's printable-ASCII values; the Linux store refuses line breaks),
//!   and a cut never falls inside a character.
//!
//! - Every read here asks the store itself ([`SecretStore::get_fresh`]),
//!   never a memory of an earlier answer (the stores of macOS and Linux
//!   remember what they read, [`crate::secrets::Cached`]): another
//!   OpenStation program may have renewed or ended the sign-in meanwhile,
//!   and with refresh-token rotation a renewal with the remembered record
//!   fails (docs/decisions.md, package REL-c3b).
//!
//! Nothing here writes a token anywhere but into the store, and no error
//! text holds what was kept.

use super::OAuthError;
use super::flow::Record;
use super::token::TokenSet;
use crate::crypto::{b64url_decode, b64url_encode};
use crate::secrets::{SecretStore, key_name};
use serde_json::{Value, json};

/// The longest value kept in one entry, and the size of each part of a
/// longer one (bytes). Under the 2560 bytes Credential Manager takes, with
/// room for the `osparts:<N>:` in front of the first part.
pub const PART_MAX: usize = 2000;

/// The most parts a value is cut into (so at most 128 000 bytes).
pub const MOST_PARTS: usize = 64;

/// How the first entry of a value kept in parts begins.
const PARTS: &str = "osparts:";

/// The name of the `k`-th part (from 1) of the value kept under `name`.
#[must_use]
pub fn part_name(name: &str, k: usize) -> String {
    format!("{name}.p{k}")
}

/// The name a provider's [`Record`] is kept under:
/// `OpenStation/ai/<provider id>/oauth`.
#[must_use]
pub fn record_name(provider_id: &str) -> String {
    format!("{}/oauth", key_name(provider_id))
}

fn store_error(e: String) -> OAuthError {
    OAuthError::Store(e)
}

/// `text` cut into pieces of at most `max` bytes, each ending on a
/// character's boundary.
fn cut(text: &str, max: usize) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let mut end = rest.len().min(max);
        while !rest.is_char_boundary(end) {
            end -= 1;
        }
        // A character longer than `max` bytes cannot happen with max >= 4;
        // take it whole rather than loop.
        if end == 0 {
            end = rest.chars().next().map_or(rest.len(), char::len_utf8);
        }
        parts.push(&rest[..end]);
        rest = &rest[end..];
    }
    parts
}

/// The number of parts a first entry names, and its own part.
fn header(first: &str) -> Option<Result<(usize, &str), String>> {
    let rest = first.strip_prefix(PARTS)?;
    let parsed = rest
        .split_once(':')
        .and_then(|(n, part)| Some((n.parse::<usize>().ok()?, part)))
        .filter(|(n, _)| (1..=MOST_PARTS).contains(n));
    Some(parsed.ok_or_else(|| "a kept value in parts has a damaged first entry".to_owned()))
}

/// Keep `value` under `name`, in parts when it is longer than
/// [`PART_MAX`]. The parts are written before the first entry, so a reader
/// never finds a first entry whose parts are not there yet; parts of an
/// earlier, longer value are deleted after it.
///
/// # Errors
/// [`OAuthError::Store`] when the store cannot be written, or the value
/// would need more than [`MOST_PARTS`] parts.
pub fn put_long(store: &dyn SecretStore, name: &str, value: &str) -> Result<(), OAuthError> {
    let before = parts_named(store, name);
    let kept = if value.len() <= PART_MAX && !value.starts_with(PARTS) {
        store.set(name, value).map_err(store_error)?;
        1
    } else {
        let parts = cut(value, PART_MAX);
        if parts.len() > MOST_PARTS {
            return Err(OAuthError::Store(format!(
                "the value is longer than {} bytes",
                PART_MAX * MOST_PARTS
            )));
        }
        for (k, part) in parts.iter().enumerate().skip(1) {
            store.set(&part_name(name, k), part).map_err(store_error)?;
        }
        let first = format!("{PARTS}{}:{}", parts.len(), parts.first().unwrap_or(&""));
        store.set(name, &first).map_err(store_error)?;
        parts.len()
    };
    for k in kept..before {
        store.delete(&part_name(name, k)).map_err(store_error)?;
    }
    Ok(())
}

/// How many entries the value kept under `name` takes now (1 when it is
/// not in parts or not there; a damaged first entry counts as the most).
fn parts_named(store: &dyn SecretStore, name: &str) -> usize {
    match store.get_fresh(name) {
        Ok(Some(first)) => match header(&first) {
            Some(Ok((n, _))) => n,
            Some(Err(_)) => MOST_PARTS,
            None => 1,
        },
        _ => 1,
    }
}

/// The value kept under `name`, put together from its parts; `None` when
/// nothing is kept.
///
/// # Errors
/// [`OAuthError::Store`] when the store cannot be read, the first entry is
/// damaged, or a part is missing.
pub fn get_long(store: &dyn SecretStore, name: &str) -> Result<Option<String>, OAuthError> {
    let Some(first) = store.get_fresh(name).map_err(store_error)? else {
        return Ok(None);
    };
    let Some(parsed) = header(&first) else {
        return Ok(Some(first));
    };
    let (n, part0) = parsed.map_err(store_error)?;
    let mut value = String::with_capacity(n * PART_MAX);
    value.push_str(part0);
    for k in 1..n {
        let part = store
            .get_fresh(&part_name(name, k))
            .map_err(store_error)?
            .ok_or_else(|| {
                OAuthError::Store(format!(
                    "part {} of {n} of a kept value is missing (sign in again)",
                    k + 1
                ))
            })?;
        value.push_str(&part);
    }
    Ok(Some(value))
}

/// Delete the value kept under `name` and every part of it: the parts its
/// first entry names, then any further `.p<k>` while there is one (left by
/// an earlier, longer value), up to [`MOST_PARTS`].
///
/// # Errors
/// [`OAuthError::Store`] when the store cannot be read or written.
pub fn delete_long(store: &dyn SecretStore, name: &str) -> Result<(), OAuthError> {
    let named = parts_named(store, name);
    store.delete(name).map_err(store_error)?;
    for k in 1..MOST_PARTS {
        let name_k = part_name(name, k);
        if k >= named && store.get_fresh(&name_k).map_err(store_error)?.is_none() {
            break;
        }
        store.delete(&name_k).map_err(store_error)?;
    }
    Ok(())
}

fn tokens_to_json(t: &TokenSet) -> Value {
    json!({
        "access_token": t.access_token,
        "token_type": t.token_type,
        "saved_at": t.saved_at,
        "expires_at": t.expires_at,
        "refresh_token": t.refresh_token,
        "id_token": t.id_token,
        "scope": t.scope,
        "earliest_refresh_at": t.earliest_refresh_at,
    })
}

fn text(v: &Value, name: &str) -> Option<String> {
    v.get(name).and_then(Value::as_str).map(str::to_owned)
}

fn tokens_from_json(v: &Value) -> Option<TokenSet> {
    Some(TokenSet {
        access_token: text(v, "access_token").filter(|t| !t.is_empty())?,
        token_type: text(v, "token_type").unwrap_or_default(),
        saved_at: v.get("saved_at").and_then(Value::as_u64)?,
        expires_at: v.get("expires_at").and_then(Value::as_u64),
        refresh_token: text(v, "refresh_token"),
        id_token: text(v, "id_token"),
        scope: v.get("scope").and_then(Value::as_array).map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        }),
        earliest_refresh_at: v.get("earliest_refresh_at").and_then(Value::as_u64),
    })
}

/// The text a [`Record`] is kept as: its JSON in base64url.
#[must_use]
pub fn encode_record(rec: &Record) -> String {
    let doc = json!({
        "v": 1,
        "tokens": rec.tokens.as_ref().map(tokens_to_json),
        "client_id": rec.client_id,
        "account": rec.account,
        "subject": rec.subject,
        "plan_usage": rec.plan_usage,
    });
    b64url_encode(doc.to_string().as_bytes())
}

/// The [`Record`] of a kept text.
///
/// # Errors
/// [`OAuthError::Store`] when the text is not a kept record (it never shows
/// the text).
pub fn decode_record(kept: &str) -> Result<Record, OAuthError> {
    let damaged =
        || OAuthError::Store("the kept sign-in cannot be read (sign in again)".to_owned());
    let bytes = b64url_decode(kept.trim()).ok_or_else(damaged)?;
    let doc: Value = serde_json::from_slice(&bytes).map_err(|_| damaged())?;
    if !doc.is_object() {
        return Err(damaged());
    }
    let tokens = match doc.get("tokens") {
        None | Some(Value::Null) => None,
        Some(t) => Some(tokens_from_json(t).ok_or_else(damaged)?),
    };
    Ok(Record {
        tokens,
        client_id: text(&doc, "client_id"),
        account: text(&doc, "account"),
        subject: text(&doc, "subject"),
        plan_usage: doc.get("plan_usage").and_then(Value::as_bool),
    })
}

/// The [`Record`] kept for a provider; `None` when there is none.
///
/// # Errors
/// [`OAuthError::Store`]: see [`get_long`] and [`decode_record`].
pub fn load(store: &dyn SecretStore, provider_id: &str) -> Result<Option<Record>, OAuthError> {
    get_long(store, &record_name(provider_id))?
        .map(|kept| decode_record(&kept))
        .transpose()
}

/// Keep a provider's [`Record`].
///
/// # Errors
/// [`OAuthError::Store`]: see [`put_long`].
pub fn save(store: &dyn SecretStore, provider_id: &str, rec: &Record) -> Result<(), OAuthError> {
    put_long(store, &record_name(provider_id), &encode_record(rec))
}

/// Forget a provider's [`Record`] and its parts.
///
/// # Errors
/// [`OAuthError::Store`]: see [`delete_long`].
pub fn delete(store: &dyn SecretStore, provider_id: &str) -> Result<(), OAuthError> {
    delete_long(store, &record_name(provider_id))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::secrets::MemoryStore;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    /// A store with the limits of the planned ones: Credential Manager's
    /// 2560 bytes in one entry, the macOS store's names of
    /// `[A-Za-z0-9._/-]` and values of printable ASCII, and the Linux
    /// store's refusal of line breaks. Everything it was asked to keep is
    /// visible to the test.
    #[derive(Default)]
    struct CappedStore(Mutex<BTreeMap<String, String>>);

    impl CappedStore {
        fn names(&self) -> Vec<String> {
            self.0.lock().unwrap().keys().cloned().collect()
        }
        fn values(&self) -> Vec<String> {
            self.0.lock().unwrap().values().cloned().collect()
        }
    }

    fn name_ok(name: &str) -> bool {
        !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '/' | '-'))
    }

    impl SecretStore for CappedStore {
        fn get(&self, name: &str) -> Result<Option<String>, String> {
            Ok(self.0.lock().unwrap().get(name).cloned())
        }
        fn set(&self, name: &str, value: &str) -> Result<(), String> {
            if value.len() > 2560 {
                return Err(format!("{} bytes do not fit", value.len()));
            }
            if !name_ok(name) {
                return Err(format!("the name {name} is refused"));
            }
            if !value.chars().all(|c| c.is_ascii_graphic() || c == ' ') {
                return Err("the value is not printable ASCII".to_owned());
            }
            self.0
                .lock()
                .unwrap()
                .insert(name.to_owned(), value.to_owned());
            Ok(())
        }
        fn delete(&self, name: &str) -> Result<(), String> {
            self.0.lock().unwrap().remove(name);
            Ok(())
        }
    }

    /// Text of `n` bytes that is not the same everywhere, so a part in the
    /// wrong place shows.
    fn long_text(n: usize) -> String {
        (0..n)
            .map(|i| char::from(b'A' + u8::try_from(i % 26).unwrap()))
            .collect()
    }

    fn sample_record() -> Record {
        Record {
            tokens: Some(TokenSet {
                access_token: format!("at-{}", long_text(3000)),
                token_type: "Bearer".to_owned(),
                saved_at: 1_900_000_000,
                expires_at: Some(1_900_003_600),
                refresh_token: Some(format!("rt-{}", long_text(1500))),
                id_token: Some(format!("id.{}.sig", long_text(1200))),
                scope: Some(vec!["openid".to_owned(), "offline_access".to_owned()]),
                earliest_refresh_at: Some(1_900_001_800),
            }),
            client_id: Some("issued-client".to_owned()),
            account: Some("Zoë Example <zoe@example.invalid>".to_owned()),
            subject: Some("sub 1".to_owned()),
            plan_usage: Some(true),
        }
    }

    #[test]
    fn long_values_chunk_and_reassemble() {
        let store = CappedStore::default();
        // At the limit: one entry, kept as it is.
        let at_limit = long_text(PART_MAX);
        put_long(&store, "OpenStation/ai/x/oauth", &at_limit).unwrap();
        assert_eq!(store.names(), ["OpenStation/ai/x/oauth"]);
        assert_eq!(store.values(), std::slice::from_ref(&at_limit));
        assert_eq!(
            get_long(&store, "OpenStation/ai/x/oauth").unwrap(),
            Some(at_limit)
        );
        // One byte more: two parts, the first with the count in front.
        for n in [PART_MAX + 1, 6 * 1024, PART_MAX * MOST_PARTS] {
            let value = long_text(n);
            put_long(&store, "OpenStation/ai/x/oauth", &value).unwrap();
            let parts = n.div_ceil(PART_MAX);
            assert_eq!(store.names().len(), parts, "{n}");
            let first = store.get("OpenStation/ai/x/oauth").unwrap().unwrap();
            assert!(first.starts_with(&format!("osparts:{parts}:")), "{n}");
            assert_eq!(
                get_long(&store, "OpenStation/ai/x/oauth").unwrap(),
                Some(value),
                "{n}"
            );
        }
        // Too long for the parts: refused, nothing changed.
        let before = store.names();
        let e = put_long(
            &store,
            "OpenStation/ai/x/oauth",
            &long_text(PART_MAX * MOST_PARTS + 1),
        )
        .unwrap_err();
        assert!(matches!(e, OAuthError::Store(_)), "{e:?}");
        assert_eq!(store.names(), before);
        // A shorter value after a longer one leaves no part behind.
        put_long(
            &store,
            "OpenStation/ai/x/oauth",
            &long_text(PART_MAX * 2 + 5),
        )
        .unwrap();
        assert_eq!(store.names().len(), 3);
        put_long(&store, "OpenStation/ai/x/oauth", "short").unwrap();
        assert_eq!(store.names(), ["OpenStation/ai/x/oauth"]);
        assert_eq!(
            get_long(&store, "OpenStation/ai/x/oauth")
                .unwrap()
                .as_deref(),
            Some("short")
        );
        // A short value that looks like a first entry is kept in parts, so
        // it reads back as written.
        put_long(&store, "n", "osparts:2:x").unwrap();
        assert_eq!(
            get_long(&store, "n").unwrap().as_deref(),
            Some("osparts:2:x")
        );
        // Cuts end on characters (a value that is not ASCII, in a store
        // without the ASCII rule).
        let mem = MemoryStore::default();
        let wide = "é".repeat(PART_MAX);
        put_long(&mem, "w", &wide).unwrap();
        assert_eq!(get_long(&mem, "w").unwrap(), Some(wide));
        assert_eq!(get_long(&mem, "nothing").unwrap(), None);
    }

    #[test]
    fn delete_long_removes_all_parts() {
        let store = CappedStore::default();
        put_long(&store, "a", &long_text(PART_MAX * 3 + 1)).unwrap();
        store.set("other", "kept").unwrap();
        assert_eq!(store.names().len(), 5);
        delete_long(&store, "a").unwrap();
        assert_eq!(store.names(), ["other"]);
        // Parts left behind by an earlier value whose first entry is gone
        // or plain: found while they are there.
        store.set("b", "plain").unwrap();
        store.set("b.p1", "x").unwrap();
        store.set("b.p2", "y").unwrap();
        delete_long(&store, "b").unwrap();
        assert_eq!(store.names(), ["other"]);
        // Nothing there: no error.
        delete_long(&store, "c").unwrap();
        // A damaged first entry: every part name is tried.
        store.set("d", "osparts:x:broken").unwrap();
        store.set("d.p5", "z").unwrap();
        delete_long(&store, "d").unwrap();
        assert_eq!(store.names(), ["other"]);
    }

    #[test]
    fn missing_part_is_an_error() {
        let store = CappedStore::default();
        put_long(&store, "a", &long_text(PART_MAX * 2 + 1)).unwrap();
        store.delete("a.p2").unwrap();
        let e = get_long(&store, "a").unwrap_err();
        assert_eq!(
            e,
            OAuthError::Store("part 3 of 3 of a kept value is missing (sign in again)".to_owned())
        );
        // A damaged first entry is an error too, not a panic.
        for broken in ["osparts:", "osparts:0:x", "osparts:65:x", "osparts:two:x"] {
            store.set("b", broken).unwrap();
            assert!(
                matches!(get_long(&store, "b"), Err(OAuthError::Store(_))),
                "{broken}"
            );
        }
        // A record that is not one: an error that does not show the text.
        store
            .set("OpenStation/ai/p/oauth", "SECRET-NOT-A-RECORD")
            .unwrap();
        let e = load(&store, "p").unwrap_err();
        assert!(!e.to_string().contains("SECRET"), "{e}");
        // In base64url: nothing, `{}` (a record without tokens), `[1]`, and
        // `{"tokens":{}}` (tokens without a token).
        for kept in ["", "e30", "WzFd", "eyJ0b2tlbnMiOnt9fQ"] {
            let r = decode_record(kept);
            if kept == "e30" {
                assert_eq!(r.unwrap(), Record::default());
            } else {
                assert!(matches!(r, Err(OAuthError::Store(_))), "{kept}");
            }
        }
    }

    #[test]
    fn stored_text_is_printable_ascii_without_spaces_or_newlines() {
        // The capped store refuses anything else, so the save itself is
        // the check; the values are looked at too.
        let store = CappedStore::default();
        let rec = sample_record();
        save(&store, "work", &rec).unwrap();
        assert!(store.names().len() > 1, "the sample needs parts");
        for v in store.values() {
            assert!(v.len() <= 2560);
            assert!(
                v.chars().all(|c| c.is_ascii_graphic() && c != ' '),
                "{v:.40}"
            );
        }
        // It reads back as it was, the account's non-ASCII letter too.
        assert_eq!(load(&store, "work").unwrap(), Some(rec.clone()));
        // Without tokens (after a sign-out), the rest stays.
        let out = Record {
            tokens: None,
            ..rec
        };
        save(&store, "work", &out).unwrap();
        assert_eq!(store.names(), ["OpenStation/ai/work/oauth"]);
        assert_eq!(load(&store, "work").unwrap(), Some(out));
        delete(&store, "work").unwrap();
        assert_eq!(load(&store, "work").unwrap(), None);
        assert!(store.names().is_empty());
        // The capped store refuses what the planned stores refuse.
        assert!(store.set("x", "a\nb").is_err());
        assert!(store.set("x", &"a".repeat(2561)).is_err());
        assert!(store.set("x#1", "a").is_err());
    }

    /// The capped store shared by two programs, each reading it through
    /// its own memory ([`crate::secrets::Cached`], the store of macOS and
    /// Linux).
    #[derive(Clone, Default)]
    struct Ring(std::sync::Arc<CappedStore>);

    impl SecretStore for Ring {
        fn get(&self, name: &str) -> Result<Option<String>, String> {
            self.0.get(name)
        }
        fn set(&self, name: &str, value: &str) -> Result<(), String> {
            self.0.set(name, value)
        }
        fn delete(&self, name: &str) -> Result<(), String> {
            self.0.delete(name)
        }
    }

    #[test]
    fn oauth_load_reads_past_the_memory() {
        use crate::secrets::Cached;
        let ring = Ring::default();
        let a = Cached::new(ring.clone());
        let b = Cached::new(ring.clone());
        let renewed = |rec: &Record, tag: &str, n: usize| Record {
            tokens: rec.tokens.clone().map(|t| TokenSet {
                access_token: format!("at-{tag}-{}", long_text(n)),
                refresh_token: Some(format!("rt-{tag}")),
                id_token: None,
                ..t
            }),
            ..rec.clone()
        };
        let first = sample_record();
        // Short records (one entry) and records in parts, either way round.
        for (step, n) in [(1, 10), (2, 4000), (3, 6000), (4, 20)] {
            save(&b, "work", &renewed(&first, &format!("old{step}"), n)).unwrap();
            assert_eq!(ring.0.names().len() == 1, n < 100, "step {step}");
            // A reads (and its memory keeps) the older record ...
            let old = load(&a, "work").unwrap().unwrap();
            assert_eq!(
                old.tokens.as_ref().and_then(|t| t.refresh_token.as_deref()),
                Some(format!("rt-old{step}").as_str())
            );
            // ... B renews it, in parts or not ...
            let new_n = if n < 100 { 5000 } else { 10 };
            let new = renewed(&first, &format!("new{step}"), new_n);
            save(&b, "work", &new).unwrap();
            // ... and A's next load gives B's record, not the remembered one.
            assert_eq!(load(&a, "work").unwrap(), Some(new), "step {step}");
            // A's memory now holds B's first entry (a fresh read is
            // remembered), so a plain read agrees with the store too.
            let remembered = a.get(&record_name("work")).unwrap();
            assert_eq!(remembered, ring.get(&record_name("work")).unwrap());
        }
        // B signs out (the record and its parts go): A sees nothing kept.
        save(&b, "work", &renewed(&first, "parts", 5000)).unwrap();
        assert!(load(&a, "work").unwrap().is_some());
        delete(&b, "work").unwrap();
        assert_eq!(load(&a, "work").unwrap(), None);
        assert!(ring.0.names().is_empty());
        // A deletes after B wrote a longer record than A last read: every
        // part goes, not only those A remembered.
        save(&b, "work", &renewed(&first, "short", 10)).unwrap();
        assert!(load(&a, "work").unwrap().is_some());
        save(&b, "work", &renewed(&first, "long", 7000)).unwrap();
        delete(&a, "work").unwrap();
        assert!(ring.0.names().is_empty(), "{:?}", ring.0.names());
    }

    #[test]
    fn part_names_avoid_hash() {
        let store = CappedStore::default();
        // The capped store refuses `#` in a name: saving in parts works.
        put_long(
            &store,
            "OpenStation/ai/my-provider_2.x/oauth",
            &long_text(5000),
        )
        .unwrap();
        for name in store.names() {
            assert!(!name.contains('#'), "{name}");
            assert!(name_ok(&name), "{name}");
        }
        assert_eq!(part_name("n", 3), "n.p3");
        assert_eq!(record_name("work"), "OpenStation/ai/work/oauth");
    }
}
