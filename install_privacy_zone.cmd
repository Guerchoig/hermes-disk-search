@echo off
rem ============================================================
rem  hermes-disk-search - wrapper for install_privacy_zone.ps1
rem
rem  Prepares the anonymous zone of the AI agent: agent.enabled /
rem  agent.root in config.yaml, the anonymization venv + models,
rem  the project registry, the mirror pass and (with -ResetIndex)
rem  the index. Pass arguments through, e.g.:
rem     install_privacy_zone.cmd -ProjectPath "D:\Projects\ERP"
rem     install_privacy_zone.cmd -DryRun -SkipProject
rem
rem  NOTE: keep this file ASCII-only (cmd.exe parses batch files in
rem  the legacy OEM codepage).
rem ============================================================
cd /d "%~dp0"

echo Removing "downloaded from internet" block flags (Unblock-File)...
powershell -NoProfile -Command "Get-ChildItem -Recurse -File | Unblock-File" >nul 2>&1

powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0install_privacy_zone.ps1" %*
if errorlevel 1 goto :error
goto :eof

:error
echo.
echo [ERROR] The privacy zone was not prepared. Common causes:
echo.
echo  1. No config.yaml: run setup.cmd first.
echo  2. bin\hds.exe missing (not a release archive and no cargo build).
echo  3. -ProjectPath must point to an existing folder OUTSIDE the zone.
echo  4. Execution policy enforced by Group Policy (AllSigned): ask IT.
echo.
pause
exit /b 1
