//! MCP App 页面声明的 CSP（`_meta.ui.csp`）里哪些地址 Kotone 会丢掉（ADR 065 第 5 期审查：`plugin validate --run` 恢复这项检查）。
//! 外壳给页面拼 CSP、读第三方页面的声明也用这一份（ADR 068 收尾第 9d 期删了老插件契约里抄的那一份，只剩这里）：写法不对的、
//! 本机和局域网的地址丢掉。

use serde_json::Value;

/// CSP 里的一个外部地址规范成源；写法不对（`*`、引号、分号、空白、`@`、别的协议……）给 `None`。
///
/// 改写自 goose 的 `crates/goose/src/acp/mcp_app_proxy.rs`（`normalize_csp_source`，Apache-2.0，
/// 见 `THIRD_PARTY_NOTICES.md`）：`https://cdn.example.com/x.js` → `https://cdn.example.com`；
/// 主机名要有点（`localhost` 和 IP 除外），子域通配只能写在最前面（`*.example.com`）。
pub fn normalize_csp_source(source: &str) -> Option<String> {
    let source = source.trim();
    if source.is_empty()
        || source
            .chars()
            .any(|c| c.is_ascii_whitespace() || matches!(c, ';' | ',' | '"' | '\''))
    {
        return None;
    }
    if let Some((scheme, rest)) = source.split_once("://") {
        let scheme = scheme.to_ascii_lowercase();
        if !matches!(scheme.as_str(), "http" | "https" | "ws" | "wss") {
            return None;
        }
        let authority = rest.split(['/', '?', '#']).next()?;
        return valid_host_source(authority)
            .then(|| format!("{scheme}://{}", authority.to_ascii_lowercase()));
    }
    valid_host_source(source).then(|| source.to_ascii_lowercase())
}

/// **第三方插件**（玩家加的别人的 MCP 服务器）的 CSP 声明：在 [`normalize_csp_source`] 之上再去掉本机和局域网的地址
/// （`localhost`、`*.localhost`、`*.local` 这类、回环 / 私网 / 链路本地 / 共享地址段的 IPv4）。
///
/// 为什么：App 在 Kotone 里跑在回环代理（`127.0.0.1` 的源）上，浏览器的私网访问检查不拦它；网上的服务器要是能声明
/// `connectDomains: ["http://127.0.0.1:<端口>"]`，它的页面就能碰你电脑上、局域网里没鉴权的服务。内置插件不走这里。
/// 解析到本机的公网域名（DNS 重绑定那一类）在这里查不出来，靠的是本机服务自己检查 `Host` / `Origin`。
pub fn public_csp_source(source: &str) -> Option<String> {
    let normalized = normalize_csp_source(source)?;
    let authority = normalized
        .split_once("://")
        .map_or(normalized.as_str(), |(_, rest)| rest);
    let host = match authority.rsplit_once(':') {
        Some((host, port)) if port.chars().all(|c| c.is_ascii_digit()) => host,
        _ => authority,
    };
    (!local_host(host)).then_some(normalized)
}

/// 本机、局域网的主机名或地址（[`public_csp_source`]）。
fn local_host(host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    let bare = host.strip_prefix("*.").unwrap_or(&host);
    if bare == "localhost"
        || [
            ".localhost",
            ".local",
            ".lan",
            ".internal",
            ".intranet",
            ".home.arpa",
        ]
        .iter()
        .any(|suffix| bare.ends_with(suffix))
    {
        return true;
    }
    if let Ok(ip) = bare.parse::<std::net::Ipv4Addr>() {
        let [a, b, ..] = ip.octets();
        return ip.is_loopback()
            || ip.is_private()
            || ip.is_link_local()
            || ip.is_unspecified()
            || ip.is_broadcast()
            || a == 0
            // 100.64.0.0/10（运营商级 NAT、Tailscale 这类组网）
            || (a == 100 && (64..128).contains(&b));
    }
    // 最后一段全是数字、又不是完整的 IPv4（`*.0.0.1` 这类，像在通配地址）：不认
    bare.rsplit('.')
        .next()
        .is_some_and(|label| !label.is_empty() && label.chars().all(|c| c.is_ascii_digit()))
}

fn valid_host_source(source: &str) -> bool {
    if source.is_empty() || source == "*" || source.contains('@') {
        return false;
    }
    let (host, port) = match source.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') => (host, Some(port)),
        _ => (source, None),
    };
    if port.is_some_and(|p| p.parse::<u16>().is_err()) {
        return false;
    }
    let host = host.strip_prefix("*.").unwrap_or(host);
    if host.eq_ignore_ascii_case("localhost") || host.parse::<std::net::Ipv4Addr>().is_ok() {
        return true;
    }
    host.contains('.')
        && host.split('.').all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

/// `_meta.ui.csp` 里会被 Kotone 丢掉的地址（本机、局域网、写法不对的）：`"<键> 里的 <值>"`。
pub fn dropped_csp(meta: Option<&Value>) -> Vec<String> {
    let Some(csp) = meta
        .and_then(|m| m.get("ui"))
        .and_then(|u| u.get("csp"))
        .and_then(Value::as_object)
    else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for key in [
        "connectDomains",
        "resourceDomains",
        "frameDomains",
        "baseUriDomains",
    ] {
        for item in csp.get(key).and_then(Value::as_array).into_iter().flatten() {
            let text = item.as_str().unwrap_or_default();
            if public_csp_source(text).is_none() {
                out.push(format!("{key} 里的 {item}"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// ADR 068 收尾第 9d 期从老插件契约的 `resource` 模块搬来（外壳给页面拼 CSP、读第三方页面的声明以前用
    /// 那一份，现在用这一份）：写法检查，断言一条没改。
    #[test]
    fn csp_sources_are_normalized_or_dropped() {
        for (input, expected) in [
            (
                "https://raw.communitydragon.org/latest/x.png",
                Some("https://raw.communitydragon.org"),
            ),
            (
                "wss://api.example.com/socket",
                Some("wss://api.example.com"),
            ),
            ("https://*.cloudflare.com", Some("https://*.cloudflare.com")),
            ("cdn.example.com", Some("cdn.example.com")),
            ("localhost:3000", Some("localhost:3000")),
            ("HTTPS://CDN.Example.com", Some("https://cdn.example.com")),
            ("*", None),
            ("'unsafe-inline'", None),
            ("javascript:alert(1)", None),
            ("https://example.com;", None),
            ("https://user@example.com", None),
            ("https://a.com https://b.com", None),
            ("data:", None),
            ("https://*", None),
            ("https://example.com:99999", None),
            ("intranet", None),
        ] {
            assert_eq!(normalize_csp_source(input).as_deref(), expected, "{input}");
        }
    }

    /// 第三方插件的声明：本机、局域网的地址不要（内置插件照旧用 `normalize_csp_source`）。第 9d 期从老插件契约搬来，
    /// 断言一条没改。
    #[test]
    fn third_party_csp_drops_local_and_private_hosts() {
        for refused in [
            "http://127.0.0.1:8080",
            "http://127.0.0.1",
            "127.0.0.1:3000",
            "ws://localhost:9229",
            "localhost",
            "https://*.localhost",
            "http://printer.local",
            "https://nas.lan",
            "https://svc.internal:8443",
            "http://router.home.arpa",
            "http://10.0.0.5",
            "https://172.16.3.4",
            "https://172.31.255.1",
            "http://192.168.1.1:80",
            "http://169.254.169.254",
            "http://0.0.0.0:8000",
            "http://100.100.100.100",
            "https://*.0.0.1",
            "intranet",
        ] {
            assert_eq!(public_csp_source(refused), None, "{refused}");
        }
        for (kept, expected) in [
            ("https://api.example.com/v1", "https://api.example.com"),
            ("wss://live.example.com", "wss://live.example.com"),
            ("https://*.example.com", "https://*.example.com"),
            ("cdn.example.com:8443", "cdn.example.com:8443"),
            ("http://8.8.8.8", "http://8.8.8.8"),
            ("https://172.32.0.1", "https://172.32.0.1"),
            ("https://local.example.com", "https://local.example.com"),
        ] {
            assert_eq!(public_csp_source(kept).as_deref(), Some(expected), "{kept}");
        }
        // 内置插件的写法检查不变
        assert_eq!(
            normalize_csp_source("http://127.0.0.1:8080").as_deref(),
            Some("http://127.0.0.1:8080")
        );
    }

    /// 本机、局域网、写法不对的地址报出来（照原来 `plugin check` 的 `local_and_lan_csp_entries_are_reported`）。
    #[test]
    fn local_and_lan_csp_entries_are_reported() {
        let meta = json!({"ui": {"csp": {
            "connectDomains": ["https://api.example.com", "http://127.0.0.1:8080", "http://router.local",
                               "https://192.168.1.2", "http://100.80.0.1", "*"],
            "resourceDomains": ["https://cdn.example.com/x.js", "localhost:3000"],
        }}});
        let dropped = dropped_csp(Some(&meta));
        assert_eq!(
            dropped,
            [
                "connectDomains 里的 \"http://127.0.0.1:8080\"",
                "connectDomains 里的 \"http://router.local\"",
                "connectDomains 里的 \"https://192.168.1.2\"",
                "connectDomains 里的 \"http://100.80.0.1\"",
                "connectDomains 里的 \"*\"",
                "resourceDomains 里的 \"localhost:3000\"",
            ]
        );
        assert!(dropped_csp(Some(&json!({"ui": {}}))).is_empty());
        assert!(dropped_csp(None).is_empty());
        assert_eq!(
            public_csp_source("https://cdn.example.com/lib.js").as_deref(),
            Some("https://cdn.example.com")
        );
    }
}
