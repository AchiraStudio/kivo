<#
.SYNOPSIS
  Kivo + Antigravity CLI (agy) all-in-one setup and launcher for Windows.

.DESCRIPTION
  SETUP (default, run once per PC):
    1. Preflight checks (Windows, PowerShell, internet, TLS 1.2)
    2. Prerequisites: WebView2 Runtime and Visual C++ x64 runtime (Microsoft-signed downloads only)
    3. Install or update Kivo from the latest GitHub release
    4. Install or update the Antigravity CLI (agy)
    5. Start Kivo, read its MCP token, register the "kivo" MCP server in agy
    6. Sign in to agy (opens the browser once; cached afterwards)
    7. Create Desktop + Start Menu shortcuts, then start everything

  LAUNCH (-Launch, used by the shortcut every time):
    checks for Kivo / agy updates (at most every 6 hours), starts Kivo, waits for its MCP
    server, re-syncs the MCP token into agy, opens the browser on the Remote Control
    dashboard and starts `agy --remote-control` in the Kivo workspace folder.

.PARAMETER Launch        Start Kivo + agy (what the shortcut does) instead of full setup.
.PARAMETER NoUpdate      Skip Kivo / agy update checks.
.PARAMETER SkipPrereqs   Do not check or install WebView2 / VC++ runtimes.
.PARAMETER Daemon        Also register the always-on `agy remote-control` background daemon.
.PARAMETER NoBrowser     Do not open the browser.
.PARAMETER DryRun        Show what would happen; install, register and change nothing.
.PARAMETER Workspace     Folder agy opens in (default: %USERPROFILE%\Kivo-Workspace).
.PARAMETER Effort        Reasoning level of the locked model: low, medium or high (default high).
                         agy always starts with Gemini 4 Hydrogen at this level; xhigh/max are refused.

.NOTES
  Everything is per-user except the Visual C++ / WebView2 runtimes, which show a normal
  Windows UAC prompt only if they are missing. Log files: %LOCALAPPDATA%\KivoAIO\logs
#>
[CmdletBinding()]
param(
    [switch]$Launch,
    [switch]$NoUpdate,
    [switch]$SkipPrereqs,
    [switch]$Daemon,
    [switch]$NoBrowser,
    [switch]$DryRun,
    [string]$Workspace,
    [ValidateSet('low', 'medium', 'high')]
    [string]$Effort = 'high'
)

$ErrorActionPreference = 'Stop'
$ProgressPreference    = 'SilentlyContinue'   # Invoke-WebRequest is ~10x faster without the progress bar

# ----------------------------------------------------------------------------
# Constants
# ----------------------------------------------------------------------------
$script:Repo          = 'AchiraStudio/kivo'
$script:McpPort       = 3700
$script:McpName       = 'kivo'
$script:AppHome       = Join-Path $env:LOCALAPPDATA 'KivoAIO'
$script:LogDir        = Join-Path $script:AppHome 'logs'
$script:ConfigPath    = Join-Path $script:AppHome 'config.json'
$script:InstalledCopy = Join-Path $script:AppHome 'kivo-aio.ps1'
$script:KivoData      = Join-Path $env:APPDATA 'com.kivo.app'
$script:RemoteUrl     = 'https://antigravity.google.com'
$script:UpdateEveryH  = 6
$script:ModelFamily   = 'gemini-4-hydrogen'   # the only model family this launcher uses
if (-not $Workspace) { $Workspace = Join-Path $env:USERPROFILE 'Kivo-Workspace' }

# ----------------------------------------------------------------------------
# Output helpers
# ----------------------------------------------------------------------------
function Write-Step([string]$m) { Write-Host ''; Write-Host "==> $m" -ForegroundColor Cyan }
function Write-Ok([string]$m)   { Write-Host "    [ok]   $m" -ForegroundColor Green }
function Write-Info([string]$m) { Write-Host "    [..]   $m" -ForegroundColor Gray }
function Write-Warn2([string]$m){ Write-Host "    [warn] $m" -ForegroundColor Yellow }
function Write-Dry([string]$m)  { Write-Host "    [dry-run] $m" -ForegroundColor Magenta }

function Show-Failure([string]$message) {
    Write-Host ''
    Write-Host "ERROR: $message" -ForegroundColor Red
    if ($Launch -and -not $DryRun) {
        # The launcher runs hidden, so a console message would never be seen.
        try {
            Add-Type -AssemblyName System.Windows.Forms
            [void][System.Windows.Forms.MessageBox]::Show("$message`n`nLogs: $($script:LogDir)", 'Kivo launcher', 'OK', 'Error')
        } catch { }
    }
}

# ----------------------------------------------------------------------------
# Generic helpers
# ----------------------------------------------------------------------------
function Initialize-Network {
    [Net.ServicePointManager]::SecurityProtocol = [Net.SecurityProtocolType]::Tls12
}

function Test-Admin {
    $id = [Security.Principal.WindowsIdentity]::GetCurrent()
    (New-Object Security.Principal.WindowsPrincipal $id).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

function Get-Json([string]$Url) {
    $headers = @{ 'User-Agent' = 'kivo-aio-setup'; 'Accept' = 'application/vnd.github+json' }
    Invoke-RestMethod -Uri $Url -Headers $headers -TimeoutSec 20
}

function Save-Download([string]$Url, [string]$Dest) {
    for ($i = 1; $i -le 3; $i++) {
        try {
            Invoke-WebRequest -Uri $Url -OutFile $Dest -UseBasicParsing -TimeoutSec 600 -Headers @{ 'User-Agent' = 'kivo-aio-setup' }
            if ((Get-Item $Dest).Length -gt 0) { return }
        } catch {
            if ($i -eq 3) { throw "Download failed ($Url): $($_.Exception.Message)" }
            Write-Warn2 "Download attempt $i failed, retrying..."
            Start-Sleep -Seconds (2 * $i)
        }
    }
}

function New-WorkDir {
    $d = Join-Path ([IO.Path]::GetTempPath()) ('kivo-aio-' + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $d | Out-Null
    $d
}

function Assert-SignedBy([string]$Path, [string]$SubjectLike) {
    $sig = Get-AuthenticodeSignature -FilePath $Path
    if ($sig.Status -ne 'Valid' -or $sig.SignerCertificate.Subject -notlike $SubjectLike) {
        throw "Refusing to run $(Split-Path $Path -Leaf): signature is '$($sig.Status)' / '$($sig.SignerCertificate.Subject)'."
    }
}

# Run a native program with a hard timeout and captured output (never hangs the script).
function Invoke-Native([string]$File, [string[]]$Arguments, [int]$TimeoutSec = 60) {
    $psi = New-Object Diagnostics.ProcessStartInfo
    $psi.FileName = $File
    $psi.Arguments = ($Arguments | ForEach-Object { if ($_ -match '[\s"]') { '"' + ($_ -replace '"', '\"') + '"' } else { $_ } }) -join ' '
    $psi.UseShellExecute = $false
    $psi.RedirectStandardOutput = $true
    $psi.RedirectStandardError = $true
    $psi.CreateNoWindow = $true
    $p = [Diagnostics.Process]::Start($psi)
    $out = $p.StandardOutput.ReadToEndAsync()
    $err = $p.StandardError.ReadToEndAsync()
    if (-not $p.WaitForExit($TimeoutSec * 1000)) {
        try { $p.Kill() } catch { }
        return @{ ExitCode = -1; Output = 'timed out'; TimedOut = $true }
    }
    $p.WaitForExit()
    @{ ExitCode = $p.ExitCode; Output = (($out.Result + "`n" + $err.Result).Trim()); TimedOut = $false }
}

function ConvertTo-Version([string]$s) {
    $clean = ($s -replace '^[vV]', '') -replace '[-+].*$', ''
    $v = $null
    if ([version]::TryParse($clean, [ref]$v)) { return $v }
    [version]'0.0.0'
}

# ----------------------------------------------------------------------------
# Persisted config (paths, update stamps, token fingerprint - never the token itself)
# ----------------------------------------------------------------------------
function Get-Config {
    if (Test-Path $script:ConfigPath) {
        try { return Get-Content $script:ConfigPath -Raw | ConvertFrom-Json } catch { }
    }
    New-Object psobject
}

function Set-ConfigValue([string]$Name, $Value) {
    if ($DryRun) { return }
    New-Item -ItemType Directory -Force -Path $script:AppHome | Out-Null
    $cfg = Get-Config
    if ($cfg.PSObject.Properties.Name -contains $Name) { $cfg.$Name = $Value }
    else { $cfg | Add-Member -NotePropertyName $Name -NotePropertyValue $Value }
    [IO.File]::WriteAllText($script:ConfigPath, ($cfg | ConvertTo-Json -Depth 5), (New-Object Text.UTF8Encoding($false)))
}

function Get-ConfigValue([string]$Name) {
    $cfg = Get-Config
    if ($cfg.PSObject.Properties.Name -contains $Name) { return $cfg.$Name }
    $null
}

# ----------------------------------------------------------------------------
# Step 1: preflight
# ----------------------------------------------------------------------------
function Test-Preflight {
    Write-Step 'Preflight checks'
    if ([Environment]::OSVersion.Platform -ne 'Win32NT') { throw 'This script is for Windows only.' }
    if ([Environment]::OSVersion.Version.Major -lt 10)   { throw 'Windows 10 or newer is required.' }
    if (-not [Environment]::Is64BitOperatingSystem)      { throw 'A 64-bit Windows is required (Kivo ships x64 only).' }
    if ($PSVersionTable.PSVersion.Major -lt 5)           { throw 'PowerShell 5.1 or newer is required.' }
    Write-Ok "Windows $([Environment]::OSVersion.Version), PowerShell $($PSVersionTable.PSVersion)"
    Initialize-Network
    try { $null = Invoke-WebRequest -Uri 'https://api.github.com' -UseBasicParsing -TimeoutSec 15 -Headers @{ 'User-Agent' = 'kivo-aio-setup' } }
    catch { throw "Cannot reach github.com. Check the internet connection / proxy. ($($_.Exception.Message))" }
    Write-Ok 'Internet access to GitHub works'
    if ((Get-PSDrive -Name ($env:SystemDrive.TrimEnd(':')) -ErrorAction SilentlyContinue).Free -lt 1GB) {
        Write-Warn2 'Less than 1 GB free on the system drive; installs may fail.'
    }
}

# ----------------------------------------------------------------------------
# Step 2: prerequisites
# ----------------------------------------------------------------------------
function Test-WebView2 {
    $keys = @(
        'HKLM:\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}',
        'HKLM:\SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}',
        'HKCU:\SOFTWARE\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}'
    )
    foreach ($k in $keys) {
        $pv = (Get-ItemProperty -Path $k -Name pv -ErrorAction SilentlyContinue).pv
        if ($pv -and $pv -ne '0.0.0.0') { return $pv }
    }
    $null
}

function Test-VCRedist {
    $k = 'HKLM:\SOFTWARE\Microsoft\VisualStudio\14.0\VC\Runtimes\x64'
    $p = Get-ItemProperty -Path $k -ErrorAction SilentlyContinue
    if ($p -and $p.Installed -eq 1) { return "$($p.Major).$($p.Minor).$($p.Bld)" }
    $null
}

# Downloads a Microsoft installer, verifies its signature, runs it (UAC prompt only if needed).
function Install-MicrosoftRuntime([string]$Name, [string]$Url, [string[]]$InstallArgs) {
    if ($DryRun) { Write-Dry "would download + install $Name from $Url"; return }
    $dir = New-WorkDir
    try {
        $exe = Join-Path $dir (($Name -replace '\W', '') + '.exe')
        Write-Info "Downloading $Name..."
        Save-Download $Url $exe
        Assert-SignedBy $exe '*Microsoft Corporation*'
        Write-Info "Installing $Name (accept the Windows prompt if it appears)..."
        $params = @{ FilePath = $exe; ArgumentList = $InstallArgs; Wait = $true; PassThru = $true }
        if (-not (Test-Admin)) { $params.Verb = 'RunAs' }
        $p = Start-Process @params
        # 3010 = success, reboot suggested
        if ($p.ExitCode -notin 0, 1638, 3010) { throw "$Name installer exited with code $($p.ExitCode)." }
    } finally { Remove-Item $dir -Recurse -Force -ErrorAction SilentlyContinue }
}

function Install-Prerequisites {
    Write-Step 'Prerequisites'
    $vc = Test-VCRedist
    if ($vc) { Write-Ok "Visual C++ x64 runtime $vc" }
    else {
        Write-Info 'Visual C++ x64 runtime missing'
        Install-MicrosoftRuntime 'Visual C++ Redistributable' 'https://aka.ms/vs/17/release/vc_redist.x64.exe' @('/install', '/quiet', '/norestart')
        if (-not $DryRun) { if (Test-VCRedist) { Write-Ok 'Visual C++ x64 runtime installed' } else { Write-Warn2 'Could not confirm the VC++ runtime; continuing.' } }
    }
    $wv = Test-WebView2
    if ($wv) { Write-Ok "WebView2 Runtime $wv" }
    else {
        Write-Info 'WebView2 Runtime missing'
        Install-MicrosoftRuntime 'WebView2 Runtime' 'https://go.microsoft.com/fwlink/p/?LinkId=2124703' @('/silent', '/install')
        if (-not $DryRun) { if (Test-WebView2) { Write-Ok 'WebView2 Runtime installed' } else { Write-Warn2 'Could not confirm WebView2; the Kivo installer also fetches it.' } }
    }
}

# ----------------------------------------------------------------------------
# Step 3: Kivo
# ----------------------------------------------------------------------------
function Get-KivoInstall {
    $roots = @('HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall',
               'HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall',
               'HKLM:\Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall')
    foreach ($r in $roots) {
        $hit = Get-ChildItem $r -ErrorAction SilentlyContinue | Get-ItemProperty -ErrorAction SilentlyContinue |
               Where-Object { $_.DisplayName -eq 'Kivo' } | Select-Object -First 1
        if (-not $hit) { continue }
        $iconDir = $null
        $iconPath = ([string]$hit.DisplayIcon) -replace '"', '' -replace ',\d+$', ''
        if ($iconPath) { $iconDir = Split-Path $iconPath -Parent }
        $dirs = @($hit.InstallLocation, $iconDir) | Where-Object { $_ }
        foreach ($d in $dirs) {
            foreach ($n in 'Kivo.exe', 'kivo.exe') {
                $exe = Join-Path $d $n
                if (Test-Path $exe) { return @{ Exe = $exe; Version = $hit.DisplayVersion } }
            }
        }
    }
    $saved = Get-ConfigValue 'kivoExe'
    $candidates = @($saved,
        (Join-Path $env:LOCALAPPDATA 'Kivo\Kivo.exe'),
        (Join-Path $env:LOCALAPPDATA 'Programs\Kivo\Kivo.exe'),
        (Join-Path $env:ProgramFiles 'Kivo\Kivo.exe')) | Where-Object { $_ }
    foreach ($c in $candidates) {
        if (Test-Path $c) {
            return @{ Exe = $c; Version = (Get-Item $c).VersionInfo.ProductVersion }
        }
    }
    $null
}

function Get-LatestKivo {
    $rel = Get-Json "https://api.github.com/repos/$($script:Repo)/releases/latest"
    $asset = $rel.assets | Where-Object { $_.name -like '*_x64-setup.exe' } | Select-Object -First 1
    if (-not $asset) { throw "Release $($rel.tag_name) has no Windows installer (*_x64-setup.exe) yet. Its build may still be running; try again in a few minutes." }
    @{ Tag = $rel.tag_name; Version = (ConvertTo-Version $rel.tag_name); Url = $asset.browser_download_url; Size = [long]$asset.size; Name = $asset.name }
}

function Stop-Kivo {
    $procs = Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -ieq 'kivo' }
    if (-not $procs) { return }
    Write-Info 'Closing running Kivo...'
    $procs | ForEach-Object { try { [void]$_.CloseMainWindow() } catch { } }
    Start-Sleep -Seconds 4
    Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -ieq 'kivo' } | Stop-Process -Force -ErrorAction SilentlyContinue
}

function Install-Kivo($latest) {
    if ($DryRun) { Write-Dry "would download $($latest.Name) ($([math]::Round($latest.Size/1MB,1)) MB) and run it silently (/S)"; return }
    $dir = New-WorkDir
    try {
        $exe = Join-Path $dir $latest.Name
        Write-Info "Downloading $($latest.Name)..."
        Save-Download $latest.Url $exe
        $got = (Get-Item $exe).Length
        if ($got -ne $latest.Size) { throw "Downloaded installer is $got bytes but GitHub lists $($latest.Size). Aborting (corrupt or truncated download)." }
        Stop-Kivo
        Write-Info 'Installing Kivo silently...'
        $p = Start-Process -FilePath $exe -ArgumentList '/S' -Wait -PassThru
        if ($p.ExitCode -ne 0) { throw "Kivo installer exited with code $($p.ExitCode)." }
    } finally { Remove-Item $dir -Recurse -Force -ErrorAction SilentlyContinue }
}

# Installs when missing; updates when a newer release exists (unless -NoUpdate). Returns install info.
function Sync-Kivo([bool]$AllowUpdate) {
    $inst = Get-KivoInstall
    if ($inst) { Write-Ok "Kivo installed: v$($inst.Version)" } else { Write-Info 'Kivo is not installed' }
    if ($inst -and -not $AllowUpdate) { return $inst }

    try { $latest = Get-LatestKivo }
    catch {
        if (-not $inst) { throw }
        Write-Warn2 "Could not check for Kivo updates: $($_.Exception.Message)"
        return $inst
    }
    if (-not $inst) {
        Write-Info "Latest release is $($latest.Tag)"
        Install-Kivo $latest
    } elseif ((ConvertTo-Version $inst.Version) -lt $latest.Version) {
        Write-Info "Update available: v$($inst.Version) -> $($latest.Tag)"
        Install-Kivo $latest
    } else {
        Write-Ok "Kivo is up to date ($($latest.Tag))"
        return $inst
    }
    if ($DryRun) { return $inst }
    $inst = Get-KivoInstall
    if (-not $inst) { throw 'Kivo installer finished but kivo.exe was not found. Check the installer / antivirus.' }
    Set-ConfigValue 'kivoExe' $inst.Exe
    Write-Ok "Kivo is now v$($inst.Version)"
    $inst
}

# ----------------------------------------------------------------------------
# Step 4: agy
# ----------------------------------------------------------------------------
function Get-AgyPath {
    $cmd = Get-Command agy -ErrorAction SilentlyContinue
    if ($cmd) { return $cmd.Source }
    $p = Join-Path $env:LOCALAPPDATA 'agy\bin\agy.exe'
    if (Test-Path $p) { return $p }
    $null
}

function Add-AgyToSessionPath {
    $bin = Join-Path $env:LOCALAPPDATA 'agy\bin'
    if ((Test-Path $bin) -and ($env:PATH -notlike "*$bin*")) { $env:PATH = "$bin;$env:PATH" }
}

function Sync-Agy([bool]$AllowUpdate) {
    $agy = Get-AgyPath
    if (-not $agy) {
        Write-Info 'agy is not installed'
        if ($DryRun) { Write-Dry 'would run the official installer: https://antigravity.google/cli/install.ps1'; return $null }
        $dir = New-WorkDir
        try {
            $script = Join-Path $dir 'install-agy.ps1'
            Save-Download 'https://antigravity.google/cli/install.ps1' $script
            Write-Info 'Running the official Antigravity CLI installer...'
            & powershell.exe -NoProfile -ExecutionPolicy Bypass -File $script
        } finally { Remove-Item $dir -Recurse -Force -ErrorAction SilentlyContinue }
        Add-AgyToSessionPath
        $agy = Get-AgyPath
        if (-not $agy) { throw 'agy installer finished but agy.exe was not found.' }
        $r = Invoke-Native $agy @('install') 60   # make sure PATH / shell settings are configured
        if ($r.ExitCode -ne 0) { Write-Warn2 "agy install: $($r.Output)" }
    } elseif ($AllowUpdate) {
        if ($DryRun) { Write-Dry 'would run: agy update' }
        else {
            Write-Info 'Checking for agy updates...'
            $r = Invoke-Native $agy @('update') 180
            if ($r.ExitCode -ne 0) { Write-Warn2 "agy update did not finish cleanly: $($r.Output)" }
        }
    }
    Add-AgyToSessionPath
    $v = Invoke-Native $agy @('--version') 30
    Write-Ok "agy $($v.Output.Trim())"
    $agy
}

# The launcher is locked to one model family (Hydrogen) at low / medium / high effort.
function Get-LockedModelId([string]$Level) {
    if ($Level -notin 'low', 'medium', 'high') { throw "Effort '$Level' is not allowed. Use low, medium or high." }
    "$($script:ModelFamily)-$Level"
}

# Confirms the locked model id is offered by this agy build/account, so a rename or a missing
# entitlement shows up as a clear message instead of agy silently picking another model.
function Assert-ModelAvailable([string]$Agy, [string]$ModelId) {
    $r = Invoke-Native $Agy @('models') 60
    if ($r.ExitCode -ne 0 -or $r.TimedOut) { Write-Warn2 'Could not list agy models; starting with the locked model anyway.'; return }
    $ids = @($r.Output -split "`n" | ForEach-Object { ($_ -split "\s+")[0].Trim() })
    if ($ids -notcontains $ModelId) {
        throw "Model '$ModelId' is not available on this account/agy version. Run 'agy models' to see what is offered."
    }
}

# Sign-in is cached in the OS keyring. `agy usage` needs a valid session, so it doubles as the check.
function Test-AgySignedIn([string]$Agy) {
    $r = Invoke-Native $Agy @('usage') 45
    if ($r.TimedOut -or $r.ExitCode -ne 0) { return $false }
    if ($r.Output -match '(?i)not logged|not signed|log ?in|sign ?in|unauthor|authenticat') { return $false }
    [bool]($r.Output.Trim())
}

function Invoke-AgySignIn([string]$Agy) {
    if (Test-AgySignedIn $Agy) { Write-Ok 'agy is signed in'; return }
    Write-Step 'Sign in to Antigravity'
    if ($DryRun) { Write-Dry 'would open agy so you can sign in with Google in the browser'; return }
    Write-Info 'A new window opens agy and your browser opens a Google sign-in page.'
    Write-Info 'Choose "Google OAuth", finish signing in, then close the agy window (or type /exit).'
    $p = Start-Process -FilePath $Agy -WorkingDirectory $env:USERPROFILE -PassThru
    $deadline = (Get-Date).AddMinutes(6)
    while ((Get-Date) -lt $deadline) {
        Start-Sleep -Seconds 6
        if (Test-AgySignedIn $Agy) { Write-Ok 'Signed in'; if (-not $p.HasExited) { Write-Info 'You can close the agy window now.' }; return }
        if ($p.HasExited) { break }
    }
    if (Test-AgySignedIn $Agy) { Write-Ok 'Signed in'; return }
    Write-Warn2 'Could not confirm sign-in. Open agy once manually and sign in; the shortcut will still work afterwards.'
}

# Lets agy open the workspace folder without the "trust this folder?" prompt.
function Add-TrustedWorkspace([string]$Path) {
    $file = Join-Path $env:USERPROFILE '.gemini\antigravity-cli\settings.json'
    if ($DryRun) { Write-Dry "would mark $Path as a trusted agy workspace"; return }
    if (-not (Test-Path $file)) { Write-Info 'agy settings not created yet; the first launch may ask to trust the folder.'; return }
    try {
        $obj = Get-Content $file -Raw | ConvertFrom-Json
        $list = @()
        if ($obj.PSObject.Properties.Name -contains 'trustedWorkspaces') { $list = @($obj.trustedWorkspaces) }
        if ($list -contains $Path) { return }
        $list += $Path
        if ($obj.PSObject.Properties.Name -contains 'trustedWorkspaces') { $obj.trustedWorkspaces = $list }
        else { $obj | Add-Member -NotePropertyName trustedWorkspaces -NotePropertyValue $list }
        [IO.File]::WriteAllText($file, ($obj | ConvertTo-Json -Depth 10), (New-Object Text.UTF8Encoding($false)))
        Write-Ok "Workspace trusted: $Path"
    } catch { Write-Warn2 "Could not update agy settings ($($_.Exception.Message)); agy may ask to trust the folder." }
}

# ----------------------------------------------------------------------------
# Step 5: Kivo MCP -> agy
# ----------------------------------------------------------------------------
function Get-McpHealth {
    try {
        $h = Invoke-RestMethod -Uri "http://127.0.0.1:$($script:McpPort)/mcp/health" -TimeoutSec 3
        return $h
    } catch { return $null }
}

function Start-KivoApp($Inst) {
    if (Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -ieq 'kivo' }) { Write-Ok 'Kivo is already running'; return }
    if ($DryRun) { Write-Dry "would start $($Inst.Exe)"; return }
    Write-Info 'Starting Kivo...'
    Start-Process -FilePath $Inst.Exe | Out-Null
}

function Wait-KivoMcp([int]$TimeoutSec = 90) {
    if ($DryRun) { Write-Dry 'would wait for the Kivo MCP server on 127.0.0.1:3700'; return $true }
    $deadline = (Get-Date).AddSeconds($TimeoutSec)
    while ((Get-Date) -lt $deadline) {
        $h = Get-McpHealth
        if ($h -and $h.status -eq 'ok') { Write-Ok "Kivo MCP server is up (v$($h.version), $($h.tools) tools)"; return $true }
        if ($h -and $h.status -eq 'stopped') {
            Write-Warn2 'Kivo MCP server is switched off. In Kivo open Settings > MCP Server and enable it.'
        }
        Start-Sleep -Seconds 2
    }
    $false
}

function Test-McpToken([string]$Token) {
    try {
        $body = '{"jsonrpc":"2.0","id":1,"method":"ping"}'
        $r = Invoke-WebRequest -Uri "http://127.0.0.1:$($script:McpPort)/mcp" -Method Post -Body $body -ContentType 'application/json' `
             -Headers @{ Authorization = "Bearer $Token" } -UseBasicParsing -TimeoutSec 5
        return ($r.StatusCode -eq 200)
    } catch { return $false }
}

# The token lives in plain text in Kivo's SQLite file. Scan it in chunks (the file can be large and
# is open by Kivo, so share-read) and keep only candidates the live server accepts.
function Find-TokenCandidates([string[]]$Files) {
    $rx = [regex]'kivo_mcp_[0-9a-f]{32}'
    $found = New-Object 'System.Collections.Generic.List[string]'
    foreach ($f in $Files) {
        if (-not (Test-Path $f)) { continue }
        $fs = [IO.File]::Open($f, 'Open', 'Read', 'ReadWrite')
        try {
            $buf = New-Object byte[] (4MB)
            $carry = ''
            while (($n = $fs.Read($buf, 0, $buf.Length)) -gt 0) {
                $text = $carry + [Text.Encoding]::GetEncoding(28591).GetString($buf, 0, $n)
                foreach ($m in $rx.Matches($text)) { $found.Add($m.Value) }
                $carry = if ($text.Length -gt 64) { $text.Substring($text.Length - 64) } else { $text }
            }
        } finally { $fs.Dispose() }
    }
    # newest occurrences last in the file; test those first, drop duplicates
    $found.Reverse()
    @($found | Select-Object -Unique)
}

function Get-KivoMcpToken {
    $files = @((Join-Path $script:KivoData 'kivo.db-wal'), (Join-Path $script:KivoData 'kivo.db'))
    foreach ($t in (Find-TokenCandidates $files)) { if (Test-McpToken $t) { return $t } }
    $null
}

function Register-KivoMcp([string]$Agy, [string]$Token) {
    $url = "http://127.0.0.1:$($script:McpPort)/mcp"
    $masked = $Token.Substring(0, 14) + '...'
    # flags must come before <name> (agy requirement); `mcp add` updates an existing entry
    $r = Invoke-Native $Agy @('mcp', 'add', '--header', "Authorization: Bearer $Token", $script:McpName, $url) 60
    if ($r.ExitCode -ne 0) { throw "agy mcp add failed: $($r.Output -replace [regex]::Escape($Token), $masked)" }
    $null = Invoke-Native $Agy @('mcp', 'enable', $script:McpName) 30
    $list = Invoke-Native $Agy @('mcp', 'list') 30
    if ($list.Output -notmatch [regex]::Escape($script:McpName)) { throw 'agy does not list the kivo MCP server after adding it.' }
    $fp = [BitConverter]::ToString([Security.Cryptography.SHA256]::Create().ComputeHash([Text.Encoding]::UTF8.GetBytes($Token))).Replace('-', '')
    Set-ConfigValue 'tokenFingerprint' $fp
    Write-Ok "Registered MCP server '$($script:McpName)' in agy ($url, token $masked)"
}

# Idempotent: connects (or reconnects after a token change) agy to the running Kivo.
function Sync-KivoMcp([string]$Agy, $Inst) {
    Write-Step 'Connect agy to the Kivo MCP server'
    Start-KivoApp $Inst
    if (-not (Wait-KivoMcp)) {
        throw 'The Kivo MCP server did not come up within 90 seconds. Open Kivo, finish its first-run setup, then run this again.'
    }
    if ($DryRun) { Write-Dry "would read the token from $($script:KivoData) and run: agy mcp add --header ... kivo http://127.0.0.1:3700/mcp"; return }
    $token = Get-KivoMcpToken
    if (-not $token) {
        throw "Could not find a valid Kivo MCP token in $($script:KivoData). Copy it from Kivo > Settings > MCP Server and run: agy mcp add --header `"Authorization: Bearer <token>`" kivo http://127.0.0.1:3700/mcp"
    }
    Register-KivoMcp $Agy $token
}

# ----------------------------------------------------------------------------
# Step 7: shortcuts
# ----------------------------------------------------------------------------
function New-Shortcut([string]$LnkPath, [string]$Target, [string]$Arguments, [string]$Icon, [string]$Description) {
    $sh = New-Object -ComObject WScript.Shell
    $lnk = $sh.CreateShortcut($LnkPath)
    $lnk.TargetPath = $Target
    $lnk.Arguments = $Arguments
    $lnk.WorkingDirectory = $script:AppHome
    $lnk.Description = $Description
    if ($Icon -and (Test-Path $Icon)) { $lnk.IconLocation = "$Icon,0" }
    $lnk.Save()
}

function Install-Shortcuts($Inst) {
    Write-Step 'Desktop shortcut'
    if ($DryRun) { Write-Dry 'would copy this script to %LOCALAPPDATA%\KivoAIO and create Desktop + Start Menu shortcuts'; return }
    New-Item -ItemType Directory -Force -Path $script:AppHome | Out-Null
    if ($PSCommandPath -and ($PSCommandPath -ne $script:InstalledCopy)) { Copy-Item -Path $PSCommandPath -Destination $script:InstalledCopy -Force }
    elseif (-not (Test-Path $script:InstalledCopy)) { throw 'Run this script from a saved .ps1 file (not piped) so the shortcut can reuse it.' }

    $args = "-NoProfile -ExecutionPolicy Bypass -WindowStyle Hidden -File `"$($script:InstalledCopy)`" -Launch -Workspace `"$Workspace`" -Effort $Effort"
    if ($Daemon)    { $args += ' -Daemon' }
    if ($NoBrowser) { $args += ' -NoBrowser' }
    $ps = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
    $desc = 'Start Kivo and the Antigravity CLI (Remote Control + browser)'
    $desktop = [Environment]::GetFolderPath('Desktop')
    $startMenu = Join-Path ([Environment]::GetFolderPath('Programs')) 'Kivo + AGY.lnk'
    New-Shortcut (Join-Path $desktop 'Kivo + AGY.lnk') $ps $args $Inst.Exe $desc
    New-Shortcut $startMenu $ps $args $Inst.Exe $desc
    Write-Ok "Created 'Kivo + AGY' on the Desktop and in the Start Menu"
}

# ----------------------------------------------------------------------------
# Launch: Kivo + agy with Remote Control + browser
# ----------------------------------------------------------------------------
function Test-UpdateDue {
    $last = Get-ConfigValue 'lastUpdateCheck'
    if (-not $last) { return $true }
    try { return ((Get-Date) - [datetime]::Parse($last)).TotalHours -ge $script:UpdateEveryH } catch { return $true }
}

function Start-Session($Inst, [string]$Agy) {
    Write-Step 'Starting Kivo + agy'
    New-Item -ItemType Directory -Force -Path $Workspace | Out-Null
    Sync-KivoMcp $Agy $Inst
    Invoke-AgySignIn $Agy
    Add-TrustedWorkspace $Workspace

    if ($Daemon) {
        if ($DryRun) { Write-Dry 'would run: agy remote-control start' }
        else {
            $r = Invoke-Native $Agy @('remote-control', 'start', '--name', $env:COMPUTERNAME) 60
            if ($r.ExitCode -eq 0) { Write-Ok 'Remote Control daemon registered' } else { Write-Warn2 "remote-control daemon: $($r.Output)" }
        }
    }
    if (-not $NoBrowser) {
        if ($DryRun) { Write-Dry "would open $($script:RemoteUrl)" }
        else { Start-Process $script:RemoteUrl; Write-Ok "Opened $($script:RemoteUrl) (Remote Control dashboard)" }
    }
    $model = Get-LockedModelId $Effort
    if ($DryRun) { Write-Dry "would start: agy --remote-control --model $model (in $Workspace)"; return }
    Assert-ModelAvailable $Agy $model
    Start-Process -FilePath $Agy -ArgumentList @('--remote-control', '--model', $model) -WorkingDirectory $Workspace | Out-Null
    Write-Ok "agy started with Remote Control, model locked to $model. Open the dashboard on any device to connect."
}

# ----------------------------------------------------------------------------
# Entry points
# ----------------------------------------------------------------------------
function Invoke-Launch {
    Initialize-Network
    $allowUpdate = (-not $NoUpdate) -and (Test-UpdateDue)
    $kivoRunning = [bool](Get-Process -ErrorAction SilentlyContinue | Where-Object { $_.ProcessName -ieq 'kivo' })
    if ($allowUpdate -and $kivoRunning) { Write-Info 'Kivo is already running; skipping its update check this time.' }
    $inst = Sync-Kivo ($allowUpdate -and -not $kivoRunning)
    if (-not $inst) { throw 'Kivo is not installed. Run the setup (kivo-aio.ps1 without -Launch) first.' }
    $agy = Sync-Agy $allowUpdate
    if (-not $agy) { throw 'agy is not installed. Run the setup (kivo-aio.ps1 without -Launch) first.' }
    if ($allowUpdate) { Set-ConfigValue 'lastUpdateCheck' ((Get-Date).ToString('o')) }
    Start-Session $inst $agy
}

function Invoke-Setup {
    Write-Host ''
    Write-Host '  Kivo + Antigravity CLI  -  all-in-one setup' -ForegroundColor White
    if ($DryRun) { Write-Host '  DRY RUN: nothing will be installed or changed.' -ForegroundColor Magenta }
    Test-Preflight
    if ($SkipPrereqs) { Write-Warn2 'Skipping prerequisite checks (-SkipPrereqs)' } else { Install-Prerequisites }

    Write-Step 'Kivo'
    $inst = Sync-Kivo $true
    Write-Step 'Antigravity CLI (agy)'
    $agy = Sync-Agy $true

    if ($DryRun -and (-not $inst -or -not $agy)) {
        Write-Dry 'Kivo / agy would be installed first; the remaining steps (MCP link, sign-in, shortcut, launch) would follow.'
        Install-Shortcuts @{ Exe = '' }
        Write-Host ''; Write-Host 'Dry run finished. Nothing was changed.' -ForegroundColor Magenta
        return
    }
    New-Item -ItemType Directory -Force -Path $Workspace | Out-Null
    Set-ConfigValue 'workspace' $Workspace
    Set-ConfigValue 'lastUpdateCheck' ((Get-Date).ToString('o'))
    Start-Session $inst $agy
    Install-Shortcuts $inst

    Write-Host ''
    Write-Host '  All set.' -ForegroundColor Green
    Write-Host "  Use the 'Kivo + AGY' shortcut on the Desktop to start Kivo and agy (Remote Control + browser)."
    Write-Host "  Dashboard: $($script:RemoteUrl)    Workspace: $Workspace    Logs: $($script:LogDir)"
}

if ($env:KIVO_AIO_NO_MAIN -eq '1') { return }   # lets tests dot-source the functions

$transcript = $null
try {
    if (-not $DryRun) {
        New-Item -ItemType Directory -Force -Path $script:LogDir | Out-Null
        $transcript = Join-Path $script:LogDir ('kivo-aio-{0:yyyyMMdd-HHmmss}.log' -f (Get-Date))
        Start-Transcript -Path $transcript | Out-Null
        # keep the 15 newest logs
        Get-ChildItem $script:LogDir -Filter 'kivo-aio-*.log' | Sort-Object LastWriteTime -Descending | Select-Object -Skip 15 | Remove-Item -Force -ErrorAction SilentlyContinue
    }
    if ($Launch) { Invoke-Launch } else { Invoke-Setup }
} catch {
    Show-Failure $_.Exception.Message
    if ($transcript) { Write-Host "Log: $transcript" -ForegroundColor DarkGray }
    if (-not $Launch) { Write-Host ''; Write-Host 'Fix the problem above and run the script again; finished steps are skipped automatically.' -ForegroundColor Yellow }
    try { if ($transcript) { Stop-Transcript | Out-Null } } catch { }
    exit 1
}
try { if ($transcript) { Stop-Transcript | Out-Null } } catch { }
