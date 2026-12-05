//! 内置插件升级时给“0.2.0 变了什么”那一页的一句话（ADR 072）：写这句话的地方就说它算哪一类（[`Kind`]），Kotone 记进
//! `upgrade-notes.json` 时照它，不再照说法猜（第 4 步 10b 审查）。只给 Kotone 自带插件的 `upgrade` 模块用，不是插件标准的一部分；
//! 不依赖 `kotone-core`（本体那边是 `kotone_core::upgrade::notes::Said`，外壳按 [`Kind::name`] 对上）。
//!
//! [`Said`] 当字符串用（`Deref<Target = str>`、和 `&str` / `String` 比、`join`），以前拿 `Vec<String>` 写的断言照旧成立。

use std::borrow::Borrow;
use std::fmt;
use std::ops::Deref;

/// 一句话算哪一类。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// 照搬了的（照旧能用，搬到了新地方也照旧）。
    Carried,
    /// 恢复了默认的、去掉了的、不会再有的。
    Reset,
    /// 别的变化：换了写法、要玩家去哪里点一下才照旧。
    Changed,
    /// 出错了（没搬成、没存上）。
    Error,
}

impl Kind {
    /// `upgrade-notes.json` 里的写法（和 `kotone_core::upgrade::notes::Kind` 的一样）。
    pub fn name(self) -> &'static str {
        match self {
            Kind::Carried => "carried",
            Kind::Reset => "reset",
            Kind::Changed => "changed",
            Kind::Error => "error",
        }
    }
}

/// 一句话和它算哪一类。
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Said {
    pub kind: Kind,
    pub what: String,
}

impl Said {
    pub fn new(kind: Kind, what: impl Into<String>) -> Self {
        Self {
            kind,
            what: what.into(),
        }
    }

    pub fn carried(what: impl Into<String>) -> Self {
        Self::new(Kind::Carried, what)
    }

    pub fn reset(what: impl Into<String>) -> Self {
        Self::new(Kind::Reset, what)
    }

    pub fn changed(what: impl Into<String>) -> Self {
        Self::new(Kind::Changed, what)
    }

    pub fn error(what: impl Into<String>) -> Self {
        Self::new(Kind::Error, what)
    }
}

impl Deref for Said {
    type Target = str;
    fn deref(&self) -> &str {
        &self.what
    }
}

impl Borrow<str> for Said {
    fn borrow(&self) -> &str {
        &self.what
    }
}

impl fmt::Display for Said {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.what)
    }
}

impl PartialEq<str> for Said {
    fn eq(&self, other: &str) -> bool {
        self.what == other
    }
}

impl PartialEq<&str> for Said {
    fn eq(&self, other: &&str) -> bool {
        self.what == *other
    }
}

impl PartialEq<String> for Said {
    fn eq(&self, other: &String) -> bool {
        &self.what == other
    }
}

impl From<Said> for String {
    fn from(said: Said) -> String {
        said.what
    }
}
