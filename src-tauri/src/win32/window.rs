use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct AppWindow {
    pub hwnd: isize,
    pub pid: u32,
    pub title: String,
    pub minimized: bool,
    pub foreground: bool,
}

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct ActivateResult {
    pub was_minimized: bool,
    pub is_foreground: bool,
    pub elapsed_ms: u64,
}

#[cfg(windows)]
mod imp {
    use super::*;
    use std::path::Path;
    use windows::core::PWSTR;
    use windows::Win32::Foundation::{CloseHandle, BOOL, HWND, LPARAM, MAX_PATH};
    use windows::Win32::System::Threading::{
        AttachThreadInput, GetCurrentThreadId, OpenProcess, QueryFullProcessImageNameW,
        PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{keybd_event, KEYEVENTF_KEYUP, VK_MENU};
    use windows::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, EnumWindows, GetForegroundWindow, GetWindowTextLengthW, GetWindowTextW,
        GetWindowThreadProcessId, IsIconic, IsWindowVisible, SetForegroundWindow, ShowWindow,
        SW_RESTORE, SW_SHOW,
    };

    fn process_exe_name(pid: u32) -> Option<String> {
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
            let mut buf = vec![0u16; MAX_PATH as usize * 2];
            let mut size = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(
                handle,
                PROCESS_NAME_FORMAT(0),
                PWSTR(buf.as_mut_ptr()),
                &mut size,
            )
            .is_ok();
            let _ = CloseHandle(handle);
            if !ok || size == 0 {
                return None;
            }
            let full = String::from_utf16_lossy(&buf[..size as usize]);
            Path::new(&full)
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
        }
    }

    pub fn get_window_title(hwnd: isize) -> String {
        unsafe {
            let h = HWND(hwnd as *mut core::ffi::c_void);
            let len = GetWindowTextLengthW(h);
            if len <= 0 {
                return String::new();
            }
            let mut buf = vec![0u16; (len + 1) as usize];
            let copied = GetWindowTextW(h, &mut buf);
            if copied <= 0 {
                return String::new();
            }
            String::from_utf16_lossy(&buf[..copied as usize])
        }
    }

    struct EnumCtx {
        target_exe_lower: String,
        fg_hwnd: isize,
        found: Vec<AppWindow>,
    }

    unsafe extern "system" fn enum_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let ctx = &mut *(lparam.0 as *mut EnumCtx);
        if !IsWindowVisible(hwnd).as_bool() {
            return BOOL(1);
        }
        let h_raw = hwnd.0 as isize;
        let title = get_window_title(h_raw);
        if title.is_empty() {
            return BOOL(1);
        }
        let mut pid: u32 = 0;
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid == 0 {
            return BOOL(1);
        }
        if let Some(exe) = process_exe_name(pid) {
            if exe.to_ascii_lowercase() == ctx.target_exe_lower {
                ctx.found.push(AppWindow {
                    hwnd: h_raw,
                    pid,
                    title,
                    minimized: IsIconic(hwnd).as_bool(),
                    foreground: h_raw == ctx.fg_hwnd,
                });
            }
        }
        BOOL(1)
    }

    pub fn find_app_windows(exe_name: &str) -> Vec<AppWindow> {
        unsafe {
            let fg = GetForegroundWindow().0 as isize;
            let mut ctx = EnumCtx {
                target_exe_lower: exe_name.to_ascii_lowercase(),
                fg_hwnd: fg,
                found: Vec::new(),
            };
            let _ = EnumWindows(Some(enum_cb), LPARAM(&mut ctx as *mut EnumCtx as isize));
            ctx.found
        }
    }

    pub fn is_app_foreground(exe_name: &str) -> bool {
        unsafe {
            let fg = GetForegroundWindow();
            if fg.0.is_null() {
                return false;
            }
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(fg, Some(&mut pid));
            if pid == 0 {
                return false;
            }
            process_exe_name(pid)
                .map(|n| n.eq_ignore_ascii_case(exe_name))
                .unwrap_or(false)
        }
    }

    pub fn activate_window(hwnd_raw: isize) -> ActivateResult {
        let start = Instant::now();
        unsafe {
            let hwnd = HWND(hwnd_raw as *mut core::ffi::c_void);
            let was_minimized = IsIconic(hwnd).as_bool();
            if was_minimized {
                let _ = ShowWindow(hwnd, SW_RESTORE);
                std::thread::sleep(Duration::from_millis(120));
            } else {
                let _ = ShowWindow(hwnd, SW_SHOW);
            }

            let fg = GetForegroundWindow();
            let cur_tid = GetCurrentThreadId();
            let fg_tid = if !fg.0.is_null() {
                GetWindowThreadProcessId(fg, None)
            } else {
                0
            };
            let tgt_tid = GetWindowThreadProcessId(hwnd, None);

            let attached_fg = fg_tid != 0
                && fg_tid != cur_tid
                && AttachThreadInput(cur_tid, fg_tid, true).as_bool();
            let attached_tgt = tgt_tid != 0
                && tgt_tid != cur_tid
                && AttachThreadInput(cur_tid, tgt_tid, true).as_bool();

            let _ = BringWindowToTop(hwnd);
            let mut ok = SetForegroundWindow(hwnd).as_bool();
            if !ok {
                // Windows foreground lock fallback: brief Alt tap
                keybd_event(VK_MENU.0 as u8, 0, Default::default(), 0);
                keybd_event(VK_MENU.0 as u8, 0, KEYEVENTF_KEYUP, 0);
                let _ = BringWindowToTop(hwnd);
                ok = SetForegroundWindow(hwnd).as_bool();
            }

            if attached_fg {
                let _ = AttachThreadInput(cur_tid, fg_tid, false);
            }
            if attached_tgt {
                let _ = AttachThreadInput(cur_tid, tgt_tid, false);
            }

            if !ok || GetForegroundWindow() != hwnd {
                for _ in 0..8 {
                    if GetForegroundWindow() == hwnd && !IsIconic(hwnd).as_bool() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(25));
                }
            }

            ActivateResult {
                was_minimized,
                is_foreground: GetForegroundWindow() == hwnd,
                elapsed_ms: start.elapsed().as_millis() as u64,
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn get_window_title(_hwnd: isize) -> String {
        String::new()
    }

    pub fn find_app_windows(_exe_name: &str) -> Vec<AppWindow> {
        Vec::new()
    }

    pub fn is_app_foreground(_exe_name: &str) -> bool {
        false
    }

    pub fn activate_window(_hwnd: isize) -> ActivateResult {
        ActivateResult {
            was_minimized: false,
            is_foreground: false,
            elapsed_ms: 0,
        }
    }
}

pub use imp::{activate_window, find_app_windows, get_window_title, is_app_foreground};
