//! 用量与费用（[`kotone_core::usage`]）的桌面端接线：每次花钱的调用记一行，界面和工具读汇总。
//!
//! 记账失败只写日志，不影响正在做的事；只记数字和模型名，不记内容。

use kotone_ai::agent::{now_ms, TokenUsage};
use kotone_core::usage::{self, UsageKind, UsageLedger, UsageRecord};
use serde_json::{json, Value};
use tauri::{AppHandle, Manager};

/// 启动时打开账本（`<KOTONE_HOME>/usage.jsonl`）；之后各处的在线调用都记到这里。
pub fn start() {
    usage::enable(UsageLedger::default_path());
}

fn append(record: UsageRecord) {
    usage::record(record);
}

/// 一次模型调用（她的一轮、压缩、复盘……），`source` 是谁花的（ADR 067）。
pub fn record_model(
    kind: UsageKind,
    provider: &str,
    model: &str,
    conversation: &str,
    source: &kotone_core::catalog::Caller,
    usage: &TokenUsage,
) {
    let (cost, currency) = match (usage.cost, &usage.currency, usage.cost_usd) {
        (Some(cost), Some(currency), _) => (Some(cost), currency.clone()),
        (_, _, Some(usd)) => (Some(usd), "USD".to_string()),
        _ => (None, String::new()),
    };
    append(UsageRecord {
        at_ms: now_ms(),
        kind: Some(kind),
        provider: provider.to_string(),
        model: model.to_string(),
        conversation: (!conversation.is_empty()).then(|| conversation.to_string()),
        source: Some(source.clone()),
        input_tokens: usage.input_tokens,
        cache_hit_tokens: usage.cached_input_tokens,
        output_tokens: usage.output_tokens,
        reasoning_tokens: usage.reasoning_tokens,
        cost,
        currency,
        ..Default::default()
    });
}

/// 同 [`record_model`]，明确记到某段对话的某一轮（交给后台的事：记到派它出去的那一轮，ADR 029 第二期），
/// 并标成后台的（每轮的页脚里单独显示“后台 ¥…”）；算 `owner.source` 花的。
pub fn record_model_for(
    kind: UsageKind,
    provider: &str,
    model: &str,
    owner: &usage::Owner,
    usage: &TokenUsage,
) {
    append(model_record_for(kind, provider, model, owner, usage));
}

/// [`record_model_for`] 记下的那一条（记给 `owner`：哪段主会话、哪一轮、谁的）。
pub(crate) fn model_record_for(
    kind: UsageKind,
    provider: &str,
    model: &str,
    owner: &usage::Owner,
    usage: &TokenUsage,
) -> UsageRecord {
    let (cost, currency) = match (usage.cost, &usage.currency, usage.cost_usd) {
        (Some(cost), Some(currency), _) => (Some(cost), currency.clone()),
        (_, _, Some(usd)) => (Some(usd), "USD".to_string()),
        _ => (None, String::new()),
    };
    UsageRecord {
        at_ms: now_ms(),
        kind: Some(kind),
        provider: provider.to_string(),
        model: model.to_string(),
        conversation: Some(owner.conversation.clone()),
        turn: owner.turn,
        background: true,
        source: Some(owner.source.clone()),
        input_tokens: usage.input_tokens,
        cache_hit_tokens: usage.cached_input_tokens,
        output_tokens: usage.output_tokens,
        reasoning_tokens: usage.reasoning_tokens,
        cost,
        currency,
        ..Default::default()
    }
}

fn totals_json(t: &usage::UsageTotals) -> Value {
    json!({
        "requests": t.requests,
        "inputTokens": t.input_tokens,
        "cacheHitTokens": t.cache_hit_tokens,
        "outputTokens": t.output_tokens,
        "characters": t.characters,
        "audioMs": t.audio_ms,
        "images": t.images,
        "hitRate": t.hit_rate(),
        "cost": t.cost,
        "unpriced": t.unpriced,
    })
}

/// 本月按来源（ADR 067）：每组 `{group: {kind, id?, name?}, totals, items: [{source, totals}]}`，`source` 是 ADR 057 的
/// 调用方（旧记录没有来源：null，组是 `legacy`）。名字（插件名、自动化名）由界面去查。
fn by_source_json(list: &[usage::SourceUsage]) -> Vec<Value> {
    list.iter()
        .map(|g| {
            json!({
                "group": g.group,
                "totals": totals_json(&g.totals),
                "items": g.items.iter().map(|(source, t)| json!({"source": source, "totals": totals_json(t)})).collect::<Vec<_>>(),
            })
        })
        .collect()
}

/// 今天、本月、本月按用途 / 按模型 / 按来源、最近 30 天（界面「用量」和工具 `usage.summary` 共用）。按来源那一份里，
/// 自动化库里没有的自动化 id（临时程序的执行 id `run-12`、删掉了的）按作者合成一项“临时程序”（[`usage::fold_adhoc`]）。
pub fn summary(app: &AppHandle) -> Value {
    let saved: std::collections::HashSet<String> = crate::automation::saved_list(app)
        .into_iter()
        .map(|a| a.id)
        .collect();
    summary_with(|id| saved.contains(id))
}

fn summary_with(saved: impl Fn(&str) -> bool) -> Value {
    let now = now_ms();
    let records = usage::global()
        .map(|l| l.read_since(usage::summary_since(now)))
        .unwrap_or_default();
    let mut s = usage::summarize(&records, now);
    s.by_source = usage::fold_adhoc(std::mem::take(&mut s.by_source), saved);
    json!({
        "today": totals_json(&s.today),
        "month": totals_json(&s.month),
        "byKind": s.by_kind.iter().map(|(kind, t)| json!({"kind": kind, "label": kind.label(), "totals": totals_json(t)})).collect::<Vec<_>>(),
        "byModel": s.by_model.iter().map(|(model, t)| json!({"model": model, "totals": totals_json(t)})).collect::<Vec<_>>(),
        "bySource": by_source_json(&s.by_source),
        "days": s.days.iter().map(|d| json!({
            "day": d.day,
            "totals": totals_json(&d.totals),
            "byKind": d.by_kind.iter().map(|(kind, t)| json!({"kind": kind, "label": kind.label(), "totals": totals_json(t)})).collect::<Vec<_>>(),
            "byModel": d.by_model.iter().map(|(model, t)| json!({"model": model, "totals": totals_json(t)})).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "priceSource": s.price_source,
        "note": "费用按 Kotone 内置的价格表估算（DeepSeek 分高峰 / 空闲时段，节假日按工作日算，会略偏高），以服务商账单为准；没有价格的模型只记 token。",
        "ledger": usage::global().map(|l| l.path().display().to_string()),
    })
}

fn by_category_json(list: &[(usage::CostCategory, usage::UsageTotals)]) -> Vec<Value> {
    list.iter()
        .map(|(category, t)| json!({"category": category, "label": category.label(), "totals": totals_json(t)}))
        .collect()
}

/// 一段对话的费用（玩家要求，2026-11-20）：整段按类别（对话 / 语音 / 读屏 / 搜索），
/// 以及每一轮的（`turn` = 那一轮玩家那句话的时间，聊天里每轮的页脚用）。`since_ms`：从哪天读起
/// （对话开始的时间），不用读整本账。
pub fn conversation(id: &str, since_ms: u64) -> Value {
    let records = usage::global()
        .map(|l| l.read_since(since_ms))
        .unwrap_or_default();
    let costs = usage::conversation_costs(&records, id);
    json!({
        "conversationId": id,
        "total": by_category_json(&costs.total),
        "turns": costs.turns.iter().map(|(turn, by)| json!({"turn": turn, "byCategory": by_category_json(by)})).collect::<Vec<_>>(),
    })
}

#[tauri::command]
pub fn usage_summary(app: AppHandle) -> Value {
    summary(&app)
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageBalance {
    connection_name: String,
    balances: Vec<kotone_ai::agent::deepseek::BalanceAmount>,
}

/// 用量详情打开时才查询余额，聊天里的今日花费照旧从本机账本读取。
#[tauri::command]
pub async fn usage_balance(app: AppHandle) -> Result<Option<UsageBalance>, String> {
    let settings = app
        .state::<crate::SharedState>()
        .settings
        .read()
        .unwrap()
        .clone();
    let Ok(connection) = crate::companion::companion::connection_ready(&app, &settings) else {
        return Ok(None);
    };
    let balances = kotone_ai::agent::deepseek::account_balance(&connection).await?;
    Ok(balances.map(|balances| UsageBalance {
        connection_name: connection.display_name,
        balances,
    }))
}

#[tauri::command]
pub fn usage_conversation(id: String, since_ms: Option<u64>) -> Value {
    conversation(&id, since_ms.unwrap_or(0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use kotone_core::catalog::caller::{Author, Caller};

    /// 「用量」页拿到的按来源分组（ADR 067）：组写明是哪一类（插件带 id、外部 Agent 带名字），组里每一方带 ADR 057 的调用方；
    /// 旧记录的来源是 null，组是 `legacy`。
    #[test]
    fn usage_by_source_reaches_the_page_as_groups() {
        let record = |source: Option<Caller>| UsageRecord {
            at_ms: 1,
            kind: Some(UsageKind::Chat),
            cost: Some(0.1),
            currency: "CNY".into(),
            source,
            ..Default::default()
        };
        let records = vec![
            record(Some(Caller::plugin("lol"))),
            record(Some(Caller::automation(
                "lol.enemy-item",
                Author::Plugin { id: "lol".into() },
            ))),
            record(Some(Caller::external_agent("Claude"))),
            record(None),
        ];
        let json = Value::Array(by_source_json(&usage::by_source(&records)));
        assert_eq!(json[0]["group"], json!({"kind": "plugin", "id": "lol"}));
        assert_eq!(
            json[0]["items"][0]["source"],
            json!({"kind": "plugin", "id": "lol"})
        );
        assert_eq!(
            json[0]["items"][1]["source"],
            json!({"kind": "automation", "id": "lol.enemy-item", "author": {"kind": "plugin", "id": "lol"}})
        );
        assert_eq!(json[0]["totals"]["requests"], 2);
        assert_eq!(
            json[1]["group"],
            json!({"kind": "externalAgent", "name": "Claude"})
        );
        assert_eq!(json[2]["group"], json!({"kind": "legacy"}));
        assert_eq!(json[2]["items"][0]["source"], Value::Null);
    }
}
