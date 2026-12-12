@echo off
chcp 65001 >nul
REM ============================================================
REM  AutoCAD 图纸批量打印工具 - PyInstaller 打包脚本
REM  说明：
REM    - 打包必须使用「带 tkinter 的完整 Python」（本机为 Python 3.14，
REM      位于 %LOCALAPPDATA%\Programs\Python\Python314）。
REM    - 模块名是 PyInstaller（大写 P），需用 -m PyInstaller 调用。
REM  产物：dist\CadBatchPrint.exe（单文件，免 Python 环境）
REM ============================================================
cd /d "%~dp0"

REM 定位带 tkinter 的 Python（优先 3.14，其次 py 启动器）
set "PY="
if exist "%LOCALAPPDATA%\Programs\Python\Python314\python.exe" (
    set "PY=%LOCALAPPDATA%\Programs\Python\Python314\python.exe"
    goto :found
)
for /f "delims=" %%i in ('py -c "import sys;print(sys.executable)" 2^>nul') do set "PY=%%i"
if defined PY goto :found

echo.
echo [错误] 未找到带 tkinter 的 Python，请安装 Python 3.x 完整版。
echo.
pause
exit /b 1

:found
echo 使用 Python: %PY%
echo.

REM 确认该 Python 已装 pyinstaller
"%PY%" -m PyInstaller --version >nul 2>&1
if errorlevel 1 (
    echo 首次使用，正在安装 PyInstaller ...
    "%PY%" -m pip install pyinstaller
    if errorlevel 1 (
        echo.
        echo [错误] PyInstaller 安装失败，请检查网络或手动执行：
        echo     "%PY%" -m pip install pyinstaller
        echo.
        pause
        exit /b 1
    )
)

echo 开始打包 ...
"%PY%" -m PyInstaller --noconfirm --clean --onefile --windowed --name CadBatchPrint cad_batch_print.py

if errorlevel 1 (
    echo.
    echo 打包失败，请检查上方报错信息。
) else (
    echo.
    echo 打包完成，产物在 dist\CadBatchPrint.exe
)
echo.
pause
