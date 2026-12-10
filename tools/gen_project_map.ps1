# gen_project_map.ps1 - collects data for PROJECT_MAP.md (tree, public API, deps).
#
# Output (default %TEMP%\hds-map):
#   tree.md     - files/modules with purpose (from doc comments), LOC, public item count
#   types.md    - public types per module (struct / enum / trait / alias / const)
#   uses.md     - `pub use` re-exports per module (public surface)
#   deps.md     - crate-level edges from Cargo.toml, module-level use-edges,
#                 God-object candidates (LOC / public items / fan-in / fan-out)
#   portable.md - portable runtimes and directories outside git (section 1.4 of the map)
#
# Usage:
#   powershell -NoProfile -ExecutionPolicy Bypass -File tools\gen_project_map.ps1
#   ... -OutDir D:\tmp\map
#
# ASCII-only on purpose (Windows PowerShell 5.1 reads a BOM-less .ps1 as ANSI).
param([string]$OutDir = "")

$ErrorActionPreference = "Stop"
$root = Split-Path $PSScriptRoot -Parent
if (-not $OutDir) { $OutDir = Join-Path $env:TEMP "hds-map" }
New-Item -ItemType Directory -Force -Path $OutDir | Out-Null

$textExt = @(".rs", ".py", ".ts", ".ps1", ".cmd", ".md")

# Tracked files come from the git index: walking the tree hits portable
# sidecar\node / sidecar\python (thousands of files) and junctions. The cmd
# redirect is used so PowerShell does not re-encode non-ASCII file names.
function Get-TrackedFiles([string]$repo) {
    $listPath = Join-Path $env:TEMP ("hds-files-" + [Guid]::NewGuid().ToString("N") + ".txt")
    $cmdLine = 'git -C "' + $repo + '" -c core.quotepath=false ls-files > "' + $listPath + '"'
    & cmd /c $cmdLine | Out-Null
    if (-not (Test-Path -LiteralPath $listPath)) { throw "git ls-files failed" }
    $lines = @(Get-Content -LiteralPath $listPath -Encoding UTF8 | Where-Object { $_.Trim().Length -gt 0 })
    Remove-Item -LiteralPath $listPath -Force -ErrorAction SilentlyContinue
    # git uses "/" separators; Windows needs "\"
    return @($lines | ForEach-Object { Join-Path $repo ($_ -replace "/", "\") })
}

function Read-Text([string]$path) {
    try { return [System.IO.File]::ReadAllText($path) } catch { return "" }
}

# First //! block of a Rust file -> one line (up to 220 chars).
function Get-RustDoc([string[]]$lines) {
    $doc = @()
    $seen = $false
    for ($i = 0; $i -lt [Math]::Min($lines.Count, 30); $i++) {
        $t = $lines[$i].TrimEnd()
        if ($t.StartsWith("#![")) { continue }
        if ($t.TrimStart().StartsWith("//!")) {
            $seen = $true
            $doc += ($t.TrimStart() -replace "^//!\s?", "")
            if ($doc.Count -ge 2) { break }
            continue
        }
        if ($seen) { break }
        if ($t.Trim().Length -gt 0) { break }
    }
    $text = ($doc -join " ").Trim()
    if ($text.Length -gt 220) { $text = $text.Substring(0, 217) + "..." }
    return $text
}

# First comment block of a .ps1/.cmd/.py file -> one line.
function Get-ScriptDoc([string[]]$lines) {
    $doc = @()
    foreach ($l in $lines) {
        $t = $l.Trim()
        if ($t.Length -eq 0) { if ($doc.Count -gt 0) { break } else { continue } }
        if ($t.StartsWith("#") -and -not $t.StartsWith("#!")) {
            $doc += ($t -replace "^#\s?", "")
            if ($doc.Count -ge 2) { break }
            continue
        }
        break
    }
    $text = ($doc -join " ").Trim()
    if ($text.Length -eq 0) { return "" }
    if ($text.Length -gt 200) { $text = $text.Substring(0, 197) + "..." }
    return $text
}

# Python module docstring (first """ line).
function Get-PyDoc([string[]]$lines) {
    for ($i = 0; $i -lt [Math]::Min($lines.Count, 40); $i++) {
        $t = $lines[$i].Trim()
        if ($t.Length -eq 0 -or $t.StartsWith("#") -or $t.StartsWith("from ") -or $t.StartsWith("import ")) { continue }
        if ($t.StartsWith('"""') -or $t.StartsWith("'''")) {
            $body = $t.Trim('"').Trim("'").Trim()
            if ($body.Length -eq 0 -and $i + 1 -lt $lines.Count) { $body = $lines[$i + 1].Trim() }
            if ($body.Length -gt 200) { $body = $body.Substring(0, 197) + "..." }
            return $body
        }
        break
    }
    return ""
}

# TypeScript: leading // block (file header), -> one line.
function Get-SlashDoc([string[]]$lines) {
    $doc = @()
    foreach ($l in $lines) {
        $t = $l.Trim()
        if ($t.Length -eq 0) { if ($doc.Count -gt 0) { break } else { continue } }
        if ($t.StartsWith("//")) {
            $doc += ($t -replace "^//\s?", "")
            if ($doc.Count -ge 2) { break }
            continue
        }
        break
    }
    $text = ($doc -join " ").Trim()
    if ($text.Length -eq 0) { return "" }
    if ($text.Length -gt 200) { $text = $text.Substring(0, 197) + "..." }
    return $text
}

function Get-ModuleKey([string]$rel) {
    $parts = $rel -split "[\\/]"
    if ($parts.Count -lt 3 -or $parts[0] -ne "crates") { return "" }
    $crate = $parts[1]
    $mods = @()
    for ($i = 3; $i -lt $parts.Count; $i++) { $mods += [System.IO.Path]::GetFileNameWithoutExtension($parts[$i]) }
    if ($mods.Count -gt 0 -and ($mods[$mods.Count - 1] -eq "lib" -or $mods[$mods.Count - 1] -eq "mod")) {
        $mods = @($mods[0..($mods.Count - 2)])
    }
    $key = $crate
    foreach ($m in $mods) { $key = $key + "::" + $m }
    return $key
}

Write-Host "[..] scanning $root"
$files = @(Get-TrackedFiles $root)
Write-Host "[..] files found: $($files.Count)"

# Extension buckets come from the whole tracked list (git ls-files), not from the
# filtered tables below: `.ts` is rendered with Python in the sidecar table and
# `.sh`/`.command` are outside $textExt, so per-table counts drift from git.
$extCount = @{}
foreach ($f in $files) {
    $e = [System.IO.Path]::GetExtension($f).ToLowerInvariant()
    if (-not $e) { $e = "(none)" }
    if ($extCount.ContainsKey($e)) { $extCount[$e]++ } else { $extCount[$e] = 1 }
}

$rust = @()
$pys = @()
$scripts = @()
$docs = @()

foreach ($f in $files) {
    $rel = $f.Substring($root.Length + 1)
    $ext = [System.IO.Path]::GetExtension($f).ToLowerInvariant()
    if ($textExt -notcontains $ext) { continue }
    $lines = @((Read-Text $f) -split "`n")
    switch ($ext) {
        ".rs" {
            $pub = @()
            for ($i = 0; $i -lt $lines.Count; $i++) {
                if ($lines[$i] -match "^\s*pub\s+(fn|struct|enum|trait|const|type|mod|use)\b") { $pub += $i }
            }
            $rust += [pscustomobject]@{
                Rel = $rel; Key = (Get-ModuleKey $rel); Lines = $lines.Count
                Pub = $pub.Count; Doc = (Get-RustDoc $lines); Text = $lines
            }
        }
        ".py" { $pys += [pscustomobject]@{ Rel = $rel; Lines = $lines.Count; Doc = (Get-PyDoc $lines) } }
        ".ts" { $pys += [pscustomobject]@{ Rel = $rel; Lines = $lines.Count; Doc = (Get-SlashDoc $lines) } }
        ".ps1" { $scripts += [pscustomobject]@{ Rel = $rel; Lines = $lines.Count; Doc = (Get-ScriptDoc $lines) } }
        ".cmd" { $scripts += [pscustomobject]@{ Rel = $rel; Lines = $lines.Count; Doc = (Get-ScriptDoc $lines) } }
        ".md" { $docs += [pscustomobject]@{ Rel = $rel; Lines = $lines.Count } }
    }
}
Write-Host "[..] rust=$($rust.Count) py+ts=$($pys.Count) scripts=$($scripts.Count) docs=$($docs.Count)"


# ---------------------------------------------------------------- tree.md ----
$tree = New-Object System.Collections.ArrayList
function Add-TreeRow([string]$rel, [int]$loc, [string]$pub, [string]$doc) {
    $d = $doc
    if (-not $d -or $d.Trim().Length -eq 0) { $d = "-" }
    [void]$tree.Add("| ``$rel`` | $loc | $pub | $d |")
}

$crateDocs = @{}
foreach ($r in $rust) {
    if ($r.Rel -like "crates\*\src\lib.rs") {
        $name = ($r.Rel -split "[\\/]")[1]
        $crateDocs[$name] = $r.Doc
    }
}

$crateNames = @($rust | ForEach-Object { ($_.Rel -split "[\\/]")[1] } | Sort-Object -Unique)
foreach ($c in $crateNames) {
    $own = @($rust | Where-Object { ($_.Rel -split "[\\/]")[1] -eq $c })
    $loc = ($own | Measure-Object -Property Lines -Sum).Sum
    $doc = $crateDocs[$c]
    if (-not $doc) { $doc = "-" }
    [void]$tree.Add("")
    [void]$tree.Add("### crates/$c - $loc lines, $($own.Count) files")
    [void]$tree.Add("")
    [void]$tree.Add($doc)
    [void]$tree.Add("")
    [void]$tree.Add("| File (from repo root) | LOC | pub | Purpose |")
    [void]$tree.Add("|---|---|---|---|")
    foreach ($r in ($own | Sort-Object Rel)) { Add-TreeRow $r.Rel $r.Lines $r.Pub $r.Doc }
}

[void]$tree.Add("")
[void]$tree.Add("### sidecar (Python / TypeScript)")
[void]$tree.Add("")
[void]$tree.Add("| File (from repo root) | LOC | Purpose |")
[void]$tree.Add("|---|---|---|")
foreach ($p in ($pys | Sort-Object Rel)) {
    $d = $p.Doc; if (-not $d) { $d = "-" }
    [void]$tree.Add("| ``$($p.Rel)`` | $($p.Lines) | $d |")
}

[void]$tree.Add("")
[void]$tree.Add("### Installer, launcher and tool scripts")
[void]$tree.Add("")
[void]$tree.Add("| File (from repo root) | LOC | Purpose |")
[void]$tree.Add("|---|---|---|")
foreach ($s in ($scripts | Sort-Object Rel)) {
    $d = $s.Doc; if (-not $d) { $d = "-" }
    [void]$tree.Add("| ``$($s.Rel)`` | $($s.Lines) | $d |")
}

[void]$tree.Add("")
[void]$tree.Add("### Documentation (grouped)")
[void]$tree.Add("")
[void]$tree.Add("| Group (name regex) | Files | What |")
[void]$tree.Add("|---|---|---|")
$groups = [ordered]@{
    "^PLAN_" = "Plans and accepted decisions (do not rewrite)"
    "^M[0-9]+_" = "Rust-migration stage reports/prompts (M1..M9)"
    "^AGENT_A" = "Agent phases reports, stages and prompts (A0..A6)"
    "^RELEASE_NOTES" = "Release notes"
    "^(DIARIZATION|PYTHON_SIDECAR|TRANSCRIBE_SERVICE|ANONYMIZER_SIDECAR|DOCS_UNIFIED)" = "Subsystem prompts/reports"
    "^docs[\\/]archive[\\/]" = "Archived service documents of past passes (index: docs/archive/README.md)"
    "^README" = "Guides (unified README + pointers)"
    "^(RELEASING|STATUS|NOTICE|MIGRATION_PLAN_RUST)" = "Release process, status, licenses, migration plan"
    "^(cline-rules|hermes-skill)[\\/]" = "Assistant rules and the Hermes skill"
    "^(installers|sidecar|engine-patch|tools)[\\/].*\.md$" = "Local READMEs: installers, sidecar, engine patch, benches"
}
foreach ($k in $groups.Keys) {
    $n = @($docs | Where-Object { $_.Rel -match $k }).Count
    if ($n -gt 0) { [void]$tree.Add("| ``$k`` | $n | $($groups[$k]) |") }
}
[void]$tree.Add("")
$bucketOrder = @(".rs", ".py", ".ts", ".ps1", ".cmd", ".sh", ".command", ".md")
$bucketParts = @()
$bucketSum = 0
foreach ($e in $bucketOrder) {
    $n = 0
    if ($extCount.ContainsKey($e)) { $n = $extCount[$e] }
    $bucketSum += $n
    $bucketParts += ("{0}: {1}" -f $e, $n)
}
$otherCount = $files.Count - $bucketSum
[void]$tree.Add("Files scanned: $($files.Count); " + ($bucketParts -join ", ") + ", other: $otherCount.")
Set-Content -LiteralPath (Join-Path $OutDir "tree.md") -Value $tree -Encoding UTF8
Write-Host "[ok] tree.md"

# ------------------------------------------------ types / re-exports (git grep) --
# Fast path: `git grep` instead of per-line PowerShell loops over 267 files.
function Invoke-GitGrep([string]$pattern, [string]$outPath, [string]$pathspec) {
    $cmdLine = 'git -C "' + $root + '" grep -n -E "' + $pattern + '" -- ' + $pathspec + ' > "' + $outPath + '"'
    & cmd /c $cmdLine | Out-Null
    if (-not (Test-Path -LiteralPath $outPath)) { New-Item -ItemType File -Path $outPath | Out-Null }
    return @(Get-Content -LiteralPath $outPath -Encoding UTF8 | Where-Object { $_.Trim().Length -gt 0 })
}

$typeLines = @(Invoke-GitGrep "^pub (struct|enum|trait)" (Join-Path $OutDir "types.txt") "crates")
$useLines = @(Invoke-GitGrep "^pub use" (Join-Path $OutDir "uses.txt") "crates")

$types = New-Object System.Collections.ArrayList
[void]$types.Add("#### Public types (generated)")
[void]$types.Add("")
[void]$types.Add("| Module | Kind | Name |")
[void]$types.Add("|---|---|---|")
foreach ($line in ($typeLines | Sort-Object)) {
    if ($line -like "*\tests\*") { continue }
    $m = [regex]::Match($line, "^([^:]+):(\d+):pub (struct|enum|trait) ([A-Za-z0-9_]+)")
    if (-not $m.Success) { continue }
    $path = $m.Groups[1].Value -replace "/", "\"
    $key = Get-ModuleKey $path
    if (-not $key) { $key = "?" }
    [void]$types.Add("| $key | $($m.Groups[3].Value) | $($m.Groups[4].Value) |")
}
Set-Content -LiteralPath (Join-Path $OutDir "types.md") -Value $types -Encoding UTF8
Write-Host "[ok] types.md ($($types.Count - 4) rows)"

$uses = New-Object System.Collections.ArrayList
[void]$uses.Add("#### Re-exports (generated)")
foreach ($line in ($useLines | Sort-Object)) {
    $m = [regex]::Match($line, "^([^:]+):(\d+):(pub use .+)$")
    if (-not $m.Success) { continue }
    $crate = (($m.Groups[1].Value -replace "/", "\") -split "[\\/]")[1]
    [void]$uses.Add("")
    [void]$uses.Add("* [$crate] ``$($m.Groups[3].Value)``")
}
Set-Content -LiteralPath (Join-Path $OutDir "uses.md") -Value $uses -Encoding UTF8
Write-Host "[ok] uses.md ($($useLines.Count) re-exports)"

# ---------------------------------------------------------------- deps.md ----
$deps = New-Object System.Collections.ArrayList

# --- crate-level edges from Cargo.toml ---
$crateEdges = @()
foreach ($c in $crateNames) {
    $tomlPath = Join-Path $root "crates\$c\Cargo.toml"
    if (-not (Test-Path -LiteralPath $tomlPath)) { continue }
    $section = ""
    foreach ($l in @((Read-Text $tomlPath) -split "`n")) {
        $t = $l.Trim()
        if ($t -match "^\[(.+)\]$") { $section = $Matches[1]; continue }
        if ($section -notmatch "dependenc") { continue }
        if ($t -match "^([A-Za-z0-9_-]+)\s*=") {
            $dep = $Matches[1]
            if ($crateNames -contains $dep) { $crateEdges += [pscustomobject]@{ From = $c; To = $dep } }
        }
    }
}
[void]$deps.Add("### 4.1 Crate level (Cargo.toml)")
[void]$deps.Add("")
[void]$deps.Add("| Crate | Internal crates it depends on |")
[void]$deps.Add("|---|---|")
foreach ($c in $crateNames) {
    $to = @($crateEdges | Where-Object { $_.From -eq $c } | ForEach-Object { $_.To } | Sort-Object -Unique)
    $text = "-"
    if ($to.Count -gt 0) { $text = $to -join ", " }
    [void]$deps.Add("| $c | $text |")
}

# --- module-level edges from `use crate::` / `use super::` ---
$keySet = @{}
foreach ($r in $rust) { if ($r.Key) { $keySet[$r.Key] = $true } }

function Resolve-Target([string]$key, [string[]]$candidates) {
    foreach ($cand in $candidates) {
        if ($keySet.ContainsKey($cand)) { return $cand }
    }
    return $null
}

$modEdges = @()
foreach ($r in $rust) {
    if (-not $r.Key) { continue }
    $crate = ($r.Rel -split "[\\/]")[1]
    foreach ($line in $r.Text) {
        if ($line -match "^\s*use\s+crate::([A-Za-z0-9_]+)(::([A-Za-z0-9_]+))?") {
            $seg1 = $Matches[1]; $seg2 = $Matches[3]
            $cands = @()
            if ($seg2) { $cands += "$crate::$seg1::$seg2"; $cands += "$crate::$seg1" } else { $cands += "$crate::$seg1" }
            $to = Resolve-Target $r.Key $cands
            if ($to -and $to -ne $r.Key) { $modEdges += [pscustomobject]@{ From = $r.Key; To = $to } }
        } elseif ($line -match "^\s*use\s+super::([A-Za-z0-9_]+)") {
            $name = $Matches[1]
            $parts = $r.Key -split "::"
            if ($parts.Count -ge 3) { $parent = ($parts[0..($parts.Count - 2)]) -join "::" } else { $parent = $parts[0] }
            $to = Resolve-Target $r.Key @("$parent::$name", $parent)
            if ($to -and $to -ne $r.Key) { $modEdges += [pscustomobject]@{ From = $r.Key; To = $to } }
        }
    }
}
$uniqEdges = @($modEdges | Sort-Object From, To -Unique)

$fanIn = @{}; $fanOut = @{}
foreach ($e in $uniqEdges) {
    if (-not $fanIn.ContainsKey($e.To)) { $fanIn[$e.To] = 0 }
    $fanIn[$e.To] = $fanIn[$e.To] + 1
    if (-not $fanOut.ContainsKey($e.From)) { $fanOut[$e.From] = @() }
    $fanOut[$e.From] = @($fanOut[$e.From] + $e.To | Sort-Object -Unique)
}

[void]$deps.Add("")
[void]$deps.Add("### 4.2 Module edges (use crate::... / use super::...)")
[void]$deps.Add("")
[void]$deps.Add("An edge = one module uses another. Unique edges: $($uniqEdges.Count).")
[void]$deps.Add("")
[void]$deps.Add("| Module (from) | Uses (to) |")
[void]$deps.Add("|---|---|")
foreach ($k in ($fanOut.Keys | Sort-Object)) {


    [void]$deps.Add("| $k | $((($fanOut[$k]) -join ', ')) |")
}



# --- God-object candidates (score) ---
# Cycle detection is not implemented yet, so this table is NOT printed under a
# "cycles" heading: the map states the fact explicitly instead of lying.
[void]$deps.Add("")
[void]$deps.Add("### 4.3 God-object candidates (score)")
[void]$deps.Add("")
[void]$deps.Add("| Module | LOC | pub | fan-in | fan-out |")
[void]$deps.Add("|---|---|---|---|---|")
$rows = @()
foreach ($r in $rust) {
    if (-not $r.Key) { continue }
    $in = 0
    if ($fanIn.ContainsKey($r.Key)) { $in = $fanIn[$r.Key] }
    $out = 0
    if ($fanOut.ContainsKey($r.Key)) { $out = $fanOut[$r.Key].Count }
    $rows += [pscustomobject]@{ Key = $r.Key; Rel = $r.Rel; Lines = $r.Lines; Pub = $r.Pub; In = $in; Out = $out; Score = ($r.Lines / 100 + $r.Pub + 3 * $in + 2 * $out) }
}
foreach ($r in ($rows | Sort-Object Score -Descending | Select-Object -First 25)) {
    [void]$deps.Add("| $($r.Key) (``$($r.Rel)``) | $($r.Lines) | $($r.Pub) | $($r.In) | $($r.Out) |")
}
[void]$deps.Add("")
[void]$deps.Add("Score = LOC/100 + pub + 3*fan-in + 2*fan-out.")
Set-Content -LiteralPath (Join-Path $OutDir "deps.md") -Value $deps -Encoding UTF8
Write-Host "[ok] deps.md"

# Portable runtimes and non-git directories: separate script (size measurement is slow).
& (Join-Path $PSScriptRoot "gen_portable_map.ps1") -Root $root -OutDir $OutDir
Write-Host "[done] output: $OutDir"

