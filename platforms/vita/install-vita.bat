@echo off
rem Puts XI on Vita on a PS Vita memory card: double-click this file, or run
rem it from a terminal with install-vita.ps1's options (-Card, -Game, -Server).
rem The steps are in docs\platforms\vita.md (README.md in a release folder).
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0install-vita.ps1" %*
set STATUS=%ERRORLEVEL%
rem a double-click's window stays open to read
if "%~1"=="" (echo. & pause)
exit /b %STATUS%
