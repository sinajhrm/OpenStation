//! What turns cost, and the limits the user sets (ADR-013: token and money
//! budgets, a dated price table the user can edit).
//!
//! - [`catalog`]: known models with their context window, output limit and
//!   prices in US dollars per million tokens, each with the date and
//!   source it was read from. Prices change: the user's own table
//!   ([`PriceTable::with_overrides`]) wins, and a model nobody priced shows
//!   tokens with its cost unknown.
//! - [`Ledger`]: every turn's tokens and cost, kept as JSON lines.
//! - [`Budget`]: limits per chat, day and month, in dollars and tokens;
//!   warn at 80 %, stop at 100 % (the user decides to go on). Days and
//!   months are UTC.

use crate::chat::Usage;
use serde_json::{Value, json};
use std::path::PathBuf;

/// Prices in US dollars per million tokens.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Price {
    /// Input.
    pub input: f64,
    /// Input read from the cache.
    pub cache_read: f64,
    /// Input written to the cache.
    pub cache_write: f64,
    /// Output (thinking included).
    pub output: f64,
}

impl Price {
    /// What a turn's tokens cost.
    #[must_use]
    pub fn cost(&self, u: &Usage) -> f64 {
        (u.input as f64 * self.input
            + u.cache_read as f64 * self.cache_read
            + u.cache_write as f64 * self.cache_write
            + u.output as f64 * self.output)
            / 1_000_000.0
    }
}

/// A model OpenStation knows.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelInfo {
    /// Its id as the provider names it.
    pub id: String,
    /// Context window (tokens).
    pub context: u64,
    /// Most output tokens per turn.
    pub max_output: u32,
    /// Its prices, when known.
    pub price: Option<Price>,
    /// Where they were read, and when.
    pub source: String,
}

fn m(id: &str, context: u64, max_output: u32, price: Option<Price>, source: &str) -> ModelInfo {
    ModelInfo {
        id: id.to_owned(),
        context,
        max_output,
        price,
        source: source.to_owned(),
    }
}

/// Anthropic's rates (cache writes ~1.25× input, reads as listed).
fn anthropic(input: f64, cache_read: f64, output: f64) -> Option<Price> {
    Some(Price {
        input,
        cache_read,
        cache_write: input * 1.25,
        output,
    })
}

/// The models known, with dated sources (decisions.md, M8 stage 2).
#[must_use]
pub fn catalog() -> Vec<ModelInfo> {
    const ANTHROPIC: &str =
        "Anthropic models and pricing, read 2026-12-21 (Anthropic's model table cached 2026-11-03)";
    // Claude Opus 5.6 "$4 / MTok | $5 / MTok | $8 / MTok | $0.20 / MTok |
    // $20 / MTok" and Sonnet 5.6 "$2 / MTok | $2.50 / MTok | $4 / MTok |
    // $0.10 / MTok | $10 / MTok" (base input, 5-minute cache writes, 1-hour
    // cache writes, cache hits, output: the 5-minute write is the 1.25x of
    // `anthropic`); 1M context, 128K output (models overview).
    const ANTHROPIC_5_6: &str = "Anthropic pricing and models overview, read 2026-12-23";
    let mut v = vec![
        m(
            "claude-opus-5-6",
            1_000_000,
            128_000,
            anthropic(4.0, 0.20, 20.0),
            ANTHROPIC_5_6,
        ),
        m(
            "claude-sonnet-5-6",
            1_000_000,
            128_000,
            anthropic(2.0, 0.10, 10.0),
            ANTHROPIC_5_6,
        ),
        m(
            "claude-opus-5-5",
            1_000_000,
            128_000,
            anthropic(4.0, 0.20, 20.0),
            ANTHROPIC,
        ),
        m(
            "claude-sonnet-5-5",
            1_000_000,
            128_000,
            anthropic(2.0, 0.10, 10.0),
            ANTHROPIC,
        ),
        // Haiku 5.5: these rates hold for prompts up to 100K tokens.
        m(
            "claude-haiku-5-5",
            1_000_000,
            128_000,
            anthropic(0.10, 0.01, 0.50),
            ANTHROPIC,
        ),
        m(
            "claude-fable-5-2",
            1_000_000,
            128_000,
            anthropic(8.0, 0.20, 40.0),
            ANTHROPIC,
        ),
        m(
            "claude-opus-5",
            1_000_000,
            128_000,
            anthropic(5.0, 0.50, 25.0),
            ANTHROPIC,
        ),
        m(
            "claude-sonnet-5",
            1_000_000,
            128_000,
            anthropic(2.0, 0.20, 10.0),
            ANTHROPIC,
        ),
        m(
            "claude-opus-4-8",
            1_000_000,
            128_000,
            anthropic(5.0, 0.50, 25.0),
            ANTHROPIC,
        ),
        m(
            "claude-sonnet-4-6",
            1_000_000,
            128_000,
            anthropic(3.0, 0.30, 15.0),
            ANTHROPIC,
        ),
        m(
            "claude-haiku-4-5",
            200_000,
            64_000,
            anthropic(1.0, 0.10, 5.0),
            ANTHROPIC,
        ),
    ];
    v.extend(crate::providers::openai_responses::catalog());
    v.extend(crate::providers::gemini::catalog());
    v
}

/// Prices and windows: the catalog, with the user's own table on top.
#[derive(Debug, Clone, PartialEq)]
pub struct PriceTable {
    entries: Vec<ModelInfo>,
}

impl Default for PriceTable {
    fn default() -> Self {
        Self { entries: catalog() }
    }
}

impl PriceTable {
    /// The catalog with the user's entries (`prices.json`: a list of
    /// `{"model", "input", "cache_read", "cache_write", "output",
    /// "context", "max_output", "source"}`) replacing or adding models.
    #[must_use]
    pub fn with_overrides(text: &str) -> Self {
        let mut t = Self::default();
        let Ok(Value::Array(items)) = serde_json::from_str::<Value>(text) else {
            return t;
        };
        for it in items {
            let Some(id) = it.get("model").and_then(Value::as_str) else {
                continue;
            };
            let f = |k: &str| it.get(k).and_then(Value::as_f64);
            let base = t.lookup(id);
            let price = match (f("input"), f("output")) {
                (Some(i), Some(o)) => Some(Price {
                    input: i,
                    cache_read: f("cache_read").unwrap_or(i),
                    cache_write: f("cache_write").unwrap_or(i),
                    output: o,
                }),
                _ => base.as_ref().and_then(|b| b.price),
            };
            let info = ModelInfo {
                id: id.to_owned(),
                context: it
                    .get("context")
                    .and_then(Value::as_u64)
                    .or(base.as_ref().map(|b| b.context))
                    .unwrap_or(128_000),
                max_output: it
                    .get("max_output")
                    .and_then(Value::as_u64)
                    .and_then(|n| u32::try_from(n).ok())
                    .or(base.as_ref().map(|b| b.max_output))
                    .unwrap_or(16_000),
                price,
                source: it
                    .get("source")
                    .and_then(Value::as_str)
                    .unwrap_or("your own price table")
                    .to_owned(),
            };
            t.entries.retain(|e| !e.id.eq_ignore_ascii_case(id));
            t.entries.push(info);
        }
        t
    }

    /// What is known of a model (exact id; else a gateway name ending in
    /// it, `anthropic/claude-…`).
    #[must_use]
    pub fn lookup(&self, model: &str) -> Option<ModelInfo> {
        let lower = model.to_ascii_lowercase();
        self.entries
            .iter()
            .find(|e| e.id.eq_ignore_ascii_case(&lower))
            .or_else(|| {
                self.entries
                    .iter()
                    .find(|e| lower.rsplit('/').next() == Some(e.id.as_str()))
            })
            .cloned()
    }

    /// Every entry.
    #[must_use]
    pub fn entries(&self) -> &[ModelInfo] {
        &self.entries
    }
}

/// The day number (UTC) of a time in seconds since 1970.
#[must_use]
pub fn day_of(unix_s: u64) -> u64 {
    unix_s / 86_400
}

/// The year and month (UTC) of a day number (Howard Hinnant's
/// `civil_from_days`).
#[must_use]
pub fn month_of(day: u64) -> (i64, u32) {
    let z = day as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let mo = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if mo <= 2 { y + 1 } else { y };
    (y, u32::try_from(mo).unwrap_or(1))
}

/// Seconds since 1970 now.
#[must_use]
pub fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// One turn's spending.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// When (s since 1970).
    pub at: u64,
    /// The provider's id.
    pub provider: String,
    /// The model.
    pub model: String,
    /// The chat.
    pub chat: String,
    /// The tokens.
    pub usage: Usage,
    /// The cost, when the model's prices are known.
    pub cost: Option<f64>,
}

impl Entry {
    fn to_json(&self) -> Value {
        json!({
            "at": self.at, "provider": self.provider, "model": self.model, "chat": self.chat,
            "input": self.usage.input, "cache_read": self.usage.cache_read,
            "cache_write": self.usage.cache_write, "output": self.usage.output,
            "cost": self.cost,
        })
    }

    fn from_json(v: &Value) -> Option<Self> {
        let n = |k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0);
        let s = |k: &str| {
            v.get(k)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        };
        Some(Self {
            at: v.get("at")?.as_u64()?,
            provider: s("provider"),
            model: s("model"),
            chat: s("chat"),
            usage: Usage {
                input: n("input"),
                cache_read: n("cache_read"),
                cache_write: n("cache_write"),
                output: n("output"),
            },
            cost: v.get("cost").and_then(Value::as_f64),
        })
    }
}

/// Spending summed.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Totals {
    /// Tokens.
    pub tokens: u64,
    /// Dollars (of priced turns).
    pub usd: f64,
    /// Turns without a price.
    pub unpriced: u32,
}

impl Totals {
    fn add(&mut self, e: &Entry) {
        self.tokens += e.usage.total();
        match e.cost {
            Some(c) => self.usd += c,
            None => self.unpriced += 1,
        }
    }
}

/// Every turn's spending, kept in a file of JSON lines.
#[derive(Debug, Default)]
pub struct Ledger {
    path: Option<PathBuf>,
    entries: Vec<Entry>,
}

impl Ledger {
    /// The ledger kept at `path` (empty when missing; turns older than 400
    /// days are not read).
    #[must_use]
    pub fn load(path: Option<PathBuf>) -> Self {
        let mut entries = Vec::new();
        if let Some(p) = &path
            && let Ok(text) = std::fs::read_to_string(p)
        {
            let since = now().saturating_sub(400 * 86_400);
            entries = text
                .lines()
                .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                .filter_map(|v| Entry::from_json(&v))
                .filter(|e| e.at >= since)
                .collect();
        }
        Self { path, entries }
    }

    /// Record a turn (written at once; a failed write keeps it in memory).
    ///
    /// # Errors
    /// The file cannot be written.
    pub fn record(&mut self, e: Entry) -> Result<(), String> {
        let line = format!("{}\n", e.to_json());
        self.entries.push(e);
        if let Some(p) = &self.path {
            if let Some(d) = p.parent() {
                std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
            }
            use std::io::Write;
            let mut f = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(p)
                .map_err(|e| e.to_string())?;
            f.write_all(line.as_bytes()).map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    /// Spending of one chat, one day and one month (of `at`).
    #[must_use]
    pub fn totals(&self, chat: &str, at: u64) -> (Totals, Totals, Totals) {
        self.totals_for(chat, None, at)
    }

    /// Spending of one chat, one day and one month (of `at`), of one
    /// provider only when `provider` names it.
    #[must_use]
    pub fn totals_for(
        &self,
        chat: &str,
        provider: Option<&str>,
        at: u64,
    ) -> (Totals, Totals, Totals) {
        let (day, month) = (day_of(at), month_of(day_of(at)));
        let (mut c, mut d, mut m) = (Totals::default(), Totals::default(), Totals::default());
        for e in self
            .entries
            .iter()
            .filter(|e| provider.is_none_or(|p| e.provider.eq_ignore_ascii_case(p)))
        {
            if e.chat == chat {
                c.add(e);
            }
            let ed = day_of(e.at);
            if ed == day {
                d.add(e);
            }
            if month_of(ed) == month {
                m.add(e);
            }
        }
        (c, d, m)
    }

    /// Spending per day (UTC) of the `days` days up to the day of `at`,
    /// oldest first, only days with spending (of one provider when
    /// `provider` names it): the day number and its totals.
    #[must_use]
    pub fn per_day(&self, at: u64, days: u64, provider: Option<&str>) -> Vec<(u64, Totals)> {
        let last = day_of(at);
        let first = last.saturating_sub(days.saturating_sub(1));
        let mut by_day = std::collections::BTreeMap::<u64, Totals>::new();
        for e in self
            .entries
            .iter()
            .filter(|e| provider.is_none_or(|p| e.provider.eq_ignore_ascii_case(p)))
        {
            let d = day_of(e.at);
            if days > 0 && (first..=last).contains(&d) {
                by_day.entry(d).or_default().add(e);
            }
        }
        by_day.into_iter().collect()
    }

    /// Every turn as CSV (UTC dates).
    #[must_use]
    pub fn csv(&self) -> String {
        let mut s = String::from(
            "time_utc_s,provider,model,chat,input,cache_read,cache_write,output,cost_usd\n",
        );
        for e in &self.entries {
            s.push_str(&format!(
                "{},{},{},{},{},{},{},{},{}\n",
                e.at,
                e.provider.replace(',', " "),
                e.model.replace(',', " "),
                e.chat.replace(',', " "),
                e.usage.input,
                e.usage.cache_read,
                e.usage.cache_write,
                e.usage.output,
                e.cost.map_or_else(String::new, |c| format!("{c:.6}")),
            ));
        }
        s
    }

    /// Every turn.
    #[must_use]
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }
}

/// Spending limits (none set: no limit).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Budget {
    /// Dollars per chat.
    pub chat_usd: Option<f64>,
    /// Dollars per day.
    pub day_usd: Option<f64>,
    /// Dollars per month.
    pub month_usd: Option<f64>,
    /// Tokens per chat.
    pub chat_tokens: Option<u64>,
    /// Tokens per day.
    pub day_tokens: Option<u64>,
    /// Tokens per month.
    pub month_tokens: Option<u64>,
}

/// Where spending stands against the budget.
#[derive(Debug, Clone, PartialEq)]
pub enum BudgetState {
    /// Under 80 % everywhere.
    Fine,
    /// 80 % or more of a limit (which, and how much).
    Warn(String),
    /// A limit reached: the next turn waits for the user.
    Over(String),
}

impl Budget {
    /// As JSON.
    #[must_use]
    pub fn to_json(&self) -> Value {
        json!({
            "chat_usd": self.chat_usd, "day_usd": self.day_usd, "month_usd": self.month_usd,
            "chat_tokens": self.chat_tokens, "day_tokens": self.day_tokens, "month_tokens": self.month_tokens,
        })
    }

    /// From JSON.
    #[must_use]
    pub fn from_json(v: &Value) -> Self {
        let f = |k: &str| v.get(k).and_then(Value::as_f64).filter(|x| *x > 0.0);
        let n = |k: &str| v.get(k).and_then(Value::as_u64).filter(|x| *x > 0);
        Self {
            chat_usd: f("chat_usd"),
            day_usd: f("day_usd"),
            month_usd: f("month_usd"),
            chat_tokens: n("chat_tokens"),
            day_tokens: n("day_tokens"),
            month_tokens: n("month_tokens"),
        }
    }

    /// Where `chat` stands at `at`.
    #[must_use]
    pub fn check(&self, ledger: &Ledger, chat: &str, at: u64) -> BudgetState {
        let (c, d, m) = ledger.totals(chat, at);
        let mut worst = BudgetState::Fine;
        let mut look = |name: &str, used: f64, limit: Option<f64>, unit: &str| {
            let Some(l) = limit.filter(|l| *l > 0.0) else {
                return;
            };
            let share = used / l;
            let say = if unit == "$" {
                format!("{name}: ${used:.2} of ${l:.2}")
            } else {
                format!("{name}: {used:.0} of {l:.0} tokens")
            };
            if share >= 1.0 {
                worst = BudgetState::Over(say);
            } else if share >= 0.8 && !matches!(worst, BudgetState::Over(_)) {
                worst = BudgetState::Warn(say);
            }
        };
        look("this chat", c.usd, self.chat_usd, "$");
        look("today", d.usd, self.day_usd, "$");
        look("this month", m.usd, self.month_usd, "$");
        look(
            "this chat",
            c.tokens as f64,
            self.chat_tokens.map(|x| x as f64),
            "tokens",
        );
        look(
            "today",
            d.tokens as f64,
            self.day_tokens.map(|x| x as f64),
            "tokens",
        );
        look(
            "this month",
            m.tokens as f64,
            self.month_tokens.map(|x| x as f64),
            "tokens",
        );
        worst
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn costs_budgets_dates_and_the_users_prices() {
        let t = PriceTable::default();
        let opus = t.lookup("claude-opus-5-5").unwrap();
        let u = Usage {
            input: 1_000_000,
            cache_read: 1_000_000,
            cache_write: 0,
            output: 100_000,
        };
        assert!((opus.price.unwrap().cost(&u) - (4.0 + 0.2 + 2.0)).abs() < 1e-9);
        assert_eq!(
            t.lookup("anthropic/claude-opus-5-5").unwrap().id,
            "claude-opus-5-5"
        );
        let mine = PriceTable::with_overrides(
            r#"[{"model":"claude-opus-5-5","input":3,"output":15},{"model":"local-llm","input":0,"output":0,"context":32768}]"#,
        );
        assert!((mine.lookup("claude-opus-5-5").unwrap().price.unwrap().input - 3.0).abs() < 1e-12);
        assert_eq!(mine.lookup("local-llm").unwrap().context, 32_768);
        // 2026-12-21 is day 20808 since 1970.
        assert_eq!(month_of(20_808), (2026, 12));
        assert_eq!(month_of(0), (1970, 1));
        assert_eq!(month_of(day_of(951_782_400)), (2000, 2), "2000-02-29");
        let dir = std::env::temp_dir().join(format!("openstation-ledger-{}", std::process::id()));
        let path = dir.join("usage.jsonl");
        let mut l = Ledger::load(Some(path.clone()));
        let at = 20_808 * 86_400 + 3600;
        for i in 0..4 {
            l.record(Entry {
                at: at + i,
                provider: "anthropic".into(),
                model: "claude-opus-5-5".into(),
                chat: "c1".into(),
                usage: u,
                cost: Some(2.5),
            })
            .unwrap();
        }
        let b = Budget {
            chat_usd: Some(10.0),
            month_usd: Some(12.0),
            ..Budget::default()
        };
        assert!(matches!(b.check(&l, "c1", at), BudgetState::Over(s) if s.contains("this chat")));
        let b = Budget {
            day_usd: Some(12.0),
            ..Budget::default()
        };
        assert!(matches!(b.check(&l, "c1", at), BudgetState::Warn(s) if s.contains("today")));
        assert_eq!(Budget::from_json(&b.to_json()), b);
        let again = Ledger::load(Some(path));
        assert_eq!(again.entries().len(), 4);
        assert!(again.csv().lines().count() == 5);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_5_6_models_are_priced_as_anthropic_lists_them() {
        let t = PriceTable::default();
        for (id, input, read, write, output) in [
            ("claude-opus-5-6", 4.0, 0.20, 5.0, 20.0),
            ("claude-sonnet-5-6", 2.0, 0.10, 2.50, 10.0),
        ] {
            let m = t.lookup(id).unwrap();
            let p = m.price.unwrap();
            assert!((p.input - input).abs() < 1e-12, "{id}");
            assert!((p.cache_read - read).abs() < 1e-12, "{id}");
            assert!((p.cache_write - write).abs() < 1e-12, "{id}");
            assert!((p.output - output).abs() < 1e-12, "{id}");
            assert_eq!((m.context, m.max_output), (1_000_000, 128_000), "{id}");
            assert!(m.source.contains("read 2026-12-23"), "{id}");
        }
    }

    #[test]
    fn per_day_and_per_provider_totals() {
        let mut l = Ledger::load(None);
        let day = 20_808 * 86_400;
        let one = Usage {
            input: 10,
            output: 5,
            ..Usage::default()
        };
        for (at, provider, cost) in [
            (day - 2 * 86_400, "anthropic", Some(1.0)),
            (day - 86_400 + 5, "openai", None),
            (day + 1, "anthropic", Some(0.5)),
            (day + 2, "openai", Some(0.25)),
            (day - 30 * 86_400, "anthropic", Some(9.0)),
        ] {
            l.record(Entry {
                at,
                provider: provider.into(),
                model: "m".into(),
                chat: "c".into(),
                usage: one,
                cost,
            })
            .unwrap();
        }
        let days = l.per_day(day + 100, 7, None);
        assert_eq!(
            days.iter().map(|(d, _)| *d).collect::<Vec<_>>(),
            [20_806, 20_807, 20_808]
        );
        assert!((days[2].1.usd - 0.75).abs() < 1e-12);
        assert_eq!(days[1].1.unpriced, 1);
        assert_eq!(days[2].1.tokens, 30);
        let anthropic = l.per_day(day + 100, 7, Some("Anthropic"));
        assert_eq!(anthropic.len(), 2);
        assert!((anthropic[1].1.usd - 0.5).abs() < 1e-12);
        assert_eq!(l.per_day(day, 1, None).len(), 1);
        assert!(l.per_day(day, 0, None).is_empty());
        assert_eq!(l.per_day(day, 31, None).len(), 4);
        let (c, d, _) = l.totals_for("c", Some("openai"), day);
        assert!((d.usd - 0.25).abs() < 1e-12);
        assert_eq!((c.unpriced, c.tokens), (1, 30));
        assert_eq!(l.totals_for("c", None, day), l.totals("c", day));
    }
}
