use crate::ui::hit_test::Rect;
use crate::ui::theme::Palette;
use windows::Win32::Foundation::{CloseHandle, COLORREF, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    CreatePen, CreateSolidBrush, DT_CENTER, DT_NOPREFIX, DT_SINGLELINE, DT_VCENTER, DeleteObject,
    DrawTextW, Ellipse, FillRect, FrameRect, HDC, LineTo, MoveToEx, PS_SOLID, SelectObject,
    SetTextColor,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, OpenProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
    PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SET_INFORMATION, PROCESS_SET_QUOTA,
    ProcessPowerThrottling, SetProcessInformation, SetProcessWorkingSetSize,
};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowTextLengthW, GetWindowTextW};

fn collect_descendant_pids(root_pid: u32) -> Vec<u32> {
    let mut pairs = Vec::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return Vec::new();
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                pairs.push((entry.th32ProcessID, entry.th32ParentProcessID));
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }

    let mut result = Vec::new();
    let mut frontier = vec![root_pid];
    while let Some(parent) = frontier.pop() {
        for &(pid, ppid) in &pairs {
            if ppid == parent && pid != root_pid && !result.contains(&pid) {
                result.push(pid);
                frontier.push(pid);
            }
        }
    }
    result
}

pub fn trim_process_working_set() {
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
        for pid in collect_descendant_pids(GetCurrentProcessId()) {
            if let Ok(handle) = OpenProcess(
                PROCESS_SET_QUOTA | PROCESS_QUERY_LIMITED_INFORMATION,
                false,
                pid,
            ) {
                let _ = SetProcessWorkingSetSize(handle, usize::MAX, usize::MAX);
                let _ = CloseHandle(handle);
            }
        }
    }
}

pub fn set_process_tree_eco_qos(enabled: bool) {
    let state = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: if enabled {
            PROCESS_POWER_THROTTLING_EXECUTION_SPEED
        } else {
            0
        },
    };
    let size = std::mem::size_of::<PROCESS_POWER_THROTTLING_STATE>() as u32;
    let ptr = &state as *const PROCESS_POWER_THROTTLING_STATE as *const std::ffi::c_void;
    unsafe {
        let _ = SetProcessInformation(GetCurrentProcess(), ProcessPowerThrottling, ptr, size);
        for pid in collect_descendant_pids(GetCurrentProcessId()) {
            if let Ok(handle) = OpenProcess(
                PROCESS_SET_INFORMATION | PROCESS_QUERY_LIMITED_INFORMATION,
                false,
                pid,
            ) {
                let _ = SetProcessInformation(handle, ProcessPowerThrottling, ptr, size);
                let _ = CloseHandle(handle);
            }
        }
    }
}

#[allow(dead_code)]
pub fn log_err<E: std::fmt::Display>(context: &str, err: E) {
    eprintln!("[Hayabusa] {context}: {err}");
}

pub fn get_xy(lparam: LPARAM) -> (i32, i32) {
    let x = (lparam.0 & 0xFFFF) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    (x, y)
}

pub fn read_edit_text(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    let mut buf = vec![0u16; (len + 1).max(1) as usize];
    let copied = unsafe { GetWindowTextW(hwnd, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..copied])
}

pub unsafe fn fill_rect(hdc: HDC, r: Rect, color: COLORREF) {
    unsafe {
        let brush = CreateSolidBrush(color);
        let wr = RECT {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        };
        FillRect(hdc, &wr, brush);
        let _ = DeleteObject(brush.into());
    }
}

pub unsafe fn draw_rect_border(hdc: HDC, r: Rect, color: COLORREF) {
    unsafe {
        let brush = CreateSolidBrush(color);
        let wr = RECT {
            left: r.left,
            top: r.top,
            right: r.right,
            bottom: r.bottom,
        };
        FrameRect(hdc, &wr, brush);
        let _ = DeleteObject(brush.into());
    }
}

pub unsafe fn draw_hline(hdc: HDC, x1: i32, x2: i32, y: i32, color: COLORREF) {
    unsafe {
        let pen = CreatePen(PS_SOLID, 1, color);
        let old = SelectObject(hdc, pen.into());
        let _ = MoveToEx(hdc, x1, y, None);
        let _ = LineTo(hdc, x2, y);
        SelectObject(hdc, old);
        let _ = DeleteObject(pen.into());
    }
}

pub unsafe fn draw_vline(hdc: HDC, x: i32, y1: i32, y2: i32, color: COLORREF) {
    unsafe {
        let pen = CreatePen(PS_SOLID, 1, color);
        let old = SelectObject(hdc, pen.into());
        let _ = MoveToEx(hdc, x, y1, None);
        let _ = LineTo(hdc, x, y2);
        SelectObject(hdc, old);
        let _ = DeleteObject(pen.into());
    }
}

pub unsafe fn draw_dot(hdc: HDC, cx: i32, cy: i32, r: i32, color: COLORREF) {
    unsafe {
        let brush = CreateSolidBrush(color);
        let pen = CreatePen(PS_SOLID, 1, color);
        let ob = SelectObject(hdc, brush.into());
        let op = SelectObject(hdc, pen.into());
        let _ = Ellipse(hdc, cx - r, cy - r, cx + r + 1, cy + r + 1);
        SelectObject(hdc, ob);
        SelectObject(hdc, op);
        let _ = DeleteObject(brush.into());
        let _ = DeleteObject(pen.into());
    }
}

pub unsafe fn draw_text(
    hdc: HDC,
    text: &str,
    r: Rect,
    color: COLORREF,
    flags: windows::Win32::Graphics::Gdi::DRAW_TEXT_FORMAT,
) {
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    if wide.is_empty() {
        return;
    }
    let mut wr = RECT {
        left: r.left,
        top: r.top,
        right: r.right,
        bottom: r.bottom,
    };
    unsafe {
        SetTextColor(hdc, color);
        DrawTextW(hdc, &mut wide, &mut wr, flags | DT_NOPREFIX);
    }
}

pub unsafe fn draw_button(hdc: HDC, r: Rect, text: &str, hovered: bool, p: &Palette) {
    unsafe {
        let bg = if hovered { p.tab_hover } else { p.surface };
        fill_rect(hdc, r, bg);
        draw_rect_border(hdc, r, p.border);
        draw_text(hdc, text, r, p.text, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    }
}

pub unsafe fn draw_nav_button(
    hdc: HDC,
    r: Rect,
    text: &str,
    enabled: bool,
    hovered: bool,
    p: &Palette,
) {
    unsafe {
        let bg = if hovered && enabled {
            p.tab_hover
        } else {
            p.surface
        };
        fill_rect(hdc, r, bg);
        let color = if enabled { p.text } else { p.text_muted };
        draw_text(hdc, text, r, color, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    }
}
