# install_privacy_zone.ps1 - prepare the anonymous zone of the AI agent (desktop).
#
# What it does, in the ONLY order that works in code (see README chapter 20):
#   1. config.yaml: agent.enabled: true + agent.root (the zone root);
#   2. anonymization stack: sidecar\venv-anonymize (build_anonymize_sidecar.ps1);
#   3. anonymization models: found in HDS_MODELS_DIR / the machine dir / the
#      shared models dir / <install>\models, else fetched (fetch_anonymize_models.ps1);
#   4. project: hds agent project add  (registry only - it does NOT create dirs);
#   5. mirror:   hds agent sync --once  (creates <zone>\P0001\workspace);
#   6. index:    hds agent init --yes   (ONLY with -ResetIndex: it DROPS index.db);
#   7. autostart: installers\install_agent_sync_task.ps1 (setup.ps1 does not do this);
#   8. verification: hds agent check.
#
# Examples:
#   powershell -NoProfile -ExecutionPolicy Bypass -File install_privacy_zone.ps1 `
#       -ProjectPath "D:\Projects\ERP" -ProjectName "ERP pilot"
#   ... -ZoneRoot D:\hds-anon -Profile cuda -ResetIndex
#   ... -DryRun                     # print the plan, change nothing
#
# NOTE: ASCII-only on purpose - Windows PowerShell 5.1 reads a BOM-less .ps1 as
# ANSI and mangles non-ASCII text (same rule as setup.ps1 / install_autostart.ps1).
param(
    # Anonymous zone root (agent.root). Default: the existing value, else
    # <SystemDrive>\hds-anon (outside the user profile on purpose).
    [string]$ZoneRoot = "",
    # Folder of the project in the USER zone (originals). Must exist and must not
    # be inside the anonymous zone. Required unless -SkipProject is given.
    [string]$ProjectPath = "",
    # Project id (P + 4 digits). Default: the next free one.
    [string]$ProjectId = "",
    [string]$ProjectName = "",
    # Anonymization venv profile: auto -> cuda on NVIDIA, cpu otherwise.
    [ValidateSet("auto", "cuda", "cpu")]
    [string]$Profile = "auto",
    # Models directory override (HDS_MODELS_DIR / machine dir / <install>\models).
    [string]$ModelsDir = "",
    [switch]$SkipSidecar,     # do not build sidecar\venv-anonymize
    [switch]$SkipModels,      # do not look for / download models
    [switch]$SkipProject,     # zone + stack only, no project/sync/index
    [switch]$ResetIndex,      # run `hds agent init --yes` (DROPS the existing index.db)
    [switch]$NoAutostart,     # do not register the mirror logon task
    [switch]$DryRun           # print the plan, change nothing
)

$ErrorActionPreference = "Stop"
$root = $PSScriptRoot
Set-Location $root
. (Join-Path $root "hds_bin.ps1")
. (Join-Path $root "installers\sidecar_common.ps1")

function Step($m) { Write-Host ""; Write-Host "== $m ==" -ForegroundColor Cyan }
function Ok($m) { Write-Host "[ok] $m" -ForegroundColor Green }
function Warn($m) { Write-Host "[--] $m" -ForegroundColor Yellow }
function Note($m) { Write-Host "     $m" -ForegroundColor DarkGray }
function Die($m) { Write-Host "[!!] $m" -ForegroundColor Red; exit 1 }

# --- inputs -----------------------------------------------------------------
$hdsExe = Get-HdsBinPath -Root $root -Name "hds.exe"
if (-not $hdsExe) { Die "hds.exe not found: run setup.cmd first (or build: cargo build --release -p hds-cli)" }

$cfgPath = ""
if ($env:HDS_CONFIG) { $cfgPath = $env:HDS_CONFIG }
elseif (Test-Path (Join-Path $root "config.yaml")) { $cfgPath = Join-Path $root "config.yaml" }
elseif ($env:ProgramData -and (Test-Path (Join-Path $env:ProgramData "hermes-disk-search\config.yaml"))) {
    $cfgPath = Join-Path $env:ProgramData "hermes-disk-search\config.yaml"
}
if (-not $cfgPath -or -not (Test-Path -LiteralPath $cfgPath)) {
    Die "config.yaml not found: run setup.cmd first (it creates the default config)"
}
$projectsFile = Join-Path $root "data\agent\projects.json"

if (-not $SkipProject -and -not $ProjectPath) {
    Die "-ProjectPath is required (the project folder with the ORIGINALS) or pass -SkipProject"
}
if ($SkipProject -and $ProjectPath) { Die "-ProjectPath and -SkipProject are mutually exclusive" }

Write-Host "[..] hds: $hdsExe"
Write-Host "[..] config: $cfgPath"
if ($DryRun) { Warn "DRY RUN: nothing will be changed" }


# --- helpers ----------------------------------------------------------------
# Value of "  key: value" inside a top-level [Section] of config.yaml ($null if absent).
function Get-ConfigScalar {
    param([string]$Path, [string]$Section, [string]$Key)
    try {
        $enc = New-Object System.Text.UTF8Encoding($false)
        $lines = @([System.IO.File]::ReadAllText($Path, $enc) -split "`n")
        $inSection = $false
        foreach ($line in $lines) {
            if ($line -match "^([A-Za-z_][\w.-]*):") { $inSection = ($Matches[1] -eq $Section); continue }
            if ($inSection) {
                $t = $line.Trim()
                if ($t.StartsWith($Key + ":")) {
                    $v = $t.Substring($Key.Length + 1).Trim()
                    $h = $v.IndexOf("#")
                    if ($h -ge 0) { $v = $v.Substring(0, $h).Trim() }
                    return $v.Trim("'").Trim('"')
                }
            }
        }
        return $null
    } catch { return $null }
}

# Write agent.enabled / agent.root, preserving every other line (comments,
# CRLF, key order) - the same line-based edit setup.ps1 uses.
function Set-AgentConfig {
    param([string]$Path, [string]$Zone, [switch]$Plan)
    $enc = New-Object System.Text.UTF8Encoding($false)
    $lines = @([System.IO.File]::ReadAllText($Path, $enc) -split "`n")
    $enabledLine = "  enabled: true"
    $rootLine = "  root: '" + $Zone + "'"
    $start = -1
    for ($i = 0; $i -lt $lines.Count; $i++) {
        if ($lines[$i].TrimEnd() -eq "agent:") { $start = $i; break }
    }
    if ($start -lt 0) {
        # no agent: section at all (hds config init does not create one)
        while ($lines.Count -gt 0 -and $lines[$lines.Count - 1].Trim().Length -eq 0) {
            $lines = @($lines | Select-Object -First ($lines.Count - 1))
        }
        $lines = @($lines) + @("agent:", $enabledLine, $rootLine, "")
    } else {
        $end = $lines.Count
        for ($i = $start + 1; $i -lt $lines.Count; $i++) {
            $l = $lines[$i]
            if ($l.Trim().Length -gt 0 -and -not ($l.StartsWith(" ") -or $l.StartsWith("`t"))) { $end = $i; break }
        }
        $hasRoot = $false
        $hasEnabled = $false
        for ($i = $start + 1; $i -lt $end; $i++) {
            $t = $lines[$i].TrimStart()
            if ($t.StartsWith("root:")) { $lines[$i] = $rootLine; $hasRoot = $true }
            elseif ($t.StartsWith("enabled:")) { $lines[$i] = $enabledLine; $hasEnabled = $true }
        }
        if (-not $hasEnabled -or -not $hasRoot) {
            $insert = @()
            if (-not $hasEnabled) { $insert += $enabledLine }
            if (-not $hasRoot) { $insert += $rootLine }
            $out = New-Object System.Collections.ArrayList
            for ($i = 0; $i -lt $lines.Count; $i++) {
                [void]$out.Add($lines[$i])
                if ($i -eq $start) { foreach ($x in $insert) { [void]$out.Add($x) } }
            }
            $lines = $out.ToArray()
        }
    }
    if ($Plan) {
        Note "config.yaml would get:"
        Write-Host ("    " + $enabledLine.Trim())
        Write-Host ("    " + $rootLine.Trim())
        return
    }
    [System.IO.File]::WriteAllText($Path, ($lines -join "`n"), $enc)
}

# Models layout from fetch_anonymize_models.ps1: hf-home + the two tarballs.
function Test-AnonModels {
    param([string]$Dir)
    if (-not $Dir) { return $false }
    if (Test-Path (Join-Path $Dir "hf-home")) { return $true }
    if (Test-Path (Join-Path $Dir "avec_news_v1_1B_250K_300d_100q.tar")) { return $true }
    if (Test-Path (Join-Path $Dir "slovnet_ner_news_v1.tar")) { return $true }
    return $false
}

# Next free project id: zone directories + data\agent\projects.json.
function Get-NextProjectId {
    param([string]$Zone, [string]$Registry)
    $max = 0
    $ids = @()
    if ($Zone -and (Test-Path -LiteralPath $Zone)) {
        $ids += @(Get-ChildItem -LiteralPath $Zone -Directory -ErrorAction SilentlyContinue |
            Where-Object { $_.Name -match "^P\d{4}$" } | ForEach-Object { $_.Name })
    }
    if ($Registry -and (Test-Path -LiteralPath $Registry)) {
        try {
            $j = Get-Content -LiteralPath $Registry -Raw | ConvertFrom-Json
            $ids += @($j.projects | ForEach-Object { $_.id })
        } catch { }
    }
    foreach ($id in $ids) {
        if ($id -match "^P(\d{4})$") {
            $n = [int]$Matches[1]
            if ($n -gt $max) { $max = $n }
        }
    }
    return ("P{0:D4}" -f ($max + 1))
}

function Invoke-Hds {
    param([string[]]$HdsArgs, [string]$What)
    $shown = "hds.exe " + ($HdsArgs -join " ")
    if ($DryRun) { Write-Host "[dry] $shown" -ForegroundColor DarkGray; return 0 }
    Write-Host "[..] $shown"
    # Out-Host: hds output goes to the console and NOT into the return value.
    & $hdsExe @HdsArgs | Out-Host
    $code = $LASTEXITCODE
    if ($code -ne 0) { Warn "$What -> exit code $code" }
    return $code
}

# --- 1. anonymous zone root ------------------------------------------------
Step "1/8 anonymous zone (agent.root)"
$existingRoot = Get-ConfigScalar -Path $cfgPath -Section "agent" -Key "root"
$zone = $ZoneRoot
if (-not $zone) {
    if ($existingRoot) { $zone = $existingRoot } else { $zone = Join-Path $env:SystemDrive "hds-anon" }
}
$zone = $zone.Trim().TrimEnd('\')
if (-not [System.IO.Path]::IsPathRooted($zone)) { Die "zone root must be an absolute path: $zone" }
if ($env:USERPROFILE -and $zone.StartsWith($env:USERPROFILE, [System.StringComparison]::OrdinalIgnoreCase)) {
    Warn "zone root is inside the user profile ($($env:USERPROFILE)): the Windows login name is part of every path; prefer another folder, e.g. D:\hds-anon"
}
Ok "agent.root = $zone"
if ($DryRun) {
    Set-AgentConfig -Path $cfgPath -Zone $zone -Plan
} else {
    Set-AgentConfig -Path $cfgPath -Zone $zone
    Ok "config.yaml: agent.enabled: true, agent.root written"
}

# --- 2. anonymization stack ------------------------------------------------
Step "2/8 anonymization stack (sidecar\venv-anonymize)"
$venvPy = Join-Path $root "sidecar\venv-anonymize\Scripts\python.exe"
if ($SkipSidecar) {
    Warn "skipped (-SkipSidecar): the zone will fail with 'interpreter not found'"
} elseif (Test-Path -LiteralPath $venvPy) {
    Ok "venv present: $venvPy"
} else {
    $buildProfile = $Profile
    if ($buildProfile -eq "auto") {
        if ((Get-GpuVendor) -eq "nvidia") { $buildProfile = "cuda" } else { $buildProfile = "cpu" }
    }
    if ($DryRun) {
        Write-Host "[dry] installers\build_anonymize_sidecar.ps1 -Profile $buildProfile -SelfTest" -ForegroundColor DarkGray
    } else {
        & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root "installers\build_anonymize_sidecar.ps1") -Profile $buildProfile -SelfTest
        if ($LASTEXITCODE -ne 0) { Die "build_anonymize_sidecar.ps1 failed (exit $LASTEXITCODE); repeat it manually to see the pip output" }
        Ok "venv-anonymize ready (profile $buildProfile)"
    }
}

# --- 3. models -------------------------------------------------------------
Step "3/8 anonymization models"
$machineModels = ""
if ($env:ProgramData) { $machineModels = Join-Path $env:ProgramData "hermes-disk-search\models\anonymize" }
$sharedModels = ""
if ($env:APPDATA) { $sharedModels = Join-Path $env:APPDATA "OpenResearchTools\models\anonymize" }
$localModels = Join-Path $root "models\anonymize"
$explicitModels = ""
if ($ModelsDir) { $explicitModels = Join-Path $ModelsDir "anonymize" }
elseif ($env:HDS_MODELS_DIR) { $explicitModels = Join-Path $env:HDS_MODELS_DIR "anonymize" }
$candidates = @(@($explicitModels, $machineModels, $sharedModels, $localModels) | Where-Object { $_ -and $_.Trim().Length -gt 0 })
$found = $null
foreach ($c in $candidates) { if (Test-AnonModels -Dir $c) { $found = $c; break } }
if ($SkipModels) {
    Warn "skipped (-SkipModels)"
} elseif ($found) {
    Ok "models found: $found"
} else {
    $target = ""
    if ($ModelsDir) { $target = $ModelsDir }
    elseif ($env:HDS_MODELS_DIR) { $target = $env:HDS_MODELS_DIR }
    elseif ($env:ProgramData) { $target = Join-Path $env:ProgramData "hermes-disk-search\models" }
    else { $target = Join-Path $root "models" }
    Note ("nothing found in: " + ($candidates -join "; "))
    if ($DryRun) {
        Write-Host "[dry] installers\fetch_anonymize_models.ps1 -ModelsDir $target" -ForegroundColor DarkGray
    } else {
        & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root "installers\fetch_anonymize_models.ps1") -ModelsDir $target
        if ($LASTEXITCODE -ne 0) {
            Warn "fetch_anonymize_models.ps1 failed (exit $LASTEXITCODE): full NER will report model_missing; repeat it manually"
        } else {
            Ok "models fetched into $target"
        }
    }
}

# --- 4-6. project, mirror, index -------------------------------------------
$projectId = ""
$projFull = ""
if ($SkipProject) {
    Step "4/8 project (skipped: -SkipProject)"
    Note "next: hds agent project add P0001 --name NAME --path DIR"
    Note "then: hds agent sync --project P0001 --once     (creates the workspace)"
    Note "then: hds agent init --yes                     (drops the old index.db!)"
} else {
    Step "4/8 project registry"
    if (-not [System.IO.Path]::IsPathRooted($ProjectPath)) { Die "project path must be absolute: $ProjectPath" }
    $projFull = [System.IO.Path]::GetFullPath($ProjectPath).TrimEnd('\')
    if (-not (Test-Path -LiteralPath $projFull -PathType Container)) { Die "project folder not found: $projFull" }
    $zoneFull = [System.IO.Path]::GetFullPath($zone).TrimEnd('\')
    if ($projFull -ieq $zoneFull -or $projFull.StartsWith($zoneFull + "\", [System.StringComparison]::OrdinalIgnoreCase)) {
        Die "project folder must be OUTSIDE agent.root ($zoneFull): $projFull"
    }
    if ($ProjectId) { $projectId = $ProjectId } else { $projectId = Get-NextProjectId -Zone $zone -Registry $projectsFile }
    if ($projectId -notmatch "^P\d{4}$") { Die "project id must be P + 4 digits (D21): $projectId" }
    $addArgs = @("agent", "project", "add", $projectId)
    if ($ProjectName) { $addArgs += @("--name", $ProjectName) }
    $addArgs += @("--path", $projFull)
    $code = Invoke-Hds -HdsArgs $addArgs -What "project add"
    if ($code -ne 0) { Die "hds agent project add failed: fix the message above and re-run" }
    if (-not $DryRun) { Ok "project $projectId registered (data\agent\projects.json)" }

    Step "5/8 mirror pass (creates <zone>\$projectId\workspace)"
    $code = Invoke-Hds -HdsArgs @("agent", "sync", "--project", $projectId, "--once") -What "agent sync"
    if ($code -ne 0) { Warn "sync failed: no anonymized copies yet - see <zone>\$projectId\agent-state\sync.log" }

    Step "6/8 index over the anonymous zone"
    if ($ResetIndex) {
        Warn "hds agent init DROPS index.db and data\anonymized (D9 / TR-4.2) - this is the documented switch of the zone"
        $code = Invoke-Hds -HdsArgs @("agent", "init", "--yes") -What "agent init"
        if ($code -ne 0) { Warn "agent init failed - repeat it manually after fixing the message above" }
    } else {
        Note "skipped: the index is reset only with -ResetIndex (it deletes index.db - hours of indexing)"
        Note "run later: hds agent init --yes"
    }
}

# --- 7. autostart of the mirror daemon -------------------------------------
Step "7/8 mirror autostart (HermesDiskSearchAgentSync)"
if ($NoAutostart) {
    Warn "skipped (-NoAutostart): the mirror runs only on manual 'hds agent sync --all'"
} elseif ($DryRun) {
    Write-Host "[dry] installers\install_agent_sync_task.ps1" -ForegroundColor DarkGray
} else {
    & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root "installers\install_agent_sync_task.ps1")
    if ($LASTEXITCODE -ne 0) { Warn "install_agent_sync_task.ps1 failed (exit $LASTEXITCODE)" }
}

# --- 8. verification -------------------------------------------------------
Step "8/8 verification (hds agent check)"
if ($DryRun) {
    Write-Host "[dry] hds.exe agent check" -ForegroundColor DarkGray
} else {
    & $hdsExe agent check
    if ($LASTEXITCODE -ne 0) { Warn "agent check reported problems (see the lines above)" }
}

Step "summary"
Ok "agent.root: $zone"
if ($projectId) { Ok "project $projectId -> $projFull" }
Note "provider key: data\agent\secrets.json only, e.g. {`"providers`":{`"openrouter`":{`"api_key`":`"...`"}}} - never in config.yaml"
Note "UI: hds ui -> http://127.0.0.1:8765 -> tab Agent (desktop profile only)"
Note "GPU in the zone: anonymize.gpu: zone (auto = CPU in the mirror/gateway, lease only for hds anon acts)"
if ($DryRun) { Warn "dry run: nothing was changed" }
exit 0
