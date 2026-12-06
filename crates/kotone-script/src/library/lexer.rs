//! Luau 源码记号器、全局符号分析与升级改写（函数/工具重命名）。

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Token<'a> {
    Name(&'a str),
    /// 反引号字符串里字面那部分的名字：一律算用到（保守）。
    Quoted(&'a str),
    /// 反引号字符串里插值 `{…}` 里的名字（是代码）：一律算用到；升级改写时当代码改（[`rename_functions`]）。
    Interpolated(&'a str),
    /// `"…"` / `'…'` 字符串（引号里的原文，不解转义）。
    Str(&'a str),
    /// 单个 `.`（不是 `..`、`...`）。
    Dot,
    /// 单个 `:`（不是 `::`）。
    Colon,
    /// 单个 `=`（不是 `==`、`~=`、`<=`、`>=`）。
    Assign,
    /// `(`
    Open,
    /// `)`
    Close,
    /// `,`
    Comma,
    /// `{`
    LBrace,
    /// `}`
    RBrace,
    Other,
}

fn ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn ident_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// `[` 开始的长括号（`[[`、`[==[`）的等号个数；不是长括号为 None。
fn long_bracket(b: &[u8], at: usize) -> Option<usize> {
    let mut i = at + 1;
    while b.get(i) == Some(&b'=') {
        i += 1;
    }
    (b.get(i) == Some(&b'[')).then_some(i - at - 1)
}

/// 跳过长括号的内容，返回结束后的位置（没结束就到末尾）。
fn skip_long(b: &[u8], at: usize, level: usize) -> usize {
    let mut i = at + level + 2;
    while i < b.len() {
        if b[i] == b']' {
            let mut j = i + 1;
            while j < b.len() && b[j] == b'=' {
                j += 1;
            }
            if j - i - 1 == level && b.get(j) == Some(&b']') {
                return j + 1;
            }
        }
        i += 1;
    }
    b.len()
}

/// 粗切成记号：跳过注释、字符串、数字。
pub(super) fn tokens(source: &str) -> Vec<Token<'_>> {
    let b = source.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
        } else if c == b'-' && b.get(i + 1) == Some(&b'-') {
            i += 2;
            match (b.get(i) == Some(&b'['))
                .then(|| long_bracket(b, i))
                .flatten()
            {
                Some(level) => i = skip_long(b, i, level),
                None => {
                    while i < b.len() && b[i] != b'\n' {
                        i += 1;
                    }
                }
            }
        } else if c == b'"' || c == b'\'' {
            i += 1;
            let start = i;
            while i < b.len() && b[i] != c && b[i] != b'\n' {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            let end = i.min(b.len());
            i += 1;
            out.push(Token::Str(source.get(start..end).unwrap_or("")));
        } else if c == b'`' {
            let start = i + 1;
            i += 1;
            while i < b.len() && b[i] != b'`' {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            let end = i.min(b.len());
            let mut j = start;
            // 插值 `{…}` 的深度（`\{` 是转义，不算）
            let mut depth = 0usize;
            while j < end {
                if b[j] == b'\\' {
                    j += 2;
                } else if b[j] == b'{' {
                    depth += 1;
                    j += 1;
                } else if b[j] == b'}' {
                    depth = depth.saturating_sub(1);
                    j += 1;
                } else if ident_start(b[j]) && (j == start || !ident_char(b[j - 1])) {
                    let k = (j..end).find(|&k| !ident_char(b[k])).unwrap_or(end);
                    out.push(if depth > 0 {
                        Token::Interpolated(&source[j..k])
                    } else {
                        Token::Quoted(&source[j..k])
                    });
                    j = k;
                } else {
                    j += 1;
                }
            }
            i += 1;
            out.push(Token::Other);
        } else if c == b'[' && long_bracket(b, i).is_some() {
            i = skip_long(b, i, long_bracket(b, i).unwrap_or(0));
            out.push(Token::Other);
        } else if ident_start(c) {
            let start = i;
            while i < b.len() && ident_char(b[i]) {
                i += 1;
            }
            out.push(Token::Name(&source[start..i]));
        } else if c.is_ascii_digit() {
            while i < b.len() && (ident_char(b[i]) || b[i] == b'.') {
                let exponent = matches!(b[i], b'e' | b'E');
                i += 1;
                if exponent && matches!(b.get(i), Some(b'+' | b'-')) {
                    i += 1;
                }
            }
            out.push(Token::Other);
        } else {
            let next = b.get(i + 1).copied();
            let token = match c {
                b'.' if next == Some(b'.') => {
                    while i < b.len() && b[i] == b'.' {
                        i += 1;
                    }
                    out.push(Token::Other);
                    continue;
                }
                b'.' => Token::Dot,
                b':' if next == Some(b':') => {
                    i += 1;
                    Token::Other
                }
                b':' => Token::Colon,
                b'=' if next == Some(b'=') => {
                    i += 1;
                    Token::Other
                }
                b'=' => Token::Assign,
                b'~' | b'<' | b'>' | b'+' | b'-' | b'*' | b'/' | b'%' | b'^'
                    if next == Some(b'=') =>
                {
                    i += 1;
                    Token::Other
                }
                b'(' => Token::Open,
                b')' => Token::Close,
                b',' => Token::Comma,
                b'{' => Token::LBrace,
                b'}' => Token::RBrace,
                _ => Token::Other,
            };
            i += 1;
            out.push(token);
        }
    }
    out
}

/// 程序里调了这个全局函数没有（照源码判，注释和字符串里的不算；收尾小修 11e：安排前看用不用第二档输出）。
pub fn calls(source: &str, function: &str) -> bool {
    used_names(source).contains(&function)
}

/// 程序里当全局名字用到的名字（保守：字段 `a.b`、方法 `a:b`、表键 / 赋值目标 `b = …` 不算，`_G.b` 算）。
pub(super) fn used_names(source: &str) -> Vec<&str> {
    let tokens = tokens(source);
    let mut out = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        match *token {
            Token::Quoted(name) | Token::Interpolated(name) => out.push(name),
            Token::Name(name) if global_use(&tokens, i) => out.push(name),
            _ => {}
        }
    }
    out
}

/// Luau 的关键字（后面跟括号的 `function (…)`、`not (…)` 不是调函数）。
const KEYWORDS: &[&str] = &[
    "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "if", "in", "local",
    "nil", "not", "or", "repeat", "return", "then", "true", "until", "while", "continue",
];

/// 当全局函数调的名字（`f(…)`、`f{…}`、`f"…"`，按出现的先后、不重复）：字段、方法（`a.f()`、`a:f()`）、关键字、程序自己定义的
/// （`local function f`、参数……）不算。`on.when` 的条件保存时查（ADR 075 第 3 期，[`crate::when`]）：条件里只能调纯函数。
pub(crate) fn called_globals(source: &str) -> Vec<&str> {
    let tokens = tokens(source);
    let bound = bound_names(&tokens);
    let mut out: Vec<&str> = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        let Token::Name(name) = *token else {
            continue;
        };
        let called = matches!(
            tokens.get(i + 1),
            Some(Token::Open | Token::Str(_) | Token::LBrace)
        );
        let field = matches!(
            i.checked_sub(1).map(|j| tokens[j]),
            Some(Token::Dot | Token::Colon)
        );
        if called
            && !field
            && !KEYWORDS.contains(&name)
            && !bound.contains(&name)
            && !out.contains(&name)
        {
            out.push(name);
        }
    }
    out
}

/// 程序自己定义的名字：`local a, b`、`local function f`、`function f(…)`（全局函数）、`for a, b in` / `for i =`、函数的参数、
/// 语句里的全局赋值 `a = …` / `a, b = …` / `_G.a = …`（表构造 `{ a = 1 }` 里的键不算）。保守：认多了只是少改写一个名字。
fn bound_names<'a>(tokens: &[Token<'a>]) -> Vec<&'a str> {
    let name = |i: usize| match tokens.get(i) {
        Some(Token::Name(n)) => Some(*n),
        _ => None,
    };
    // `a, b, c` 从 i 起的名字列表
    let list = |mut i: usize, out: &mut Vec<&'a str>| {
        while let Some(n) = name(i) {
            out.push(n);
            if tokens.get(i + 1) != Some(&Token::Comma) {
                break;
            }
            i += 2;
        }
    };
    let mut out = Vec::new();
    let mut braces = 0usize;
    for (i, token) in tokens.iter().enumerate() {
        match *token {
            Token::LBrace => braces += 1,
            Token::RBrace => braces = braces.saturating_sub(1),
            Token::Name("local") if name(i + 1) == Some("function") => list(i + 2, &mut out),
            Token::Name("local") | Token::Name("for") => list(i + 1, &mut out),
            Token::Name("function") => {
                // 函数名（`function f`；`function a.b` / `a:b` 不定义 a）
                let mut j = i + 1;
                if let Some(n) = name(j) {
                    if tokens.get(j + 1) == Some(&Token::Open) {
                        out.push(n);
                    }
                    j += 1;
                    while matches!(tokens.get(j), Some(Token::Dot | Token::Colon))
                        && name(j + 1).is_some()
                    {
                        j += 2;
                    }
                }
                // 参数
                if tokens.get(j) == Some(&Token::Open) {
                    list(j + 1, &mut out);
                }
            }
            // 语句里的赋值：`a = …`、`a, b = …`（表构造里的键不算；字段 `t.a = …` 不算，`_G.a = …` 算）
            Token::Name(n) if braces == 0 => {
                let field = match i.checked_sub(1).map(|j| tokens[j]) {
                    Some(Token::Dot) => {
                        i.checked_sub(2).map(|j| tokens[j]) != Some(Token::Name("_G"))
                    }
                    Some(Token::Colon) => true,
                    _ => false,
                };
                if field {
                    continue;
                }
                let mut j = i + 1;
                let mut names = vec![n];
                while tokens.get(j) == Some(&Token::Comma) {
                    match name(j + 1) {
                        Some(next) => {
                            names.push(next);
                            j += 2;
                        }
                        None => break,
                    }
                }
                if tokens.get(j) == Some(&Token::Assign) {
                    out.extend(names);
                }
            }
            _ => {}
        }
    }
    out
}

/// 程序里改了名的全局函数照对照表改写（ADR 072 的升级改写，对照表在 `crate::upgrade`）：当全局名字用的 `old`（调用、
/// `_G.old`、`local f = old`、反引号字符串插值 `{…}` 里的）换成 `new`；`options` 里写的“某个函数的选项表里的键”
/// （`say(x, { toast = true })` 的 `toast`）也换。注释、字符串、反引号字符串的字面部分、字段 `t.old`、表键 `{ old = 1 }`
/// （不在那个函数的选项表里）不动。
///
/// - 程序自己定义了旧名字（`local old`、`function old`、`old = function … end`、循环变量、参数，见 [`bound_names`]）：那是
///   玩家自己的东西，这个名字不改；
/// - 程序自己定义了新名字（例如 `for _, line in ipairs(t) do push(line) end`）：改成 `_G.new`（沙盒里 `_G` 是本体的全局表，
///   玩家的同名变量 / 函数挡不住它）。
///
/// 没有要改的返回 None。
pub fn rename_functions(
    source: &str,
    renames: &[(&str, &str)],
    options: &[(&str, &str, &str)],
) -> Option<String> {
    let tokens = tokens(source);
    let bound = bound_names(&tokens);
    let offset = |name: &str| name.as_ptr() as usize - source.as_ptr() as usize;
    // 括号的栈：哪一层是 `函数(` 的参数、哪一层是那个函数参数里的 `{`
    #[derive(Clone, Copy, PartialEq)]
    enum Open<'a> {
        Call(&'a str),
        Paren,
        Options(&'a str),
        Brace,
    }
    let mut stack: Vec<Open> = Vec::new();
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    // `i` 处的旧名字换成什么：新名字被程序自己占了、前面又没写 `_G.` 的，写成 `_G.新名字`
    let replacement = |i: usize, new: &str| -> String {
        let after_g = i >= 2 && tokens[i - 1] == Token::Dot && tokens[i - 2] == Token::Name("_G");
        if bound.contains(&new) && !after_g {
            format!("_G.{new}")
        } else {
            new.to_string()
        }
    };
    for (i, token) in tokens.iter().enumerate() {
        match *token {
            Token::Open => {
                let callee = match i.checked_sub(1).map(|j| tokens[j]) {
                    Some(Token::Name(name)) if global_use(&tokens, i - 1) => Some(name),
                    _ => None,
                };
                stack.push(callee.map_or(Open::Paren, Open::Call));
            }
            Token::Close => {
                stack.pop();
            }
            Token::LBrace => {
                let inside = match stack.last() {
                    Some(Open::Call(callee)) => Open::Options(callee),
                    _ => Open::Brace,
                };
                stack.push(inside);
            }
            Token::RBrace => {
                stack.pop();
            }
            Token::Name(name) | Token::Interpolated(name) if bound.contains(&name) => {}
            Token::Interpolated(name) => {
                if let Some((_, new)) = renames.iter().find(|(old, _)| *old == name) {
                    edits.push((offset(name), name.len(), replacement(i, new)));
                }
            }
            Token::Name(name) if global_use(&tokens, i) => {
                if let Some((_, new)) = renames.iter().find(|(old, _)| *old == name) {
                    edits.push((offset(name), name.len(), replacement(i, new)));
                }
            }
            Token::Name(name) if tokens.get(i + 1) == Some(&Token::Assign) => {
                if let Some(Open::Options(callee)) = stack.last() {
                    if let Some((_, _, new)) = options
                        .iter()
                        .find(|(f, old, _)| f == callee && *old == name)
                    {
                        edits.push((offset(name), name.len(), new.to_string()));
                    }
                }
            }
            _ => {}
        }
    }
    if edits.is_empty() {
        return None;
    }
    edits.sort_by_key(|(start, _, _)| *start);
    let mut out = String::with_capacity(source.len() + edits.len() * 4);
    let mut at = 0;
    for (start, len, new) in edits {
        out.push_str(&source[at..start]);
        out.push_str(&new);
        at = start + len;
    }
    out.push_str(&source[at..]);
    Some(out)
}

/// 程序里调的改了名的工具照对照表改写（ADR 072 的升级改写，对照表是 `kotone_core::upgrade::RENAMED_TOOLS`）：只改
/// `tool("旧名", …)` / `tool "旧名"` 里写的工具名（引号照原样），别的字符串、注释、字段 `t.tool`、程序自己定义的 `tool` 不动。
/// 没有要改的返回 None。
pub fn rename_tools(source: &str, renames: &[(&str, &str)]) -> Option<String> {
    let tokens = tokens(source);
    if bound_names(&tokens).contains(&"tool") {
        return None;
    }
    let offset = |name: &str| name.as_ptr() as usize - source.as_ptr() as usize;
    let mut edits: Vec<(usize, usize, &str)> = Vec::new();
    for (i, token) in tokens.iter().enumerate() {
        if !matches!(*token, Token::Name("tool") if global_use(&tokens, i)) {
            continue;
        }
        let name = match (tokens.get(i + 1), tokens.get(i + 2), tokens.get(i + 3)) {
            (Some(Token::Open), Some(Token::Str(name)), Some(Token::Comma | Token::Close)) => *name,
            (Some(Token::Str(name)), _, _) => *name,
            _ => continue,
        };
        if let Some((_, new)) = renames.iter().find(|(old, _)| *old == name) {
            edits.push((offset(name), name.len(), new));
        }
    }
    if edits.is_empty() {
        return None;
    }
    let mut out = String::with_capacity(source.len() + edits.len() * 4);
    let mut at = 0;
    for (start, len, new) in edits {
        out.push_str(&source[at..start]);
        out.push_str(new);
        at = start + len;
    }
    out.push_str(&source[at..]);
    Some(out)
}

/// 第 `i` 个记号（一个名字）是不是当全局名字用：不是字段 `a.b`（`_G.b` 算）、方法 `a:b`、表键 / 赋值目标 `b = …`。
pub(super) fn global_use(tokens: &[Token<'_>], i: usize) -> bool {
    let before = |n: usize| i.checked_sub(n).map(|j| tokens[j]);
    let field = match before(1) {
        Some(Token::Dot) => before(2) != Some(Token::Name("_G")),
        Some(Token::Colon) => true,
        _ => false,
    };
    let assigned = tokens.get(i + 1) == Some(&Token::Assign);
    !field && !assigned
}
