use crate::core::types::JumpOutcome;

#[cfg(windows)]
mod imp {
    use super::*;
    use crate::win32::window::{activate_window, find_app_windows, get_window_title};
    use std::time::{Duration, Instant};
    use windows::core::{BSTR, VARIANT};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_MULTITHREADED,
    };
    use windows::Win32::UI::Accessibility::{
        CUIAutomation, IUIAutomation, IUIAutomationCondition, IUIAutomationElement,
        IUIAutomationInvokePattern, IUIAutomationScrollItemPattern,
        IUIAutomationSelectionItemPattern, IUIAutomationValuePattern, TreeScope_Descendants,
        UIA_ButtonControlTypeId, UIA_ComboBoxControlTypeId, UIA_ControlTypePropertyId,
        UIA_EditControlTypeId, UIA_HyperlinkControlTypeId, UIA_InvokePatternId,
        UIA_ListItemControlTypeId, UIA_NamePropertyId, UIA_ScrollItemPatternId,
        UIA_SelectionItemPatternId, UIA_ValuePatternId,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        keybd_event, KEYEVENTF_KEYUP, VK_ESCAPE, VK_RETURN,
    };

    struct ComGuard(bool);

    impl ComGuard {
        fn init() -> Self {
            unsafe {
                let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
                Self(hr.is_ok())
            }
        }
    }

    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize() };
            }
        }
    }

    fn prop_name(uia: &IUIAutomation, name: &str) -> windows::core::Result<IUIAutomationCondition> {
        unsafe { uia.CreatePropertyCondition(UIA_NamePropertyId, &VARIANT::from(BSTR::from(name))) }
    }

    fn prop_ctrl(
        uia: &IUIAutomation,
        ctrl_id: i32,
    ) -> windows::core::Result<IUIAutomationCondition> {
        unsafe { uia.CreatePropertyCondition(UIA_ControlTypePropertyId, &VARIANT::from(ctrl_id)) }
    }

    fn elem_name(el: &IUIAutomationElement) -> String {
        unsafe { el.CurrentName().map(|b| b.to_string()).unwrap_or_default() }
    }

    fn elem_value(el: &IUIAutomationElement) -> String {
        unsafe {
            el.GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                .ok()
                .and_then(|vp| vp.CurrentValue().ok())
                .map(|b| b.to_string())
                .unwrap_or_default()
        }
    }

    fn scroll_and_invoke(el: &IUIAutomationElement) -> bool {
        unsafe {
            if let Ok(sp) =
                el.GetCurrentPatternAs::<IUIAutomationScrollItemPattern>(UIA_ScrollItemPatternId)
            {
                let _ = sp.ScrollIntoView();
                std::thread::sleep(Duration::from_millis(45));
            }
            if let Ok(ip) =
                el.GetCurrentPatternAs::<IUIAutomationInvokePattern>(UIA_InvokePatternId)
            {
                return ip.Invoke().is_ok();
            }
            false
        }
    }

    fn press_escape() {
        unsafe {
            keybd_event(VK_ESCAPE.0 as u8, 0, Default::default(), 0);
            keybd_event(VK_ESCAPE.0 as u8, 0, KEYEVENTF_KEYUP, 0);
        }
    }

    fn select_and_enter(el: &IUIAutomationElement) -> bool {
        unsafe {
            if let Ok(sel) = el
                .GetCurrentPatternAs::<IUIAutomationSelectionItemPattern>(UIA_SelectionItemPatternId)
            {
                let _ = sel.Select();
            }
            let _ = el.SetFocus();
            std::thread::sleep(Duration::from_millis(40));
            keybd_event(VK_RETURN.0 as u8, 0, Default::default(), 0);
            keybd_event(VK_RETURN.0 as u8, 0, KEYEVENTF_KEYUP, 0);
            true
        }
    }

    fn verify_window_title(hwnd: isize, title: &str) -> bool {
        let prefix: String = title.chars().take(16).collect::<String>().to_lowercase();
        if prefix.is_empty() {
            return true;
        }
        for _ in 0..16 {
            let now_title = get_window_title(hwnd).to_lowercase();
            if now_title.contains(&prefix) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        false
    }

    fn try_tier1_sidebar_hyperlink(
        uia: &IUIAutomation,
        sidebar: &IUIAutomationElement,
        conv_id: &str,
    ) -> bool {
        let suffix = format!("/c/{}", conv_id.to_ascii_lowercase());
        unsafe {
            let Ok(cond) = prop_ctrl(uia, UIA_HyperlinkControlTypeId.0) else {
                return false;
            };
            let Ok(arr) = sidebar.FindAll(TreeScope_Descendants, &cond) else {
                return false;
            };
            let len = arr.Length().unwrap_or(0);
            for i in 0..len {
                if let Ok(el) = arr.GetElement(i) {
                    let href = elem_value(&el).to_ascii_lowercase();
                    if href.ends_with(&suffix) {
                        return scroll_and_invoke(&el);
                    }
                }
            }
        }
        false
    }

    fn try_tier2_in_progress_monitor(
        uia: &IUIAutomation,
        sidebar: &IUIAutomationElement,
        title: &str,
    ) -> bool {
        if title.is_empty() {
            return false;
        }
        let target_lower = title.to_lowercase();
        unsafe {
            let Ok(grp_cond) = prop_name(uia, "进行中会话监控") else {
                return false;
            };
            let Ok(grp) = sidebar.FindFirst(TreeScope_Descendants, &grp_cond) else {
                return false;
            };
            let Ok(li_cond) = prop_ctrl(uia, UIA_ListItemControlTypeId.0) else {
                return false;
            };
            let Ok(arr) = grp.FindAll(TreeScope_Descendants, &li_cond) else {
                return false;
            };
            let len = arr.Length().unwrap_or(0);
            for i in 0..len {
                if let Ok(el) = arr.GetElement(i) {
                    let nm = elem_name(&el).to_lowercase();
                    if nm.starts_with(&target_lower) {
                        return scroll_and_invoke(&el);
                    }
                }
            }
        }
        false
    }

    fn try_tier3_search_modal(
        uia: &IUIAutomation,
        root: &IUIAutomationElement,
        hwnd: isize,
        conv_id: &str,
        title: &str,
        project_name: &str,
    ) -> bool {
        if title.is_empty() {
            return false;
        }
        unsafe {
            let Ok(btn_ctrl) = prop_ctrl(uia, UIA_ButtonControlTypeId.0) else {
                return false;
            };
            let Ok(btn_name) = prop_name(uia, "Search Conversations") else {
                return false;
            };
            let Ok(and_cond) = uia.CreateAndCondition(&btn_ctrl, &btn_name) else {
                return false;
            };
            let Ok(search_btn) = root.FindFirst(TreeScope_Descendants, &and_cond) else {
                return false;
            };
            if !scroll_and_invoke(&search_btn) {
                return false;
            }

            // Wait up to 1.5s for the Search Conversations ComboBox / Edit input
            let Ok(combo_cond) = prop_ctrl(uia, UIA_ComboBoxControlTypeId.0) else {
                return false;
            };
            let Ok(edit_cond) = prop_ctrl(uia, UIA_EditControlTypeId.0) else {
                return false;
            };
            let Ok(input_cond) = uia.CreateOrCondition(&combo_cond, &edit_cond) else {
                return false;
            };

            let mut search_input: Option<IUIAutomationElement> = None;
            for _ in 0..25 {
                std::thread::sleep(Duration::from_millis(50));
                if let Ok(cands) = root.FindAll(TreeScope_Descendants, &input_cond) {
                    let len = cands.Length().unwrap_or(0);
                    for i in 0..len {
                        if let Ok(el) = cands.GetElement(i) {
                            let nm = elem_name(&el);
                            let nml = nm.to_lowercase();
                            if nm.contains("搜索会话")
                                || nml.contains("search conversations")
                                || nml.contains("filter conversations")
                            {
                                search_input = Some(el);
                                break;
                            }
                        }
                    }
                }
                if search_input.is_some() {
                    break;
                }
            }

            let Some(input_el) = search_input else {
                press_escape();
                return false;
            };

            // ValuePattern::SetValue updates Antigravity's search modal directly without touching clipboard
            let set_ok = input_el
                .GetCurrentPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId)
                .and_then(|vp| vp.SetValue(&BSTR::from(title)))
                .is_ok();
            if !set_ok {
                press_escape();
                return false;
            }

            // Poll up to 1.6s (every 80ms) for debounced FTS search results to render
            let Ok(li_cond) = prop_ctrl(uia, UIA_ListItemControlTypeId.0) else {
                press_escape();
                return false;
            };
            let Ok(hl_cond) = prop_ctrl(uia, UIA_HyperlinkControlTypeId.0) else {
                press_escape();
                return false;
            };
            let Ok(res_cond) = uia.CreateOrCondition(&li_cond, &hl_cond) else {
                press_escape();
                return false;
            };

            let suffix = format!("/c/{}", conv_id.to_ascii_lowercase());
            let title_lower = title.to_lowercase();
            let title_proj_lower = if project_name.is_empty() {
                String::new()
            } else {
                format!("{} {}", title_lower, project_name.to_lowercase())
            };
            let proj_lower = project_name.to_lowercase();

            let mut best: Option<(u8, IUIAutomationElement)> = None;
            for attempt in 0..20 {
                std::thread::sleep(Duration::from_millis(if attempt == 0 { 160 } else { 80 }));
                best = None;
                if let Ok(cands) = root.FindAll(TreeScope_Descendants, &res_cond) {
                    let len = cands.Length().unwrap_or(0);
                    for i in 0..len {
                        let Ok(el) = cands.GetElement(i) else {
                            continue;
                        };
                        let Ok(rect) = el.CurrentBoundingRectangle() else {
                            continue;
                        };
                        let width = rect.right - rect.left;
                        // Search modal list items appear in the centered modal region
                        if rect.left <= 220 || rect.top <= 60 || rect.top >= 850 || width <= 150 {
                            continue;
                        }
                        let href = elem_value(&el).to_ascii_lowercase();
                        if href.ends_with(&suffix) {
                            best = Some((100, el));
                            break;
                        }
                        let nm = elem_name(&el);
                        let nml = nm.to_lowercase();
                        if nml.is_empty() {
                            continue;
                        }
                        let score = if !title_proj_lower.is_empty()
                            && nml.starts_with(&title_proj_lower)
                        {
                            90
                        } else if nml.starts_with(&title_lower) {
                            80
                        } else if nml.contains(&title_lower)
                            && (proj_lower.is_empty() || nml.contains(&proj_lower))
                        {
                            60
                        } else {
                            0
                        };
                        if score > best.as_ref().map(|(s, _)| *s).unwrap_or(0) {
                            best = Some((score, el));
                        }
                    }
                }
                if best.as_ref().map(|(s, _)| *s).unwrap_or(0) >= 80 {
                    break;
                }
            }

            if let Some((_, winner)) = best {
                let prefix: String = title.chars().take(16).collect::<String>().to_lowercase();
                if scroll_and_invoke(&winner) {
                    std::thread::sleep(Duration::from_millis(220));
                    if !prefix.is_empty() && !get_window_title(hwnd).to_lowercase().contains(&prefix)
                    {
                        let _ = select_and_enter(&winner);
                    }
                    return true;
                }
                if select_and_enter(&winner) {
                    return true;
                }
            }

            press_escape();
            false
        }
    }

    pub fn jump_antigravity_session(
        conv_id: &str,
        title: &str,
        project_name: &str,
    ) -> JumpOutcome {
        let start = Instant::now();
        let windows = find_app_windows("Antigravity.exe");
        let Some(win) = windows.first() else {
            return JumpOutcome {
                ok: false,
                tier: "app_not_running".to_string(),
                verified: false,
                elapsed_ms: start.elapsed().as_millis() as u64,
                message: "Antigravity 未运行，可点击右侧按钮启动。".to_string(),
                app_not_running: true,
            };
        };

        let hwnd = win.hwnd;
        let act = activate_window(hwnd);

        // If the window title already displays this conversation, we're done immediately
        let prefix: String = title.chars().take(16).collect::<String>().to_lowercase();
        if !prefix.is_empty() && get_window_title(hwnd).to_lowercase().contains(&prefix) {
            return JumpOutcome {
                ok: true,
                tier: "already_active_window".to_string(),
                verified: true,
                elapsed_ms: start.elapsed().as_millis() as u64,
                message: format!("已置顶 Antigravity（当前已在目标会话，耗时 {} ms）", act.elapsed_ms),
                app_not_running: false,
            };
        }

        let _com = ComGuard::init();
        let uia: IUIAutomation = match unsafe {
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
        } {
            Ok(u) => u,
            Err(e) => {
                return JumpOutcome {
                    ok: true,
                    tier: "fallback_window_only".to_string(),
                    verified: false,
                    elapsed_ms: start.elapsed().as_millis() as u64,
                    message: format!("已置顶 Antigravity 窗口（UIA 初始化失败：{e}）"),
                    app_not_running: false,
                };
            }
        };

        let root = match unsafe { uia.ElementFromHandle(HWND(hwnd as *mut core::ffi::c_void)) } {
            Ok(el) => el,
            Err(e) => {
                return JumpOutcome {
                    ok: true,
                    tier: "fallback_window_only".to_string(),
                    verified: false,
                    elapsed_ms: start.elapsed().as_millis() as u64,
                    message: format!("已置顶 Antigravity 窗口（UIA 句柄失败：{e}）"),
                    app_not_running: false,
                };
            }
        };

        // Wait up to 2.5s for Sidebar when restored from minimized
        let mut sidebar: Option<IUIAutomationElement> = None;
        if let Ok(sb_cond) = prop_name(&uia, "Sidebar") {
            let max_tries = if act.was_minimized { 25 } else { 4 };
            for _ in 0..max_tries {
                if let Ok(sb) = unsafe { root.FindFirst(TreeScope_Descendants, &sb_cond) } {
                    sidebar = Some(sb);
                    break;
                }
                std::thread::sleep(Duration::from_millis(80));
            }
        }

        // Tier 1: Direct /c/<conversation_id> hyperlink in Sidebar
        if let Some(ref sb) = sidebar {
            if try_tier1_sidebar_hyperlink(&uia, sb, conv_id) {
                let verified = verify_window_title(hwnd, title);
                let ms = start.elapsed().as_millis() as u64;
                return JumpOutcome {
                    ok: true,
                    tier: "tier1_exact_hyperlink_id".to_string(),
                    verified,
                    elapsed_ms: ms,
                    message: format!("已精准切换至目标会话（侧栏直达，{ms} ms）"),
                    app_not_running: false,
                };
            }
            // Tier 2: In-progress monitor ListItem
            if try_tier2_in_progress_monitor(&uia, sb, title) {
                let verified = verify_window_title(hwnd, title);
                let ms = start.elapsed().as_millis() as u64;
                return JumpOutcome {
                    ok: true,
                    tier: "tier2_in_progress_monitor".to_string(),
                    verified,
                    elapsed_ms: ms,
                    message: format!("已精准切换至目标会话（进行中列表，{ms} ms）"),
                    app_not_running: false,
                };
            }
        }

        // Tier 3: Top-bar Search Conversations modal (handles collapsed projects, virtual scroll, hidden sidebar)
        if try_tier3_search_modal(&uia, &root, hwnd, conv_id, title, project_name) {
            let verified = verify_window_title(hwnd, title);
            let ms = start.elapsed().as_millis() as u64;
            return JumpOutcome {
                ok: true,
                tier: "tier3_search_modal".to_string(),
                verified,
                elapsed_ms: ms,
                message: format!("已通过搜索弹窗精准切换（{ms} ms）"),
                app_not_running: false,
            };
        }

        let ms = start.elapsed().as_millis() as u64;
        JumpOutcome {
            ok: true,
            tier: "fallback_window_only".to_string(),
            verified: false,
            elapsed_ms: ms,
            message: "已置顶 Antigravity 窗口，但未在侧栏或搜索结果中命中该会话，请在左侧手动点选。".to_string(),
            app_not_running: false,
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use super::*;

    pub fn jump_antigravity_session(
        _conv_id: &str,
        _title: &str,
        _project_name: &str,
    ) -> JumpOutcome {
        JumpOutcome {
            ok: false,
            tier: "unsupported_os".to_string(),
            verified: false,
            elapsed_ms: 0,
            message: "Windows UIA 跳转仅支持 Windows 平台。".to_string(),
            app_not_running: false,
        }
    }
}

pub use imp::jump_antigravity_session;
