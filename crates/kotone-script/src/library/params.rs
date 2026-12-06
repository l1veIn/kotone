//! 入参校验、事件入参映射与草稿规范化。

use serde_json::{Map, Value};

use kotone_core::bus::Event;
use kotone_core::catalog::EventCatalog;

use crate::schedule::{MAX_NAME_CHARS, MAX_SOURCE_CHARS};
use crate::triggers::validate_on;

use super::analyze::tools_called;
use super::types::{
    is_automation_tool, is_image_id, AutomationBody, AutomationDraft, ParamKind, ParamSpec,
    DELAY_PARAM, MAX_CHOICES, MAX_DESCRIPTION_CHARS, MAX_LABEL_CHARS, MAX_PARAMS,
    MAX_TEXT_PARAM_CHARS,
};

pub(super) fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_lowercase())
        && name.len() <= 32
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
}

/// 与脚本引擎同一规则：字母、数字、空格、`+`，最多 32 个字符（宿主再精确解析）。
fn is_key_name(key: &str) -> bool {
    !key.trim().is_empty()
        && key.len() <= 32
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == ' ')
}

fn unit(v: Option<f64>) -> Option<f64> {
    v.filter(|v| v.is_finite() && (0.0..=1.0).contains(v))
}

fn check_value(spec: &ParamSpec, value: &Value) -> Result<Value, String> {
    let name = &spec.name;
    match &spec.kind {
        ParamKind::Number { min, max, integer } => {
            let n = value
                .as_f64()
                .filter(|n| n.is_finite())
                .ok_or_else(|| format!("参数 {name} 要是数字"))?;
            if *integer && n.fract() != 0.0 {
                return Err(format!("参数 {name} 要是整数"));
            }
            if min.is_some_and(|m| n < m) || max.is_some_and(|m| n > m) {
                return Err(format!(
                    "参数 {name} 超出范围（{} 到 {}）",
                    min.map_or("-∞".into(), |m| m.to_string()),
                    max.map_or("∞".into(), |m| m.to_string())
                ));
            }
            Ok(value.clone())
        }
        ParamKind::Text { max_length } => {
            let s = value
                .as_str()
                .ok_or_else(|| format!("参数 {name} 要是文字"))?;
            if s.chars().count() > *max_length as usize || s.chars().any(char::is_control) {
                return Err(format!(
                    "参数 {name} 超过 {max_length} 字或含有换行等控制字符"
                ));
            }
            Ok(value.clone())
        }
        ParamKind::Boolean => value
            .as_bool()
            .map(Value::Bool)
            .ok_or_else(|| format!("参数 {name} 要是 true 或 false")),
        ParamKind::Choice { options } => {
            let s = value
                .as_str()
                .ok_or_else(|| format!("参数 {name} 要是文字"))?;
            if options.iter().any(|o| o == s) {
                Ok(value.clone())
            } else {
                Err(format!("参数 {name} 只能是：{}", options.join(" / ")))
            }
        }
        ParamKind::Key => match value.as_str() {
            Some(key) if is_key_name(key) => Ok(Value::String(key.trim().into())),
            _ => Err(format!("参数 {name} 要是按键名，如 Q、Enter、Ctrl+Q")),
        },
        ParamKind::Region => {
            let get = |k: &str| unit(value.get(k).and_then(Value::as_f64));
            let (Some(x), Some(y), Some(w), Some(h)) = (get("x"), get("y"), get("w"), get("h"))
            else {
                return Err(format!(
                    "参数 {name} 要是区域 {{x, y, w, h}}（窗口比例 0 到 1）"
                ));
            };
            let extra = value.as_object().is_some_and(|o| o.len() != 4);
            if extra || w <= 0.0 || h <= 0.0 || x + w > 1.0001 || y + h > 1.0001 {
                return Err(format!(
                    "参数 {name} 的区域不合法：只能有 x、y、w、h，且不能超出窗口"
                ));
            }
            Ok(serde_json::json!({"x": x, "y": y, "w": w, "h": h}))
        }
        ParamKind::Color => {
            let get = |k: &str| value.get(k).and_then(Value::as_u64).filter(|v| *v <= 255);
            match (
                get("r"),
                get("g"),
                get("b"),
                value.as_object().map(Map::len),
            ) {
                (Some(r), Some(g), Some(b), Some(3)) => {
                    Ok(serde_json::json!({"r": r, "g": g, "b": b}))
                }
                _ => Err(format!("参数 {name} 要是颜色 {{r, g, b}}（0 到 255）")),
            }
        }
        ParamKind::Image => match value
            .as_object()
            .filter(|o| o.len() == 1)
            .and_then(|o| o.get("image"))
            .and_then(Value::as_str)
        {
            Some(id) if is_image_id(id) => Ok(serde_json::json!({"image": id})),
            _ => Err(format!(
                "参数 {name} 要是图片（{{png: base64}}，保存后变成 {{image: <编号>}}）"
            )),
        },
    }
}

/// 按声明校验调用时的入参：不认识的参数、缺少必填参数、类型或范围不对都报错；
/// 返回补上缺省值、规范化之后的入参。
pub fn validate_args(
    params: &[ParamSpec],
    given: &Map<String, Value>,
) -> Result<Map<String, Value>, String> {
    if let Some(unknown) = given.keys().find(|k| !params.iter().any(|p| &p.name == *k)) {
        return Err(format!("没有名为 {unknown} 的参数"));
    }
    let mut out = Map::new();
    for spec in params {
        let value = match given.get(&spec.name).filter(|v| !v.is_null()) {
            Some(value) => value,
            None => match &spec.default {
                Some(default) => default,
                None => return Err(format!("缺少参数 {}", spec.name)),
            },
        };
        out.insert(spec.name.clone(), check_value(spec, value)?);
    }
    Ok(out)
}

/// 几秒后再开始（ADR 045 D7，毫秒）：声明了数字参数 `delay_seconds` 的自动化，运行时就晚这么多秒开始
/// （以前只对播报有效）。和工具的 `delaySeconds` 相加，合计不超过 7 天由调度器查。
pub fn delay_ms(params: &[ParamSpec], args: &Map<String, Value>) -> u64 {
    let declared = params
        .iter()
        .any(|p| p.name == DELAY_PARAM && matches!(p.kind, ParamKind::Number { .. }));
    if !declared {
        return 0;
    }
    args.get(DELAY_PARAM)
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite() && *v > 0.0)
        .map(|v| (v * 1000.0) as u64)
        .unwrap_or(0)
}

/// `elapsedSeconds` → `elapsed_seconds`（参数名只能是小写字母、数字、下划线）。
pub(crate) fn snake(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_uppercase() {
            out.push('_');
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// 游戏事件触发时的入参（ADR 036 D6，事件是函数的输入）：和事件 `data` 字段同名的参数自动填上
/// （camelCase 字段对 snake_case 参数）。[`crate::runs::ProgramAction::check_ask`] 按同一个规矩认“从事件填进来的值”。
pub fn event_args(params: &[ParamSpec], event: &Event) -> Map<String, Value> {
    params
        .iter()
        .filter_map(|p| {
            event
                .fields()
                .find(|(k, _)| **k == p.name || snake(k) == p.name)
                .map(|(_, v)| (p.name.clone(), v.clone()))
        })
        .collect()
}

/// 插件带的自动化（实例，ADR 067 第 2 期）由事件触发时程序拿到的 `args`：声明过的参数（玩家调的值，没调过的是默认值），加上
/// 事件 `data` 的**全部**字段（camelCase 字段写成 snake_case，和 [`event_args`] 同一个规矩）；和参数同名的以参数为准（玩家调的
/// 不会被事件盖掉）。照 ADR 067 的示例：`args.side`、`args.champion` 是事件的，`args.whose` 是参数。事件里别人起的名字照样
/// 进不了 `ask()` 的话（[`crate::runs::ProgramAction::check_ask`] 看的是所有等于事件字段的值）。
pub fn instance_event_args(
    params: &[ParamSpec],
    event: &Event,
) -> Result<Map<String, Value>, String> {
    let mut args = validate_args(params, &Map::new())?;
    for (key, value) in event.fields() {
        args.entry(snake(key)).or_insert_with(|| value.clone());
    }
    Ok(args)
}

fn validate_params(params: &mut [ParamSpec]) -> Result<(), String> {
    if params.len() > MAX_PARAMS {
        return Err(format!("最多 {MAX_PARAMS} 个参数"));
    }
    for spec in params.iter_mut() {
        if !is_identifier(&spec.name) {
            return Err(format!(
                "参数名 {} 不合法：用小写字母开头，只含小写字母、数字、下划线",
                spec.name
            ));
        }
        spec.label = spec.label.trim().to_string();
        if spec.label.is_empty() {
            spec.label = spec.name.clone();
        }
        spec.description = spec.description.trim().to_string();
        if spec.label.chars().count() > MAX_LABEL_CHARS
            || spec.description.chars().count() > MAX_DESCRIPTION_CHARS
        {
            return Err(format!("参数 {} 的名字或说明太长", spec.name));
        }
        match &spec.kind {
            ParamKind::Number {
                min: Some(a),
                max: Some(b),
                ..
            } if a > b => {
                return Err(format!("参数 {} 的最小值大于最大值", spec.name));
            }
            ParamKind::Text { max_length }
                if *max_length == 0 || *max_length > MAX_TEXT_PARAM_CHARS =>
            {
                return Err(format!(
                    "参数 {} 的长度上限要在 1 到 {MAX_TEXT_PARAM_CHARS} 之间",
                    spec.name
                ));
            }
            ParamKind::Choice { options }
                if options.is_empty()
                    || options.len() > MAX_CHOICES
                    || options
                        .iter()
                        .any(|o| o.trim().is_empty() || o.chars().count() > MAX_LABEL_CHARS) =>
            {
                return Err(format!(
                    "参数 {} 要有 1 到 {MAX_CHOICES} 个选项，每个不超过 {MAX_LABEL_CHARS} 字",
                    spec.name
                ));
            }
            _ => {}
        }
        if let Some(default) = spec.default.clone().filter(|v| !v.is_null()) {
            spec.default = Some(check_value(spec, &default).map_err(|e| format!("缺省值：{e}"))?);
        } else {
            spec.default = None;
        }
    }
    let mut names: Vec<&str> = params.iter().map(|p| p.name.as_str()).collect();
    names.sort_unstable();
    if names.windows(2).any(|w| w[0] == w[1]) {
        return Err("参数名重复".into());
    }
    Ok(())
}

impl AutomationDraft {
    /// 检查并整理。游戏事件触发按合并后的事件目录 `events` 认名字（本体的 `game.*` 加插件登记的）。
    /// 旧写法在解析时已经转成程序；程序的语法由桌面端（脚本引擎）查。
    pub(super) fn normalized(mut self, events: &EventCatalog) -> Result<Self, String> {
        self.name = self.name.trim().to_string();
        self.description = self.description.trim().to_string();
        if self.name.is_empty() || self.name.chars().count() > MAX_NAME_CHARS {
            return Err(format!("自动化名字不能为空，最多 {MAX_NAME_CHARS} 字"));
        }
        if self.description.chars().count() > MAX_DESCRIPTION_CHARS {
            return Err(format!("说明最多 {MAX_DESCRIPTION_CHARS} 字"));
        }
        validate_params(&mut self.params)?;
        if let Some(schedule) = &mut self.schedule {
            schedule.cron = schedule.cron.trim().to_string();
            crate::schedule::cron::Cron::parse(&schedule.cron)?;
            validate_args(&self.params, &schedule.args)?;
        }
        if let Some(on) = &self.on {
            self.on = Some(validate_on(
                on,
                events,
                &crate::when::LuauConditions::default(),
            )?);
        }
        let AutomationBody::Program(program) = &mut self.action;
        program.source = program.source.trim().to_string();
        let chars = program.source.chars().count();
        if chars == 0 || chars > MAX_SOURCE_CHARS {
            return Err(format!("自动化内容为空或超过 {MAX_SOURCE_CHARS} 字"));
        }
        for tool in tools_called(&program.source)? {
            if is_automation_tool(&tool) {
                return Err(format!(
                    "程序里不能调自动化自己的工具（{tool}）：会绕圈，也能绕过确认"
                ));
            }
        }
        Ok(self)
    }
}
