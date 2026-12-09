<#
.SYNOPSIS
    重置本机 Kotone 到“首次安装、从零开始”的干净状态（Windows）。

.DESCRIPTION
    用于反复体验 Kotone 的首次启动与引导流程。默认会：
      1. 优雅结束正在运行的 Kotone 进程（kotone / kotone-tauri）；
      2. 清理用户数据目录 ~/.kotone（配置、对话、记忆、自动化、已装插件、内置浏览器、日志等）；
      3. 清理 Tauri WebView2 本地存储（%LOCALAPPDATA%\com.l1vein.kotone 与 %APPDATA%\com.l1vein.kotone）；
      4. 清理 Windows 凭据管理器中主实例保存的 *.kotone 凭据（API Key、插件登录凭据等）；
      5. 移除当前用户开机自启注册表项 HKCU\...\Run\Kotone。

    注意：本脚本只清理配置与运行时数据，不卸载 Kotone 程序本身。

.PARAMETER KeepModels
    保留 ~/.kotone/models（本地语音识别 / 语音合成 / 唤醒模型），避免重复下载大文件。

.PARAMETER KeepSecrets
    保留 Windows 凭据管理器中的 *.kotone 凭据（API Key 等）。

.PARAMETER IncludeIsolated
    同时清理自动化测试残留的隔离凭据（*.kotone@*）。

.PARAMETER DryRun
    仅打印将要清理的项目，不做任何实际删除。

.PARAMETER Force
    跳过交互式确认提示，直接执行清理。

.EXAMPLE
    .\scripts\reset-kotone-fresh.ps1 -DryRun
    先预览会被清理的所有项目。

.EXAMPLE
    .\scripts\reset-kotone-fresh.ps1 -Force
    完全清空本机 Kotone（含模型与凭据），回到纯零状态。

.EXAMPLE
    .\scripts\reset-kotone-fresh.ps1 -KeepModels -Force
    清空全部配置、插件与凭据，但保留已下载的本地模型，适合高频反复测首次引导。
#>
[CmdletBinding()]
param(
    [switch]$KeepModels,
    [switch]$KeepSecrets,
    [switch]$IncludeIsolated,
    [switch]$DryRun,
    [switch]$Force
)

$ErrorActionPreference = "Stop"

$kotoneHome = if ($env:KOTONE_HOME) { $env:KOTONE_HOME } else { Join-Path $env:USERPROFILE ".kotone" }
$localWebViewDir = Join-Path $env:LOCALAPPDATA "com.l1vein.kotone"
$roamingWebViewDir = Join-Path $env:APPDATA "com.l1vein.kotone"
$runRegPath = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
$runRegName = "Kotone"

# Win32 Credential Manager P/Invoke（不依赖 cmdkey 文本输出，避免中英文系统及长目标名换行截断）
$credHelperCode = @"
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;

public static class KotoneCredHelper
{
    private const uint CRED_TYPE_GENERIC = 1;

    [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
    private struct CREDENTIAL
    {
        public uint Flags;
        public uint Type;
        public string TargetName;
        public string Comment;
        public System.Runtime.InteropServices.ComTypes.FILETIME LastWritten;
        public uint CredentialBlobSize;
        public IntPtr CredentialBlob;
        public uint Persist;
        public uint AttributeCount;
        public IntPtr Attributes;
        public string TargetAlias;
        public string UserName;
    }

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern bool CredEnumerateW(string filter, uint flags, out uint count, out IntPtr credentials);

    [DllImport("advapi32.dll", CharSet = CharSet.Unicode, SetLastError = true)]
    private static extern bool CredDeleteW(string target, uint type, uint flags);

    [DllImport("advapi32.dll", SetLastError = true)]
    private static extern void CredFree(IntPtr buffer);

    public static string[] ListTargets(bool includeIsolated)
    {
        uint count;
        IntPtr pCreds;
        if (!CredEnumerateW(null, 0, out count, out pCreds))
        {
            return new string[0];
        }
        var results = new List<string>();
        try
        {
            int ptrSize = IntPtr.Size;
            for (int i = 0; i < count; i++)
            {
                IntPtr pCred = Marshal.ReadIntPtr(pCreds, i * ptrSize);
                CREDENTIAL cred = (CREDENTIAL)Marshal.PtrToStructure(pCred, typeof(CREDENTIAL));
                if (cred.Type != CRED_TYPE_GENERIC || string.IsNullOrEmpty(cred.TargetName))
                {
                    continue;
                }
                string t = cred.TargetName;
                bool isMain = t.EndsWith(".kotone", StringComparison.OrdinalIgnoreCase);
                bool isIsolated = includeIsolated && t.IndexOf(".kotone@", StringComparison.OrdinalIgnoreCase) >= 0;
                if (isMain || isIsolated)
                {
                    results.Add(t);
                }
            }
        }
        finally
        {
            CredFree(pCreds);
        }
        results.Sort(StringComparer.OrdinalIgnoreCase);
        return results.ToArray();
    }

    public static bool DeleteTarget(string target)
    {
        return CredDeleteW(target, CRED_TYPE_GENERIC, 0);
    }
}
"@

if (-not ("KotoneCredHelper" -as [type])) {
    Add-Type -TypeDefinition $credHelperCode -Language CSharp
}

function Write-Section([string]$Title) {
    Write-Host ""
    Write-Host "== $Title ==" -ForegroundColor Cyan
}

function Format-Action([string]$Label, [string]$Detail) {
    if ($DryRun) {
        Write-Host ("  [预览] {0}: {1}" -f $Label, $Detail) -ForegroundColor Yellow
    } else {
        Write-Host ("  [清理] {0}: {1}" -f $Label, $Detail) -ForegroundColor Green
    }
}

# 1. 盘点将要清理的内容
$runningProcs = @(Get-Process -Name "kotone", "kotone-tauri" -ErrorAction SilentlyContinue)
$homeEntries = @()
if (Test-Path -LiteralPath $kotoneHome) {
    $homeEntries = @(Get-ChildItem -LiteralPath $kotoneHome -Force -ErrorAction SilentlyContinue | Where-Object {
        -not ($KeepModels -and $_.PSIsContainer -and $_.Name -ieq "models")
    })
}
$webViewDirs = @($localWebViewDir, $roamingWebViewDir | Where-Object { Test-Path -LiteralPath $_ })
$credTargets = if ($KeepSecrets) { @() } else { @([KotoneCredHelper]::ListTargets([bool]$IncludeIsolated)) }
$hasAutostart = $false
try {
    $regItem = Get-ItemProperty -Path $runRegPath -Name $runRegName -ErrorAction SilentlyContinue
    if ($null -ne $regItem -and $null -ne $regItem.$runRegName) {
        $hasAutostart = $true
    }
} catch {
    $hasAutostart = $false
}

Write-Section "Kotone 干净初始化计划"
Write-Host ("  数据目录: {0}" -f $kotoneHome)
Write-Host ("  保留模型: {0}    保留凭据: {1}    含测试隔离凭据: {2}    预览模式: {3}" -f $KeepModels.IsPresent, $KeepSecrets.IsPresent, $IncludeIsolated.IsPresent, $DryRun.IsPresent)

if ($runningProcs.Count -gt 0) {
    Write-Host ("  运行中进程: {0}" -f (($runningProcs | ForEach-Object { "$($_.ProcessName)(PID $($_.Id))" }) -join ", "))
}
if ($homeEntries.Count -gt 0) {
    $names = ($homeEntries | ForEach-Object { if ($_.PSIsContainer) { "$($_.Name)/" } else { $_.Name } }) -join ", "
    Write-Host ("  数据目录待删 ({0} 项): {1}" -f $homeEntries.Count, $names)
} else {
    Write-Host "  数据目录: 无需清理（目录不存在或已清空）"
}
if ($webViewDirs.Count -gt 0) {
    Write-Host ("  WebView2 缓存 ({0} 处): {1}" -f $webViewDirs.Count, ($webViewDirs -join ", "))
}
if (-not $KeepSecrets) {
    Write-Host ("  Windows 凭据 ({0} 条): {1}" -f $credTargets.Count, $(if ($credTargets.Count -gt 0) { $credTargets -join ", " } else { "无" }))
}
if ($hasAutostart) {
    Write-Host ("  开机自启项: {0}\{1}" -f $runRegPath, $runRegName)
}

$nothingToDo = ($runningProcs.Count -eq 0) -and ($homeEntries.Count -eq 0) -and ($webViewDirs.Count -eq 0) -and ($credTargets.Count -eq 0) -and (-not $hasAutostart)
if ($nothingToDo) {
    Write-Host ""
    Write-Host "本机已经没有可清理的 Kotone 配置与状态，处于全新状态。" -ForegroundColor Green
    exit 0
}

if (-not $DryRun -and -not $Force) {
    Write-Host ""
    $answer = Read-Host "确认执行以上清理？输入 y 继续，其他任意键取消"
    if ($answer -notmatch '^(y|yes)$') {
        Write-Host "已取消，未做任何修改。" -ForegroundColor Yellow
        exit 0
    }
}

# 2. 停止运行中的 Kotone 进程
if ($runningProcs.Count -gt 0) {
    Write-Section "停止运行中的 Kotone 进程"
    foreach ($proc in $runningProcs) {
        Format-Action "停止进程" ("{0} (PID {1})" -f $proc.ProcessName, $proc.Id)
        if (-not $DryRun) {
            Stop-Process -Id $proc.Id -Force -ErrorAction SilentlyContinue
        }
    }
    if (-not $DryRun) {
        Start-Sleep -Milliseconds 800
    }
}

# 3. 清理 ~/.kotone
if ($homeEntries.Count -gt 0) {
    Write-Section "清理用户数据目录"
    if (-not $KeepModels -and (Test-Path -LiteralPath $kotoneHome)) {
        Format-Action "删除目录" $kotoneHome
        if (-not $DryRun) {
            Remove-Item -LiteralPath $kotoneHome -Recurse -Force
        }
    } else {
        foreach ($item in $homeEntries) {
            $kind = if ($item.PSIsContainer) { "删除目录" } else { "删除文件" }
            Format-Action $kind $item.FullName
            if (-not $DryRun) {
                Remove-Item -LiteralPath $item.FullName -Recurse -Force
            }
        }
    }
}

# 4. 清理 Tauri WebView2 本地存储（localStorage / 引导标记 / 语言偏好）
if ($webViewDirs.Count -gt 0) {
    Write-Section "清理 WebView2 本地存储"
    foreach ($dir in $webViewDirs) {
        Format-Action "删除目录" $dir
        if (-not $DryRun) {
            Remove-Item -LiteralPath $dir -Recurse -Force
        }
    }
}

# 5. 清理 Windows 凭据管理器中的 Kotone 凭据
if ($credTargets.Count -gt 0) {
    Write-Section "清理 Windows 凭据管理器"
    foreach ($target in $credTargets) {
        Format-Action "删除凭据" $target
        if (-not $DryRun) {
            $ok = [KotoneCredHelper]::DeleteTarget($target)
            if (-not $ok) {
                Write-Warning ("删除凭据失败：{0}" -f $target)
            }
        }
    }
}

# 6. 清理开机自启注册表项
if ($hasAutostart) {
    Write-Section "清理开机自启项"
    Format-Action "移除注册表值" ("{0}\{1}" -f $runRegPath, $runRegName)
    if (-not $DryRun) {
        Remove-ItemProperty -Path $runRegPath -Name $runRegName -ErrorAction SilentlyContinue
    }
}

Write-Host ""
if ($DryRun) {
    Write-Host "预览结束，未删除任何文件或凭据。去掉 -DryRun 即可真正执行。" -ForegroundColor Yellow
} else {
    Write-Host "Kotone 已重置完成！现在重新启动 Kotone 即可从零开始体验首次引导。" -ForegroundColor Green
}
