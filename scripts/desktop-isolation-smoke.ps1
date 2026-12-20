# 原生桌面隔离冒烟（T1）：在隔离根目录中启动真实桌面程序，确认状态与 WebView 数据只写入隔离根目录，
# 退出后没有残留进程，最后用 isolation-clean 清理。只读取真实位置的元数据（是否存在、修改时间），不读写其内容。
#
# 用法：先构建带前端的桌面程序（npx tauri build --debug --no-bundle），再运行
#   pwsh scripts/desktop-isolation-smoke.ps1 [-Exe <程序路径>] [-TimeoutSec 90]
param(
    [string]$Exe = (Join-Path $PSScriptRoot '..\src-tauri\target\debug\skill-sync-manager.exe'),
    [int]$TimeoutSec = 90
)
$ErrorActionPreference = 'Stop'
$Exe = (Resolve-Path $Exe).Path

function Get-Stamp([string]$Path) {
    if (Test-Path -LiteralPath $Path) { (Get-Item -LiteralPath $Path -Force).LastWriteTimeUtc.Ticks } else { 'absent' }
}

# 真实位置：正式数据目录与框架默认的 WebView 配置目录。
$realLocal = [Environment]::GetFolderPath('LocalApplicationData')
$watched = @(
    (Join-Path $realLocal 'skill-sync-manager'),
    (Join-Path $realLocal 'skill-sync-manager\state.json'),
    (Join-Path $realLocal 'com.skill-sync.manager'),
    (Join-Path $realLocal 'com.skill-sync.manager\EBWebView')
)
$before = @{}; foreach ($p in $watched) { $before[$p] = Get-Stamp $p }

$root = Join-Path ([IO.Path]::GetTempPath()) ("sm-iso-smoke-" + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $root | Out-Null
Set-Content -LiteralPath (Join-Path $root '.skills-manager-isolation') -Value 'smoke'
$sentinel = Join-Path $root 'home\.codex\skills\isolation-sentinel'
New-Item -ItemType Directory -Path $sentinel -Force | Out-Null
Set-Content -LiteralPath (Join-Path $sentinel 'SKILL.md') -Value "---`nname: isolation-sentinel`ndescription: 合成哨兵`n---"

$failures = New-Object System.Collections.Generic.List[string]
$env:SKILLS_MANAGER_ISOLATION_ROOT = $root
Remove-Item Env:SKILLS_MANAGER_DATA_DIR -ErrorAction SilentlyContinue
$proc = Start-Process -FilePath $Exe -PassThru
try {
    $state = Join-Path $root 'data\state.json'
    $webview = Join-Path $root 'data\webview'
    $deadline = (Get-Date).AddSeconds($TimeoutSec)
    while ((Get-Date) -lt $deadline -and -not ((Test-Path $state) -and (Test-Path $webview))) {
        if ($proc.HasExited) { $failures.Add("桌面程序提前退出，退出码 $($proc.ExitCode)"); break }
        Start-Sleep -Milliseconds 500
    }
    # 系统边界证据：WebView2 浏览器进程实际使用的用户数据目录必须在隔离根目录内。
    $exeName = [IO.Path]::GetFileName($Exe)
    $webviews = @()
    $wvDeadline = (Get-Date).AddSeconds(20)
    while ((Get-Date) -lt $wvDeadline -and -not $webviews) {
        $webviews = @(Get-CimInstance Win32_Process -Filter "Name = 'msedgewebview2.exe'" |
            Where-Object { $_.CommandLine -and $_.CommandLine.Contains("--webview-exe-name=$exeName") -and $_.CommandLine.Contains('--user-data-dir=') })
        if (-not $webviews) { Start-Sleep -Milliseconds 500 }
    }
    if (-not $webviews) { $failures.Add('没有观察到本程序的 WebView2 浏览器进程') }
    $checked = 0
    foreach ($wv in $webviews) {
        if ($wv.CommandLine -match '--user-data-dir="?([^"]+?)"?(\s--|$)') {
            $dir = $Matches[1]
            $checked++
            if (-not $dir.StartsWith($root, [StringComparison]::OrdinalIgnoreCase)) { $failures.Add("WebView2 进程 #$($wv.ProcessId) 的用户数据目录越出隔离根目录：$dir") }
        }
    }
    if ($webviews -and $checked -eq 0) { $failures.Add('未能从 WebView2 进程命令行解析出用户数据目录') }
    if ($checked) { Write-Host "观察到 $($webviews.Count) 个 WebView2 进程，核对了其中 $checked 个的用户数据目录" }
    if (-not (Test-Path (Join-Path $webview 'EBWebView'))) { $failures.Add('WebView2 未在隔离根目录内生成 EBWebView 配置') }
    if (-not (Test-Path $state)) { $failures.Add('隔离数据目录中没有生成状态文件（前端未完成初始化）') }
    if (-not (Test-Path $webview)) { $failures.Add('WebView 数据目录没有落在隔离根目录内') }
    if (Test-Path $state) {
        $text = Get-Content -LiteralPath $state -Raw
        $hub = (Join-Path $root 'hub').Replace('\', '\\')
        if (-not $text.Contains($hub)) { $failures.Add('状态文件中的中枢不在隔离根目录内') }
    }
}
finally {
    if (-not $proc.HasExited) { & taskkill.exe /PID $proc.Id /T /F | Out-Null }
    Remove-Item Env:SKILLS_MANAGER_ISOLATION_ROOT
}

Start-Sleep -Seconds 3
$leftover = Get-CimInstance Win32_Process | Where-Object { $_.CommandLine -and $_.CommandLine.Contains($root) }
if ($leftover) { $failures.Add("退出后仍有残留进程：$(($leftover | ForEach-Object { "$($_.Name)#$($_.ProcessId)" }) -join ', ')") }

foreach ($p in $watched) {
    $after = Get-Stamp $p
    if ($after -ne $before[$p]) { $failures.Add("真实位置发生变化：$p（$($before[$p]) -> $after）") }
}

# 清理命令本身也在一个新的隔离根目录中运行。
$runner = Join-Path ([IO.Path]::GetTempPath()) ("sm-iso-runner-" + [guid]::NewGuid().ToString('N'))
$env:SKILLS_MANAGER_ISOLATION_ROOT = $runner
& $Exe isolation-clean $root | Out-Host
$cleanExit = $LASTEXITCODE
Remove-Item Env:SKILLS_MANAGER_ISOLATION_ROOT
& $Exe isolation-clean $runner | Out-Null
if ($cleanExit -ne 0 -or (Test-Path $root)) { $failures.Add('isolation-clean 未能删除带标记的隔离根目录') }

if ($failures.Count) {
    Write-Host "桌面隔离冒烟失败："
    $failures | ForEach-Object { Write-Host "  - $_" }
    exit 1
}
Write-Host "桌面隔离冒烟通过：状态与 WebView 数据只写入隔离根目录，无残留进程，真实位置未变化，已清理。"
