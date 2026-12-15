@echo off
setlocal
cd /d "%~dp0"
if not defined CARGO_TARGET_DIR set "CARGO_TARGET_DIR=%CD%\target"
if not exist dist mkdir dist
where.exe cargo >nul 2>&1 || goto norust
cargo test --locked --offline --manifest-path core\Cargo.toml || goto fail
cargo build --locked --offline --release --manifest-path core\Cargo.toml || goto fail
copy /y "%CARGO_TARGET_DIR%\release\cad-print-cli.exe" "dist\cad-print-cli.exe" >nul || goto fail
"dist\cad-print-cli.exe" --selftest || goto fail
if /i "%~1"=="core" goto ok
if not defined GPUI_FXC_PATH for /f "delims=" %%F in ('where.exe fxc.exe 2^>nul') do set "GPUI_FXC_PATH=%%F"
if not defined GPUI_FXC_PATH for /d %%D in ("%ProgramFiles(x86)%\Windows Kits\10\bin\10.*") do if exist "%%~fD\x64\fxc.exe" set "GPUI_FXC_PATH=%%~fD\x64\fxc.exe"
if not exist "%GPUI_FXC_PATH%" goto nosdk
echo Using "%GPUI_FXC_PATH%"
call :dependencies || goto fail
cargo build --frozen --release || goto fail
copy /y "%CARGO_TARGET_DIR%\release\cad-batch-print.exe" "dist\CadBatchPrint.exe" >nul || goto fail
start "" /wait "dist\CadBatchPrint.exe" --selftest
if errorlevel 1 goto fail
:ok
echo Build succeeded. See the dist folder.
if "%~1"=="" pause
exit /b 0
:norust
echo Install Rust stable x64 MSVC and Visual Studio C++ Build Tools.
goto fail
:nosdk
echo Install Windows SDK or set GPUI_FXC_PATH to the full path of fxc.exe.
:fail
echo Build failed. See the error above.
if "%~1"=="" pause
exit /b 1

:dependencies
setlocal
set "CBP_TARGET=x86_64-pc-windows-msvc"
if not exist Cargo.lock goto online
cargo fetch --frozen --target %CBP_TARGET% >nul 2>&1
if not errorlevel 1 exit /b 0
:online
echo Downloading dependencies with the current Cargo settings...
if not defined CARGO_NET_RETRY set "CARGO_NET_RETRY=1"
cargo fetch --target %CBP_TARGET%
if not errorlevel 1 exit /b 0
if defined GITHUB_ACTIONS exit /b 1
set "CARGO_HTTP_MULTIPLEXING=false"
set "CARGO_HTTP_PROXY=http://127.0.0.1:7890"
echo Retrying with %CARGO_HTTP_PROXY% ...
cargo fetch --target %CBP_TARGET%
if not errorlevel 1 exit /b 0
set "CARGO_HTTP_PROXY=socks5h://127.0.0.1:7890"
echo Retrying with %CARGO_HTTP_PROXY% ...
cargo fetch --target %CBP_TARGET%
if not errorlevel 1 exit /b 0
echo Could not download GPUI dependencies. Check the Cargo error above.
echo If you use a local proxy, check that it is reachable on 127.0.0.1:7890.
exit /b 1
