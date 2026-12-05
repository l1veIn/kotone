//! 插件用到的宿主（第 4 步 8d-1，ADR 068）：插件自己的一个小接口，只有英雄联盟真用到的那几样。插件的代码只经它用宿主——
//! 插件桥那一份实现它（[`crate::plugin`] 的 `BridgeHost`；8d-2b 以前旧插件表那一层也实现过，包着旧契约，8d-2b 删了）；测试里的
//! 假宿主也实现它（不连真客户端、不起真进程快照）。
//!
//! 工具结果、截图识别的一行字、本地文字识别的状态也是插件自己的类型（和旧契约里的同样子，旧那一层换过去）。

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// 宿主交给插件的东西。
pub trait Host: Send + Sync {
    /// 插件开着没有。
    fn enabled(&self) -> bool;
    /// 宿主已经不要这个插件了（插件桥断了：插件被关掉、Kotone 退出）：后台循环到这里就停（第 4 步 8d-2a；旧插件表的插件跟着
    /// Kotone 一起停，一直是 false）。
    fn closed(&self) -> bool {
        false
    }
    /// 数据源现在能不能用（`[[sources]]` 的 id；不能用时带原因，给伙伴和插件页看，免得她编战绩；ADR 068）。插件桥那一份报给
    /// 宿主（`source.status`，变了才报）；旧插件表没有这一项，什么都不做。
    fn source_status(&self, _source: &str, _available: bool, _reason: Option<&str>) {}
    /// 整块覆盖插件自己的状态表（ADR 075 的 `state.put`，命名空间 `lol`；第 4 步 8d-3）：插件桥那一份按先后发给宿主（和事件、
    /// 数据源状态同一个队）；别的什么都不做。
    fn state_put(&self, _value: Value) {}
    /// 插件里的某个数据开关（清单 `[[sources]]` 的 id）开着没有（插件关着时也是关）。
    fn source_enabled(&self, source: &str) -> bool;
    /// 插件自带的某条自动化（`automations/<name>.luau` 的文件名）开着没有（收尾小修 11f）：插件桥那一份照宿主的通知答
    /// （那条关着、玩家从它复制的那条也关着才是 false）；宿主没说过、测试的假宿主默认开着（和以前一样）。
    fn automation_enabled(&self, name: &str) -> bool {
        let _ = name;
        true
    }
    /// Kotone 的版本（告诉 OP.GG 是哪个应用在用它的接口）。
    fn app_version(&self) -> String {
        String::new()
    }
    /// 插件自己的设置（没有时是空对象）。
    fn settings(&self) -> Value;
    /// 合并进插件自己的设置（对象按字段合并，其余整个替换）。
    fn update_settings(&self, patch: Value) -> Result<(), String> {
        let _ = patch;
        Err("这里不能改设置".to_string())
    }
    /// 插件自己的存储目录（用时才建）。
    fn data_dir(&self) -> PathBuf;
    /// 在 Kotone 的异步运行时里跑一个后台任务。
    fn spawn(&self, task: BoxFuture<'static, ()>);
    /// 叫这个名字的进程（不分大小写）的 pid（真的那一份是 [`crate::system::pids_by_name`]）。
    fn process_ids(&self, exe: &str) -> Vec<u32>;
    /// 某个进程的命令行（读不到时 None；真的那一份是 [`crate::system::command_line`]）。
    fn process_command_line(&self, pid: u32) -> Option<String>;
    /// 报一件事（`lol.<名字>`，清单 `[[events]]` 里登记过的）。
    fn game_event(
        &self,
        game: &str,
        kind: &str,
        source: &str,
        data: Map<String, Value>,
        game_time: Option<f64>,
    );
    /// 经 Kotone 唯一的发话入口发到游戏（`lol.shout`；`channel`：`team` / `all`，None = 默认频道）。成了返回入口的结果。
    fn send_to_game(
        &self,
        text: &str,
        channel: Option<&str>,
    ) -> BoxFuture<'static, Result<Value, String>> {
        let _ = (text, channel);
        Box::pin(async { Err("这里不能发到游戏".to_string()) })
    }
    /// 截前台窗口的一块（客户区比例 `[x, y, w, h]`）识别文字；前台不是 `process` 的窗口时不截。`local_only`：固定用本地模型。
    fn screen_text(
        &self,
        process: &str,
        region: [f64; 4],
        local_only: bool,
    ) -> BoxFuture<'static, Result<Vec<ScreenText>, String>> {
        let _ = (process, region, local_only);
        Box::pin(async { Err("这里没有截图识别".to_string()) })
    }
    /// 本地文字识别能不能用（要快：只核对文件）。
    fn local_ocr(&self) -> LocalOcr {
        LocalOcr::Failed {
            reason: "这里没有本地文字识别".to_string(),
        }
    }
    /// 下载 [`LocalOcr::Missing`] 里推荐的本地文字识别模型（只在玩家点了页面上的“下载”时调）。
    fn download_local_ocr(&self) -> BoxFuture<'static, Result<(), String>> {
        Box::pin(async { Err("这里不能下载文字识别模型".to_string()) })
    }
}

/// 工具结果（照 MCP 的 `CallToolResult`）。
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolResult {
    /// 给她的：只有这份进她的上下文，要短。
    pub content: Value,
    /// 给页面的数据。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub structured_content: Option<Value>,
    /// 用哪个页面显示。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ui: Option<UiRef>,
}

/// 显示结果的页面。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct UiRef {
    pub uri: String,
    #[serde(skip_serializing_if = "Value::is_null")]
    pub params: Value,
}

impl ToolResult {
    /// 只有给她的那份。
    pub fn content(content: Value) -> Self {
        Self {
            content,
            structured_content: None,
            ui: None,
        }
    }

    /// 带页面：`data` 给页面，`uri` 显示它。
    pub fn with_page(mut self, uri: &str, data: Value) -> Self {
        self.structured_content = Some(data);
        self.ui = Some(UiRef {
            uri: uri.into(),
            params: Value::Null,
        });
        self
    }
}

/// 截图识别出来的一行字：位置是前台窗口客户区的比例 `[x, y, w, h]`。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScreenText {
    pub text: String,
    pub rect: [f64; 4],
}

/// 本地文字识别能不能用。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum LocalOcr {
    /// 能用：用的是这个本地模型（清单 id 和名字）。
    #[serde(rename_all = "camelCase")]
    Ready { model: String, name: String },
    /// 一个能用的本地模型都没装：推荐下载这个（清单 id、名字、一共多少字节）。
    #[serde(rename_all = "camelCase")]
    Missing {
        model: String,
        name: String,
        bytes: u64,
    },
    /// 用不了（原因，玩家看得懂的一句）。
    #[serde(rename_all = "camelCase")]
    Failed { reason: String },
}
