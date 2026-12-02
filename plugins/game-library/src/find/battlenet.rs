//! 战网（ADR 069 第 1 期新加的来源）：照 Playnite 的战网库插件（MIT）的做法，战网装的游戏在系统“卸载程序”列表里有一项，卸载命令是
//! `"…\Battle.net\Agent\Blizzard Uninstaller.exe" --lang=zhCN --uid=<产品> --displayname="…"`；`uid` 认产品，名字用这一项的
//! `DisplayName`（战网按玩家的语言写的）。启动走战网：`Battle.net.exe --exec="launch <代号>"`（Playnite 同样的写法），找不到战网
//! 客户端时用它的链接 `battlenet://<代号>`。这里只放纯解析（读注册表在 `scan`），不碰真注册表也能测。

use super::{command, InstalledGame};

/// 一个认得的战网产品。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BattleNetProduct {
    /// 卸载命令里 `--uid=` 后面的（`prometheus`）。
    pub uid: &'static str,
    /// 战网启动它用的代号（`Pro`）。
    pub code: &'static str,
    /// 游戏进程名（和游戏库认游戏对上用）。
    pub process: &'static str,
}

/// 认得的战网产品（照 Playnite `BattleNetGames`：uid、启动代号、进程名）。不在表里的照样列出来（名字照卸载列表），只是不知道
/// 怎么直接启动（打开战网）。
const PRODUCTS: &[BattleNetProduct] = &[
    BattleNetProduct {
        uid: "wow",
        code: "WoW",
        process: "Wow.exe",
    },
    BattleNetProduct {
        uid: "wow_classic",
        code: "WoWC",
        process: "WowClassic.exe",
    },
    BattleNetProduct {
        uid: "prometheus",
        code: "Pro",
        process: "Overwatch.exe",
    },
    BattleNetProduct {
        uid: "hs_beta",
        code: "WTCG",
        process: "Hearthstone.exe",
    },
    BattleNetProduct {
        uid: "heroes",
        code: "Hero",
        process: "HeroesOfTheStorm_x64.exe",
    },
    BattleNetProduct {
        uid: "s2",
        code: "S2",
        process: "SC2_x64.exe",
    },
    BattleNetProduct {
        uid: "s1",
        code: "S1",
        process: "StarCraft.exe",
    },
    BattleNetProduct {
        uid: "diablo3",
        code: "D3",
        process: "Diablo III64.exe",
    },
    BattleNetProduct {
        uid: "osi",
        code: "OSI",
        process: "D2R.exe",
    },
    BattleNetProduct {
        uid: "fenris",
        code: "Fen",
        process: "Diablo IV.exe",
    },
    BattleNetProduct {
        uid: "w3",
        code: "W3",
        process: "Warcraft III.exe",
    },
    BattleNetProduct {
        uid: "anbs",
        code: "ANBS",
        process: "DiabloImmortal.exe",
    },
    BattleNetProduct {
        uid: "odin",
        code: "ODIN",
        process: "ModernWarfare.exe",
    },
    BattleNetProduct {
        uid: "viper",
        code: "VIPR",
        process: "BlackOps4.exe",
    },
    BattleNetProduct {
        uid: "zeus",
        code: "ZEUS",
        process: "BlackOpsColdWar.exe",
    },
    BattleNetProduct {
        uid: "fore",
        code: "FORE",
        process: "Vanguard.exe",
    },
    BattleNetProduct {
        uid: "auks",
        code: "AUKS",
        process: "cod.exe",
    },
];

/// 这个 uid 是不是认得的战网产品（不分大小写）。
pub fn battlenet_product(uid: &str) -> Option<&'static BattleNetProduct> {
    PRODUCTS.iter().find(|p| p.uid.eq_ignore_ascii_case(uid))
}

/// 卸载命令里 `--name=value` 的值（值可以带引号）。
fn flag(command: &str, name: &str) -> Option<String> {
    let at = command.find(&format!("--{name}="))? + name.len() + 3;
    let rest = &command[at..];
    let value = match rest.strip_prefix('"') {
        Some(quoted) => &quoted[..quoted.find('"').unwrap_or(quoted.len())],
        None => rest.split_whitespace().next().unwrap_or(""),
    };
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_string())
}

/// 卸载列表里的一项 → 战网的游戏（不是战网装的返回 None）。`client` 是战网客户端的程序（找得到的话）。
///
/// - 认战网：卸载命令里有 `Battle.net\Agent\` 和 `--uid=`（战网客户端自己那一项没有 `--uid`）；
/// - id `battlenet:<uid>`；名字用 `DisplayName`，没有就用 `--displayname=`；
/// - 认得的产品：进程名、启动命令（`"<战网>" --exec="launch <代号>"`，没有战网客户端用 `battlenet://<代号>`）；不认得的：
///   不知道怎么直接启动（`launch` 是打开战网）。
pub fn parse_blizzard_uninstall(
    display_name: &str,
    uninstall: &str,
    install_dir: &str,
    client: Option<&str>,
) -> Option<InstalledGame> {
    let normalized = uninstall.replace('/', "\\").to_ascii_lowercase();
    if !normalized.contains("battle.net\\agent\\") {
        return None;
    }
    let uid = flag(uninstall, "uid")?;
    // 战网自己的组件（Agent、客户端）不算游戏
    if uid.eq_ignore_ascii_case("battle.net") || uid.eq_ignore_ascii_case("agent") {
        return None;
    }
    let name = Some(display_name.trim())
        .filter(|n| !n.is_empty())
        .map(str::to_string)
        .or_else(|| flag(uninstall, "displayname"))?;
    let dir = install_dir.trim().trim_matches('"').replace('/', "\\");
    if dir.is_empty() {
        return None;
    }
    let product = battlenet_product(&uid);
    let launch = match (product, client) {
        (Some(p), Some(exe)) => Some(command(exe, &[&format!("--exec=\"launch {}\"", p.code)])),
        (Some(p), None) => Some(format!("battlenet://{}", p.code)),
        (None, Some(exe)) => Some(command(exe, &[])),
        (None, None) => None,
    };
    Some(InstalledGame {
        id: format!("battlenet:{}", uid.to_ascii_lowercase()),
        name,
        source: "battlenet".into(),
        install_dir: dir.trim_end_matches('\\').to_string(),
        launch,
        process_names: product
            .map(|p| vec![p.process.to_string()])
            .unwrap_or_default(),
        needs_admin: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const AGENT: &str = r#""C:\ProgramData\Battle.net\Agent\Blizzard Uninstaller.exe" --lang=zhCN --uid=prometheus --displayname="守望先锋""#;

    /// 战网装的游戏（卸载列表里的一项，夹具，不碰真注册表）：认 uid、名字照卸载列表、经战网启动。
    #[test]
    fn reads_a_battlenet_game_from_its_uninstall_entry() {
        let client = r"C:\Program Files (x86)\Battle.net\Battle.net.exe";
        let game =
            parse_blizzard_uninstall("守望先锋", AGENT, r"D:\Games\Overwatch\", Some(client))
                .unwrap();
        assert_eq!(game.id, "battlenet:prometheus");
        assert_eq!(game.name, "守望先锋");
        assert_eq!(game.source, "battlenet");
        assert_eq!(game.install_dir, r"D:\Games\Overwatch");
        assert_eq!(game.process_names, ["Overwatch.exe"]);
        assert_eq!(
            game.launch.as_deref(),
            Some(r#""C:\Program Files (x86)\Battle.net\Battle.net.exe" --exec="launch Pro""#)
        );
        // 没有战网客户端：用战网的链接
        let game =
            parse_blizzard_uninstall("守望先锋", AGENT, r"D:\Games\Overwatch", None).unwrap();
        assert_eq!(game.launch.as_deref(), Some("battlenet://Pro"));
        // DisplayName 空的：用卸载命令里的 --displayname
        let game = parse_blizzard_uninstall("", AGENT, r"D:\Games\Overwatch", None).unwrap();
        assert_eq!(game.name, "守望先锋");
    }

    /// 不认得的产品照样列出来（名字照卸载列表），打开战网；不是战网装的、战网自己、没有安装目录的不算。
    #[test]
    fn unknown_products_open_battlenet_and_others_are_skipped() {
        let unknown = AGENT.replace("prometheus", "newgame");
        let game = parse_blizzard_uninstall(
            "New Game",
            &unknown,
            r"E:\New Game",
            Some(r"C:\B\Battle.net.exe"),
        )
        .unwrap();
        assert_eq!(game.id, "battlenet:newgame");
        assert!(game.process_names.is_empty());
        assert_eq!(game.launch.as_deref(), Some(r#""C:\B\Battle.net.exe""#));
        assert_eq!(
            parse_blizzard_uninstall("New Game", &unknown, r"E:\New Game", None).map(|g| g.launch),
            Some(None)
        );
        assert!(parse_blizzard_uninstall(
            "Steam",
            r#""C:\Program Files (x86)\Steam\uninstall.exe""#,
            r"C:\Steam",
            None
        )
        .is_none());
        assert!(parse_blizzard_uninstall(
            "Battle.net",
            r#""C:\Program Files (x86)\Battle.net\Battle.net Uninstaller.exe" --lang=zhCN --uid=battle.net"#,
            r"C:\Program Files (x86)\Battle.net",
            None
        )
        .is_none());
        assert!(parse_blizzard_uninstall("守望先锋", AGENT, "", None).is_none());
        assert_eq!(battlenet_product("PROMETHEUS").map(|p| p.code), Some("Pro"));
        assert_eq!(
            flag("x --uid=wow --lang=enUS", "uid").as_deref(),
            Some("wow")
        );
        assert_eq!(
            flag("x --displayname=\"A B\" y", "displayname").as_deref(),
            Some("A B")
        );
        assert_eq!(flag("x --uid=", "uid"), None);
    }
}
