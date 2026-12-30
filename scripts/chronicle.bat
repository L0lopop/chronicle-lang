@echo off
if not exist "%~dp0..\dist\chronicle.exe" (
    echo Run scripts\build.bat first
    exit /b 1
)
"%~dp0..\dist\chronicle.exe" %*
exit /b %ERRORLEVEL%
