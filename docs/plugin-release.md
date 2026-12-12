# 官方独立插件发布流程

本文供维护者发布从内置迁出的官方插件。玩家请看[安装说明](../README.md#官方独立插件)，插件作者请看[插件标准](plugin-standard.md)。下表是首批发布目标，实际上架和放量状态以市场目录、公开制品和桌面更新清单为准。

| 对象 | 首批目标 | 版本来源 |
| --- | --- | --- |
| CS2、原神 | 各 0.2.0，要求 Kotone `>=0.2.4` | 各自仓库的 `plugin.toml`、`Cargo.toml`、`package.json` |
| 市场目录 | `@kotone-plugins/registry@0.2.13` | `kotone-plugins-registry/package.json`，目录格式 `registry.json.version` 仍为 1 |
| 桌面端 | `v0.2.4-rc.1` 验收后发布 `v0.2.4` | 主仓 `pnpm release:bump`，见 [Windows 发布清单](release-checklist.md) |

这三类版本独立递增。兼容现有宿主的插件修复只需发布新插件和新目录。新增宿主能力、变更插件公钥或调整[迁移表](../crates/kotone-plugin/src/host/market/migrations.json)时，需要同步安排宿主版本和兼容性验证。网易云音乐等六个内置插件继续随宿主发布。

## 兼容和迁移

- **旧宿主**继续读取目录的 `plugins` 数组，使用内置 CS2 和原神。将这两个 ID 只放在顶层 `officialPlugins` 数组，避免旧宿主重复安装。其他市场插件仍留在 `plugins`。
- **新宿主**只从 `officialPlugins` 接收迁移表登记的 ID。目录和插件清单均应写明最低宿主版本。桌面端过滤不兼容的目录条目，安装时还会检查包内清单。比较时去掉宿主的预发布后缀，因此 `0.2.4-rc.1` 可用于验收 `>=0.2.4` 的包。
- **首版迁移**保留原设置、插件开关和数据开关。升级前已开启且尚未安装的用户在「插件」页确认安装。未上架时可用官方签名 ZIP 本地安装。原来停用的插件不自动安装。插件更新由玩家手动发起，桌面更新器不会代为升级插件。
- **下载版本**由市场目录决定。对迁出的插件，宿主优先请求 `@kotone-plugins/<id>@<version>`。获取失败时可尝试目录中的 ZIP 和对应版本的 GitHub Release。校验失败应停止安装。npm 的 `latest` 标签变更不代表市场已更新。

## 签名和制品

### 准备

1. 在各插件仓库核对版本、最低宿主版本、`bridge_api`、启动命令和许可变更。检查可执行文件、技能、自动化、页面、翻译和配置还原逻辑。插件仓库的 CI 应通过。
2. 在 Windows x64 上分别运行下列命令，任何一步失败都应先排查。最后一步生成的 `target/release-dist/<id>-<version>.zip` 是**未签名构建产物**，仅作为签名输入。

```powershell
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo test --locked
.\scripts\package.ps1
```

### 签名

在持有插件签名身份的 Windows 账户下使用 Python 3.12 和 `cryptography >= 41`。插件使用独立的 Ed25519 密钥。仓库只保存[公钥](../crates/kotone-plugin/src/host/market/official-public-key.bin)。私钥用 Windows 当前用户的 DPAPI 加密，保存在 `%LOCALAPPDATA%\Kotone\ReleaseKeys\plugins-ed25519.dpapi`，不得放进仓库、制品或日志。

仅首次建立签名身份时，维护者才手动运行 `python scripts/sign-market-plugin.py --init`。只要公钥或私钥文件已存在就不能重新初始化。若私钥不可用或公钥不匹配，暂停签名，先恢复签名身份或安排宿主换钥。桌面 Tauri 更新签名使用另一套密钥。

以下在主仓根目录执行，假定主仓与 `kotone-plugins` 同级。后续发布按实际版本替换输入文件和输出目录。

```powershell
$plugins = (Resolve-Path -LiteralPath '..\kotone-plugins').Path
$out = Join-Path $plugins 'release-dist\0.2.4'
foreach ($id in 'cs2', 'genshin') {
    $source = Join-Path $plugins "kotone-plugin-$id\target\release-dist\$id-0.2.0.zip"
    python scripts/sign-market-plugin.py $source $out
    if ($LASTEXITCODE -ne 0) { throw "$id signing failed" }
}
```

[签名工具](../scripts/sign-market-plugin.py)一次生成三份文件。只发布签名输出目录中的制品。

| 文件 | 用途 |
| --- | --- |
| `<id>-<version>.zip` | GitHub Release、本地安装和市场备用下载 |
| `<id>-<version>.zip.sha256` | 最终 ZIP 的 SHA-256，用于本地校验并填写市场目录 |
| `kotone-plugins-<id>-<version>.tgz` | 直接发布到 npm，避免二次打包改变已签名文件 |

ZIP 与 TGZ 去掉 npm 的 `package/` 前缀后，文件名和内容必须逐一相同。二者都包含 `kotone-signature.json`，签名范围见[插件标准](plugin-standard.md#从内置迁出的官方插件)。修改任何文件后须重新构建、审核和签名。只重算 ZIP 的 SHA-256 无法通过宿主验签。

## 验收

首批回归读取 `kotone-plugins/release-dist/0.2.4/` 中的签名 ZIP 与校验文件。先关闭 BetterGI，再从主仓根目录运行以下隔离测试。测试使用临时数据目录，无需启动游戏。

```powershell
$env:KOTONE_TEST_MARKET_PLUGINS = (Resolve-Path -LiteralPath '..\kotone-plugins').Path
cargo test --locked -p kotone-plugin --features host --test migrated_packages -- --ignored
cargo test --locked -p kotone-tauri --lib migrated -- --ignored --test-threads=1
```

分别记录测试版本、包摘要和结果。桌面候选版还需实机检查以下场景。

| 场景 | 验收要点 |
| --- | --- |
| 旧版与新装 | 0.2.3 不重复展示独立版。新宿主仅有六个内置插件，能从市场和本地安装匹配的签名包。 |
| 升级与许可 | 开启、停用、无旧配置分别验证。确认前不安装，安装后沿用旧设置和开关，检查自动化许可。历史卡片安装前可读摘要，安装后可打开对应页面。 |
| 拒绝异常包 | 缺签名、文件被替换、同名冒用、版本不符或最低宿主版本不满足时，安装失败且原有可用版本不应被替换。 |
| CS2 | 验证 GSI 连接、比分与提醒、工具和自动化卡片。核对关闭或卸载后的配置还原，检查覆盖更新不会误触发清理。 |
| 原神 | 验证 BetterGI 目录、任务状态、输入许可、通知和进度卡片。退出 BetterGI 后卸载，检查原有通知设置能否还原。 |
| 更新与卸载 | 手动更新后检查版本、设置和重启。通过桌面端卸载，检查还原失败时保留包和数据，排除原因后能重试。 |

## 发布顺序

首批利用旧宿主忽略 `officialPlugins` 的行为，先准备插件，再发布桌面端。后续仅更新兼容的插件时，完成前四步和已发布宿主回归即可。

1. 在各自的 `l1veIn/kotone-plugin-<id>` 仓库为已验收提交创建 **GitHub Release**，Tag 为 `v<version>`，附上签名 ZIP 和对应的 `.zip.sha256`。从公开地址重新下载核对摘要。
2. 将每份签名 TGZ 直接发布到 **npm**，例如 `npm publish ./kotone-plugins-cs2-0.2.0.tgz --access public --registry=https://registry.npmjs.org`。核对包名、确切版本及从 npm 下载的内容。切勿在源码目录重新打包。
3. 在 **市场目录** 仓库 `kotone-plugins-registry` 的 `registry.json` 更新 `updated` 和 `officialPlugins`。核对 `id`、`version`、`kotone`、`npm`、`repo`、`latestZipUrl` 及签名 ZIP 的 `sha256`。递增目录包版本，发布 `@kotone-plugins/registry`。检查 npm 官方源能读到新目录和两个指定版本的插件。
4. 确认 npm 官方源已生效后，依次将插件包和目录包同步到 **npmmirror**。可对 `https://registry-direct.npmmirror.com/@kotone-plugins/<包名>/sync?sync_upstream=true` 发起 PUT 请求。再从客户端使用的 `https://registry.npmmirror.com` 检查目录版本、指定插件版本和实际安装结果。
5. 按 [Windows 发布清单](release-checklist.md#02x-常规发布)构建**宿主候选版**，在真实目录和两个下载源上复核兼容性、签名、旧版迁移及手动更新。
6. 候选版通过并确认发布后再推送**宿主正式版** Tag。GitHub Release 与 COS 沿用桌面发布流程，默认只推进 COS 的 `releases/latest-0.2.json`。记录宿主、目录和插件版本、公开制品摘要以及验收结果。

### 发现问题

某一步验证失败时停止后续发布。已公开的同版本制品保持不变。若错误版本已进入市场，发布新目录移除该条目或指回上一个可用的签名版本。已安装的用户不会随目录回退自动降级，应提供修复版本和手动更新说明。若怀疑签名密钥泄露，停止分发并安排宿主信任变更，仅撤下目录条目无法让旧宿主拒绝已有签名。

## 后续路线

以下均为后续计划，首版仍由用户确认安装和更新。

- 在启动时检查兼容更新。官方插件的常规更新可自动安装，并提供关闭选项。社区插件继续手动更新。
- 新增许可时先征得用户明确同意。游戏或任务运行中延后切换，更新失败时恢复上一可用版本。
- 对升级前明确开启的插件，后续可考虑自动迁移。保持停用的插件不安装。
