# -*- coding: utf-8 -*-
"""
AutoCAD 图纸批量打印工具（A4 / Extents / Fit / accoreconsole 无界面核心）

功能说明
--------
- 平台：Windows + AutoCAD 2022+（理论上兼容 2016+，取决于 -PLOT 提示序列）
- 只打 A4；打印范围 = Extents；铺满 = Fit
- 输出：直接发送到物理打印机（提交到 Windows 打印队列即视为完成，不等出纸）
- 图纸：单图单文件，用户选择一个文件夹，打印其中所有 .dwg（不递归子目录）
- 形态：Tkinter 图形界面，每次运行前选打印机
- 引擎：优先 accoreconsole.exe（无界面核心，逐图单进程，不弹窗、启动快、无
  多文档切换问题）；找不到时自动回退 acad.exe（完整版，同样逐图单进程兜底）。
  每张 .dwg 起一个独立进程，跑完退出再下一张，天然规避多文档切换失控 bug。
- 异常：单张打开/打印失败自动跳过并记录日志，不中断整批

依赖：仅 Python 标准库（tkinter / ctypes / winreg / subprocess / queue / ...）
作者：程不宕（后端服务工程师）
"""

import os
import sys
import glob
import time
import queue
import threading
import itertools
import subprocess
import tempfile
import csv
import logging
import ctypes
from ctypes import wintypes
import winreg

import tkinter as tk
from tkinter import ttk, filedialog, messagebox, scrolledtext


# ---------------------------------------------------------------------------
# 常量
# ---------------------------------------------------------------------------
PRINTER_ENUM_LOCAL = 2          # EnumPrinters：本地打印机
PRINTER_ENUM_CONNECTIONS = 4    # EnumPrinters：网络连接打印机
DC_PAPERNAMES = 16              # DeviceCapabilities：纸张名列表（本地化名）
DC_PAPERSIZE = 3                # DeviceCapabilities：纸张尺寸列表（0.1mm 单位）

# A4 = 210mm x 297mm
A4_W_TENTH_MM = 2100            # 0.1mm 单位，用于 DC_PAPERSIZE
A4_H_TENTH_MM = 2970
A4_W_THOUSANDTH_MM = 210000     # 0.001mm 单位，用于 EnumForms 的表单尺寸
A4_H_THOUSANDTH_MM = 297000

STATUS_OK = "OK"
STATUS_FAIL = "FAIL"
STATUS_TIMEOUT = "TIMEOUT"
STATUS_CANCELLED = "CANCELLED"

# 出图引擎
ENGINE_ACCORECONSOLE = "accoreconsole"   # 无界面核心（优先，逐图单进程）
ENGINE_ACAD = "acad"                      # 完整版（兜底，逐图单进程）

# accoreconsole 退出脚本与完整版 acad 退出脚本的应答差异：
#   accoreconsole 用 _y（放弃修改退出），完整版 acad 用 _n（不保存退出）。
#   参考 GitHub hwdemtv/batchplot-plugin：accoreconsole 下 _.quit _y。
QUIT_ANSWER = {
    ENGINE_ACCORECONSOLE: "_y",
    ENGINE_ACAD: "_n",
}

# 纸张方向 -> (-PLOT 命令用词, ActiveX PlotRotation 取值)
# "自动"：根据图纸 Extents 实际宽高比动态判断，宽>高→横向，否则纵向。
ORIENT_MAP = {
    "自动": ("Landscape", -1),  # -1 表示由脚本内 LISP 根据图纸宽高比动态决定
    "横向": ("Landscape", 1),   # ac90degrees
    "纵向": ("Portrait", 0),    # ac0degrees
}

# 日志 / 结果存放目录
APP_DATA = os.path.join(os.environ.get("APPDATA", os.path.expanduser("~")), "CadBatchPrint")
LOG_DIR = os.path.join(APP_DATA, "logs")
RESULT_DIR = os.path.join(APP_DATA, "results")


# ---------------------------------------------------------------------------
# Win32 结构体与 winspool / kernel32 函数绑定
# ---------------------------------------------------------------------------
class PRINTER_INFO_2(ctypes.Structure):
    """EnumPrinters(Level=2) 返回的打印机信息结构（含端口名）。"""
    _fields_ = [
        ("pServerName", wintypes.LPWSTR),
        ("pPrinterName", wintypes.LPWSTR),
        ("pShareName", wintypes.LPWSTR),
        ("pPortName", wintypes.LPWSTR),
        ("pDriverName", wintypes.LPWSTR),
        ("pComment", wintypes.LPWSTR),
        ("pLocation", wintypes.LPWSTR),
        ("pDevMode", ctypes.c_void_p),
        ("pSepFile", wintypes.LPWSTR),
        ("pPrintProcessor", wintypes.LPWSTR),
        ("pDatatype", wintypes.LPWSTR),
        ("pParameters", wintypes.LPWSTR),
        ("pSecurityDescriptor", ctypes.c_void_p),
        ("Attributes", wintypes.DWORD),
        ("Priority", wintypes.DWORD),
        ("DefaultPriority", wintypes.DWORD),
        ("StartTime", wintypes.DWORD),
        ("UntilTime", wintypes.DWORD),
        ("Status", wintypes.DWORD),
        ("cJobs", wintypes.DWORD),
        ("AveragePPM", wintypes.DWORD),
    ]


class SIZEL(ctypes.Structure):
    _fields_ = [("cx", wintypes.LONG), ("cy", wintypes.LONG)]


class FORM_INFO_1(ctypes.Structure):
    """EnumForms(Level=1) 返回的表单信息（表单名 = 规范介质名）。"""
    _fields_ = [
        ("Flags", wintypes.DWORD),
        ("pName", wintypes.LPWSTR),
        ("Size", SIZEL),
        ("ImageableArea", SIZEL),
    ]


# 注意：winspool 必须以完整文件名 winspool.drv 加载（ctypes.windll.winspool
# 会去找不存在的 winspool.dll，在多数系统上会加载失败）。
_spool = ctypes.WinDLL("winspool.drv")
_kernel32 = ctypes.windll.kernel32

_spool.EnumPrintersW.argtypes = [
    wintypes.DWORD,                                   # Flags
    wintypes.LPWSTR,                                  # Name
    wintypes.DWORD,                                   # Level
    ctypes.c_void_p,                                  # pPrinterEnum
    wintypes.DWORD,                                   # cbBuf
    ctypes.POINTER(wintypes.DWORD),                   # pcbNeeded
    ctypes.POINTER(wintypes.DWORD),                   # pcReturned
]
_spool.EnumPrintersW.restype = wintypes.BOOL

_spool.DeviceCapabilitiesW.argtypes = [
    wintypes.LPCWSTR,                                 # pDevice（打印机名或端口名）
    wintypes.LPCWSTR,                                 # pPort
    wintypes.WORD,                                    # fwCapability
    ctypes.c_void_p,                                  # pOutput
    ctypes.c_void_p,                                  # pDevMode
]
_spool.DeviceCapabilitiesW.restype = ctypes.c_int

_spool.OpenPrinterW.argtypes = [
    wintypes.LPWSTR,                                  # pPrinterName
    ctypes.POINTER(wintypes.HANDLE),                  # phPrinter
    ctypes.c_void_p,                                  # pDefault
]
_spool.OpenPrinterW.restype = wintypes.BOOL

_spool.EnumFormsW.argtypes = [
    wintypes.HANDLE,                                  # hPrinter
    wintypes.DWORD,                                   # Level
    ctypes.c_void_p,                                  # pForm
    wintypes.DWORD,                                   # cbBuf
    ctypes.POINTER(wintypes.DWORD),                   # pcbNeeded
    ctypes.POINTER(wintypes.DWORD),                   # pcReturned
]
_spool.EnumFormsW.restype = wintypes.BOOL

_spool.ClosePrinter.argtypes = [wintypes.HANDLE]
_spool.ClosePrinter.restype = wintypes.BOOL

_kernel32.GetShortPathNameW.argtypes = [
    wintypes.LPCWSTR,                                 # lpszLongPath
    wintypes.LPWSTR,                                  # lpszShortPath
    wintypes.DWORD,                                   # cchBuffer
]
_kernel32.GetShortPathNameW.restype = wintypes.DWORD


# ---------------------------------------------------------------------------
# 打印机枚举与 A4 纸张匹配
# ---------------------------------------------------------------------------
def enum_printers():
    """枚举本地 + 网络打印机，返回 [(打印机名, 端口名), ...]。"""
    flags = PRINTER_ENUM_LOCAL | PRINTER_ENUM_CONNECTIONS
    needed = wintypes.DWORD(0)
    returned = wintypes.DWORD(0)
    _spool.EnumPrintersW(flags, None, 2, None, 0, ctypes.byref(needed), ctypes.byref(returned))
    if needed.value == 0:
        return []
    buf = ctypes.create_string_buffer(needed.value)
    if not _spool.EnumPrintersW(flags, None, 2, ctypes.cast(buf, ctypes.c_void_p),
                                needed.value, ctypes.byref(needed), ctypes.byref(returned)):
        return []
    printers = []
    size = ctypes.sizeof(PRINTER_INFO_2)
    base = ctypes.addressof(buf)
    for i in range(returned.value):
        info = PRINTER_INFO_2.from_address(base + i * size)
        name = info.pPrinterName or ""
        port = info.pPortName or ""
        printers.append((name, port))
    return printers


def _find_a4_one(device, port):
    """对给定 (device, port) 组合尝试匹配 A4 纸张本地化名，返回纸张名或 None。"""
    try:
        count = _spool.DeviceCapabilitiesW(device, port, DC_PAPERNAMES, None, None)
        if count <= 0:
            return None
        names_buf = ctypes.create_unicode_buffer(64 * count)
        sizes_buf = (wintypes.POINT * count)()
        n1 = _spool.DeviceCapabilitiesW(device, port, DC_PAPERNAMES,
                                        ctypes.cast(names_buf, ctypes.c_void_p), None)
        n2 = _spool.DeviceCapabilitiesW(device, port, DC_PAPERSIZE,
                                        ctypes.cast(sizes_buf, ctypes.c_void_p), None)
        n = min(n1 if n1 > 0 else count, n2 if n2 > 0 else count, count)
        # 逐条读取 64 宽字符的纸张名（wstring_at 读到空字符为止）
        names = []
        for i in range(n):
            try:
                name = ctypes.wstring_at(
                    ctypes.addressof(names_buf) + i * 64 * ctypes.sizeof(ctypes.c_wchar))
                names.append(name)
            except Exception:
                names.append("")
        sizes = [(sizes_buf[i].x, sizes_buf[i].y) for i in range(n)]
        # 1) 尺寸精确匹配优先（210x297 或 297x210）
        for name, (w, h) in zip(names, sizes):
            if (w, h) in ((A4_W_TENTH_MM, A4_H_TENTH_MM), (A4_H_TENTH_MM, A4_W_TENTH_MM)):
                return name
        # 2) 名称包含 A4
        for name in names:
            if "A4" in name.upper():
                return name
    except Exception:
        return None
    return None


def find_a4_paper(printer_name, port_name):
    """返回 -PLOT 命令可用的 A4 纸张本地化名；失败返回 None。

    DeviceCapabilitiesW 的第一个参数 pDevice 可以是打印机名，某些驱动下也
    接受端口名，因此这里按多种组合逐一尝试，提高匹配成功率。
    """
    combos = []
    if printer_name and port_name:
        combos.append((printer_name, port_name))
    if printer_name:
        combos.append((printer_name, None))
    if port_name:
        combos.append((port_name, None))
    for device, port in combos:
        name = _find_a4_one(device, port)
        if name:
            return name
    return None


def find_canonical_a4(printer_name):
    """通过 EnumForms 按尺寸匹配 A4 的规范介质名（ActiveX 用）；失败返回 None。

    ActiveX 的 CanonicalMediaName 期望的是规范名（如 "A4"），而不是 -PLOT
    使用的本地化名，因此单独枚举一次表单。
    """
    handle = wintypes.HANDLE()
    if not _spool.OpenPrinterW(printer_name, ctypes.byref(handle), None):
        return None
    try:
        needed = wintypes.DWORD(0)
        returned = wintypes.DWORD(0)
        _spool.EnumFormsW(handle, 1, None, 0, ctypes.byref(needed), ctypes.byref(returned))
        if needed.value == 0:
            return None
        buf = ctypes.create_string_buffer(needed.value)
        if not _spool.EnumFormsW(handle, 1, ctypes.cast(buf, ctypes.c_void_p),
                                 needed.value, ctypes.byref(needed), ctypes.byref(returned)):
            return None
        size = ctypes.sizeof(FORM_INFO_1)
        base = ctypes.addressof(buf)
        for i in range(returned.value):
            fi = FORM_INFO_1.from_address(base + i * size)
            w = fi.Size.cx
            h = fi.Size.cy
            if (w, h) in ((A4_W_THOUSANDTH_MM, A4_H_THOUSANDTH_MM),
                          (A4_H_THOUSANDTH_MM, A4_W_THOUSANDTH_MM)):
                return fi.pName
    except Exception:
        return None
    finally:
        _spool.ClosePrinter(handle)
    return None


# ---------------------------------------------------------------------------
# AutoCAD 程序定位
# ---------------------------------------------------------------------------
def find_acad_exe():
    """定位 acad.exe：先读注册表 App Paths，再通配 Autodesk 安装目录。"""
    reg_path = r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\acad.exe"
    for access in (winreg.KEY_READ | winreg.KEY_WOW64_64KEY,
                   winreg.KEY_READ | winreg.KEY_WOW64_32KEY,
                   winreg.KEY_READ):
        try:
            key = winreg.OpenKey(winreg.HKEY_LOCAL_MACHINE, reg_path, 0, access)
            val, _ = winreg.QueryValueEx(key, None)  # 默认值即 exe 完整路径
            winreg.CloseKey(key)
            if val and os.path.isfile(val):
                return val
        except OSError:
            continue
    # 回退：通配 Autodesk 安装目录，取最新版本
    for pattern in (r"C:\Program Files\Autodesk\AutoCAD 20*\acad.exe",
                    r"C:\Program Files (x86)\Autodesk\AutoCAD 20*\acad.exe"):
        matches = sorted(glob.glob(pattern), reverse=True)
        for p in matches:
            if os.path.isfile(p):
                return p
    return None


def find_accoreconsole_exe():
    """定位 accoreconsole.exe（AutoCAD 无界面核心，与 acad.exe 同目录）。

    优先从注册表 App Paths\\acad.exe 拿到 acad.exe 路径，取其同目录下的
    accoreconsole.exe；回退到 Autodesk 安装目录通配（含 x86）。
    精简版 / 个别版本可能没有 accoreconsole，返回 None 表示需回退 acad.exe。
    """
    # 1) 通过 acad.exe 路径反推同目录
    acad = find_acad_exe()
    if acad:
        cand = os.path.join(os.path.dirname(acad), "accoreconsole.exe")
        if os.path.isfile(cand):
            return cand
    # 2) 直接通配 Autodesk 安装目录（含 x86），取最新版本
    for pattern in (r"C:\Program Files\Autodesk\AutoCAD 20*\accoreconsole.exe",
                    r"C:\Program Files (x86)\Autodesk\AutoCAD 20*\accoreconsole.exe"):
        matches = sorted(glob.glob(pattern), reverse=True)
        for p in matches:
            if os.path.isfile(p):
                return p
    return None


def detect_engines():
    """探测可用出图引擎，返回 (accoreconsole_path, acad_path)。

    两个值都可能为 None；调用方优先用 accoreconsole，缺失则回退 acad.exe。
    """
    return find_accoreconsole_exe(), find_acad_exe()


# ---------------------------------------------------------------------------
# 出图脚本生成
# ---------------------------------------------------------------------------
def build_plot_script(printer, paper, orientation, style, sentinel,
                      engine=ENGINE_ACAD):
    """生成 -PLOT 出图脚本（单图单进程）。

    style："."（本色）或 "monochrome.ctb"（黑白）。
    sentinel：已转为正斜杠的 sentinel 文件路径。
    orientation：可为 "Landscape"/"Portrait"，或 "auto" 表示根据图纸 Extents
    宽高比动态决定（宽>高→横向，否则纵向）。
    engine：出图引擎（ENGINE_ACCORECONSOLE / ENGINE_ACAD），决定结尾 quit 应答。

    统一采用 LISP (command "._-plot" ...) 形式调用，以便方向参数能引用变量。
    """
    # 方向：固定值时直接给字符串；自动时用 LISP 表达式按宽高比动态求值。
    if orientation == "auto":
        orient_expr = '(if (> _dx _dy) "Landscape" "Portrait")'
    else:
        orient_expr = '"%s"' % orientation

    # accoreconsole 与 acad.exe 的 quit 应答不同，必须按引擎区分
    quit_ans = QUIT_ANSWER.get(engine, "_n")

    lines = [
        "(vl-load-com)",
        '(setq _sv_filedia (getvar "FILEDIA") _sv_cmddia (getvar "CMDDIA") '
        '_sv_attdia (getvar "ATTDIA") _sv_fontalt (getvar "FONTALT") '
        '_sv_bgplot (getvar "BACKGROUNDPLOT"))',
        "FILEDIA", "0",
        "CMDDIA", "0",
        "ATTDIA", "0",
        "BACKGROUNDPLOT", "0",
        "FONTALT", "simplex.shx",
        "ZOOM", "E",
        '(setq _extmin (getvar "EXTMIN") _extmax (getvar "EXTMAX"))',
        '(setq _dx (- (car _extmax) (car _extmin)))',
        '(setq _dy (- (cadr _extmax) (cadr _extmin)))',
        '(command "._-plot" "_y" "Model"'
        ' "%s" "%s" "_Millimeters" %s "_No" "_Extents" "_Fit" "_Center"'
        ' "_Yes" "%s" "_Yes" "_As" "_No" "_No" "_Yes")'
        % (printer, paper, orient_expr, style),
        '(setq f (open "%s" "w"))' % sentinel,
        '(write-line "OK" f)',
        "(close f)",
        '(setvar "FILEDIA" _sv_filedia)',
        '(setvar "CMDDIA" _sv_cmddia)',
        '(setvar "ATTDIA" _sv_attdia)',
        '(setvar "FONTALT" _sv_fontalt)',
        '(setvar "BACKGROUNDPLOT" _sv_bgplot)',
        '(command "._quit" "%s")' % quit_ans,
    ]
    return "\n".join(lines) + "\n"


def build_activex_script(printer, paper, rotation, style, sentinel,
                         engine=ENGINE_ACAD):
    """生成备选的 ActiveX 出图脚本（-PLOT 路径失败时自动切换，单图单进程）。

    paper：规范介质名（CanonicalMediaName 期望规范名）。
    rotation：1=横向(ac90degrees)，0=纵向(ac0degrees)，-1=自动（按图纸宽高比）。
    style：""（本色，无样式表）或 "monochrome.ctb"（黑白）。
    engine：出图引擎（ENGINE_ACCORECONSOLE / ENGINE_ACAD），决定结尾 quit 应答。
    """
    # 自动方向：rotation=-1 时，用 LISP 按 Extents 宽高比动态求值。
    if rotation == -1:
        rot_expr = '(if (> _dx _dy) 1 0)'
        pre_lines = [
            '(setq _extmin (getvar "EXTMIN") _extmax (getvar "EXTMAX"))',
            '(setq _dx (- (car _extmax) (car _extmin)))',
            '(setq _dy (- (cadr _extmax) (cadr _extmin)))',
        ]
    else:
        rot_expr = "%d" % rotation
        pre_lines = []

    # accoreconsole 与 acad.exe 的 quit 应答不同，必须按引擎区分
    quit_ans = QUIT_ANSWER.get(engine, "_n")

    lines = [
        "(vl-load-com)",
        '(setq _sv_bgplot (getvar "BACKGROUNDPLOT"))',
        "(setq acad (vlax-get-acad-object))",
        "(setq doc (vla-get-ActiveDocument acad))",
        '(setq lay (vla-item (vla-get-Layouts doc) "Model"))',
        "(vla-put-ActiveLayout doc lay)",
        '(setvar "BACKGROUNDPLOT" 0)',
    ] + pre_lines + [
        '(vla-put-ConfigName lay "%s")' % printer,
        '(vla-put-CanonicalMediaName lay "%s")' % paper,
        "(vla-put-PaperUnits lay 1)",        # acMillimeters
        "(vla-put-PlotRotation lay %s)" % rot_expr,
        "(vla-put-PlotType lay 1)",          # acExtents
        "(vla-put-StandardScale lay 0)",     # acScaleToFit
        "(vla-put-CenterPlot lay :vlax-true)",
        "(vla-put-PlotWithPlotStyles lay :vlax-true)",
        "(vla-put-PlotWithLineweights lay :vlax-true)",
        '(vla-put-StyleSheet lay "%s")' % style,
        "(vla-RefreshPlotDeviceInfo lay)",
        "(setq plot (vla-get-Plot doc))",
        "(setq result (vl-catch-all-apply 'vla-PlotToDevice (list plot \"\")))",
        '(setq f (open "%s" "w"))' % sentinel,
        '(if (vl-catch-all-error-p result) (write-line "FAIL" f) (write-line "OK" f))',
        "(close f)",
        '(setvar "BACKGROUNDPLOT" _sv_bgplot)',
        '(command "._quit" "%s")' % quit_ans,
    ]
    return "\n".join(lines) + "\n"


# 注：原「单次启动、脚本内多文档顺序打印」的 build_batch_script() 已移除。
# accoreconsole 与 acad.exe 现在统一走「逐图单进程」的 plot_one() / plot_many()
# 路径，从根本上规避 vla-put-activedocument 多文档切换失控的 bug。


# ---------------------------------------------------------------------------
# 通用工具函数
# ---------------------------------------------------------------------------
def write_scr(text, path):
    """以 mbcs（系统 ANSI 代码页，中文 Windows 为 GBK）写 .scr 脚本。"""
    with open(path, "w", encoding="mbcs") as f:
        f.write(text)


def get_short_path(long_path):
    """取 8.3 短路径，避免命令行参数含空格时 AutoCAD /b 解析出错。"""
    try:
        buf = ctypes.create_unicode_buffer(1024)
        n = _kernel32.GetShortPathNameW(long_path, buf, 1024)
        if 0 < n < 1024:
            return buf.value
    except Exception:
        pass
    return long_path


def kill_tree(pid):
    """强制结束进程及其子进程树。"""
    try:
        subprocess.run(["taskkill", "/T", "/F", "/PID", str(pid)],
                       stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                       creationflags=subprocess.CREATE_NO_WINDOW)
    except Exception:
        pass


def _safe_remove(path):
    try:
        if path and os.path.exists(path):
            os.remove(path)
    except OSError:
        pass


def read_text(path):
    try:
        with open(path, "r", encoding="utf-8", errors="ignore") as f:
            return f.read().strip()
    except OSError:
        return ""


def list_dwg_files(folder):
    """列出文件夹下所有 .dwg（不递归子目录，按名称排序）。"""
    try:
        names = sorted(os.listdir(folder))
    except OSError:
        return []
    return [os.path.join(folder, n) for n in names
            if n.lower().endswith(".dwg") and os.path.isfile(os.path.join(folder, n))]


def write_results_csv(results):
    """把打印结果写成 CSV（utf-8-sig，便于 Excel 直接打开）。"""
    os.makedirs(RESULT_DIR, exist_ok=True)
    ts = time.strftime("%Y%m%d_%H%M%S")
    path = os.path.join(RESULT_DIR, "result_%s.csv" % ts)
    with open(path, "w", newline="", encoding="utf-8-sig") as f:
        w = csv.writer(f)
        w.writerow(["文件名", "状态", "耗时(秒)", "原因"])
        for r in results:
            w.writerow(r)
    return path


# ---------------------------------------------------------------------------
# 单张图纸出图
# ---------------------------------------------------------------------------
_counter = itertools.count(1)


def plot_one(engine, engine_exe, dwg_path, printer_name, paper_name, canonical_paper,
             orientation, rotation, monochrome, use_activex=False,
             timeout=120, cancel_event=None, log=None):
    """启动一个独立进程（accoreconsole / acad.exe）完成单张图纸出图。

    单图单进程，跑完退出；accoreconsole 用 /i 打开图纸、/s 跑脚本，
    acad.exe 用「图纸路径 + /b 脚本」。逐图单进程天然规避多文档切换 bug。

    返回 (status, elapsed, reason)。
    状态判定：
      - returncode != 0                       -> FAIL（进程异常退出）
      - returncode == 0 且 sentinel == "OK"   -> OK
      - returncode == 0 且 sentinel == "FAIL" -> FAIL（ActiveX 调用失败）
      - returncode == 0 且 sentinel 缺失      -> FAIL（疑似设备/纸张名错误或脚本失步）
      - 超时 / 用户取消                        -> TIMEOUT / CANCELLED
    """
    n = next(_counter)
    # 脚本必须写到一个「无空格、纯 ASCII」的固定目录，并直接用完整路径传给 /s 或 /b。
    # 若用 8.3 短路径（如 CADBAT~1.SCR），AutoCAD 会在其后再补一次 .scr 扩展名，
    # 导致找不到文件（报 CADBAT~1.SCR.scr）。这里优先用 C:\Windows\Temp。
    scr_dir = os.path.join(os.environ.get("SystemRoot", r"C:\Windows"), "Temp")
    if not os.path.isdir(scr_dir):
        scr_dir = tempfile.gettempdir()
    sentinel = os.path.join(scr_dir, "cadbatch_plot_%d_%d.ok" % (os.getpid(), n))
    sentinel_lisp = sentinel.replace("\\", "/")   # Lisp 字符串用正斜杠
    mode = "activex" if use_activex else "plot"
    scr_path = os.path.join(scr_dir, "cadbatch_%s_%d_%d.scr" % (mode, os.getpid(), n))

    _safe_remove(sentinel)

    style = "monochrome.ctb" if monochrome else "."
    activex_style = "monochrome.ctb" if monochrome else ""
    # 自动方向：rotation == -1，脚本内根据图纸宽高比动态决定横竖。
    # 统一归一化为 "auto" 传给脚本构建函数。
    auto_orient = (rotation == -1)
    if use_activex:
        script = build_activex_script(printer_name, canonical_paper, rotation,
                                      activex_style, sentinel_lisp, engine)
    else:
        script = build_plot_script(printer_name, paper_name,
                                   "auto" if auto_orient else orientation,
                                   style, sentinel_lisp, engine)

    try:
        write_scr(script, scr_path)
    except OSError as e:
        return STATUS_FAIL, 0.0, "写脚本文件失败：%s" % e

    dwg_short = get_short_path(dwg_path)
    # 脚本路径直接传完整路径（脚本目录已保证无空格/纯 ASCII），
    # 不再转短路径，避免 AutoCAD 二次补 .scr 扩展名导致找不到文件。
    scr_arg = scr_path
    engine_basename = os.path.basename(engine_exe)
    if engine == ENGINE_ACCORECONSOLE:
        # accoreconsole 标准用法：/i 打开图纸、/s 跑脚本（单图单进程）
        cmd = [engine_exe, "/i", dwg_short, "/s", scr_arg]
    else:
        # 完整版 acad.exe：图纸路径 + /b 脚本
        cmd = [engine_exe, dwg_short, "/b", scr_arg]
    if log:
        log("    执行：%s" % " ".join(cmd))

    start = time.time()
    try:
        proc = subprocess.Popen(
            cmd,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.DEVNULL,
            creationflags=subprocess.CREATE_NO_WINDOW,
        )
    except OSError as e:
        _safe_remove(scr_path)
        return STATUS_FAIL, 0.0, "启动 %s 失败：%s" % (engine_basename, e)

    deadline = start + timeout
    rc = None
    try:
        while True:
            if cancel_event is not None and cancel_event.is_set():
                kill_tree(proc.pid)
                _safe_remove(scr_path)
                _safe_remove(sentinel)
                return STATUS_CANCELLED, time.time() - start, "用户取消"
            rc = proc.poll()
            if rc is not None:
                break
            if time.time() > deadline:
                kill_tree(proc.pid)
                _safe_remove(scr_path)
                _safe_remove(sentinel)
                return STATUS_TIMEOUT, time.time() - start, "超时（>%ds），已强制结束进程树" % timeout
            time.sleep(0.2)
    except Exception as e:
        kill_tree(proc.pid)
        _safe_remove(scr_path)
        _safe_remove(sentinel)
        return STATUS_FAIL, time.time() - start, "进程监控异常：%s" % e

    elapsed = time.time() - start
    status = STATUS_FAIL
    reason = ""
    if rc != 0:
        reason = "%s 返回码 %d" % (engine_basename, rc)
    else:
        content = read_text(sentinel)
        if content == "OK":
            status = STATUS_OK
        elif content == "FAIL":
            reason = "ActiveX 打印调用返回错误"
        else:
            reason = "sentinel 未生成，疑似设备/纸张名错误或脚本失步"

    _safe_remove(scr_path)
    _safe_remove(sentinel)
    return status, elapsed, reason


# ---------------------------------------------------------------------------
# 逐图单进程批量出图（accoreconsole / acad.exe 通用）
# ---------------------------------------------------------------------------
def plot_many(engine, engine_exe, dwg_files, printer_name, paper_name,
              canonical_paper, orientation, rotation, monochrome,
              use_activex=False, per_dwg_timeout=120, cancel_event=None,
              log=None, progress_cb=None):
    """逐图单进程出图：每个 .dwg 起一个独立进程，跑完退出再下一个。

    返回 (results, aborted)。
      - results: [(basename, status, elapsed_str, reason), ...]，与 dwg_files 同序
      - aborted : 是否因用户取消而中止

    引擎由 engine / engine_exe 指定（ENGINE_ACCORECONSOLE 或 ENGINE_ACAD）。
    逐图单进程天然规避 vla-put-activedocument 多文档切换 bug。
    """
    total = len(dwg_files)
    if total == 0:
        return [], False

    results = []
    aborted = False
    for i, dwg in enumerate(dwg_files, 1):
        if cancel_event is not None and cancel_event.is_set():
            aborted = True
            break
        name = os.path.basename(dwg)
        status, elapsed, reason = plot_one(
            engine, engine_exe, dwg, printer_name, paper_name, canonical_paper,
            orientation, rotation, monochrome, use_activex=use_activex,
            timeout=per_dwg_timeout, cancel_event=cancel_event, log=log)
        if progress_cb is not None:
            progress_cb(i, total, name)
        results.append((name, status, "%.1f" % elapsed, reason))
        if log is not None:
            if status == STATUS_OK:
                log("    [%d/%d] %s -> 成功（%.1fs）" % (i, total, name, elapsed))
            else:
                log("    [%d/%d] %s -> %s：%s（%.1fs）" %
                    (i, total, name, status, reason, elapsed))
        if status == STATUS_CANCELLED:
            aborted = True
            break

    # 取消中断时，未处理到的图纸统一记为 CANCELLED
    for dwg in dwg_files[len(results):]:
        results.append((os.path.basename(dwg), STATUS_CANCELLED, "0.0", "用户取消"))
    return results, aborted


# ---------------------------------------------------------------------------
# 批量打印后台线程
# ---------------------------------------------------------------------------
class BatchRunner(threading.Thread):
    """后台批量打印线程：逐图单进程出图，失败跳过不中断整批。"""

    def __init__(self, queue_, log, engine, engine_exe, printer_name, paper_name,
                 canonical_paper, orientation, rotation, monochrome,
                 use_activex, dwg_files, timeout=120):
        super().__init__(daemon=True)
        self.queue = queue_
        self.log = log
        self.engine = engine
        self.engine_exe = engine_exe
        self.printer_name = printer_name
        self.paper_name = paper_name
        self.canonical_paper = canonical_paper
        self.orientation = orientation
        self.rotation = rotation
        self.monochrome = monochrome
        self.use_activex = use_activex
        self.dwg_files = dwg_files
        self.timeout = timeout
        self.cancel_event = threading.Event()

    def cancel(self):
        self.cancel_event.set()

    def _on_progress(self, idx, total, name):
        self.queue.put(("progress", idx, total, name))

    def run(self):
        total = len(self.dwg_files)
        mode = "ActiveX" if self.use_activex else "-PLOT"
        orient_label = "自动" if self.rotation == -1 else self.orientation
        engine_label = os.path.basename(self.engine_exe) or self.engine
        self.log("=== 批量打印开始，共 %d 个文件（引擎：%s，逐图单进程）===" %
                 (total, engine_label))
        self.log("打印机：%s | A4 纸张：%s | 方向：%s | %s | 出图路径：%s" %
                 (self.printer_name, self.paper_name, orient_label,
                  "黑白" if self.monochrome else "彩色", mode))

        results, aborted = plot_many(
            engine=self.engine,
            engine_exe=self.engine_exe,
            dwg_files=self.dwg_files,
            printer_name=self.printer_name,
            paper_name=self.paper_name,
            canonical_paper=self.canonical_paper,
            orientation=self.orientation,
            rotation=self.rotation,
            monochrome=self.monochrome,
            use_activex=self.use_activex,
            per_dwg_timeout=self.timeout,
            cancel_event=self.cancel_event,
            log=self.log,
            progress_cb=self._on_progress,
        )

        result_csv = write_results_csv(results)
        ok = sum(1 for r in results if r[1] == STATUS_OK)
        fail = len(results) - ok
        self.log("=== 批量打印结束：成功 %d，失败/超时 %d，共 %d ===" % (ok, fail, len(results)))
        self.log("结果文件：%s" % result_csv)
        self.queue.put(("done", {
            "results": results,
            "result_csv": result_csv,
            "ok": ok,
            "fail": fail,
            "aborted": aborted,
            "total": total,
        }))


# ---------------------------------------------------------------------------
# 图形界面
# ---------------------------------------------------------------------------
class App:
    def __init__(self, root):
        self.root = root
        self.queue = queue.Queue()
        self.runner = None
        self.printers = []          # [(name, port), ...]
        self.locale_paper = None    # -PLOT 用的 A4 本地化名
        self.canonical_paper = None # ActiveX 用的 A4 规范名
        self.log_path = None
        self.last_result_csv = None
        self.use_activex = False    # 测试打印失败后切换为 ActiveX 路径
        self.logger = None

        self._build_ui()
        self._setup_logging()

        accore, acad = detect_engines()
        self.accore_var.set(accore or "")
        self.acad_var.set(acad or "")
        if accore:
            self.log("自动检测到 accoreconsole.exe（无界面核心）：%s" % accore)
        else:
            self.log("未检测到 accoreconsole.exe（部分精简版可能不带），将回退 acad.exe")
        if acad:
            self.log("自动检测到 acad.exe（完整版兜底）：%s" % acad)
        else:
            self.log("未检测到 acad.exe，请通过“浏览”手动指定")

        self._refresh_printers()
        self.root.after(100, self._poll_queue)
        # 延迟到主循环启动、窗口映射完成后再注册拖放目标，
        # 确保 root.winfo_id() 返回有效且稳定的窗口句柄。
        self.root.after(300, self._enable_drag_drop)

    # ---- 拖放支持（把文件夹或 .dwg 文件拖进窗口自动填入）----
    def _enable_drag_drop(self):
        """注册窗口为 Windows 拖放目标，支持把文件夹 / .dwg 文件拖进来。

        直接对 Tk 顶层窗口（root.winfo_id()）注册 DragAcceptFiles 并子类化
        其 WndProc；非 WM_DROPFILES 消息用 CallWindowProcW 转发回原过程。
        """
        if sys.platform != "win32":
            return
        try:
            hwnd = self.root.winfo_id()
            # 声明 64 位安全的函数原型，避免指针被截断成 32 位 int
            user32 = ctypes.windll.user32
            shell32 = ctypes.windll.shell32
            LRESULT = ctypes.c_ssize_t
            WPARAM = ctypes.c_void_p
            LPARAM = ctypes.c_void_p
            shell32.DragAcceptFiles.argtypes = [ctypes.c_void_p, ctypes.c_bool]
            shell32.DragQueryFileW.argtypes = [ctypes.c_void_p, ctypes.c_uint,
                                               ctypes.c_void_p, ctypes.c_uint]
            shell32.DragQueryFileW.restype = ctypes.c_uint
            shell32.DragFinish.argtypes = [ctypes.c_void_p]
            user32.SetWindowLongPtrW.argtypes = [ctypes.c_void_p, ctypes.c_int,
                                                 ctypes.c_void_p]
            user32.SetWindowLongPtrW.restype = ctypes.c_void_p
            user32.GetWindowLongPtrW.argtypes = [ctypes.c_void_p, ctypes.c_int]
            user32.GetWindowLongPtrW.restype = ctypes.c_void_p
            user32.CallWindowProcW.argtypes = [ctypes.c_void_p, ctypes.c_void_p,
                                               ctypes.c_uint, WPARAM, LPARAM]
            user32.CallWindowProcW.restype = LRESULT

            shell32.DragAcceptFiles(hwnd, True)
            self._dnd_hwnd = hwnd
            self._dnd_old_proc = None

            def _drop_cb(hwnd_, msg_, wparam_, lparam_):
                # WM_DROPFILES = 0x0233
                if msg_ == 0x0233:
                    try:
                        buf = ctypes.create_unicode_buffer(32768)
                        cnt = shell32.DragQueryFileW(
                            wparam_, 0xFFFFFFFF, None, 0)
                        n = shell32.DragQueryFileW(
                            wparam_, 0, buf, len(buf))
                        if n:
                            path = buf.value
                            self.queue.put(("drop", path))
                        else:
                            self.queue.put(("log", "拖放：未取到路径（DragQueryFileW 返回 %d，共 %d 项）" % (n, cnt)))
                        shell32.DragFinish(wparam_)
                    except Exception as e:
                        self.queue.put(("log", "拖放处理异常：%s" % e))
                    return 0
                if self._dnd_old_proc:
                    return user32.CallWindowProcW(
                        self._dnd_old_proc, hwnd_, msg_, wparam_, lparam_)
                return user32.DefWindowProcW(hwnd_, msg_, wparam_, lparam_)

            WNDPROC = ctypes.WINFUNCTYPE(
                LRESULT, ctypes.c_void_p, ctypes.c_uint, WPARAM, LPARAM)
            self._dnd_proc = WNDPROC(_drop_cb)
            GWLP_WNDPROC = -4
            self._dnd_old_proc = user32.GetWindowLongPtrW(hwnd, GWLP_WNDPROC)
            user32.SetWindowLongPtrW(hwnd, GWLP_WNDPROC, self._dnd_proc)
        except Exception as e:
            self._dnd_proc = None
            self._dnd_old_proc = None
            self.log("拖放注册失败（不影响正常使用）：%s" % e)

    def _handle_drop(self, path):
        """处理拖入的路径：文件夹直接填入；.dwg 文件取其所在文件夹填入。"""
        try:
            if os.path.isdir(path):
                target = path
            elif os.path.isfile(path) and path.lower().endswith(".dwg"):
                target = os.path.dirname(path)
            else:
                self.log("已忽略拖入的非文件夹/非 dwg 路径：%s" % path)
                return
            self.folder_var.set(target)
            dwgs = list_dwg_files(target)
            self.log("已通过拖放选择：%s（含 %d 个 .dwg）" % (target, len(dwgs)))
        except Exception as e:
            self.log("处理拖放路径失败：%s" % e)

    # ---- UI 构建 ----
    def _build_ui(self):
        self.root.title("AutoCAD 图纸批量打印工具（A4 / Extents / Fit / accoreconsole）")
        self.root.geometry("840x720")
        pad = {"padx": 6, "pady": 4}
        frm = ttk.Frame(self.root, padding=10)
        frm.pack(fill="both", expand=True)

        ttk.Label(frm, text="图纸文件夹：").grid(row=0, column=0, sticky="e", **pad)
        self.folder_var = tk.StringVar()
        ttk.Entry(frm, textvariable=self.folder_var).grid(row=0, column=1, columnspan=2, sticky="ew", **pad)
        ttk.Button(frm, text="选择…", command=self._pick_folder).grid(row=0, column=3, **pad)

        ttk.Label(frm, text="打印机：").grid(row=1, column=0, sticky="e", **pad)
        self.printer_var = tk.StringVar()
        self.printer_combo = ttk.Combobox(frm, textvariable=self.printer_var, state="readonly", width=48)
        self.printer_combo.grid(row=1, column=1, columnspan=2, sticky="ew", **pad)
        self.printer_combo.bind("<<ComboboxSelected>>", self._on_printer_selected)
        ttk.Button(frm, text="刷新打印机", command=self._refresh_printers).grid(row=1, column=3, **pad)

        ttk.Label(frm, text="纸张方向：").grid(row=2, column=0, sticky="e", **pad)
        self.orient_var = tk.StringVar(value="自动")
        ttk.Combobox(frm, textvariable=self.orient_var, state="readonly",
                     values=["自动", "横向", "纵向"], width=12).grid(row=2, column=1, sticky="w", **pad)
        self.mono_var = tk.BooleanVar(value=True)
        ttk.Checkbutton(frm, text="黑白打印（monochrome.ctb）", variable=self.mono_var)\
            .grid(row=2, column=2, sticky="w", **pad)

        ttk.Label(frm, text="打印引擎：").grid(row=3, column=0, sticky="e", **pad)
        self.engine_var = tk.StringVar(value="自动（accoreconsole 优先）")
        ttk.Combobox(frm, textvariable=self.engine_var, state="readonly", width=24,
                     values=["自动（accoreconsole 优先）", "accoreconsole.exe", "acad.exe"])\
            .grid(row=3, column=1, sticky="w", **pad)

        ttk.Label(frm, text="accoreconsole.exe：").grid(row=4, column=0, sticky="e", **pad)
        self.accore_var = tk.StringVar()
        ttk.Entry(frm, textvariable=self.accore_var).grid(row=4, column=1, columnspan=2, sticky="ew", **pad)
        ttk.Button(frm, text="浏览…", command=self._pick_accore).grid(row=4, column=3, **pad)

        ttk.Label(frm, text="acad.exe（兜底）：").grid(row=5, column=0, sticky="e", **pad)
        self.acad_var = tk.StringVar()
        ttk.Entry(frm, textvariable=self.acad_var).grid(row=5, column=1, columnspan=2, sticky="ew", **pad)
        ttk.Button(frm, text="浏览…", command=self._pick_acad).grid(row=5, column=3, **pad)

        btns = ttk.Frame(frm)
        btns.grid(row=6, column=0, columnspan=4, sticky="w", **pad)
        self.btn_test = ttk.Button(btns, text="测试打印", command=self._test_print)
        self.btn_test.pack(side="left", padx=4)
        self.btn_start = ttk.Button(btns, text="开始打印", command=self._start_batch)
        self.btn_start.pack(side="left", padx=4)
        self.btn_cancel = ttk.Button(btns, text="取消", command=self._cancel, state="disabled")
        self.btn_cancel.pack(side="left", padx=4)
        self.btn_open = ttk.Button(btns, text="打开日志/结果", command=self._open_results)
        self.btn_open.pack(side="left", padx=4)

        self.progress = ttk.Progressbar(frm, mode="determinate")
        self.progress.grid(row=7, column=0, columnspan=4, sticky="ew", **pad)
        self.status_var = tk.StringVar(value="就绪")
        ttk.Label(frm, textvariable=self.status_var).grid(row=8, column=0, columnspan=4, sticky="w", **pad)

        self.log_text = scrolledtext.ScrolledText(frm, height=18, state="disabled", wrap="word")
        self.log_text.grid(row=9, column=0, columnspan=4, sticky="nsew", **pad)

        frm.columnconfigure(1, weight=1)
        frm.columnconfigure(2, weight=1)
        frm.rowconfigure(9, weight=1)

    # ---- 日志 ----
    def _setup_logging(self):
        os.makedirs(LOG_DIR, exist_ok=True)
        ts = time.strftime("%Y%m%d_%H%M%S")
        self.log_path = os.path.join(LOG_DIR, "batch_%s.log" % ts)
        self.logger = logging.getLogger("cadbatch")
        self.logger.setLevel(logging.INFO)
        self.logger.handlers.clear()
        fh = logging.FileHandler(self.log_path, encoding="utf-8")
        fh.setFormatter(logging.Formatter("%(asctime)s [%(levelname)s] %(message)s"))
        self.logger.addHandler(fh)

    def log(self, msg):
        """线程安全：写文件 + 丢进 UI 队列。"""
        if self.logger:
            self.logger.info(msg)
        self.queue.put(("log", msg))

    # ---- UI 事件 ----
    def _pick_folder(self):
        d = filedialog.askdirectory(title="选择包含 .dwg 的文件夹")
        if d:
            self.folder_var.set(d)
            dwgs = list_dwg_files(d)
            self.log("已选择文件夹：%s（含 %d 个 .dwg）" % (d, len(dwgs)))

    def _pick_accore(self):
        f = filedialog.askopenfilename(title="选择 accoreconsole.exe",
                                       filetypes=[("accoreconsole.exe", "accoreconsole.exe"),
                                                  ("所有文件", "*.*")])
        if f:
            self.accore_var.set(f)
            self.log("已指定 accoreconsole.exe：%s" % f)

    def _pick_acad(self):
        f = filedialog.askopenfilename(title="选择 acad.exe",
                                       filetypes=[("acad.exe", "acad.exe"), ("所有文件", "*.*")])
        if f:
            self.acad_var.set(f)
            self.log("已指定 acad.exe（兜底）：%s" % f)

    def _refresh_printers(self):
        self.log("正在枚举打印机（含网络打印机）…")
        try:
            printers = enum_printers()
        except Exception as e:
            self.log("枚举打印机失败：%s" % e)
            printers = []
        seen = set()
        self.printers = []
        for name, port in printers:
            if name and name not in seen:
                seen.add(name)
                self.printers.append((name, port))
        names = [p[0] for p in self.printers]
        self.printer_combo["values"] = names
        if names:
            self.printer_combo.current(0)
            self._on_printer_selected()
        else:
            self.printer_var.set("")
            self.locale_paper = None
            self.canonical_paper = None
            self.log("未找到任何打印机")
        self.log("共找到 %d 台打印机" % len(names))

    def _on_printer_selected(self, event=None):
        name = self.printer_var.get()
        if not name:
            self.locale_paper = None
            self.canonical_paper = None
            return
        port = self._find_port(name)
        self.log("检测打印机 %s 的 A4 纸张…" % name)
        self.locale_paper = find_a4_paper(name, port)
        self.canonical_paper = find_canonical_a4(name) or self.locale_paper
        if self.locale_paper:
            self.log("  A4 纸张名（-PLOT）：%s" % self.locale_paper)
        else:
            self.log("  警告：未匹配到 A4 纸张，该打印机可能不支持 A4，请更换打印机")
        if self.canonical_paper:
            self.log("  A4 规范名（ActiveX）：%s" % self.canonical_paper)

    def _find_port(self, name):
        for n, p in self.printers:
            if n == name:
                return p
        return ""

    def _resolve_engine(self):
        """按 UI 选择解析实际出图引擎，返回 (engine, engine_exe) 或 (None, None)。

        - "自动（accoreconsole 优先）"：优先 accoreconsole，找不到回退 acad.exe
        - "accoreconsole.exe"：仅用 accoreconsole，无效时回退 acad.exe 并日志说明
        - "acad.exe"：仅用 acad.exe
        """
        choice = self.engine_var.get()
        accore = self.accore_var.get().strip()
        acad = self.acad_var.get().strip()
        accore_ok = bool(accore) and os.path.isfile(accore)
        acad_ok = bool(acad) and os.path.isfile(acad)

        if choice == "accoreconsole.exe":
            if accore_ok:
                return ENGINE_ACCORECONSOLE, accore
            self.log("警告：accoreconsole.exe 路径无效，回退到 acad.exe")
            if acad_ok:
                return ENGINE_ACAD, acad
            return None, None
        if choice == "acad.exe":
            if acad_ok:
                return ENGINE_ACAD, acad
            self.log("警告：acad.exe 路径无效")
            return None, None
        # 自动（accoreconsole 优先）
        if accore_ok:
            return ENGINE_ACCORECONSOLE, accore
        if acad_ok:
            self.log("未找到 accoreconsole.exe，自动回退到 acad.exe（完整版）")
            return ENGINE_ACAD, acad
        return None, None

    def _validate_basic(self):
        # 只校验打印机与纸张；引擎校验由调用方 _resolve_engine 完成
        if not self.printer_var.get():
            messagebox.showerror("错误", "请选择打印机")
            return False
        if not self.locale_paper:
            messagebox.showerror("错误", "所选打印机未匹配到 A4 纸张，可能不支持 A4，请更换打印机")
            return False
        return True

    def _set_running(self, running):
        self.btn_start.configure(state="disabled" if running else "normal")
        self.btn_test.configure(state="disabled" if running else "normal")
        self.btn_cancel.configure(state="normal" if running else "disabled")

    def _start_batch(self):
        if self.runner and self.runner.is_alive():
            messagebox.showinfo("提示", "已有打印任务在运行")
            return
        engine, engine_exe = self._resolve_engine()
        if not engine or not engine_exe:
            messagebox.showerror("错误", "未找到可用的出图引擎（accoreconsole.exe / acad.exe），请浏览指定有效路径")
            return
        if not self._validate_basic():
            return
        folder = self.folder_var.get().strip()
        if not folder:
            messagebox.showerror("错误", "请选择图纸文件夹")
            return
        dwgs = list_dwg_files(folder)
        if not dwgs:
            messagebox.showwarning("提示", "所选文件夹中没有 .dwg 文件")
            return
        if not messagebox.askyesno("确认", "将打印 %d 个 .dwg 文件（%s），是否继续？" %
                                   (len(dwgs), "黑白" if self.mono_var.get() else "彩色")):
            return
        self._set_running(True)
        self.progress["value"] = 0
        self.progress["maximum"] = len(dwgs)
        orientation, rotation = ORIENT_MAP[self.orient_var.get()]
        # accoreconsole 比 acad.exe 快，单图超时给短一些
        timeout = 60 if engine == ENGINE_ACCORECONSOLE else 120
        self.runner = BatchRunner(
            queue_=self.queue,
            log=self.log,
            engine=engine,
            engine_exe=engine_exe,
            printer_name=self.printer_var.get(),
            paper_name=self.locale_paper,
            canonical_paper=self.canonical_paper or self.locale_paper,
            orientation=orientation,
            rotation=rotation,
            monochrome=self.mono_var.get(),
            use_activex=self.use_activex,
            dwg_files=dwgs,
            timeout=timeout,
        )
        self.runner.start()

    def _cancel(self):
        if self.runner and self.runner.is_alive():
            self.runner.cancel()
            self.log("已发送取消请求，等待当前图纸结束…")

    def _test_print(self):
        if self.runner and self.runner.is_alive():
            messagebox.showinfo("提示", "已有任务在运行")
            return
        engine, engine_exe = self._resolve_engine()
        if not engine or not engine_exe:
            messagebox.showerror("错误", "未找到可用的出图引擎（accoreconsole.exe / acad.exe），请浏览指定有效路径")
            return
        if not self._validate_basic():
            return
        dwg = self._pick_test_dwg()
        if not dwg:
            return
        self._set_running(True)
        orientation, rotation = ORIENT_MAP[self.orient_var.get()]
        t = threading.Thread(target=self._test_worker,
                             args=(dwg, orientation, rotation, engine, engine_exe), daemon=True)
        t.start()

    def _pick_test_dwg(self):
        folder = self.folder_var.get().strip()
        if folder:
            dwgs = list_dwg_files(folder)
            if dwgs:
                return dwgs[0]
        f = filedialog.askopenfilename(title="选择一张测试图纸",
                                       filetypes=[("AutoCAD 图纸", "*.dwg"), ("所有文件", "*.*")])
        return f or None

    def _test_worker(self, dwg, orientation, rotation, engine, engine_exe):
        printer = self.printer_var.get()
        paper = self.locale_paper
        canonical = self.canonical_paper or self.locale_paper
        mono = self.mono_var.get()
        timeout = 60 if engine == ENGINE_ACCORECONSOLE else 120
        engine_label = os.path.basename(engine_exe)

        self.log("=== 测试打印开始（引擎：%s，-PLOT 路径）：%s ===" %
                 (engine_label, os.path.basename(dwg)))
        status, elapsed, reason = plot_one(
            engine, engine_exe, dwg, printer, paper, canonical, orientation, rotation, mono,
            use_activex=False, timeout=timeout, cancel_event=None, log=self.log)
        if status == STATUS_OK:
            self.log("测试打印成功（-PLOT 路径，%.1fs）" % elapsed)
            self.queue.put(("test_done", True, "测试打印成功（-PLOT 路径）。\n可直接开始批量打印。", False))
            return

        self.log("-PLOT 路径失败：%s，自动切换到 ActiveX 路径重试…" % reason)
        status2, elapsed2, reason2 = plot_one(
            engine, engine_exe, dwg, printer, paper, canonical, orientation, rotation, mono,
            use_activex=True, timeout=timeout, cancel_event=None, log=self.log)
        if status2 == STATUS_OK:
            self.log("ActiveX 路径测试成功（%.1fs），后续批量将使用 ActiveX 路径" % elapsed2)
            self.queue.put(("test_done", True,
                            "测试打印成功（ActiveX 路径）。\n后续批量将自动使用 ActiveX 路径。", True))
        else:
            self.log("ActiveX 路径也失败：%s" % reason2)
            self.queue.put(("test_done", False,
                            "测试打印失败。\n-PLOT 路径：%s\nActiveX 路径：%s\n\n"
                            "请检查打印机/纸张名/权限后重试。" % (reason, reason2), False))

    def _open_results(self):
        target = None
        if self.last_result_csv and os.path.exists(self.last_result_csv):
            target = self.last_result_csv
        elif self.log_path and os.path.exists(self.log_path):
            target = self.log_path
        if not target:
            messagebox.showinfo("提示", "暂无日志/结果文件")
            return
        try:
            os.startfile(target)
        except OSError as e:
            messagebox.showerror("错误", "无法打开 %s：%s" % (target, e))

    # ---- 队列轮询 ----
    def _poll_queue(self):
        try:
            while True:
                self._handle(self.queue.get_nowait())
        except queue.Empty:
            pass
        self.root.after(100, self._poll_queue)

    def _handle(self, msg):
        kind = msg[0]
        if kind == "log":
            self._append_log(msg[1])
        elif kind == "drop":
            self._handle_drop(msg[1])
        elif kind == "progress":
            _, done, total, name = msg
            self.progress["maximum"] = total
            self.progress["value"] = done
            self.status_var.set("正在处理：%s（%d/%d）" % (name, done, total))
        elif kind == "test_done":
            _, ok, info, use_activex = msg
            self._set_running(False)
            if ok:
                self.use_activex = use_activex
            messagebox.showinfo("测试打印", info)
        elif kind == "done":
            payload = msg[1]
            self._set_running(False)
            self.last_result_csv = payload.get("result_csv")
            total = max(payload.get("total", 0), 1)
            self.progress["maximum"] = total
            self.progress["value"] = total
            summary = "打印结束：成功 %d，失败/超时 %d" % (payload.get("ok", 0), payload.get("fail", 0))
            if payload.get("aborted"):
                summary += "（已中止）"
            if payload.get("result_csv"):
                summary += "\n结果文件：%s" % payload["result_csv"]
            self.status_var.set(summary)
            messagebox.showinfo("完成", summary)

    def _append_log(self, text):
        self.log_text.configure(state="normal")
        self.log_text.insert("end", text + "\n")
        self.log_text.see("end")
        self.log_text.configure(state="disabled")


def selftest():
    """本地自测（不真连 AutoCAD）：验证单图脚本结构、引擎 quit 差异与进度行解析。

    用法：python cad_batch_print.py --selftest
    """
    sentinel = "C:/Windows/Temp/cadbatch_selftest.ok"
    ok = True

    print("=" * 72)
    print("自测 1/3：单图 -PLOT 脚本（accoreconsole / acad 引擎差异）")
    print("=" * 72)
    script_acc = build_plot_script("Test Printer", "A4", "auto",
                                   "monochrome.ctb", sentinel, ENGINE_ACCORECONSOLE)
    script_acad = build_plot_script("Test Printer", "A4", "auto",
                                    "monochrome.ctb", sentinel, ENGINE_ACAD)
    print(script_acc)
    checks = [
        ("vl-load-com", "(vl-load-com)" in script_acc),
        ("accoreconsole 含 -PLOT", "._-plot" in script_acc),
        ("accoreconsole quit 用 _y", '(command "._quit" "_y")' in script_acc),
        ("accoreconsole 无 _n quit", '(command "._quit" "_n")' not in script_acc),
        ("acad quit 用 _n", '(command "._quit" "_n")' in script_acad),
        ("acad 无 _y quit", '(command "._quit" "_y")' not in script_acad),
        ("-PLOT 应答序列完整", all(k in script_acc for k in
           ("._-plot", "_Extents", "_Fit", "_Center", "_Millimeters", "_As"))),
        ("自动方向表达式", '(if (> _dx _dy) "Landscape" "Portrait")' in script_acc),
        ("黑白样式表", "monochrome.ctb" in script_acc),
        ("恢复系统变量", '(setvar "FILEDIA" _sv_filedia)' in script_acc),
    ]
    for name, passed in checks:
        print("  [%s] %s" % ("PASS" if passed else "FAIL", name))
        ok = ok and passed

    print("=" * 72)
    print("自测 2/3：单图 ActiveX 脚本")
    print("=" * 72)
    script_ax = build_activex_script("Test Printer", "A4", -1,
                                     "monochrome.ctb", sentinel, ENGINE_ACCORECONSOLE)
    ax_checks = [
        ("ActiveX 用 vla-PlotToDevice", "vla-PlotToDevice" in script_ax),
        ("ActiveX 不用 -PLOT", "._-plot" not in script_ax),
        ("ActiveX 设 CanonicalMediaName", "vla-put-CanonicalMediaName" in script_ax),
        ("ActiveX 写 FAIL/OK sentinel", "vl-catch-all-error-p result" in script_ax),
        ("ActiveX accoreconsole quit 用 _y", '(command "._quit" "_y")' in script_ax),
    ]
    for name, passed in ax_checks:
        print("  [%s] %s" % ("PASS" if passed else "FAIL", name))
        ok = ok and passed

    print("=" * 72)
    print("自测 3/3：引擎探测与 quit 应答映射")
    print("=" * 72)
    accore = find_accoreconsole_exe()
    acad = find_acad_exe()
    print("  accoreconsole.exe = %r" % accore)
    print("  acad.exe          = %r" % acad)
    # 探测函数不抛异常即可通过；本机是否安装 AutoCAD 不影响自测结论
    ok = ok and isinstance(accore, (str, type(None))) and isinstance(acad, (str, type(None)))

    quit_checks = [
        ("accoreconsole quit 应答为 _y", QUIT_ANSWER.get(ENGINE_ACCORECONSOLE) == "_y"),
        ("acad quit 应答为 _n", QUIT_ANSWER.get(ENGINE_ACAD) == "_n"),
    ]
    for name, passed in quit_checks:
        print("  [%s] %s" % ("PASS" if passed else "FAIL", name))
        ok = ok and passed

    print("=" * 72)
    print("自测结果：%s" % ("全部通过" if ok else "存在失败"))
    print("=" * 72)
    return 0 if ok else 1


def enable_dpi_awareness():
    """声明 DPI 感知，避免在系统 UI 缩放（125%/150% 等）时 Tkinter 界面发糊。

    必须在创建任何 Tk 窗口之前调用。优先用 Per-Monitor V2（Win10 1703+），
    逐级回退到 Per-Monitor（Win8.1+）和 System（Vista+）。
    """
    if sys.platform != "win32":
        return
    try:
        # 优先 SetProcessDpiAwarenessContext（Win10 1703+），Per-Monitor V2 效果最好
        ctypes.windll.user32.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))
        return
    except Exception:
        pass
    try:
        # 次选 SetProcessDpiAwareness（Win8.1+）
        ctypes.windll.shcore.SetProcessDpiAwareness(2)  # 2 = PROCESS_PER_MONITOR_DPI_AWARE
        return
    except Exception:
        pass
    try:
        # 兜底 SetProcessDPIAware（Vista+）
        ctypes.windll.user32.SetProcessDPIAware()
    except Exception:
        pass


def main():
    if len(sys.argv) > 1 and sys.argv[1] in ("--selftest", "-t", "selftest"):
        return selftest()
    if sys.platform != "win32":
        print("本工具仅支持 Windows 平台", file=sys.stderr)
        return 1
    enable_dpi_awareness()
    root = tk.Tk()
    App(root)
    root.mainloop()
    return 0


if __name__ == "__main__":
    sys.exit(main())
