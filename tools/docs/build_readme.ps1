# =============================================================================
# tools/docs/build_readme.ps1 - one source of truth, two shipped documents
# =============================================================================
#
# Мастер: `README.md`. Из него собираются два поставляемых документа:
#
#   README_SERVER_MULTIUSER.md   <- блок  <!-- docs:server:begin --> ... <!-- docs:server:end -->
#   installers\client_readme.md  <- блок  <!-- docs:client:begin --> ... <!-- docs:client:end -->
#
# Артефакты руками НЕ правятся: правка уходит в `README.md`, сборка перезаписывает файл,
# а CI (`rust.yml`, джоба `docs`) пересобирает артефакты и падает на `git diff --exit-code`.
#
# Правила (проверяются, а не предполагаются):
#   * в мастере ровно одна пара маркеров каждого вида, `begin` раньше `end`;
#   * маркер стоит отдельной строкой - иначе он неотличим от текста про маркеры;
#   * пустой блок (только пустые строки и HTML-комментарии) означает "ещё не наполнен":
#     артефакт НЕ перезаписывается и печатается `[warn]`. Так инфраструктура (E1) не ломает
#     уже поставляемые документы, а CI-проверка `tools\docs\check_readme.py` (E6/E7) считает
#     пустой блок ошибкой - «забыли наполнить» краснеет на ревью, а не в руках у читателя;
#   * кодировка и переводы строк берутся у мастера (сейчас UTF-8 без BOM + CRLF);
#   * повторный прогон без правок мастера ничего не меняет (идемпотентность);
#   * код возврата 1 - только на ошибке разметки маркеров (внятное сообщение).
#
# PowerShell 5.1: файл хранится в UTF-8 **с BOM** (иначе 5.1 прочитает кириллицу как ANSI).
# Запись - через `[IO.File]::WriteAllText` с кодировкой мастера: `Set-Content -Encoding utf8`
# в 5.1 добавил бы BOM и файл разошёлся бы с мастером.

param(
    # Корень репозитория. По умолчанию - на два уровня выше tools\docs.
    [string]$Root
)

$ErrorActionPreference = 'Stop'
try { [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false) } catch { }

if (-not $Root) { $Root = Split-Path -Parent (Split-Path -Parent $PSScriptRoot) }
$masterPath = Join-Path $Root 'README.md'
if (-not (Test-Path -LiteralPath $masterPath)) {
    Write-Host "[err] нет мастера: $masterPath"
    exit 1
}

# Артефакт -> его блок. Заголовок ставит скрипт, а не мастер: в README.md он был бы
# дублем к заголовку главы; читателю же отдельного файла заголовок нужен.
$targets = @(
    [pscustomobject]@{
        Kind  = 'server'
        Path  = 'README_SERVER_MULTIUSER.md'
        Title = '# Hermes Disk Search — сервер для нескольких пользователей: общий поиск, расшифровка видео/аудио и другие службы'
        # Оглавление собирается из заголовков `## N.` самого блока: руками его не синхронизировать,
        # а CI-проверка diff не даст ему разойтись с текстом.
        Toc   = $true
    },
    [pscustomobject]@{
        Kind  = 'client'
        Path  = 'installers\client_readme.md'
        Title = '# hermes-disk-search — памятка пользователя'
        Toc   = $false
    }
)

$note = '> Этот файл собран из `README.md` (`tools/docs/build_readme.ps1`) — правьте `README.md`, здесь изменения перезапишутся.'

$bytes = [IO.File]::ReadAllBytes($masterPath)
$hasBom = ($bytes.Length -ge 3 -and $bytes[0] -eq 0xEF -and $bytes[1] -eq 0xBB -and $bytes[2] -eq 0xBF)
$enc = New-Object System.Text.UTF8Encoding($hasBom)
$text = [IO.File]::ReadAllText($masterPath, $enc)
$nl = "`n"
if ($text.Contains("`r`n")) { $nl = "`r`n" }
$lines = $text -split "`r`n|`n"

$beginRe = '^\s*<!--\s*docs:(server|client):begin\s*-->\s*$'
$endRe = '^\s*<!--\s*docs:(server|client):end\s*-->\s*$'

$blocks = @{}
foreach ($kind in @('server', 'client')) {
    $begins = @()
    $ends = @()
    for ($i = 0; $i -lt $lines.Count; $i++) {
        $line = $lines[$i]
        if ($line -match $beginRe) {
            if ($Matches[1] -eq $kind) { $begins += $i }
        }
        elseif ($line -match $endRe) {
            if ($Matches[1] -eq $kind) { $ends += $i }
        }
    }
    if ($begins.Count -ne 1 -or $ends.Count -ne 1) {
        Write-Host ("[err] маркер docs:{0} потерян или задвоен: begin={1}, end={2} (нужно ровно по одному)" -f $kind, $begins.Count, $ends.Count)
        exit 1
    }
    if ($begins[0] -ge $ends[0]) {
        Write-Host ("[err] маркер docs:{0}:begin (строка {1}) идёт после end (строка {2})" -f $kind, ($begins[0] + 1), ($ends[0] + 1))
        exit 1
    }
    $body = @()
    if ($ends[0] -gt $begins[0] + 1) { $body = $lines[($begins[0] + 1)..($ends[0] - 1)] }
    # пустые строки по краям блока в артефакт не уходят
    while ($body.Count -gt 0 -and $body[0].Trim() -eq '') { $body = @($body | Select-Object -Skip 1) }
    while ($body.Count -gt 0 -and $body[$body.Count - 1].Trim() -eq '') { $body = @($body | Select-Object -First ($body.Count - 1)) }
    $meaningful = @($body | Where-Object { $_.Trim() -ne '' -and $_.Trim() -notmatch '^<!--.*-->$' })
    $blocks[$kind] = [pscustomobject]@{
        Body  = ($body -join $nl)
        Lines = $body.Count
        Empty = ($meaningful.Count -eq 0)
    }
}

foreach ($t in $targets) {
    $block = $blocks[$t.Kind]
    $dst = Join-Path $Root $t.Path
    if ($block.Empty) {
        Write-Host ("[warn] блок docs:{0} в README.md пуст — {1} не пересобран" -f $t.Kind, $t.Path)
        continue
    }
    $body = $block.Body
    $toc = ''
    if ($t.Toc) {
        $entries = @()
        foreach ($line in ($block.Body -split "`r`n|`n")) {
            if ($line -match '^##\s+(\d+\..+?)\s*$') { $entries += $Matches[1] }
        }
        if ($entries.Count -gt 0) {
            $toc = '## Содержание' + $nl + $nl + (($entries -join $nl)) + $nl + $nl
        }
    }
    $out = $t.Title + $nl + $nl + $note + $nl + $nl + $toc + $body + $nl
    $state = 'записан'
    if (Test-Path -LiteralPath $dst) {
        $old = [IO.File]::ReadAllText($dst, $enc)
        if ($old -ceq $out) { $state = 'без изменений' }
    }
    if ($state -eq 'записан') { [IO.File]::WriteAllText($dst, $out, $enc) }
    $count = (($out -split "`r`n|`n").Count - 1)
    Write-Host ("[ok] собрано: {0} ({1} строк, {2})" -f $t.Path, $count, $state)
}

exit 0
