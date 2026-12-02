//! 外壳接游戏库插件的几处（ADR 069）：升级时从旧的游戏配置搬一次、游戏库关着时的数据退路（待玩家定）、认得的游戏给界面。
//! 游戏中心（进程轮询、阶段合成、`game.*` / `profiles.*` 工具）ADR 069 第 4 期删了：游戏开了关了、在前台的是游戏库插件的事件
//! 和状态。

pub mod library;

/// 启动时（插件开后台循环以前）：把游戏库插件找 Steam 游戏的那一份交给还在用它的旧路。找游戏的代码 ADR 069 第 1 期从系统适配层
/// 搬进了游戏库插件（`kotone_plugin_game_library::find`），系统适配层和 CS2 插件都不依赖它（插件之间不直接依赖），由外壳交进去：
///
/// - 控制台通道找游戏的 cfg 目录（ADR 032 决定 3：按名字、进程名在 Steam 库里找，先比进程名、再比名字）；
/// - CS2 插件找写 GSI 配置的游戏目录（按 `steam:730`）。
///
/// 都和原来同一份代码（Steam 库 = 注册表 → `libraryfolders.vdf` → `appmanifest_*.acf`）。CS2 那一期重做时去掉（控制台通道那时一起挪进 CS2 插件）。
pub fn link_game_finders() {
    use kotone_plugin_game_library::find;
    #[cfg(windows)]
    kotone_platform_windows::console_chat::set_steam_finder(|name, processes| {
        find::find_match(&find::steam_games(), name, processes)
            .map(|g| std::path::PathBuf::from(&g.install_dir))
    });
    kotone_plugin_cs2::cfg::set_steam_finder(|id| {
        find::steam_games()
            .into_iter()
            .find(|g| g.id == id)
            .map(|g| std::path::PathBuf::from(g.install_dir))
    });
}

/// 认得的游戏（界面选游戏、显示游戏名用：自动化的“哪个游戏”、插件信息里的游戏）：游戏库在跑时是它报的，没在跑时直接读它的数据
/// （`kotone_core::known_games::games_or_library`）。以前界面读旧的游戏配置（`list_profiles`，ADR 069 第 4 期随旧「游戏」页删了）。
#[tauri::command]
pub fn known_games() -> Vec<serde_json::Value> {
    kotone_core::known_games::games_or_library()
        .into_iter()
        .map(|g| serde_json::json!({"id": g.id, "name": g.name, "processNames": g.process_names}))
        .collect()
}
