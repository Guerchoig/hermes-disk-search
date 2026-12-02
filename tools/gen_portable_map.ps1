# gen_portable_map.ps1 - describes everything outside git: portable Node/CPython,
# the two sidecar venvs, local models, runtime state, releases and build artifacts.
# Produces portable.md for PROJECT_MAP.md section 1.4. Called by gen_project_map.ps1
# (it passes -Root/-OutDir); can also run directly.
#
# NOTE: sizes are measured on the real tree - minutes on a dev machine
# (target/ ~74 GB, tools\parity\out ~7 GB, venvs ~11 GB); each dir is scanned once.
#
# ASCII-only on purpose (Windows PowerShell 5.1 reads a BOM-less .ps1 as ANSI).
param([string]$Root = "", [string]$OutDir = "")

$ErrorActionPreference = "Stop"
if (-not $Root) { $Root = Split-Path $PSScriptRoot -Parent }
if (-not $OutDir) { $OutDir = Join-Path $env:TEMP "hds-map" }
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

function Get-DirStat([string]$path) {
    if (-not (Test-Path -LiteralPath $path)) { return [pscustomobject]@{ Files = 0; Bytes = 0 } }
    $files = @(Get-ChildItem -LiteralPath $path -Recurse -File -Force -ErrorAction SilentlyContinue)
    $sum = 0
    foreach ($f in $files) { $sum += $f.Length }
    return [pscustomobject]@{ Files = $files.Count; Bytes = $sum }
}
function MB([long]$bytes) { return [math]::Round($bytes / 1MB, 1) }
function Get-Text([string]$path) {
    try { return [System.IO.File]::ReadAllText($path) } catch { return "" }
}
function First-Version([string]$exe, [string[]]$exeArgs) {
    try {
        $out = & $exe @exeArgs 2>&1 | Select-Object -First 1
        return ([string]$out).Trim()
    } catch { return "?" }
}

$script:statCache = @{}
function Get-Stat([string]$rel) {
    if ($script:statCache.ContainsKey($rel)) { return $script:statCache[$rel] }
    $st = Get-DirStat (Join-Path $Root $rel)
    $script:statCache[$rel] = $st
    return $st
}

$md = New-Object System.Collections.ArrayList
function Add-Line([string]$line) { [void]$md.Add($line) }

Add-Line("#### 1.4.1 Summary (generated)")
Add-Line("")
Add-Line("| Directory | Files | Size, MB | What |")
Add-Line("|---|---|---|---|")
$rows = @(
    @("sidecar\node", "Portable Node.js for the agent worker"),
    @("sidecar\python", "Portable CPython used by the sidecar venvs"),
    @("sidecar\venv-anonymize", "Python venv of the anonymization worker (NER, office)"),
    @("sidecar\venv-transcribe", "Python venv of the transcription worker (ASR, diarization)"),
    @("models", "Local models downloaded by installers"),
    @("data", "Runtime state: label DB, logs, auto-transcribe artifacts, bench DB"),
    @("dist", "Staged release trees and archives built by installers"),
    @("out", "Scratch directory of the bench/install scripts"),
    @("tools\parity\out", "Bench outputs and vendored portable Python for sidecar checks"),
    @("target", "Cargo build artifacts (debug + release binaries)"),
    @(".venv", "Developer venv at the repo root")
)
$totalBytes = 0
$totalFiles = 0
foreach ($r in $rows) {
    $st = Get-Stat $r[0]
    $totalBytes += $st.Bytes
    $totalFiles += $st.Files
    Add-Line("| ``$($r[0])`` | $($st.Files) | $(MB $st.Bytes) | $($r[1]) |")
}
Add-Line("| **total** | **$totalFiles** | **$(MB $totalBytes)** | these directories are outside git |")

# --- sidecar\node ---
Add-Line("")
Add-Line("#### 1.4.2 ``sidecar\node`` - portable Node.js")
Add-Line("")
$nodeExe = Join-Path $Root "sidecar\node\node.exe"
if (Test-Path -LiteralPath $nodeExe) {
    Add-Line("* version: ``$(First-Version $nodeExe @('-v'))``")
    $npmPkg = Join-Path $Root "sidecar\node\node_modules\npm\package.json"
    if (Test-Path -LiteralPath $npmPkg) {
        $npmVer = ([regex]::Match((Get-Text $npmPkg), '"version"\s*:\s*"([^"]+)"')).Groups[1].Value
        if ($npmVer) { Add-Line("* bundled npm: ``$npmVer``") }
    }
} else {
    Add-Line("* ``node.exe`` not found")
}
$agentPkg = Get-Text (Join-Path $Root "sidecar\hds_agent\package.json")
if ($agentPkg) {
    $pkg = $agentPkg | ConvertFrom-Json
    $deps = @()
    foreach ($p in $pkg.dependencies.PSObject.Properties) { $deps += ($p.Name + " " + $p.Value) }
    $dev = @()
    foreach ($p in $pkg.devDependencies.PSObject.Properties) { $dev += ($p.Name + " " + $p.Value) }
    Add-Line("* worker ``sidecar\hds_agent``: ``$($pkg.name)``, engines node ``$($pkg.engines.node)``")
    Add-Line("* dependencies: $($deps -join ', ')")
    Add-Line("* dev/build: $($dev -join ', '); ``npm run build`` -> ``dist\worker.mjs`` (esbuild)")
}
$nm = Join-Path $Root "sidecar\hds_agent\node_modules"
if (Test-Path -LiteralPath $nm) {
    $pkgs = @(Get-ChildItem -LiteralPath $nm -Directory -Force | Where-Object { $_.Name -ne ".bin" })
    Add-Line("* ``node_modules``: $($pkgs.Count) top-level entries")
    $key = @("@cline", "tavily-mcp", "undici", "hono", "express", "ai", "@openrouter", "@modelcontextprotocol", "winston", "zod", "esbuild", "typescript", "yaml")
    $present = @($pkgs | Where-Object { $key -contains $_.Name } | ForEach-Object { $_.Name } | Sort-Object)
    Add-Line("* key packages: $($present -join ', ')")
}
# --- sidecar\python ---
Add-Line("")
Add-Line("#### 1.4.3 ``sidecar\python`` - portable CPython")
Add-Line("")
$pyDirs = @(Get-ChildItem -LiteralPath (Join-Path $Root "sidecar\python") -Directory -Force -ErrorAction SilentlyContinue |
    Where-Object { $_.Name -like "cpython-*" })
foreach ($d in $pyDirs) {
    $exe = Join-Path $d.FullName "python.exe"
    $ver = "?"
    if (Test-Path -LiteralPath $exe) { $ver = First-Version $exe @("-V") }
    $st = Get-DirStat $d.FullName
    Add-Line("* ``sidecar\python\$($d.Name)`` - $($st.Files) files, $(MB $st.Bytes) MB, ``$ver``")
}
foreach ($marker in @(".hds-python", ".hds-deps", ".lock")) {
    $mp = Join-Path $Root ("sidecar\python\" + $marker)
    if (Test-Path -LiteralPath $mp) {
        $body = (Get-Text $mp).Trim()
        if ($body.Length -gt 120) { $body = $body.Substring(0, 117) + "..." }
        if ($body.Length -eq 0) { $body = "(empty)" }
        Add-Line("* marker ``$marker``: $body")
    }
}

# --- python venvs of the sidecars ---
$venvs = @(
    @("venv-anonymize", "1.4.4", ".hds-anonymize-profile",
      @("torch", "onnxruntime", "gliner", "natasha", "navec", "slovnet", "pymorphy2", "transformers",
        "python-docx", "openpyxl", "huggingface", "numpy", "nvidia-")),
    @("venv-transcribe", "1.4.5", ".hds-transcribe-profile",
      @("torch", "torchaudio", "gigaam", "pyannote", "silero", "onnxruntime", "transformers",
        "numpy", "soundfile", "lightning"))
)
foreach ($v in $venvs) {
    $name = $v[0]
    $dir = Join-Path $Root ("sidecar\" + $name)
    if (-not (Test-Path -LiteralPath $dir)) { continue }
    Add-Line("")
    Add-Line("#### $($v[1]) ``sidecar\$name`` - Python venv of the worker")
    Add-Line("")
    $exe = Join-Path $dir "Scripts\python.exe"
    if (Test-Path -LiteralPath $exe) { Add-Line("* interpreter: ``$(First-Version $exe @('-V'))``") }
    $markerPath = Join-Path $dir $v[2]
    if (Test-Path -LiteralPath $markerPath) {
        Add-Line("* profile marker ``$($v[2])``:")
        Add-Line("")
        Add-Line('```text')
        foreach ($l in @((Get-Text $markerPath) -split "`n")) {
            if ($l.Trim().Length -gt 0) { Add-Line($l.TrimEnd()) }
        }
        Add-Line('```')
    }
    $sp = Join-Path $dir "Lib\site-packages"
    if (Test-Path -LiteralPath $sp) {
        $dists = @(Get-ChildItem -LiteralPath $sp -Directory -Filter "*.dist-info" -ErrorAction SilentlyContinue |
            ForEach-Object { $_.Name -replace "\.dist-info$", "" })
        Add-Line("* installed distributions: $($dists.Count)")
        $picked = @()
        foreach ($d in ($dists | Sort-Object)) {
            $low = $d.ToLowerInvariant()
            foreach ($k in $v[3]) {
                if ($low -match ("^" + [regex]::Escape($k))) { $picked += $d; break }
            }
        }
        Add-Line("* key distributions: $($picked -join ', ')")
    }
    $st = Get-DirStat $dir
    Add-Line("* size: $($st.Files) files, $(MB $st.Bytes) MB")
}


# --- models ---
$modelsDir = Join-Path $Root "models"
if (Test-Path -LiteralPath $modelsDir) {
    Add-Line("")
    Add-Line("#### 1.4.6 ``models`` - local models (downloaded by installers)")
    Add-Line("")
    Add-Line("| File | MB |")
    Add-Line("|---|---|")
    $mf = @(Get-ChildItem -LiteralPath $modelsDir -Recurse -File -ErrorAction SilentlyContinue | Sort-Object Length -Descending)
    foreach ($f in ($mf | Select-Object -First 30)) {
        $rel = $f.FullName.Substring($Root.Length + 1)
        Add-Line("| ``$rel`` | $(MB $f.Length) |")
    }
    if ($mf.Count -gt 30) { Add-Line("| ... | $($mf.Count - 30) more files |") }
}

# --- data ---
$dataDir = Join-Path $Root "data"
if (Test-Path -LiteralPath $dataDir) {
    Add-Line("")
    Add-Line("#### 1.4.7 ``data`` - runtime state (not in git)")
    Add-Line("")
    Add-Line("| File | MB |")
    Add-Line("|---|---|")
    $df = @(Get-ChildItem -LiteralPath $dataDir -Recurse -File -ErrorAction SilentlyContinue | Sort-Object Length -Descending)
    foreach ($f in ($df | Select-Object -First 25)) {
        $rel = $f.FullName.Substring($Root.Length + 1)
        Add-Line("| ``$rel`` | $(MB $f.Length) |")
    }
    if ($df.Count -gt 25) { Add-Line("| ... | $($df.Count - 25) more files |") }
}

# --- dist ---
$distDir = Join-Path $Root "dist"
if (Test-Path -LiteralPath $distDir) {
    Add-Line("")
    Add-Line("#### 1.4.8 ``dist`` - staged release trees and archives")
    Add-Line("")
    Add-Line("| Entry | MB | Kind |")
    Add-Line("|---|---|---|")
    foreach ($e in (Get-ChildItem -LiteralPath $distDir -Force -ErrorAction SilentlyContinue | Sort-Object Name)) {
        if ($e.PSIsContainer) {
            $st = Get-DirStat $e.FullName
            Add-Line("| ``$($e.Name)`` | $(MB $st.Bytes) | staged tree ($($st.Files) files) |")
        } elseif ($e.Name -like "*.sha256.txt") {
            Add-Line("| ``$($e.Name)`` | 0 | checksum |")
        } else {
            Add-Line("| ``$($e.Name)`` | $(MB $e.Length) | archive |")
        }
    }
}

# --- build artifacts and misc ---
Add-Line("")
Add-Line("#### 1.4.9 Build artifacts and other non-git directories")
Add-Line("")
Add-Line("| Directory | Files | Size, MB | What |")
Add-Line("|---|---|---|---|")
$misc = @(
    @("target", "Cargo artifacts; ``target\release\*.exe`` are the binaries under test"),
    @("tools\parity\out", "Bench outputs, vendored portable Python for sidecar checks, spike sandboxes"),
    @("out", "Scratch directory of the bench/install scripts (logs, downloads)"),
    @(".venv", "Developer venv at the repo root"),
    @("assets", "Icons used by shortcuts and the UI"),
    @("eval", "Evaluation fixtures"),
    @("cline-rules", "Assistant rules installed by ``hds cline-sync``"),
    @("hermes-skill", "Hermes skill descriptor"),
    @("runtime-manifests", "Engine runtime manifests"),
    @("shortcuts", "Desktop shortcut sources")
)
foreach ($m in $misc) {
    $st = Get-Stat $m[0]
    Add-Line("| ``$($m[0])`` | $($st.Files) | $(MB $st.Bytes) | $($m[1]) |")
}
$relBin = Join-Path $Root "target\release"
if (Test-Path -LiteralPath $relBin) {
    Add-Line("")
    Add-Line("Release binaries in ``target\release``:")
    Add-Line("")
    Add-Line("| Binary | MB | Built |")
    Add-Line("|---|---|---|")
    $exes = @(Get-ChildItem -LiteralPath $relBin -File -Filter "*.exe" -ErrorAction SilentlyContinue |
        Sort-Object Length -Descending | Select-Object -First 10)
    foreach ($e in $exes) {
        Add-Line("| ``$($e.Name)`` | $(MB $e.Length) | $($e.LastWriteTime.ToString('yyyy-MM-dd HH:mm')) |")
    }
}

Set-Content -LiteralPath (Join-Path $OutDir "portable.md") -Value $md -Encoding UTF8
Write-Host "[ok] portable.md ($($md.Count) lines)"

