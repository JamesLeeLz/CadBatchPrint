//! Windows x64. Keep system-owned buffers alive until all strings are copied.
use crate::{Paper, Printer};
use std::{
    env,
    ffi::{OsStr, OsString, c_void},
    fs, io,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
};

type Ptr = *mut c_void;
#[repr(C)]
struct PrinterInfo {
    server: *const u16,
    name: *const u16,
    share: *const u16,
    port: *const u16,
    other: [Ptr; 9],
    numbers: [u32; 8],
}
#[repr(C)]
struct Form {
    flags: u32,
    name: *const u16,
    size: [i32; 2],
    area: [i32; 4],
}

#[link(name = "winspool")]
unsafe extern "system" {
    fn EnumPrintersW(
        flags: u32,
        name: *const u16,
        level: u32,
        out: Ptr,
        len: u32,
        needed: *mut u32,
        count: *mut u32,
    ) -> i32;
    fn DeviceCapabilitiesW(
        device: *const u16,
        port: *const u16,
        which: u16,
        out: Ptr,
        mode: Ptr,
    ) -> i32;
    fn OpenPrinterW(name: *const u16, h: *mut Ptr, defaults: Ptr) -> i32;
    fn ClosePrinter(h: Ptr) -> i32;
    fn EnumFormsW(h: Ptr, level: u32, out: Ptr, len: u32, needed: *mut u32, count: *mut u32)
    -> i32;
}
#[link(name = "kernel32")]
unsafe extern "system" {
    fn WideCharToMultiByte(
        cp: u32,
        flags: u32,
        src: *const u16,
        count: i32,
        out: *mut u8,
        len: i32,
        default: *const u8,
        used: *mut i32,
    ) -> i32;
    fn GetACP() -> u32;
    fn GetShortPathNameW(path: *const u16, out: *mut u16, len: u32) -> u32;
    fn GetLocalTime(value: *mut [u16; 8]);
}
#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegGetValueW(
        key: isize,
        sub: *const u16,
        value: *const u16,
        flags: u32,
        ty: *mut u32,
        data: Ptr,
        len: *mut u32,
    ) -> i32;
    fn RegOpenKeyExW(
        key: isize,
        sub: *const u16,
        options: u32,
        access: u32,
        out: *mut isize,
    ) -> i32;
    fn RegEnumKeyW(key: isize, index: u32, buf: *mut u16, len: u32) -> i32;
    fn RegCloseKey(key: isize) -> i32;
}

fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}
fn trim(s: &[u16]) -> &[u16] {
    &s[..s.iter().position(|c| *c == 0).unwrap_or(s.len())]
}
fn text(s: &[u16]) -> String {
    String::from_utf16_lossy(trim(s))
}

struct Buffer {
    data: Vec<usize>,
    count: usize,
}
impl Buffer {
    fn read(mut call: impl FnMut(Ptr, u32, &mut u32, &mut u32) -> i32) -> io::Result<Self> {
        let (mut n, mut count) = (0, 0);
        let mut data = Vec::<usize>::new();
        for _ in 0..4 {
            let len = n;
            if len > 128 * 1024 * 1024 {
                return Err(io::Error::other("打印服务返回的数据过大"));
            }
            data.resize((len as usize).div_ceil(size_of::<usize>()), 0);
            let p = if len == 0 {
                null_mut()
            } else {
                data.as_mut_ptr().cast()
            };
            if call(p, len, &mut n, &mut count) != 0 {
                return Ok(Self {
                    data,
                    count: count as usize,
                });
            }
            let err = io::Error::last_os_error();
            if n <= len || err.raw_os_error() != Some(122) {
                return Err(err);
            }
        }
        Err(io::Error::other("打印机配置正在变更，请刷新"))
    }
    // Only used with the corresponding repr(C) records of EnumPrinters/EnumForms.
    unsafe fn records<T>(&self) -> &[T] {
        if self.count == 0 || self.count > std::mem::size_of_val(&self.data[..]) / size_of::<T>() {
            return &[];
        }
        unsafe { std::slice::from_raw_parts(self.data.as_ptr().cast(), self.count) }
    }
    fn string(&self, p: *const u16) -> String {
        let bytes = std::mem::size_of_val(&self.data[..]);
        let offset = (p as usize).wrapping_sub(self.data.as_ptr() as usize);
        if offset >= bytes || !offset.is_multiple_of(2) {
            return String::new();
        }
        let words =
            unsafe { std::slice::from_raw_parts(self.data.as_ptr().cast::<u16>(), bytes / 2) };
        text(&words[offset / 2..])
    }
}
pub fn printers() -> io::Result<Vec<Printer>> {
    let buf = Buffer::read(|p, n, needed, count| unsafe {
        EnumPrintersW(2 | 4, null(), 2, p, n, needed, count)
    })?;
    let mut all = Vec::new();
    for info in unsafe { buf.records::<PrinterInfo>() } {
        let name = buf.string(info.name);
        if !name.is_empty() {
            all.push(Printer {
                name,
                port: buf.string(info.port),
            })
        }
    }
    all.sort_by_key(|p| p.name.to_lowercase());
    all.dedup_by(|a, b| a.name.eq_ignore_ascii_case(&b.name));
    Ok(all)
}
fn a4(size: [i32; 2], scale: i32) -> bool {
    size == [210 * scale, 297 * scale] || size == [297 * scale, 210 * scale]
}
fn choose(names: &[[u16; 64]], sizes: &[[i32; 2]]) -> Option<String> {
    names
        .iter()
        .zip(sizes)
        .find(|(n, s)| n[0] != 0 && a4(**s, 10))
        .map(|(n, _)| text(n))
        .or_else(|| {
            names
                .iter()
                .map(|n| text(n))
                .find(|s| s.to_ascii_uppercase().contains("A4"))
        })
}
fn capabilities(device: &[u16], port: Option<&[u16]>) -> Option<String> {
    let get = |id, out| unsafe {
        DeviceCapabilitiesW(
            device.as_ptr(),
            port.map_or(null(), |p| p.as_ptr()),
            id,
            out,
            null_mut(),
        )
    };
    let n = get(16, null_mut());
    let m = get(3, null_mut());
    if !(1..=65535).contains(&n) || m > 65535 {
        return None;
    }
    // The two driver tables have separate counts. Reserve the WORD range for
    // each because DeviceCapabilitiesW has no output-length argument.
    let mut names = vec![[0u16; 64]; 65536];
    let mut sizes = vec![[0i32; 2]; 65536];
    let n = get(16, names.as_mut_ptr().cast()).clamp(0, 65536) as usize;
    let m = if m > 0 {
        get(3, sizes.as_mut_ptr().cast()).clamp(0, 65536) as usize
    } else {
        0
    };
    choose(&names[..n], &sizes[..m])
}
fn canonical(device: &[u16]) -> Option<String> {
    let mut h = null_mut();
    if unsafe { OpenPrinterW(device.as_ptr(), &mut h, null_mut()) } == 0 {
        return None;
    }
    let buf = Buffer::read(|p, n, b, c| unsafe { EnumFormsW(h, 1, p, n, b, c) });
    unsafe { ClosePrinter(h) };
    let buf = buf.ok()?;
    unsafe { buf.records::<Form>() }
        .iter()
        .find(|f| a4(f.size, 1000))
        .map(|f| buf.string(f.name))
        .filter(|s| !s.is_empty())
}
pub fn paper(p: &Printer) -> io::Result<Paper> {
    let device = wide(&p.name);
    let port = wide(&p.port);
    let local = (!p.port.is_empty())
        .then(|| capabilities(&device, Some(&port)))
        .flatten()
        .or_else(|| capabilities(&device, None))
        .or_else(|| {
            (!p.port.is_empty())
                .then(|| capabilities(&port, None))
                .flatten()
        })
        .ok_or_else(|| io::Error::other("驱动未提供 A4 纸张，请更换打印机或检查驱动"))?;
    Ok(Paper {
        canonical: canonical(&device).unwrap_or_else(|| local.clone()),
        local,
    })
}

pub fn short(path: &Path) -> PathBuf {
    let mut buf = vec![0u16; 32768];
    let n = unsafe { GetShortPathNameW(wide(path).as_ptr(), buf.as_mut_ptr(), buf.len() as _) }
        as usize;
    if n == 0 || n >= buf.len() {
        return path.into();
    }
    OsString::from_wide(&buf[..n]).into()
}
pub fn ansi(s: &str) -> io::Result<Vec<u8>> {
    if unsafe { GetACP() } == 65001 {
        return Ok(s.as_bytes().to_vec());
    }
    let src: Vec<u16> = s.encode_utf16().collect();
    let mut out = vec![0u8; src.len() * 4 + 4];
    let mut used = 0;
    let n = unsafe {
        WideCharToMultiByte(
            0,
            0x400,
            src.as_ptr(),
            src.len() as _,
            out.as_mut_ptr(),
            out.len() as _,
            null(),
            &mut used,
        )
    };
    if n == 0 {
        return Err(io::Error::last_os_error());
    }
    if used != 0 {
        return Err(io::Error::other(
            "系统 ANSI 编码无法表示脚本路径或打印机名称",
        ));
    }
    out.truncate(n as usize);
    Ok(out)
}
pub fn timestamp() -> String {
    let mut t = [0; 8];
    unsafe { GetLocalTime(&mut t) };
    let [y, m, _, d, h, min, s, ms] = t;
    format!("{y:04}{m:02}{d:02}_{h:02}{min:02}{s:02}_{ms:03}")
}

const HKLM: isize = 0x80000002u32 as i32 as isize;
fn value(sub: &str, key: &str, view: u32) -> Option<PathBuf> {
    let mut buf = vec![0u16; 32768];
    let mut n = (buf.len() * 2) as u32;
    let rc = unsafe {
        RegGetValueW(
            HKLM,
            wide(sub).as_ptr(),
            wide(key).as_ptr(),
            view | 6,
            null_mut(),
            buf.as_mut_ptr().cast(),
            &mut n,
        )
    };
    (rc == 0).then(|| PathBuf::from(OsString::from_wide(trim(&buf))))
}
fn subkeys(sub: &str) -> Vec<String> {
    let mut h = 0;
    let mut result = vec![];
    if unsafe { RegOpenKeyExW(HKLM, wide(sub).as_ptr(), 0, 0x20119, &mut h) } == 0 {
        for index in 0..1024 {
            let mut buf = [0; 256];
            if unsafe { RegEnumKeyW(h, index, buf.as_mut_ptr(), 256) } != 0 {
                break;
            }
            result.push(format!(r"{sub}\{}", text(&buf)));
        }
        unsafe { RegCloseKey(h) };
    }
    result.sort_unstable_by(|a, b| b.cmp(a));
    result
}
pub fn find_engine() -> Option<PathBuf> {
    let name = "accoreconsole.exe";
    for view in [0x10000, 0x20000] {
        if let Some(p) = value(
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\acad.exe",
            "",
            view,
        ) {
            let exe = p.with_file_name(name);
            if exe.is_file() {
                return Some(exe);
            }
        }
    }
    for version in subkeys(r"SOFTWARE\Autodesk\AutoCAD") {
        for product in subkeys(&version) {
            if let Some(dir) = value(&product, "AcadLocation", 0) {
                let exe = dir.join(name);
                if exe.is_file() {
                    return Some(exe);
                }
            }
        }
    }
    ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"]
        .into_iter()
        .filter_map(env::var_os)
        .flat_map(|p| {
            fs::read_dir(PathBuf::from(p).join("Autodesk"))
                .into_iter()
                .flatten()
                .flatten()
        })
        .filter(|e| e.file_name().to_string_lossy().starts_with("AutoCAD 20"))
        .map(|e| e.path().join(name))
        .filter(|p| p.is_file())
        .max_by_key(|p| p.parent().unwrap().file_name().unwrap().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn win64_layout() {
        assert_eq!(size_of::<PrinterInfo>(), 136);
        assert_eq!(size_of::<Form>(), 40)
    }
    #[test]
    fn prefer_size() {
        let mut names = [[0; 64]; 2];
        names[0][..2].copy_from_slice(&[65, 52]);
        names[1][0] = 66;
        assert_eq!(choose(&names, &[[100, 100], [2970, 2100]]).unwrap(), "B");
        assert_eq!(choose(&names, &[]).unwrap(), "A4");
        assert!(a4([210000, 297000], 1000));
        assert!(!a4([2100, 2971], 10));
    }
}
