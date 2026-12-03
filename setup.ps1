# hermes-disk-search - Windows installer for the Rust build (W4).
#
# Installs the Rust stack shipped in bin\ (hds.exe, hds_mcp.exe, llm_host.exe):
# system dependencies, sidecar worker check, engine runtime, GGUF models and the
# logon tasks (file watcher, MCP server, llm-host resident).
#
# Usage (double-click is preferred):
#   setup.cmd
# or:
#   powershell -NoProfile -ExecutionPolicy Bypass -File setup.ps1
#
# NOTE: ASCII-only on purpose - Windows PowerShell 5.1 reads a BOM-less .ps1 as
# ANSI and mangles non-ASCII text (tools/parity/README.md section 3, item 14).
param(
    [switch]$SkipModels,
    [switch]$SkipEngine,
    [switch]$NoAutostart,
    [switch]$SkipIntegrations,
    [switch]$SmokeTest,
    # 0.20.2 (incident 15.10.2026): no more per-component questions - everything
    # is installed by default, refusing is an explicit switch.
    [switch]$SkipOcr,          # do not install Tesseract OCR
    [switch]$SkipWhisper,      # do not download the whisper (ASR) model
    [switch]$SkipClip,         # do not download the CLIP image models
    [switch]$SkipDiarization,  # do not download the diarization models (Nemotron-3 + Sortformer)
    [switch]$SkipTranscribe,   # do not set up the auto-transcription pipeline
    # P5: Python transcription stack (GigaAM/pyannote) - built by default.
    [ValidateSet("auto", "cuda", "cpu", "dml")]
    [string]$TranscribeProfile = "auto",
    [string]$HfToken = "",     # only for the first download of gated models
    [switch]$SkipTranscribeStack,   # do not build the transcription venv
    [switch]$SkipTranscribeModels,  # do not pre-fetch transcription models
    [switch]$NonInteractive    # no final "Press Enter" pause (for unattended runs)
)

$ErrorActionPreference = "Stop"
$root = $PSScriptRoot
Set-Location $root
. (Join-Path $root "installers\sidecar_common.ps1")

function Step($m) { Write-Host ""; Write-Host "== $m ==" -ForegroundColor Cyan }
function Ok($m) { Write-Host "[ok] $m" -ForegroundColor Green }
function Warn($m) { Write-Host "[--] $m" -ForegroundColor Yellow }
function Note($m) { Write-Host "     $m" -ForegroundColor DarkGray }

# Set a scalar inside a top-level section of config.yaml, keeping every other
# line (comments included) as is - the same line-based editor the Rust UI uses.
# Returns $false when the section is missing (then nothing is written).
function Set-ConfigScalar {
    param([string]$Path, [string]$Section, [string]$Key, [string]$Value)
    try {
        $enc = New-Object System.Text.UTF8Encoding($false)
        $lines = @([System.IO.File]::ReadAllText($Path, $enc) -split "`n")
        $start = -1
        for ($i = 0; $i -lt $lines.Count; $i++) {
            if ($lines[$i].TrimEnd() -eq ($Section + ":")) { $start = $i; break }
        }
        if ($start -lt 0) { return $false }
        $end = $lines.Count
        for ($i = $start + 1; $i -lt $lines.Count; $i++) {
            $l = $lines[$i]
            if ($l.Trim().Length -gt 0 -and -not ($l.StartsWith(" ") -or $l.StartsWith("`t"))) { $end = $i; break }
        }
        $quoted = "'" + $Value.Replace("'", "''") + "'"
        $done = $false
        for ($i = $start + 1; $i -lt $end; $i++) {
            if ($lines[$i].TrimStart().StartsWith($Key + ":")) {
                $indent = $lines[$i].Length - $lines[$i].TrimStart().Length
                # Keep the trailing comment of the line (paths never contain '#').
                $comment = ""
                $hash = $lines[$i].IndexOf("#")
                if ($hash -ge 0) { $comment = "  " + $lines[$i].Substring($hash) }
                $lines[$i] = (" " * $indent) + $Key + ": " + $quoted + $comment
                $done = $true
                break
            }
        }
        if (-not $done) {
            $out = New-Object System.Collections.ArrayList
            for ($i = 0; $i -lt $lines.Count; $i++) {
                [void]$out.Add($lines[$i])
                if ($i -eq $start) { [void]$out.Add("  " + $Key + ": " + $quoted) }
            }
            $lines = $out.ToArray()
        }
        [System.IO.File]::WriteAllText($Path, ($lines -join "`n"), $enc)
        return $true
    } catch { return $false }
}

# --- 1. Mark of the Web -----------------------------------------------------
# A release archive unpacked by Explorer marks every file as "downloaded from the
# internet"; the RemoteSigned policy then demands a signature for scripts. This
# run already uses -ExecutionPolicy Bypass, so clearing MotW is safe.
try {
    Get-ChildItem -Path $root -Recurse -File -ErrorAction SilentlyContinue |
        Unblock-File -ErrorAction SilentlyContinue
} catch { }
Ok "cleared the 'downloaded from internet' flag (MotW)"

# --- 2. Verify the Rust artifact -------------------------------------------
$binDir = Join-Path $root "bin"
$hdsExe = Join-Path $binDir "hds.exe"
$llmHostExe = Join-Path $binDir "llm_host.exe"
$mcpExe = Join-Path $binDir "hds_mcp.exe"

Step "Checking the Rust artifact"
if (-not (Test-Path $hdsExe)) {
    Write-Host "[!!] bin\hds.exe not found - this is not a Rust release archive." -ForegroundColor Red
    Warn "If you unpacked the SOURCE archive (Python version), use the Python setup instead."
    Warn "A Rust build is produced by: installers\build_rust_release.ps1 -Version <ver>"
    Read-Host "Press Enter to exit"
    exit 1
}
Ok "found $hdsExe"
if (-not (Test-Path $llmHostExe)) { Warn "bin\llm_host.exe not found - the GPU resident cannot start" }
if (-not (Test-Path $mcpExe)) { Warn "bin\hds_mcp.exe not found - stdio MCP integration will be limited" }

# From here on native tools are invoked: keep going on non-zero exit codes and
# check $LASTEXITCODE explicitly (native stderr in a pipeline under 'Stop' is a
# terminating NativeCommandError - tools/parity/README.md section 3, item 14).
$ErrorActionPreference = "Continue"

# --- 3. System dependencies via winget -------------------------------------
$haveWinget = [bool](Get-Command winget -ErrorAction SilentlyContinue)
# Machine scope when we are admin: services (LocalSystem) start with a minimal
# PATH, so a per-user install of ffmpeg/tesseract is invisible to them.
$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent(
    )).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
$wingetScope = @()
if ($isAdmin) { $wingetScope = @("--scope", "machine") }

Step "System dependencies"
# ffmpeg (video transcription) - installed automatically
if (Get-Command ffmpeg -ErrorAction SilentlyContinue) {
    Ok "ffmpeg found"
} elseif ($haveWinget) {
    Write-Host "[..] ffmpeg not found - installing via winget (needed for video transcription)..."
    winget install -e --id Gyan.FFmpeg @wingetScope --accept-source-agreements --accept-package-agreements
    Note "If ffmpeg is still missing from PATH, open a NEW PowerShell window."
} else {
    Warn "ffmpeg not found and winget is unavailable (video without transcription)."
    Note "Install manually: https://www.gyan.dev/ffmpeg/builds/"
}

# Tesseract OCR (text inside images/scans): installed by DEFAULT, no question
# (opt out with -SkipOcr). Machine scope when we are admin - the services see it
# and the caller writes index.ocr_* into config.yaml below.
$ocrExe = ""
$ocrCandidates = @((Join-Path $env:ProgramFiles "Tesseract-OCR\tesseract.exe"))
$pf86 = [Environment]::GetEnvironmentVariable("ProgramFiles(x86)")
if ($pf86) { $ocrCandidates += (Join-Path $pf86 "Tesseract-OCR\tesseract.exe") }
if ($env:LOCALAPPDATA) { $ocrCandidates += (Join-Path $env:LOCALAPPDATA "Programs\Tesseract-OCR\tesseract.exe") }
foreach ($cand in $ocrCandidates) { if ($cand -and (Test-Path $cand)) { $ocrExe = $cand; break } }
if ($SkipOcr) {
    Warn "Tesseract OCR skipped (-SkipOcr): images are indexed without OCR."
} elseif ($ocrExe) {
    Ok "Tesseract OCR found: $ocrExe"
} elseif ($haveWinget) {
    Write-Host "[..] installing Tesseract OCR via winget..."
    winget install -e --id UB-Mannheim.TesseractOCR @wingetScope --accept-source-agreements --accept-package-agreements
    foreach ($cand in $ocrCandidates) { if ($cand -and (Test-Path $cand)) { $ocrExe = $cand; break } }
    if (-not $ocrExe) { Note "Russian OCR data: download 'rus.traineddata' from https://github.com/tesseract-ocr/tessdata" }
} else {
    Warn "Tesseract OCR not installed and winget is unavailable (images without OCR)."
    Note "Install manually: https://github.com/UB-Mannheim/tesseract/wiki"
}

# Visual C++ runtime - the Rust build links against the dynamic MSVC CRT
$vcOk = (Test-Path "$env:SystemRoot\System32\vcruntime140.dll") -and (Test-Path "$env:SystemRoot\System32\vcruntime140_1.dll")
if ($vcOk) {
    Ok "Visual C++ runtime present"
} elseif ($haveWinget) {
    Write-Host "[..] Microsoft Visual C++ runtime not found - installing..."
    winget install -e --id Microsoft.VCRedist.2015+.x64 --accept-source-agreements --accept-package-agreements
} else {
    Warn "Visual C++ runtime not found; if hds.exe fails to start, install 'Microsoft Visual C++ Redistributable (x64)'."
}

# --- 4. sidecar worker (Python) --------------------------------------------
Step "Extraction worker (sidecar)"
function Find-WorkerPython {
    if ($env:HDS_EXTRACT_PYTHON -and (Test-Path $env:HDS_EXTRACT_PYTHON)) { return $env:HDS_EXTRACT_PYTHON }
    $bundled = Join-Path $root "sidecar\python"
    if (Test-Path $bundled) {
        $exe = Get-ChildItem -Path $bundled -Recurse -Filter python.exe -ErrorAction SilentlyContinue |
            Sort-Object { $_.FullName.Length } | Select-Object -First 1
        if ($exe) { return $exe.FullName }
    }
    $venv = Join-Path $root ".venv\Scripts\python.exe"
    if (Test-Path $venv) { return $venv }
    return $null
}
function Test-Worker {
    param([string]$Python)
    $worker = Join-Path $root "sidecar\hds_extract\worker.py"
    if (-not (Test-Path $worker)) { return $false }
    $req = '{"jsonrpc":"2.0","id":1,"method":"hello","params":{"protocol":1}}'
    try { $out = $req | & $Python $worker --root $root 2>$null | Select-Object -First 1 } catch { return $false }
    if (-not $out) { return $false }
    try { $j = $out | ConvertFrom-Json } catch { return $false }
    return [bool]$j.result
}

$workerPython = Find-WorkerPython
if ($workerPython -and (Test-Worker -Python $workerPython)) {
    Ok "worker is ready ($workerPython)"
} elseif ($workerPython) {
    Warn "worker did not answer 'hello': $workerPython"
    Note "The bundled sidecar may be incomplete. Fallback: install Python 3.10+ and set HDS_EXTRACT_PYTHON."
} else {
    Warn "no Python for the extraction worker found."
    Note "Expected sidecar\python\python.exe (bundled) or .venv\Scripts\python.exe."
    Note "Fallback: install Python 3.10+ and set the HDS_EXTRACT_PYTHON environment variable."
}

# --- 4b. OCR (Tesseract): binary path + rus/eng language packs ---------------
# configure_ocr.py: finds tesseract (PATH + standard install dirs), ensures the
# rus/eng language packs in a user-writable tessdata, writes index.ocr_tesseract_cmd
# into config.yaml. Idempotent and non-blocking: "tesseract not found" prints a
# hint (winget/brew) and returns 0 - users may install Tesseract at ANY time and
# just re-run this step (it re-runs on every setup/update).
Step "OCR (Tesseract) configuration"
if ($workerPython) {
    try {
        & $workerPython (Join-Path $root "installers\configure_ocr.py") 2>&1 |
            ForEach-Object { Write-Host "    $_" }
    } catch { Warn "OCR configuration: $_" }
} else {
    Warn "no Python found - skipping OCR configuration."
    Note "Re-run later: python installers\configure_ocr.py"
}

# --- 5. config.yaml ---------------------------------------------------------
Step "config.yaml"
$cfg = Join-Path $root "config.yaml"
if (-not (Test-Path $cfg)) {
    # Single template (`config.example.yaml`) and single generator - the same
    # `hds config init` the server installers use. A plain copy no longer works:
    # the template holds both profiles behind markers (# === DESKTOP ONLY ===).
    & $hdsExe config init --profile desktop --path $cfg
    if ($LASTEXITCODE -eq 0 -and (Test-Path $cfg)) {
        Ok "created config.yaml (hds config init --profile desktop)"
        Note "Set index.roots in the web UI (or edit config.yaml)."
    } else {
        Warn "config.yaml was not created (hds config init failed) - create it manually."
    }
}

# A config.yaml copied from another computer may point at missing drives.
if (Test-Path $cfg) {
    $enc = New-Object System.Text.UTF8Encoding($false)
    $text = [System.IO.File]::ReadAllText($cfg, $enc)
    $missing = @()
    foreach ($m in [regex]::Matches($text, "[`"']?([A-Za-z]):\\\\")) {
        $letter = $m.Groups[1].Value
        $drive = $letter + ":\"
        if (-not (Test-Path ($letter + ":\")) -and ($missing -notcontains $drive)) { $missing += $drive }
    }
    if ($missing.Count -gt 0) {
        Warn "config.yaml points at missing drives: $($missing -join ', ')"
        Note "The file was probably copied from another computer."
        # 0.20.2: the question is gone - missing drives are remapped automatically.
        $ans = "y"
        if ($ans -notmatch '^[Nn]') {
            $up = $env:USERPROFILE
            $rxDb = [regex]::new("(?m)^db_path:.*$")
            $text = $rxDb.Replace($text, { param($mm) "db_path: '$up\hermes-disk-search-db\index.db'" }, 1)
            $rxList = [regex]::new('(?m)^(\s*-\s*)(["'']?)([A-Za-z]):\\+(.*?)\2\s*$')
            $text = $rxList.Replace($text, {
                param($mm)
                if ($missing -contains ($mm.Groups[3].Value + ":\")) {
                    $rest = $mm.Groups[4].Value -replace '\\+', '\'
                    if ($rest) { "$($mm.Groups[1].Value)'$up\$rest'" } else { "$($mm.Groups[1].Value)'$up'" }
                } else { $mm.Value }
            })
            [System.IO.File]::WriteAllText($cfg, $text, (New-Object System.Text.UTF8Encoding($false)))
            Ok "config.yaml updated (index.roots can be refined in the web UI)"
        }
    } else {
        Ok "all drives referenced by config.yaml exist"
    }
}

# OCR keys for the service context: its PATH/LOCALAPPDATA differ from ours, so
# the binary path and the tessdata directory go into config.yaml explicitly
# (a user-scope winget install is invisible to LocalSystem).
if ($ocrExe -and (Test-Path $cfg)) {
    $tessdata = ""
    $tdCandidates = @((Join-Path (Split-Path -Parent $ocrExe) "tessdata"))
    if ($env:LOCALAPPDATA) { $tdCandidates += (Join-Path $env:LOCALAPPDATA "Tesseract-OCR\tessdata") }
    foreach ($td in $tdCandidates) {
        if ((Test-Path $td) -and (Test-Path (Join-Path $td "rus.traineddata"))) { $tessdata = $td; break }
    }
    if (Set-ConfigScalar -Path $cfg -Section "index" -Key "ocr_tesseract_cmd" -Value $ocrExe) {
        Ok "index.ocr_tesseract_cmd = $ocrExe"
    }
    if ($tessdata) {
        if (Set-ConfigScalar -Path $cfg -Section "index" -Key "ocr_tessdata" -Value $tessdata) {
            Ok "index.ocr_tessdata = $tessdata"
        }
    } else {
        Warn "no rus.traineddata found - Russian scans would fall back to 'eng'"
        Note "Put rus.traineddata into the tessdata dir or set index.ocr_tessdata."
    }
}

# --- 6. Engine runtime (LLM host + ASR) -------------------------------------
if (-not $SkipEngine) {
    Step "Engine runtime (llm-host + ASR)"
    try {
        # -PatchEngine: our overlay is applied right after the stock runtime is
        # installed (idempotent; the script also handles the missing-runtime case
        # by installing it first and then patching).
        & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root "installers\fetch_engine_runtime.ps1") -PatchEngine
        if ($LASTEXITCODE -ne 0) { throw "fetch_engine_runtime.ps1 exited with code $LASTEXITCODE" }
    } catch {
        Warn "engine runtime not ready: $_"
        Note "Repeat later: powershell -File installers\fetch_engine_runtime.ps1"
    }
} else {
    Step "Engine runtime (skipped)"
}

# --- 7. Models --------------------------------------------------------------
if (-not $SkipModels) {
    Step "GGUF models (chat/embedding/rerank)"
    try {
        & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root "installers\fetch_llm_models.ps1") -Models chat,embedding,rerank
        if ($LASTEXITCODE -ne 0) { throw "fetch_llm_models.ps1 exited with code $LASTEXITCODE" }
    } catch {
        Warn "GGUF models not fully ready: $_"
        Note "Repeat later: powershell -File installers\fetch_llm_models.ps1"
    }

    Step "Whisper model (ASR)"
    if ($SkipWhisper) {
        Warn "skipped (-SkipWhisper): the model is downloaded on first transcription."
    } else {
        try { & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root "installers\fetch_whisper_model.ps1") }
        catch { Warn "whisper model not downloaded: $_" }
    }

    Step "CLIP ONNX models (image search)"
    if ($SkipClip) {
        Warn "skipped (-SkipClip): CLIP image search stays disabled until the models are present."
    } else {
        try { & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root "installers\fetch_clip_models.ps1") }
        catch { Warn "CLIP models not downloaded: $_" }
    }

    Step "Diarization models (auto-transcription)"
    if ($SkipDiarization) {
        Warn "skipped (-SkipDiarization): auto-transcription needs them (installers\fetch_nemotron3_model.ps1 + fetch_diarization_model.ps1)."
    } else {
        # W6: Nemotron-3 ONNX is the default backend (8 speakers); the Sortformer GGUF
        # stays as the legacy fallback, so both are fetched and both are optional.
        foreach ($s in @("fetch_nemotron3_model.ps1", "fetch_diarization_model.ps1")) {
            try { & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root ("installers\" + $s)) }
            catch { Warn "$s not downloaded: $_" }
        }
    }
} else {
    Step "Models (skipped)"
}

# --- 7a. Python transcription stack (P5) ------------------------------------
# GigaAM-v3 + pyannote run in their own venv (sidecar\venv-transcribe[-dml]);
# the profile is chosen by the GPU vendor (iGPU AMD/Intel -> cpu: P0 measured
# DML 2.2-2.5x slower there). Idempotent: an up-to-date venv is not rebuilt.
Step "Python transcription stack (GigaAM + pyannote)"
$transcribeProfile = Get-TranscribeProfile -Preferred $TranscribeProfile
$transcribeModels = $env:HDS_MODELS_DIR
if (-not $transcribeModels) { $transcribeModels = Join-Path $env:APPDATA "OpenResearchTools\models" }
$stackReady = $false
Note "profile: $transcribeProfile, models: $transcribeModels"
if ($SkipTranscribeStack) {
    Warn "skipped (-SkipTranscribeStack): the python transcription engine stays unavailable"
} else {
    try {
        $bargs = @("-NoProfile", "-ExecutionPolicy", "Bypass",
            "-File", (Join-Path $root "installers\build_transcribe_sidecar.ps1"),
            "-Profile", $transcribeProfile, "-OutDir", (Join-Path $root "sidecar"), "-SelfTest")
        & powershell @bargs
        if ($LASTEXITCODE -ne 0) { throw "build_transcribe_sidecar.ps1 exited with code $LASTEXITCODE" }
        $stackReady = $true
        Ok "venv $(Get-SidecarVenvName $transcribeProfile) ready"
    } catch {
        Warn "transcription venv not ready: $_"
        Note "Repeat later: powershell -File installers\build_transcribe_sidecar.ps1 -Profile $transcribeProfile"
    }
}

if ($SkipTranscribeModels -or $SkipTranscribeStack) {
    Warn "transcription models: not pre-fetched (ONNX export and downloads skipped)"
} else {
    if ($transcribeProfile -in @("dml", "cpu")) {
        # ONNX is mandatory for DML and measurably faster than torch on CPU
        # (P0: RTF 0.074 vs 0.170 on meet0924).
        try {
            & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root "installers\export_gigaam_onnx.ps1") `
                -ModelsDir $transcribeModels -GigaamCache (Join-Path $transcribeModels "gigaam")
            if ($LASTEXITCODE -ne 0) { Warn "ONNX export failed (exit $LASTEXITCODE)" }
        } catch { Warn "ONNX export: $_" }
    }
    try {
        $fargs = @("-NoProfile", "-ExecutionPolicy", "Bypass",
            "-File", (Join-Path $root "installers\fetch_transcribe_models.ps1"),
            "-ModelsDir", $transcribeModels)
        if ($HfToken) { $fargs += @("-HfToken", $HfToken) }
        & powershell @fargs
        if ($LASTEXITCODE -ne 0) { Warn "transcription models not fully fetched (exit $LASTEXITCODE)" }
        else { Ok "transcription models ready" }
    } catch {
        Warn "transcription models: $_"
        Note "Repeat later: powershell -File installers\fetch_transcribe_models.ps1 -ModelsDir `"$transcribeModels`""
    }
}

# Switch the pipeline to the python engine and point it at the profile/models.
# Old keys (auto_transcribe.*, index.whisper_*) stay as they are - they are the
# legacy path (transcribe.engine: legacy).
if (Test-Path $cfg) {
    if (Set-ConfigPath -Path $cfg -Section "transcribe" -Key "profile" -Value $transcribeProfile) {
        Ok "transcribe.profile = $transcribeProfile"
    } else { Warn "config.yaml has no transcribe block - set profile manually" }
    if (Set-ConfigPath -Path $cfg -Section "transcribe" -Key "models_dir" -Value "'$transcribeModels'") {
        Ok "transcribe.models_dir = $transcribeModels"
    } else { Warn "transcribe.models_dir not set (transcribe block missing?)" }
    if (-not $SkipTranscribeStack -and $stackReady) {
        if (Set-ConfigPath -Path $cfg -Section "transcribe" -Key "engine" -Value "python") {
            Ok "transcribe.engine = python"
        } else { Warn "transcribe.engine not set (transcribe block missing?)" }
    } elseif (-not $SkipTranscribeStack) {
        Warn "transcribe.engine left unchanged: the python venv is not ready (legacy path keeps working)"
    }
    if ($transcribeProfile -in @("dml", "cpu")) {
        if (Set-ConfigPathNested -Path $cfg -Section "transcribe" -Sub "asr" -Key "backend" -Value "onnx") {
            Ok "transcribe.asr.backend = onnx"
        }
        if (Set-ConfigPathNested -Path $cfg -Section "transcribe" -Sub "asr" -Key "provider" -Value $transcribeProfile) {
            Ok "transcribe.asr.provider = $transcribeProfile"
        }
    }
}

# --- 7b. Automatic transcription (desktop branch, R3.8) ---------------------
# The AtLogOn task HermesDiskSearchTranscribe (install_autostart.ps1, section 8)
# never needs these models to be present: the daemon downloads nothing and stops
# with a clear message. Here we only fetch them into the shared engine models
# directory and offer to set the pipeline folders (auto_transcribe.*).
Step "Automatic transcription (speech-to-text + speaker labels)"
if ($SkipModels) {
    Warn "models skipped: powershell -File installers\fetch_whisper_model.ps1"
    Note "                 powershell -File installers\fetch_nemotron3_model.ps1"
    Note "                 powershell -File installers\fetch_diarization_model.ps1"
} elseif ($SkipTranscribe) {
    Warn "skipped (-SkipTranscribe): automatic transcription stays off"
    Note "Enable later: config.yaml -> auto_transcribe (see config.example.yaml)"
} else {
    # 0.20.2: set up by DEFAULT (no question). Folders come from config.yaml when
    # already configured; otherwise <root>\media-in and \media-out are created
    # (both are excluded from indexing implicitly).
    # -ModelsDir: env override first (server deployments keep models under
    # ProgramData), otherwise the scripts' default (%APPDATA%\OpenResearchTools\models).
    $modelsDir = ""
    if ($env:HDS_MODELS_DIR) { $modelsDir = $env:HDS_MODELS_DIR }
    foreach ($pair in @(
            @{ script = "fetch_whisper_model.ps1"; what = "whisper (ASR)" },
            @{ script = "fetch_nemotron3_model.ps1"; what = "Nemotron-3 (diarization)" },
            @{ script = "fetch_diarization_model.ps1"; what = "Sortformer (diarization, legacy)" })) {
        $script = Join-Path $root ("installers\" + $pair.script)
        if (-not (Test-Path $script)) { Warn "$($pair.script) not found"; continue }
        $argsTr = @()
        if ($modelsDir) { $argsTr += @("-ModelsDir", $modelsDir) }
        Write-Host "[..] fetching $($pair.what)..."
        try {
            & powershell -NoProfile -ExecutionPolicy Bypass -File $script @argsTr
            if ($LASTEXITCODE -ne 0) { Warn "$($pair.script): exit code $LASTEXITCODE" }
        } catch { Warn "$($pair.what): $_" }
    }

    if (Test-Path $cfg) {
        $enc = New-Object System.Text.UTF8Encoding($false)
        $cfgText = [IO.File]::ReadAllText($cfg, $enc)
        $inbox = ""; $outDir = ""
        $mIn = [regex]::Match($cfgText, "(?m)^\s*inbox_dir:\s*'([^']+)'")
        $mOut = [regex]::Match($cfgText, "(?m)^\s*out_dir:\s*'([^']+)'")
        if ($mIn.Success -and (Test-Path $mIn.Groups[1].Value)) { $inbox = $mIn.Groups[1].Value }
        if ($mOut.Success -and (Test-Path $mOut.Groups[1].Value)) { $outDir = $mOut.Groups[1].Value }
        if (-not $inbox) {
            $inbox = Join-Path $root "media-in"
            New-Item -ItemType Directory -Force -Path $inbox | Out-Null
        }
        if (-not $outDir) {
            $outDir = Join-Path $root "media-out"
            New-Item -ItemType Directory -Force -Path $outDir | Out-Null
        }
        if (Set-ConfigScalar -Path $cfg -Section "auto_transcribe" -Key "inbox_dir" -Value $inbox) {
            Ok "auto_transcribe.inbox_dir = $inbox"
        } else { Warn "auto_transcribe section not found in config.yaml - set inbox_dir manually" }
        if (Set-ConfigScalar -Path $cfg -Section "auto_transcribe" -Key "out_dir" -Value $outDir) {
            Ok "auto_transcribe.out_dir = $outDir"
        } else { Warn "auto_transcribe section not found in config.yaml - set out_dir manually" }
        if (Set-ConfigScalar -Path $cfg -Section "auto_transcribe" -Key "enabled" -Value "true") {
            Ok "auto_transcribe.enabled = true (restart the daemon/task to apply)"
        } else { Warn "auto_transcribe section not found - set enabled manually" }
        Note "Pipeline: $inbox -> $outDir (folders are excluded from indexing implicitly)."
        Note "Note: source_disposal=delete removes a source file after a successful run."
    } else {
        Warn "config.yaml not found - folders must be set later"
    }
}

# --- 8. Logon tasks ---------------------------------------------------------
if (-not $NoAutostart) {
    Step "Logon tasks"
    # 0.20.2: no question - autostart is set up unless -NoAutostart was passed.
    $ans = "y"
    if ($ans -notmatch '^[Nn]') {
        try {
            & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root "installers\install_llm_host_task.ps1") -Start
            if ($LASTEXITCODE -ne 0) { Warn "llm-host task: exit code $LASTEXITCODE" }
        } catch { Warn "llm-host task: $_" }
        try {
            & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root "install_autostart.ps1")
        } catch { Warn "watcher/MCP tasks: $_" }
        # 0.20.2: no question - the UI logon task is registered too.
        $ansUi = "y"
        if ($ansUi -match '^[Yy]') {
            try {
                & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root "installers\install_ui_task.ps1")
            } catch { Warn "UI task: $_" }
        } else {
            Warn "skipped: the desktop shortcut still starts the UI on demand."
        }
    } else {
        Warn "skipped: start the resident manually with bin\llm_host.exe run"
    }
} else {
    Step "Logon tasks (skipped)"
}

# --- 9. Hermes / Cline integration -----------------------------------------
if (-not $SkipIntegrations) {
    Step "Hermes Desktop / Cline integration"
    try { & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root "install_hermes.ps1") } catch { Warn "Hermes: $_" }
    try { & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root "install_cline.ps1") } catch { Warn "Cline: $_" }
} else {
    Step "Integrations (skipped)"
}

# --- 10. Desktop shortcut ---------------------------------------------------
Step "Desktop shortcut"
try { & powershell -NoProfile -ExecutionPolicy Bypass -File (Join-Path $root "shortcuts\windows\create_shortcut.ps1") }
catch { Warn "shortcut: $_" }

# --- 11. Diagnostics --------------------------------------------------------
Step "Diagnostics"
& $hdsExe check

# --- 12. Optional smoke test (mini index on test_data) ----------------------
if ($SmokeTest) {
    Step "Smoke test (mini index)"
    $data = Join-Path $root "test_data"
    if (-not (Test-Path $data)) {
        Warn "test_data\ not found - smoke test skipped"
    } else {
        $stamp = [Guid]::NewGuid().ToString("N")
        $tmpCfg = Join-Path $env:TEMP ("hds-smoke-$stamp.yaml")
        $tmpDb = Join-Path $env:TEMP ("hds-smoke-$stamp.db")
        $yaml = "index:`r`n  roots:`r`n    - '$data'`r`n  ocr: false`r`n  transcribe: false`r`ndb_path: '$tmpDb'`r`n"
        [IO.File]::WriteAllText($tmpCfg, $yaml, (New-Object System.Text.UTF8Encoding($false)))
        $env:HDS_CONFIG = $tmpCfg
        & $hdsExe index --quiet
        if ($LASTEXITCODE -ne 0) { Warn "index exited with code $LASTEXITCODE (a running llm-host is required)" }
        & $hdsExe status
        Remove-Item Env:\HDS_CONFIG -ErrorAction SilentlyContinue
        Remove-Item $tmpCfg, $tmpDb -Force -ErrorAction SilentlyContinue
        Note "Smoke test uses a temporary database; the production index is not touched."
    }
}

Write-Host ""
Write-Host "== Done. Next step: the web UI ==" -ForegroundColor Cyan
Write-Host "   Use the 'Hermes Disk Search' desktop shortcut: index roots, Start indexing," -ForegroundColor Cyan
Write-Host "   watcher, model switching - all in one place." -ForegroundColor Cyan
if (-not $NonInteractive) { Read-Host "Press Enter to exit" }
