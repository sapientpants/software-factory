//! What a session used, as its stream shows it: the records of BUD-4 and
//! BUD-10, its turns (BUD-6), the running figure of its spend (BUD-3) and
//! what it says of the plan (BUD-9).

use std::collections::{BTreeMap, BTreeSet};

use factory_agent::event::{AgentEvent, ResultMessage, UsageSource};
use factory_core::config::PriceRow;
use factory_core::usage::{PlanWindow, RateLimit, SpendKind, Usage, UsageBatch, UsageRecord};
use serde_json::Value;

/// The model of an `assistant` line that the CLI writes itself, for an API
/// error for one, and that no model call made (BUD-6).
const SYNTHETIC: &str = "<synthetic>";

/// The price table, for a session whose model has a row in it (BUD-3).
#[derive(Debug, Clone, Copy)]
pub struct Prices<'a> {
    table: &'a BTreeMap<String, PriceRow>,
    model: &'a str,
    row: &'a PriceRow,
}

impl<'a> Prices<'a> {
    /// The prices of `table` for a session on `model`, or none where the
    /// table has no row for it: the host starts no such session (BUD-3).
    #[must_use]
    pub fn new(table: &'a BTreeMap<String, PriceRow>, model: &'a str) -> Option<Self> {
        let row = table.get(model)?;
        Some(Self { table, model, row })
    }

    /// A call of the main loop on `model`, with the price of the session's
    /// model where that one has none.
    fn main_loop(&self, model: &str, tokens: Tokens) -> Usage {
        tokens.priced(self.table.get(model).unwrap_or(self.row))
    }

    /// A subagent's call on `model`, without dollars where it has no price
    /// (BUD-3).
    fn subagent(&self, model: &str, tokens: Tokens) -> Usage {
        self.table
            .get(model)
            .map_or_else(|| tokens.usage(), |row| tokens.priced(row))
    }
}

/// The tokens of a call, of the five kinds that a price is for.
#[derive(Debug, Clone, Copy, Default)]
struct Tokens {
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write_5m: u64,
    cache_write_1h: u64,
}

impl Tokens {
    /// The counts of an `assistant` line or of a `message_delta`. A cache
    /// write whose lifetime is not given has the dearer one.
    fn read(usage: &Value) -> Self {
        let write_5m = number(&usage["cache_creation"]["ephemeral_5m_input_tokens"]);
        Self {
            input: number(&usage["input_tokens"]),
            output: number(&usage["output_tokens"]),
            cache_read: number(&usage["cache_read_input_tokens"]),
            cache_write_5m: write_5m,
            cache_write_1h: number(&usage["cache_creation_input_tokens"]).saturating_sub(write_5m),
        }
    }

    fn usage(self) -> Usage {
        Usage {
            input_tokens: self.input,
            output_tokens: self.output,
            cache_read_tokens: self.cache_read,
            cache_write_tokens: self.cache_write_5m.saturating_add(self.cache_write_1h),
            micro_usd: 0,
        }
    }

    /// Its usage with its dollars. A price in dollars per million tokens is
    /// one in millionths of a dollar per token.
    fn priced(self, row: &PriceRow) -> Usage {
        let micro_usd: f64 = [
            (self.input, row.input),
            (self.output, row.output),
            (self.cache_read, row.cache_read),
            (self.cache_write_5m, row.cache_write_5m),
            (self.cache_write_1h, row.cache_write_1h),
        ]
        .into_iter()
        .map(|(tokens, price)| tokens as f64 * price.get())
        .sum();
        Usage {
            micro_usd: whole(micro_usd),
            ..self.usage()
        }
    }
}

/// A call of the main loop whose `assistant` lines and `message_delta` were
/// not both read yet.
#[derive(Debug)]
struct Call {
    id: Option<String>,
    model: String,
    assistant: Option<Tokens>,
    delta: Option<Tokens>,
}

/// What was read of one session's usage.
#[derive(Debug)]
pub(super) struct Meter<'a> {
    prices: Prices<'a>,
    /// The message ids of the calls, of the main loop and of its subagents
    /// (BUD-6).
    calls: BTreeSet<Option<String>>,
    /// The call of the main loop that is under way.
    open: Option<Call>,
    /// What the calls of the main loop used, for each model.
    main_loop: BTreeMap<String, Usage>,
    /// What the lines of the subagents' calls show, for each model: no
    /// output, which they do not give (BUD-10).
    subagents: BTreeMap<String, Usage>,
    /// The last `result` line.
    result: Option<ResultMessage>,
    /// What no batch held yet.
    pending: UsageBatch,
}

impl<'a> Meter<'a> {
    pub(super) fn new(prices: Prices<'a>) -> Self {
        Self {
            prices,
            calls: BTreeSet::new(),
            open: None,
            main_loop: BTreeMap::new(),
            subagents: BTreeMap::new(),
            result: None,
            pending: UsageBatch::default(),
        }
    }

    /// Reads `event`.
    pub(super) fn read(&mut self, event: &AgentEvent) {
        match event {
            AgentEvent::Usage {
                source,
                parent,
                message_id,
                model,
                usage,
            } if model.as_deref() != Some(SYNTHETIC) => {
                let model = model.as_deref().unwrap_or(self.prices.model);
                let tokens = Tokens::read(usage);
                if parent.is_some() {
                    self.subagent(message_id, model, tokens);
                } else {
                    self.main_loop(*source, message_id, model, tokens);
                }
            }
            AgentEvent::RateLimited { info } => self.pending.rate_limits.push(rate_limit(info)),
            AgentEvent::Result(result) => self.result = Some(result.clone()),
            _ => {}
        }
    }

    /// A subagent's call has no `message_delta`, and each of its lines holds
    /// the same counts.
    fn subagent(&mut self, id: &Option<String>, model: &str, tokens: Tokens) {
        if self.calls.insert(id.clone()) {
            let tokens = Tokens {
                output: 0,
                ..tokens
            };
            let usage = self.prices.subagent(model, tokens);
            add(&mut self.subagents, model, usage);
        }
    }

    fn main_loop(&mut self, source: UsageSource, id: &Option<String>, model: &str, tokens: Tokens) {
        if self.calls.insert(id.clone()) {
            self.close();
            self.open = Some(Call {
                id: id.clone(),
                model: model.to_owned(),
                assistant: None,
                delta: None,
            });
        }
        // A line of a call that has its record already adds nothing to it.
        let Some(call) = self.open.as_mut().filter(|call| call.id == *id) else {
            return;
        };
        match source {
            UsageSource::Assistant => call.assistant = Some(tokens),
            UsageSource::MessageDelta => call.delta = Some(tokens),
        }
        if call.assistant.is_some() && call.delta.is_some() {
            self.close();
        }
    }

    /// Makes the record of the open call, of what was read of it: one that
    /// was cut off has no `message_delta`, and its placeholder stands.
    fn close(&mut self) {
        let Some(call) = self.open.take() else {
            return;
        };
        let input = call.assistant.or(call.delta).unwrap_or_default();
        let output = call.delta.unwrap_or(input).output;
        let usage = self
            .prices
            .main_loop(&call.model, Tokens { output, ..input });
        add(&mut self.main_loop, &call.model, usage);
        self.record(call.model, SpendKind::Call, usage);
    }

    fn record(&mut self, model: String, kind: SpendKind, usage: Usage) {
        self.pending
            .records
            .push(UsageRecord { model, kind, usage });
    }

    /// The turns so far.
    pub(super) fn turns(&self) -> u64 {
        self.calls.len().try_into().unwrap_or(u64::MAX)
    }

    /// The running figure, in millionths of a dollar (BUD-3).
    pub(super) fn micro_usd(&self) -> u64 {
        sum(self.main_loop.values().chain(self.subagents.values())).micro_usd
    }

    /// Whether there is something for a batch.
    pub(super) fn has_batch(&self) -> bool {
        !self.pending.is_empty()
    }

    /// What was read since the last batch.
    pub(super) fn batch(&mut self) -> UsageBatch {
        std::mem::take(&mut self.pending)
    }

    /// Makes the records that only the end of the session gives, and gives
    /// what the session used: the figures of its last `result`, or the sum
    /// of its records where there is none.
    pub(super) fn finish(&mut self) -> Usage {
        self.close();
        let totals = self.result.as_ref().and_then(Totals::read);
        let mut all = sum(self.main_loop.values());
        for (model, seen) in std::mem::take(&mut self.subagents) {
            let main_loop = self.main_loop.get(&model).copied().unwrap_or_default();
            let total = totals.as_ref().and_then(|totals| totals.models.get(&model));
            let usage = total.map_or(seen, |total| total.less(main_loop));
            all = all.plus(usage);
            self.record(model, SpendKind::SubagentRemainder, usage);
        }
        totals.map_or(all, |totals| Usage {
            micro_usd: totals.micro_usd,
            ..sum(totals.models.values())
        })
    }
}

/// What a `result` line says of its session so far (BUD-4).
struct Totals {
    micro_usd: u64,
    models: BTreeMap<String, Usage>,
}

impl Totals {
    /// Those of `result`, or none where it lacks them.
    fn read(result: &ResultMessage) -> Option<Self> {
        let models = result.raw["modelUsage"].as_object()?.iter();
        Some(Self {
            micro_usd: micro(&result.raw["total_cost_usd"])?,
            models: models
                .map(|(model, usage)| {
                    let usage = Usage {
                        input_tokens: number(&usage["inputTokens"]),
                        output_tokens: number(&usage["outputTokens"]),
                        cache_read_tokens: number(&usage["cacheReadInputTokens"]),
                        cache_write_tokens: number(&usage["cacheCreationInputTokens"]),
                        micro_usd: micro(&usage["costUSD"]).unwrap_or_default(),
                    };
                    (model.clone(), usage)
                })
                .collect(),
        })
    }
}

/// What a `rate_limit_info` shows (BUD-8, BUD-9), in the shape of P-22.
pub(super) fn rate_limit(info: &Value) -> RateLimit {
    let text = |field: &str| info[field].as_str().map(str::to_owned);
    let window = text("rateLimitType");
    RateLimit {
        status: text("status"),
        resets_at: info["resetsAt"].as_u64(),
        windows: info["unifiedWindows"]
            .as_object()
            .into_iter()
            .flatten()
            .map(|(name, window)| PlanWindow {
                name: name.clone(),
                utilisation_millionths: micro(&window["utilization"]),
                resets_at: window["resetsAt"].as_u64(),
            })
            .collect(),
        credits: text("overageStatus"),
        credits_in_use: info["isUsingOverage"] == true || window.as_deref() == Some("overage"),
        window,
    }
}

fn add(usages: &mut BTreeMap<String, Usage>, model: &str, usage: Usage) {
    let sum = usages.entry(model.to_owned()).or_default();
    *sum = sum.plus(usage);
}

fn sum<'a>(usages: impl Iterator<Item = &'a Usage>) -> Usage {
    usages.fold(Usage::default(), |sum, usage| sum.plus(*usage))
}

/// A count, or 0 where there is none.
fn number(value: &Value) -> u64 {
    value.as_u64().unwrap_or_default()
}

/// A number in millionths.
fn micro(value: &Value) -> Option<u64> {
    value.as_f64().map(|value| whole(value * 1e6))
}

/// The nearest whole number that is not negative: the cast saturates.
pub(super) fn whole(value: f64) -> u64 {
    value.round() as u64
}
