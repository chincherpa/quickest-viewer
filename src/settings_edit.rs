use std::cell::RefCell;

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::UI::Controls::Dialogs::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::tags::TagDef;
use crate::RESERVED_SHORTCUTS;

const ID_NAME: i32 = 2001;
const ID_SHORTCUT: i32 = 2002;
const ID_COLOR_BTN: i32 = 2003;
const ID_OK: i32 = 2004;
const ID_CANCEL: i32 = 2005;

thread_local! {
    static CURRENT: RefCell<Option<TagDef>> = RefCell::new(None);
    static RESULT: RefCell<Option<TagDef>> = RefCell::new(None);
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn show(parent: HWND, current: Option<TagDef>) -> Option<TagDef> {
    let initial = current.unwrap_or(TagDef {
        name: String::new(),
        shortcut: 'A',
        color: 0xCCCCCC,
    });
    CURRENT.with(|c| *c.borrow_mut() = Some(initial));
    RESULT.with(|r| *r.borrow_mut() = None);

    unsafe {
        let hinst: HMODULE = match GetModuleHandleW(None) {
            Ok(h) => h,
            Err(_) => return None,
        };
        let class_name = w!("qvTagEditWnd");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(edit_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH((COLOR_WINDOW.0 as usize + 1) as *mut _),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc);

        let _ = EnableWindow(parent, false);

        let hwnd = CreateWindowExW(
            WS_EX_DLGMODALFRAME,
            class_name,
            w!("Tag"),
            WS_CAPTION | WS_SYSMENU | WS_VISIBLE | WS_POPUP,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            360,
            220,
            parent,
            None,
            hinst,
            None,
        )
        .ok();

        if let Some(hwnd) = hwnd {
            let mut msg = MSG::default();
            while IsWindow(hwnd).as_bool() && GetMessageW(&mut msg, None, 0, 0).into() {
                if !IsDialogMessageW(hwnd, &msg).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
        }

        let _ = EnableWindow(parent, true);
        let _ = SetForegroundWindow(parent);
    }

    RESULT.with(|r| r.borrow_mut().take())
}

unsafe fn create_controls(hwnd: HWND, hinst: HMODULE) {
    let edit_class = w!("EDIT");
    let static_class = w!("STATIC");
    let btn_class = w!("BUTTON");

    let label = |text: PCWSTR, x: i32, y: i32| {
        let _ = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            static_class,
            text,
            WS_CHILD | WS_VISIBLE,
            x,
            y,
            80,
            20,
            hwnd,
            HMENU(std::ptr::null_mut()),
            hinst,
            None,
        );
    };
    label(w!("Name:"), 10, 14);
    label(w!("Shortcut:"), 10, 50);
    label(w!("Color:"), 10, 86);

    let _ = CreateWindowExW(
        WS_EX_CLIENTEDGE,
        edit_class,
        PCWSTR::null(),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP,
        100,
        10,
        220,
        24,
        hwnd,
        HMENU(ID_NAME as isize as *mut _),
        hinst,
        None,
    );
    let _ = CreateWindowExW(
        WS_EX_CLIENTEDGE,
        edit_class,
        PCWSTR::null(),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(ES_UPPERCASE as u32),
        100,
        46,
        40,
        24,
        hwnd,
        HMENU(ID_SHORTCUT as isize as *mut _),
        hinst,
        None,
    );
    let _ = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        btn_class,
        w!("Choose..."),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP,
        100,
        82,
        100,
        28,
        hwnd,
        HMENU(ID_COLOR_BTN as isize as *mut _),
        hinst,
        None,
    );
    let _ = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        btn_class,
        w!("OK"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP,
        140,
        140,
        90,
        28,
        hwnd,
        HMENU(ID_OK as isize as *mut _),
        hinst,
        None,
    );
    let _ = CreateWindowExW(
        WINDOW_EX_STYLE(0),
        btn_class,
        w!("Cancel"),
        WS_CHILD | WS_VISIBLE | WS_TABSTOP,
        240,
        140,
        90,
        28,
        hwnd,
        HMENU(ID_CANCEL as isize as *mut _),
        hinst,
        None,
    );

    // Populate fields from CURRENT
    CURRENT.with(|c| {
        if let Some(def) = c.borrow().as_ref() {
            let name_w = to_wide(&def.name);
            SetWindowTextW(GetDlgItem(hwnd, ID_NAME).unwrap_or_default(), PCWSTR(name_w.as_ptr())).ok();
            let sc = to_wide(&def.shortcut.to_string());
            SetWindowTextW(GetDlgItem(hwnd, ID_SHORTCUT).unwrap_or_default(), PCWSTR(sc.as_ptr())).ok();
        }
    });
}

unsafe fn read_text(hwnd: HWND, id: i32) -> String {
    let h = match GetDlgItem(hwnd, id) {
        Ok(h) => h,
        Err(_) => return String::new(),
    };
    let len = GetWindowTextLengthW(h);
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; (len + 1) as usize];
    let read = GetWindowTextW(h, &mut buf);
    String::from_utf16_lossy(&buf[..read as usize])
}

fn validate(name: &str, shortcut: &str) -> std::result::Result<char, String> {
    if name.trim().is_empty() {
        return Err("Name darf nicht leer sein.".to_string());
    }
    if name.contains(',') {
        // tags.txt stores the names comma-separated.
        return Err("Name darf kein Komma enthalten.".to_string());
    }
    let mut chars = shortcut.chars();
    let first = chars.next().ok_or_else(|| "Shortcut fehlt.".to_string())?;
    if chars.next().is_some() {
        return Err("Shortcut: nur ein Buchstabe.".to_string());
    }
    let up = first.to_ascii_uppercase();
    if !up.is_ascii_alphabetic() {
        return Err("Shortcut: A-Z.".to_string());
    }
    if RESERVED_SHORTCUTS.contains(&up) {
        let list: String = RESERVED_SHORTCUTS
            .iter()
            .map(|c| c.to_string())
            .collect::<Vec<_>>()
            .join("/");
        return Err(format!("Shortcut reserviert ({}).", list));
    }
    Ok(up)
}

unsafe fn pick_color(hwnd: HWND) {
    let mut current_color: u32 = CURRENT.with(|c| {
        c.borrow()
            .as_ref()
            .map(|d| d.color)
            .unwrap_or(0xCCCCCC)
    });
    // ChooseColor uses 0x00BBGGRR; convert from 0x00RRGGBB
    let bgr = ((current_color & 0xFF) << 16)
        | (current_color & 0xFF00)
        | ((current_color >> 16) & 0xFF);
    let mut custom = [COLORREF(0u32); 16];
    let mut cc = CHOOSECOLORW {
        lStructSize: std::mem::size_of::<CHOOSECOLORW>() as u32,
        hwndOwner: hwnd,
        rgbResult: COLORREF(bgr),
        lpCustColors: custom.as_mut_ptr(),
        Flags: CC_FULLOPEN | CC_RGBINIT,
        ..Default::default()
    };
    if ChooseColorW(&mut cc).as_bool() {
        let bgr = cc.rgbResult.0;
        current_color = ((bgr & 0xFF) << 16)
            | (bgr & 0xFF00)
            | ((bgr >> 16) & 0xFF);
        CURRENT.with(|c| {
            if let Some(def) = c.borrow_mut().as_mut() {
                def.color = current_color & 0xFFFFFF;
            }
        });
    }
}

extern "system" fn edit_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_CREATE => {
                let hinst: HMODULE = GetModuleHandleW(None).unwrap_or_default();
                create_controls(hwnd, hinst);
                LRESULT(0)
            }
            WM_COMMAND => {
                let id = (wp.0 & 0xFFFF) as i32;
                match id {
                    ID_COLOR_BTN => pick_color(hwnd),
                    ID_OK => {
                        let name = read_text(hwnd, ID_NAME).trim().to_string();
                        let sc = read_text(hwnd, ID_SHORTCUT);
                        match validate(&name, &sc) {
                            Ok(shortcut) => {
                                let color = CURRENT.with(|c| {
                                    c.borrow()
                                        .as_ref()
                                        .map(|d| d.color)
                                        .unwrap_or(0xCCCCCC)
                                });
                                RESULT.with(|r| {
                                    *r.borrow_mut() = Some(TagDef { name, shortcut, color });
                                });
                                let _ = DestroyWindow(hwnd);
                            }
                            Err(err) => {
                                let msg_w = to_wide(&err);
                                MessageBoxW(
                                    hwnd,
                                    PCWSTR(msg_w.as_ptr()),
                                    w!("Tag"),
                                    MB_OK | MB_ICONWARNING,
                                );
                            }
                        }
                    }
                    ID_CANCEL => {
                        RESULT.with(|r| *r.borrow_mut() = None);
                        let _ = DestroyWindow(hwnd);
                    }
                    _ => return DefWindowProcW(hwnd, msg, wp, lp),
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                RESULT.with(|r| *r.borrow_mut() = None);
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
