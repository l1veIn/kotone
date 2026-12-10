<#
.SYNOPSIS
    将本机 Kotone 数据目录置为“真实的 0.1.x 老用户升级前状态”，用于反复体验 0.1.x → 0.2.0 升级流程（Windows）。

.DESCRIPTION
    本脚本会：
      1. 停止正在运行的 Kotone 进程（kotone / kotone-tauri）；
      2. 清空 ~/.kotone 中 0.2.0 的新数据、备份与升级标记（-KeepModels 时保留 ~/.kotone/models 本地模型）；
      3. 清空 WebView2 缓存与 Windows 凭据管理器中的 *.kotone 凭据（-KeepSecrets 时保留凭据）；
      4. 写入一份真实的 0.1.x（v0.1.14 格式，无 configVersion）配置：
         - 已完成 0.1.x 引导（firstRunCompleted = true），未配置 0.2.0 琴音连接与呼叫键；
         - 语音输入说话键（默认 CapsLock，按住说话）与频道切换键（Shift+CapsLock）；
         - 拷贝 0.1.x 英雄联盟 / 通用游戏方案（profiles/*.json）并附带一条自定义热词；
         - 写入 3 条 0.1.x 语音识别历史记录（history/history.jsonl）；
         - 若本机 ~/.kotone/models 中已下载本地语音模型，自动匹配 activeModelId 以便升级后立即可按说话键测试！

.PARAMETER KeepModels
    保留 ~/.kotone/models（本地语音识别 / 语音合成 / 唤醒模型），强烈推荐开启，升级后直接可按热键说话。

.PARAMETER KeepSecrets
    保留 Windows 凭据管理器中的 *.kotone 凭据。

.PARAMETER Hotkey
    模拟老用户在 0.1.x 里绑定的说话热键，默认 CapsLock（如 RightAlt、F2、Mouse4 等）。

.PARAMETER AutoStart
    模拟老用户在 0.1.x 里是否开启「打开 Kotone 时自动启动本地识别」（默认 true；设为 false 可测试未启动时弹窗内一键启动）。

.PARAMETER DryRun
    仅预览计划，不做实际删除或写入。

.PARAMETER Force
    跳过交互式确认，直接执行。

.EXAMPLE
    .\scripts\seed-kotone-0.1.ps1 -KeepModels -Force
    保留本地模型并一键还原为 0.1.x 老用户现场，随后启动 Kotone 即可完整体验 0.1.x → 0.2.0 升级流程。

.EXAMPLE
    .\scripts\seed-kotone-0.1.ps1 -KeepModels -Hotkey "RightAlt" -AutoStart:$false -Force
    模拟使用 RightAlt 说话键且未开自启的老用户现场。
#>
[CmdletBinding()]
param(
    [switch]$KeepModels,
    [switch]$KeepSecrets,
    [string]$Hotkey = "CapsLock",
    [bool]$AutoStart = $true,
    [switch]$DryRun,
    [switch]$Force
)

$ErrorActionPreference = "Stop"

$repoRoot = Split-Path -Parent $PSScriptRoot
$fixtureConfig = Join-Path $repoRoot "apps\desktop\src-tauri\tests\fixtures\config-0.1.13-default.json"
$fixtureProfiles = Join-Path $repoRoot "apps\desktop\src-tauri\tests\fixtures\profiles-0.1.13"

if (-not (Test-Path -LiteralPath $fixtureConfig)) {
    throw "找不到 0.1.x 配置模板：$fixtureConfig"
}
if (-not (Test-Path -LiteralPath $fixtureProfiles)) {
    throw "找不到 0.1.x 游戏方案模板：$fixtureProfiles"
}

$kotoneHome = if ($env:KOTONE_HOME) { $env:KOTONE_HOME } else { Join-Path $env:USERPROFILE ".kotone" }
$modelsDir = Join-Path $kotoneHome "models"

function Detect-LocalAsrModel([string]$ModelsRoot) {
    if (-not (Test-Path -LiteralPath $ModelsRoot)) {
        return $null
    }
    # 按优先级探测本机已下载的本地语音识别模型目录
    $candidates = @(
        @{ Engine = "sherpa-streaming"; Prefix = "x-asr-" },
        @{ Engine = "sherpa-streaming"; Prefix = "sherpa-onnx-streaming-" },
        @{ Engine = "sherpa-offline";   Prefix = "sherpa-onnx-sense-voice-" },
        @{ Engine = "sherpa-offline";   Prefix = "sherpa-onnx-funasr-" },
        @{ Engine = "sherpa-offline";   Prefix = "sherpa-onnx-paraformer-" }
    )
    $dirs = @(Get-ChildItem -LiteralPath $ModelsRoot -Directory -ErrorAction SilentlyContinue)
    foreach ($c in $candidates) {
        $hit = $dirs | Where-Object { $_.Name.StartsWith($c.Prefix, [System.StringComparison]::OrdinalIgnoreCase) } | Select-Object -First 1
        if ($null -ne $hit) {
            return @{ Engine = $c.Engine; ModelId = $hit.Name }
        }
    }
    return $null
}

$detectedModel = if ($KeepModels) { Detect-LocalAsrModel $modelsDir } else { $null }

Write-Host ""
Write-Host "== Kotone 0.1.x 老用户升级现场构造计划 ==" -ForegroundColor Cyan
Write-Host ("  数据目录: {0}" -f $kotoneHome)
Write-Host ("  保留模型: {0}    保留凭据: {1}    说话键: {2}    自动加载本地识别: {3}" -f $KeepModels.IsPresent, $KeepSecrets.IsPresent, $Hotkey, $AutoStart)
if ($null -ne $detectedModel) {
    Write-Host ("  检测到本机本地模型: {0} ({1})" -f $detectedModel.ModelId, $detectedModel.Engine) -ForegroundColor Green
} else {
    Write-Host "  本地模型: 使用 0.1.x 默认配置项（未检测到已下载的本地模型或未传 -KeepModels）" -ForegroundColor DarkGray
}

if (-not $DryRun -and -not $Force) {
    Write-Host ""
    $answer = Read-Host "确认先清理当前配置并写入 0.1.x 老用户模拟现场？输入 y 继续，其他任意键取消"
    if ($answer -notmatch '^(y|yes)$') {
        Write-Host "已取消，未做任何修改。" -ForegroundColor Yellow
        exit 0
    }
}

# 1. 复用 reset-kotone-fresh.ps1 清理现有 0.2.0 状态（进程、~/.kotone、WebView2、Windows 凭据）
$resetScript = Join-Path $PSScriptRoot "reset-kotone-fresh.ps1"
$resetArgs = @{}
if ($KeepModels) { $resetArgs["KeepModels"] = $true }
if ($KeepSecrets) { $resetArgs["KeepSecrets"] = $true }
if ($DryRun) { $resetArgs["DryRun"] = $true }
$resetArgs["Force"] = $true

& $resetScript @resetArgs
if ($LASTEXITCODE -ne 0) {
    exit $LASTEXITCODE
}

if ($DryRun) {
    Write-Host ""
    Write-Host "[预览] 将写入 0.1.x config.json（无 configVersion）、profiles/*.json 与 history/history.jsonl。" -ForegroundColor Yellow
    exit 0
}

# 2. 构造 0.1.x config.json
New-Item -ItemType Directory -Force -Path $kotoneHome | Out-Null
$cfg = Get-Content -LiteralPath $fixtureConfig -Raw -Encoding UTF8 | ConvertFrom-Json
$cfg.hotkey.key = $Hotkey
$cfg.ui.firstRunCompleted = $true
$cfg.ui.autoStart = [bool]$AutoStart
if ($null -ne $detectedModel) {
    $cfg.sttEngine = $detectedModel.Engine
    $cfg.activeModelId = $detectedModel.ModelId
}

$configPath = Join-Path $kotoneHome "config.json"
$utf8NoBom = New-Object System.Text.UTF8Encoding($false)
$jsonText = $cfg | ConvertTo-Json -Depth 12
[System.IO.File]::WriteAllText($configPath, $jsonText, $utf8NoBom)

# 3. 拷贝 0.1.x 游戏方案（profiles/*.json），并在 lol.json 里加一条玩家自定义热词方便验收迁移
$profilesTarget = Join-Path $kotoneHome "profiles"
Copy-Item -LiteralPath $fixtureProfiles -Destination $profilesTarget -Recurse -Force
$lolProfilePath = Join-Path $profilesTarget "lol.json"
if (Test-Path -LiteralPath $lolProfilePath) {
    $lol = Get-Content -LiteralPath $lolProfilePath -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($lol.hotwords -notcontains "琴音老用户") {
        $lol.hotwords = @($lol.hotwords) + @("琴音老用户")
    }
    [System.IO.File]::WriteAllText($lolProfilePath, ($lol | ConvertTo-Json -Depth 10), $utf8NoBom)
}

# 4. 写入 3 条真实的 0.1.x 语音识别历史记录（history/history.jsonl）
$historyDir = Join-Path $kotoneHome "history"
New-Item -ItemType Directory -Force -Path $historyDir | Out-Null
$records = @(
    '{"sessionId":"legacy-01","ts":"2026-11-28T13:12:05Z","engineId":"sherpa-streaming","profileId":"lol","finalText":"打野来中路抓一波，对面没闪","audioMs":1820,"firstPartialMs":310,"finalizeLatencyMs":120,"outcome":"sent","error":null,"audioFile":null}',
    '{"sessionId":"legacy-02","ts":"2026-11-28T13:18:42Z","engineId":"sherpa-streaming","profileId":"lol","finalText":"先控小龙别深追","audioMs":1460,"firstPartialMs":280,"finalizeLatencyMs":110,"outcome":"sent","error":null,"audioFile":null}',
    '{"sessionId":"legacy-03","ts":"2026-11-28T13:25:19Z","engineId":"sherpa-streaming","profileId":"lol","finalText":"好兄弟这波漂亮","audioMs":1180,"firstPartialMs":250,"finalizeLatencyMs":95,"outcome":"sent","error":null,"audioFile":null}'
) -join "`n"
[System.IO.File]::WriteAllText((Join-Path $historyDir "history.jsonl"), ($records + "`n"), $utf8NoBom)

Write-Host ""
Write-Host "== 0.1.x 老用户现场已就绪 ==" -ForegroundColor Green
Write-Host ("  配置: {0}（说话键 {1} · 按住说话，频道切换 Shift+CapsLock）" -f $configPath, $Hotkey)
Write-Host ("  游戏方案: {0}（含自定义热词「琴音老用户」）" -f $profilesTarget)
Write-Host ("  识别记录: {0}（3 条旧记录）" -f (Join-Path $historyDir "history.jsonl"))
Write-Host ""
Write-Host "现在启动 Kotone 0.2.0（正式版或 .\scripts\dev-admin.ps1），即可体验完整的「0.1.x 老用户升级」流程：" -ForegroundColor Cyan
Write-Host "  1. 后台自动备份到 ~/.kotone/backup-before-0.2/，并无感迁好语音输入插件、热键、热词与识别记录；"
Write-Host "  2. 弹出简洁的「欢迎回到 Kotone 0.2.0」卡片（可点「先只用原来的语音输入」验证原热键立即可用，或直接点「填入 DeepSeek Key」进入老朋友升级引导）。"
