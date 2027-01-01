@echo off
cd /d "%~dp0"
where cargo >nul 2>nul || (echo Rust is not installed. Get it from https://rustup.rs and run this again. & pause & exit /b 1)
cargo build --release || (echo Build failed. & pause & exit /b 1)
copy /y target\release\frostshelf.exe frostshelf.exe >nul
copy /y target\release\frostshelf_tap.dll frostshelf_tap.dll >nul || echo Could not replace frostshelf_tap.dll. Restart Explorer and run this again.
echo Done: %~dp0frostshelf.exe
pause
