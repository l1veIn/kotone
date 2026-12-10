<#
.SYNOPSIS
    以管理员身份启动 Kotone 开发环境（pnpm dev），自动绕开 Windows %TEMP% 的 esbuild 权限冲突。

.DESCRIPTION
    1. 若当前终端不是管理员权限，自动弹 UAC 以管理员身份重开 PowerShell 窗口执行；
    2. 将当前会话的 TEMP / TMP 指向仓库下的 target\tmp，避免 Windows 实时扫描或 ACL 导致 esbuild 删临时文件报 Access is denied；
    3. 可选带 -Reset 先清空本机 Kotone 配置，再直接启动 pnpm dev，适合高频复测“从零开始”流程。

.PARAMETER Reset
    启动 pnpm dev 前先调用 scripts\reset-kotone-fresh.ps1 -Force 清空本机 Kotone 配置。

.PARAMETER KeepModels
    与 -Reset 配合使用：清空配置与凭据，但保留 ~/.kotone/models 已下载的本地模型。

.PARAMETER KeepSecrets
    与 -Reset 配合使用：保留 Windows 凭据管理器中的 API Key。

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File ./scripts/dev-admin.ps1
    直接以管理员身份启动 pnpm dev。

.EXAMPLE
    powershell -ExecutionPolicy Bypass -File ./scripts/dev-admin.ps1 -Reset -KeepModels
    先一键重置配置（保留本地模型），再以管理员身份启动 pnpm dev。
#>
[CmdletBinding()]
param(
    [switch]$Reset,
    [switch]$KeepModels,
    [switch]$KeepSecrets
)

$ErrorActionPreference = "Stop"

function Test-IsAdmin {
    $identity = [Security.Principal.WindowsIdentity]::GetCurrent()
    $principal = New-Object Security.Principal.WindowsPrincipal($identity)
    return $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

if (-not (Test-IsAdmin)) {
    $argList = @(
        "-NoProfile",
        "-ExecutionPolicy", "Bypass",
        "-File", "`"$PSCommandPath`""
    )
    if ($Reset) { $argList += "-Reset" }
    if ($KeepModels) { $argList += "-KeepModels" }
    if ($KeepSecrets) { $argList += "-KeepSecrets" }

    Write-Host "正在请求管理员权限以启动 Kotone dev..." -ForegroundColor Cyan
    Start-Process -FilePath "powershell.exe" -Verb RunAs -ArgumentList $argList
    exit 0
}

$repoRoot = Split-Path -Parent $PSScriptRoot
Set-Location -LiteralPath $repoRoot

$tmpDir = Join-Path $repoRoot "target\tmp"
New-Item -ItemType Directory -Force -Path $tmpDir | Out-Null
$env:TEMP = $tmpDir
$env:TMP = $tmpDir

Write-Host "== Kotone 管理员开发模式 ==" -ForegroundColor Cyan
Write-Host ("  工作目录: {0}" -f $repoRoot)
Write-Host ("  临时目录: {0}" -f $tmpDir)

if ($Reset) {
    $resetScript = Join-Path $PSScriptRoot "reset-kotone-fresh.ps1"
    $resetArgs = @{ Force = $true }
    if ($KeepModels) { $resetArgs.KeepModels = $true }
    if ($KeepSecrets) { $resetArgs.KeepSecrets = $true }
    Write-Host ""
    Write-Host "先重置本机 Kotone 配置..." -ForegroundColor Yellow
    & $resetScript @resetArgs
    if ($LASTEXITCODE -ne 0) {
        Write-Host "重置脚本失败（退出码 $LASTEXITCODE）。" -ForegroundColor Red
        Read-Host "按回车关闭窗口"
        exit $LASTEXITCODE
    }
}

Write-Host ""
Write-Host "启动 pnpm dev..." -ForegroundColor Green
pnpm dev
$code = $LASTEXITCODE
if ($code -ne 0) {
    Write-Host ""
    Write-Host "pnpm dev 异常退出（退出码 $code）。" -ForegroundColor Red
    Read-Host "按回车关闭窗口"
    exit $code
}
