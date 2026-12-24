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
//! - [`Budgets`]: the limits for all providers together and each
//!   provider's own; the next request is measured against both, and the
//!   one nearer its limit decides.

use crate::chat::Usage;
use serde_json::{Value, json};
use std::collections::BTreeMap;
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
            .or_else(|| {
                // A cloud's id for the model (Amazon Bedrock's
                // `global.anthropic.claude-opus-5-5`, Google Cloud's
                // `…@date`).
                let base = crate::providers::base_model(&lower);
                self.entries
                    .iter()
                    .find(|e| e.id.eq_ignore_ascii_case(&base))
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
        // The ledger is a file: its counts stop at the top of their range
        // instead of overflowing (docs/decisions.md, package REL-a3b).
        self.tokens = self.tokens.saturating_add(e.usage.total());
        match e.cost {
            Some(c) => self.usd += c,
            None => self.unpriced = self.unpriced.saturating_add(1),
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
    /// days are not read). A line that cannot be read is skipped; a byte
    /// that is not UTF-8 spoils only its own line, not the whole ledger
    /// (docs/decisions.md, package REL-a3b).
    #[must_use]
    pub fn load(path: Option<PathBuf>) -> Self {
        let mut entries = Vec::new();
        if let Some(p) = &path
            && let Ok(bytes) = std::fs::read(p)
        {
            let text = String::from_utf8_lossy(&bytes);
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
    /// Its words are scrubbed of every secret first
    /// ([`crate::secrets::Redactor`]).
    ///
    /// # Errors
    /// The file cannot be written.
    pub fn record(&mut self, mut e: Entry) -> Result<(), String> {
        use crate::secrets::Redactor;
        for text in [&mut e.provider, &mut e.model, &mut e.chat] {
            if let std::borrow::Cow::Owned(clean) = Redactor::scrub(text) {
                *text = clean;
            }
        }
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

    /// No limit set.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.gauges_of(Totals::default(), Totals::default(), Totals::default())
            .is_empty()
    }

    /// Where `chat` stands at `at` (all providers together).
    #[must_use]
    pub fn check(&self, ledger: &Ledger, chat: &str, at: u64) -> BudgetState {
        self.check_scope(ledger, chat, None, at)
    }

    /// Where `chat` stands at `at`, counting only `provider`'s spending
    /// when it is named (then the words begin with its id: "anthropic
    /// today: $4.10 of $5.00"). The limit nearest to its end decides.
    #[must_use]
    pub fn check_scope(
        &self,
        ledger: &Ledger,
        chat: &str,
        provider: Option<&str>,
        at: u64,
    ) -> BudgetState {
        state_of(&self.gauges(ledger, chat, provider, at), provider)
    }

    /// Each limit set, with what is used of it: the chat's, the day's and
    /// the month's spending at `at` (only `provider`'s when it is named),
    /// money before tokens.
    #[must_use]
    pub fn gauges(
        &self,
        ledger: &Ledger,
        chat: &str,
        provider: Option<&str>,
        at: u64,
    ) -> Vec<Gauge> {
        let (c, d, m) = ledger.totals_for(chat, provider, at);
        self.gauges_of(c, d, m)
    }

    fn gauges_of(&self, c: Totals, d: Totals, m: Totals) -> Vec<Gauge> {
        let money = [
            (Period::Chat, c.usd, self.chat_usd),
            (Period::Day, d.usd, self.day_usd),
            (Period::Month, m.usd, self.month_usd),
        ];
        let tokens = [
            (Period::Chat, c.tokens, self.chat_tokens),
            (Period::Day, d.tokens, self.day_tokens),
            (Period::Month, m.tokens, self.month_tokens),
        ];
        let mut out = Vec::new();
        for (period, used, limit) in money {
            if let Some(limit) = limit.filter(|l| *l > 0.0) {
                out.push(Gauge {
                    period,
                    money: true,
                    used,
                    limit,
                });
            }
        }
        for (period, used, limit) in tokens {
            if let Some(limit) = limit.filter(|l| *l > 0) {
                out.push(Gauge {
                    period,
                    money: false,
                    used: used as f64,
                    limit: limit as f64,
                });
            }
        }
        out
    }
}

/// The span a limit covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Period {
    /// One chat.
    Chat,
    /// One day (UTC).
    Day,
    /// One month (UTC).
    Month,
}

impl Period {
    /// As the budget's words say it: "this chat", "today", "this month".
    #[must_use]
    pub fn words(self) -> &'static str {
        match self {
            Self::Chat => "this chat",
            Self::Day => "today",
            Self::Month => "this month",
        }
    }
}

/// One limit and what is used of it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gauge {
    /// The span it covers.
    pub period: Period,
    /// Dollars (else tokens).
    pub money: bool,
    /// Used so far.
    pub used: f64,
    /// The limit (more than 0).
    pub limit: f64,
}

impl Gauge {
    /// How much of the limit is used (1 = all of it).
    #[must_use]
    pub fn share(&self) -> f64 {
        self.used / self.limit
    }

    /// "$4.10 of $5.00" or "41000 of 50000 tokens".
    #[must_use]
    pub fn amounts(&self) -> String {
        if self.money {
            format!("${:.2} of ${:.2}", self.used, self.limit)
        } else {
            format!("{:.0} of {:.0} tokens", self.used, self.limit)
        }
    }

    /// "today: $4.10 of $5.00", with the provider's id before it when the
    /// limit is that provider's ("anthropic today: …").
    #[must_use]
    pub fn words(&self, provider: Option<&str>) -> String {
        let scope = provider.map_or_else(String::new, |p| format!("{p} "));
        format!("{scope}{}: {}", self.period.words(), self.amounts())
    }
}

/// Where these gauges stand: the one nearest to (or furthest past) its
/// limit decides.
fn state_of(gauges: &[Gauge], provider: Option<&str>) -> BudgetState {
    let Some(worst) = gauges.iter().max_by(|a, b| a.share().total_cmp(&b.share())) else {
        return BudgetState::Fine;
    };
    let share = worst.share();
    if share >= 1.0 {
        BudgetState::Over(worst.words(provider))
    } else if share >= 0.8 {
        BudgetState::Warn(worst.words(provider))
    } else {
        BudgetState::Fine
    }
}

/// The limits for all providers together and each provider's own
/// (`ai.json`: `"budget"` and `"budgets": {"<provider id>": {…}}`).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Budgets {
    /// All providers together.
    pub total: Budget,
    /// Each provider's own limits, by its id (a provider without limits
    /// has no entry).
    pub per_provider: BTreeMap<String, Budget>,
}

impl Budgets {
    /// The own limits of `provider` (ids ignore case).
    #[must_use]
    pub fn of(&self, provider: &str) -> Option<&Budget> {
        self.per_provider
            .iter()
            .find(|(id, _)| id.eq_ignore_ascii_case(provider))
            .map(|(_, b)| b)
    }

    /// Set the own limits of `provider` (no limit left: its entry goes).
    pub fn set(&mut self, provider: &str, budget: Budget) {
        self.per_provider
            .retain(|id, _| !id.eq_ignore_ascii_case(provider));
        if !budget.is_empty() {
            self.per_provider.insert(provider.to_owned(), budget);
        }
    }

    /// Where the next request of `chat` to `provider` stands at `at`: the
    /// worse of the total limits (all providers' spending) and the
    /// provider's own (its spending only); between two of the same kind,
    /// the one nearer its end. The words name the scope: "today: …" for
    /// the total, "anthropic today: …" for the provider's own.
    #[must_use]
    pub fn check(&self, ledger: &Ledger, chat: &str, provider: &str, at: u64) -> BudgetState {
        let mut gauges: Vec<(Gauge, Option<&str>)> = self
            .total
            .gauges(ledger, chat, None, at)
            .into_iter()
            .map(|g| (g, None))
            .collect();
        if let Some(own) = self.of(provider) {
            gauges.extend(
                own.gauges(ledger, chat, Some(provider), at)
                    .into_iter()
                    .map(|g| (g, Some(provider))),
            );
        }
        // The state only grows with the share used, so the gauge with the
        // largest share is the worst.
        gauges
            .into_iter()
            .max_by(|a, b| a.0.share().total_cmp(&b.0.share()))
            .map_or(BudgetState::Fine, |(g, scope)| state_of(&[g], scope))
    }

    /// The per-provider part as JSON (the total is saved as `"budget"`).
    #[must_use]
    pub fn per_provider_json(&self) -> Value {
        Value::Object(
            self.per_provider
                .iter()
                .filter(|(_, b)| !b.is_empty())
                .map(|(id, b)| (id.clone(), b.to_json()))
                .collect(),
        )
    }

    /// From the total (`"budget"`) and the per-provider part
    /// (`"budgets"`); either may be missing (older files have no
    /// `"budgets"`). Each entry is taken as [`Budgets::set`] takes it (a
    /// later id that differs only in case replaces an earlier one), through
    /// an index of the ids in lower case: calling `set` per entry compared
    /// every id with every kept one, and 10 000 ids took seconds (found by
    /// the malformed-input harness; docs/decisions.md, package REL-a3b).
    #[must_use]
    pub fn from_json(total: Option<&Value>, per_provider: Option<&Value>) -> Self {
        let mut b = Self {
            total: total.map(Budget::from_json).unwrap_or_default(),
            per_provider: BTreeMap::new(),
        };
        if let Some(map) = per_provider.and_then(Value::as_object) {
            let mut kept: std::collections::HashMap<String, &String> =
                std::collections::HashMap::new();
            for (id, v) in map {
                let lower = id.to_ascii_lowercase();
                if let Some(old) = kept.remove(&lower) {
                    b.per_provider.remove(old);
                }
                let budget = Budget::from_json(v);
                if !budget.is_empty() {
                    b.per_provider.insert(id.clone(), budget);
                    kept.insert(lower, id);
                }
            }
        }
        b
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
        // A cloud's id finds the model it names.
        for cloud in [
            "global.anthropic.claude-opus-5-5",
            "us.anthropic.claude-opus-5-5",
            "arn:aws:bedrock:us-east-1:111122223333:inference-profile/eu.anthropic.claude-opus-5-5",
            "claude-opus-5-5@20260101",
        ] {
            assert_eq!(t.lookup(cloud).unwrap().id, "claude-opus-5-5", "{cloud}");
        }
        assert!(t.lookup("us.amazon.nova-pro-v1:0").is_none());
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
    fn the_ledger_file_holds_no_registered_secret() {
        let secret = "osk-ledger-3c4d5e6f7a8b-planted";
        crate::secrets::Redactor::register(secret);
        let dir =
            std::env::temp_dir().join(format!("openstation-ledger-secret-{}", std::process::id()));
        let path = dir.join("usage.jsonl");
        let mut l = Ledger::load(Some(path.clone()));
        l.record(Entry {
            at: 20_808 * 86_400,
            provider: "anthropic".into(),
            model: "claude-opus-5-5".into(),
            chat: format!("a chat about {secret}"),
            usage: Usage::default(),
            cost: None,
        })
        .unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let _ = std::fs::remove_dir_all(dir);
        assert!(!text.contains(secret), "{text}");
        assert!(text.contains("a chat about ••••"), "{text}");
        assert!(!l.csv().contains(secret));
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

    /// A ledger of today's turns (`at` is in the day): each provider with
    /// its cost and tokens.
    fn spent(at: u64, turns: &[(&str, f64, u64)]) -> Ledger {
        let mut l = Ledger::load(None);
        for (i, (provider, cost, tokens)) in turns.iter().enumerate() {
            l.record(Entry {
                at: at + i as u64,
                provider: (*provider).into(),
                model: "m".into(),
                chat: "c1".into(),
                usage: Usage {
                    input: *tokens,
                    ..Usage::default()
                },
                cost: Some(*cost),
            })
            .unwrap();
        }
        l
    }

    #[test]
    fn provider_budget_stops_only_that_provider() {
        let at = 20_808 * 86_400 + 3600;
        // Anthropic spent $1.20 today, OpenAI $3.00.
        let l = spent(
            at,
            &[
                ("anthropic", 0.70, 10),
                ("openai", 3.0, 10),
                ("anthropic", 0.50, 10),
            ],
        );
        let mut b = Budgets::default();
        b.set(
            "anthropic",
            Budget {
                day_usd: Some(1.0),
                ..Budget::default()
            },
        );
        b.set(
            "OpenAI",
            Budget {
                day_usd: Some(10.0),
                ..Budget::default()
            },
        );
        // Anthropic is over its own day limit, counted on its turns only.
        assert_eq!(
            b.check(&l, "c1", "anthropic", at + 10),
            BudgetState::Over("anthropic today: $1.20 of $1.00".to_owned())
        );
        // OpenAI's $3.00 is under its $10.00; Anthropic's turns do not
        // count against it (the gauge holds OpenAI's own $3.00).
        assert_eq!(b.check(&l, "c1", "openai", at + 10), BudgetState::Fine);
        assert_eq!(
            b.of("openai")
                .unwrap()
                .check_scope(&l, "c1", Some("openai"), at + 10),
            BudgetState::Fine
        );
        let g = b
            .of("openai")
            .unwrap()
            .gauges(&l, "c1", Some("openai"), at + 10);
        assert_eq!(g.len(), 1);
        assert!((g[0].used - 3.0).abs() < 1e-12, "{g:?}");
        // A provider without limits of its own: only the total counts
        // (none set here).
        assert_eq!(b.check(&l, "c1", "gemini", at + 10), BudgetState::Fine);
        // Yesterday's spending does not count today.
        assert_eq!(
            b.check(&l, "c1", "anthropic", at + 86_400),
            BudgetState::Fine
        );
        // Setting no limit removes the provider's entry.
        b.set("ANTHROPIC", Budget::default());
        assert!(b.of("anthropic").is_none());
        assert_eq!(b.per_provider.len(), 1);
    }

    #[test]
    fn total_and_provider_worst_wins() {
        let at = 20_808 * 86_400 + 3600;
        let l = spent(at, &[("anthropic", 0.90, 900), ("openai", 3.0, 100)]);
        // Total: $3.90 of $4.00 today (near); anthropic: $0.90 of $0.50
        // (over): the provider's limit decides.
        let mut b = Budgets {
            total: Budget {
                day_usd: Some(4.0),
                ..Budget::default()
            },
            per_provider: BTreeMap::new(),
        };
        b.set(
            "anthropic",
            Budget {
                day_usd: Some(0.5),
                ..Budget::default()
            },
        );
        assert_eq!(
            b.check(&l, "c1", "anthropic", at + 5),
            BudgetState::Over("anthropic today: $0.90 of $0.50".to_owned())
        );
        // Total over ($3.90 of $3.00), the provider only near (900 of
        // 1000 tokens): the total decides, with its own words.
        b.total.day_usd = Some(3.0);
        b.set(
            "anthropic",
            Budget {
                day_tokens: Some(1_000),
                ..Budget::default()
            },
        );
        assert_eq!(
            b.check(&l, "c1", "anthropic", at + 5),
            BudgetState::Over("today: $3.90 of $3.00".to_owned())
        );
        // Both near: the one nearer its end (the total at 97.5 % beats the
        // provider's 90 %).
        b.total.day_usd = Some(4.0);
        assert_eq!(
            b.check(&l, "c1", "anthropic", at + 5),
            BudgetState::Warn("today: $3.90 of $4.00".to_owned())
        );
        b.total.day_usd = Some(4.5);
        assert_eq!(
            b.check(&l, "c1", "anthropic", at + 5),
            BudgetState::Warn("anthropic today: 900 of 1000 tokens".to_owned())
        );
        // Both well under.
        b.total.day_usd = Some(100.0);
        b.set(
            "anthropic",
            Budget {
                day_tokens: Some(100_000),
                ..Budget::default()
            },
        );
        assert_eq!(b.check(&l, "c1", "anthropic", at + 5), BudgetState::Fine);
    }

    #[test]
    fn budgets_json_keeps_each_provider_and_reads_old_files() {
        let mut b = Budgets {
            total: Budget {
                month_usd: Some(20.0),
                ..Budget::default()
            },
            per_provider: BTreeMap::new(),
        };
        b.set(
            "anthropic",
            Budget {
                day_usd: Some(5.0),
                chat_tokens: Some(200_000),
                ..Budget::default()
            },
        );
        let again = Budgets::from_json(Some(&b.total.to_json()), Some(&b.per_provider_json()));
        assert_eq!(again, b);
        // A file from before per-provider budgets: the total only.
        let old = Budgets::from_json(Some(&json!({"day_usd": 2.0})), None);
        assert_eq!(old.total.day_usd, Some(2.0));
        assert!(old.per_provider.is_empty());
        // An entry with no limit in it is not kept.
        let empty = Budgets::from_json(None, Some(&json!({"openai": {"day_usd": 0}})));
        assert!(empty.per_provider.is_empty() && empty.total.is_empty());
    }
}
