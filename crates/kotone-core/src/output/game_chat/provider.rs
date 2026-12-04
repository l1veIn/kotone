//! 插件发聊天没发成时的原因（ADR 041 D3 第 2 期定的回执，外部 Agent 认 `stopped.code`，单向门）。
//!
//! 以前这里还有游戏插件提供的发法：老插件表清单的 `[[send_to_game]]`（`SendToGameSpec`）、`Plugin::send_to_game` 和入口看到的
//! `ChatProvider`（前台是登记的窗口就交给插件，不按键）。第 4 步 8d-2b 英雄联盟搬上插件桥，改成清单 `[[methods]]` 里带
//! `windows` 的选人阶段方法（8c 的窗口方法，[`super::GameChat`] 回调插件桥），老的那一套没人用了，8d-3 删掉（ADR 068）。
//! 回执照旧：插件方法在 `structuredContent.code` 里写这里认得的种类，入口照它回 `ChatFailure::Provider`。

/// 没发（或没发完）的原因。`code` 给记录和外部 Agent；`message` 给玩家和她看：怎么了、下一步怎么办（原则 21）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatStop {
    pub code: StopCode,
    pub message: String,
}

impl ChatStop {
    pub fn new(code: StopCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for ChatStop {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

/// 原因的种类：封闭的一组，外部 Agent 认这些值（`stopped.code`，单向门，ADR 041 第 2 期）。插件的具体情况写在
/// `message` 里。名字不带哪个游戏：`client` 指“游戏客户端”。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StopCode {
    /// 现在这里没有能发的聊天（不在房间 / 选英雄里、聊天还没连上、在对局里、在结算）
    NoChatHere,
    /// 这里没有要的频道（和第 1 期同一个值）
    NoSuchChannel,
    /// 连不上游戏客户端
    ClientUnavailable,
    /// 客户端回了错误，没发
    ClientRejected,
    /// 客户端在期限内没回话：可能已经发出去了
    ClientNoReply,
    /// 来不及在截止时间前发（和第 1 期同一个值）
    TimeUp,
    /// 取消了（和第 1 期同一个值）
    Cancelled,
}

impl StopCode {
    /// 全部的值（[`Self::from_code`] 照这一份认）。
    pub const ALL: [StopCode; 7] = [
        Self::NoChatHere,
        Self::NoSuchChannel,
        Self::ClientUnavailable,
        Self::ClientRejected,
        Self::ClientNoReply,
        Self::TimeUp,
        Self::Cancelled,
    ];

    /// `noChatHere` 这样的值 → 种类；不认的回 None（插件桥的方法回的 `code`，第 4 步 8c 评审）。
    pub fn from_code(code: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.as_str() == code)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoChatHere => "noChatHere",
            Self::NoSuchChannel => "noSuchChannel",
            Self::ClientUnavailable => "clientUnavailable",
            Self::ClientRejected => "clientRejected",
            Self::ClientNoReply => "clientNoReply",
            Self::TimeUp => "timeUp",
            Self::Cancelled => "cancelled",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stop_codes_keep_their_names() {
        // 单向门：外部 Agent 认这些值
        let all = [
            (StopCode::NoChatHere, "noChatHere"),
            (StopCode::NoSuchChannel, "noSuchChannel"),
            (StopCode::ClientUnavailable, "clientUnavailable"),
            (StopCode::ClientRejected, "clientRejected"),
            (StopCode::ClientNoReply, "clientNoReply"),
            (StopCode::TimeUp, "timeUp"),
            (StopCode::Cancelled, "cancelled"),
        ];
        for (code, name) in all {
            assert_eq!(code.as_str(), name);
        }
        assert_eq!(
            ChatStop::new(StopCode::NoChatHere, "进房间以后再发").to_string(),
            "进房间以后再发"
        );
    }
}
