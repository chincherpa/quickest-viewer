use std::cell::RefCell;

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::*;
use windows::Win32::UI::Controls::Dialogs::*;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::tags::{self, TagDef};

const ID_LIST: i32 = 1001;
const ID_ADD: i32 = 1002;
const ID_EDIT: i32 = 1003;
const ID_DEL: i32 = 1004;
const ID_OK: i32 = 1005;
const ID_CANCEL: i32 = 1006;

thread_local! {
    static EDITED: RefCell<Option<Vec<TagDef>>> = RefCell::new(None);
    static SAVED: RefCell<bool> = RefCell::new(false);
}

fn to_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn duplicate_check(
    defs: &[TagDef],
    candidate: &TagDef,
    skip_index: Option<usize>,
) -> Option<&'static str> {
    for (i, d) in defs.iter().enumerate() {
        if Some(i) == skip_index {
            continue;
        }
        if d.name.eq_ignore_ascii_case(&candidate.name) {
            return Some("Name bereits vergeben.");
        }
        if d.shortcut == candidate.shortcut {
            return Some("Shortcut bereits vergeben.");
        }
    }
    None
}

pub fn show(parent: HWND, current: &[TagDef]) -> Option<Vec<TagDef>> {
    EDITED.with(|e| *e.borrow_mut() = Some(current.to_vec()));
    SAVED.with(|s| *s.borrow_mut() = false);

    unsafe {
        let hinst: HMODULE = match GetModuleHandleW(None) {
            Ok(h) => h,
            Err(_) => return None,
        };
        let class_name = w!("qvSettingsWnd");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(settings_proc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hbrBackground: HBRUSH((COLOR_WINDOW.0 as usize + 1) as *mut _),
            lpszClassName: class_name,
            ..Default::default()
        };
        RegisterClassW(&wc); // ignore "already registered"

        let _ = EnableWindow(parent, false);

        let hwnd = match CreateWindowExW(
            WS_EX_DLGMODALFRAME,
            class_name,
            w!("Tags"),
            WS_CAPTION | WS_SYSMENU | WS_VISIBLE | WS_POPUP,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            520,
            360,
            parent,
            None,
            hinst,
            None,
        ) {
            Ok(h) => h,
            Err(_) => {
                let _ = EnableWindow(parent, true);
                return None;
            }
        };

        let mut msg = MSG::default();
        while IsWindow(hwnd).as_bool() && GetMessageW(&mut msg, None, 0, 0).into() {
            if !IsDialogMessageW(hwnd, &msg).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        let _ = EnableWindow(parent, true);
        let _ = SetForegroundWindow(parent);
    }

    let saved = SAVED.with(|s| *s.borrow());
    if saved {
        EDITED.with(|e| e.borrow_mut().take())
    } else {
        EDITED.with(|e| {
            e.borrow_mut().take();
        });
        None
    }
}

unsafe fn create_controls(hwnd: HWND, hinst: HMODULE) {
    let list_class = w!("SysListView32");
    let btn_class = w!("BUTTON");

    CreateWindowExW(
        WS_EX_CLIENTEDGE,
        list_class,
        PCWSTR::null(),
        WS_CHILD
            | WS_VISIBLE
            | WS_TABSTOP
            | WINDOW_STYLE((LVS_REPORT | LVS_SINGLESEL | LVS_SHOWSELALWAYS) as u32),
        10,
        10,
        380,
        310,
        hwnd,
        HMENU(ID_LIST as isize as *mut _),
        hinst,
        None,
    )
    .ok();

    let btn = |label: PCWSTR, id: i32, y: i32| {
        let _ = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            btn_class,
            label,
            WS_CHILD | WS_VISIBLE | WS_TABSTOP,
            400,
            y,
            100,
            28,
            hwnd,
            HMENU(id as isize as *mut _),
            hinst,
            None,
        );
    };
    btn(w!("Add"), ID_ADD, 10);
    btn(w!("Edit"), ID_EDIT, 44);
    btn(w!("Delete"), ID_DEL, 78);
    btn(w!("OK"), ID_OK, 260);
    btn(w!("Cancel"), ID_CANCEL, 294);

    // Configure ListView columns + extended style
    let list = GetDlgItem(hwnd, ID_LIST).unwrap_or_default();
    SendMessageW(
        list,
        LVM_SETEXTENDEDLISTVIEWSTYLE,
        WPARAM(0),
        LPARAM((LVS_EX_FULLROWSELECT | LVS_EX_GRIDLINES) as isize),
    );

    let add_col = |idx: i32, label: &str, w: i32| {
        let mut text = to_wide(label);
        let col = LVCOLUMNW {
            mask: LVCF_TEXT | LVCF_WIDTH | LVCF_SUBITEM,
            cx: w,
            pszText: PWSTR(text.as_mut_ptr()),
            iSubItem: idx,
            ..Default::default()
        };
        SendMessageW(
            list,
            LVM_INSERTCOLUMNW,
            WPARAM(idx as usize),
            LPARAM(&col as *const _ as isize),
        );
    };
    add_col(0, "Name", 200);
    add_col(1, "Shortcut", 80);
    add_col(2, "Color", 80);

    refresh_list(hwnd);
}

unsafe fn refresh_list(hwnd: HWND) {
    let list = match GetDlgItem(hwnd, ID_LIST) {
        Ok(h) => h,
        Err(_) => return,
    };
    SendMessageW(list, LVM_DELETEALLITEMS, WPARAM(0), LPARAM(0));
    EDITED.with(|e| {
        if let Some(defs) = e.borrow().as_ref() {
            for (i, d) in defs.iter().enumerate() {
                let mut name = to_wide(&d.name);
                let item = LVITEMW {
                    mask: LVIF_TEXT,
                    iItem: i as i32,
                    iSubItem: 0,
                    pszText: PWSTR(name.as_mut_ptr()),
                    ..Default::default()
                };
                SendMessageW(
                    list,
                    LVM_INSERTITEMW,
                    WPARAM(0),
                    LPARAM(&item as *const _ as isize),
                );
                let mut sc = to_wide(&d.shortcut.to_string());
                let sub1 = LVITEMW {
                    mask: LVIF_TEXT,
                    iItem: i as i32,
                    iSubItem: 1,
                    pszText: PWSTR(sc.as_mut_ptr()),
                    ..Default::default()
                };
                SendMessageW(
                    list,
                    LVM_SETITEMW,
                    WPARAM(0),
                    LPARAM(&sub1 as *const _ as isize),
                );
                let color_str = format!("#{:06X}", d.color & 0xFFFFFF);
                let mut col = to_wide(&color_str);
                let sub2 = LVITEMW {
                    mask: LVIF_TEXT,
                    iItem: i as i32,
                    iSubItem: 2,
                    pszText: PWSTR(col.as_mut_ptr()),
                    ..Default::default()
                };
                SendMessageW(
                    list,
                    LVM_SETITEMW,
                    WPARAM(0),
                    LPARAM(&sub2 as *const _ as isize),
                );
            }
        }
    });
}

unsafe fn selected_index(hwnd: HWND) -> Option<usize> {
    let list = GetDlgItem(hwnd, ID_LIST).ok()?;
    let res = SendMessageW(
        list,
        LVM_GETNEXTITEM,
        WPARAM(usize::MAX),
        LPARAM(LVNI_SELECTED as isize),
    );
    if res.0 < 0 {
        None
    } else {
        Some(res.0 as usize)
    }
}

extern "system" fn settings_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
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
                    ID_ADD => {
                        if let Some(new_def) = crate::settings_edit::show(hwnd, None) {
                            let err = EDITED.with(|e| {
                                e.borrow()
                                    .as_ref()
                                    .and_then(|v| duplicate_check(v, &new_def, None))
                            });
                            if let Some(msg) = err {
                                let w = to_wide(msg);
                                unsafe {
                                    MessageBoxW(hwnd, PCWSTR(w.as_ptr()), w!("Tag"), MB_OK | MB_ICONWARNING);
                                }
                            } else {
                                EDITED.with(|e| {
                                    if let Some(defs) = e.borrow_mut().as_mut() {
                                        defs.push(new_def);
                                    }
                                });
                                refresh_list(hwnd);
                            }
                        }
                    }
                    ID_EDIT => {
                        if let Some(idx) = selected_index(hwnd) {
                            let cur = EDITED.with(|e| {
                                e.borrow().as_ref().and_then(|v| v.get(idx).cloned())
                            });
                            if let Some(c) = cur {
                                if let Some(updated) = crate::settings_edit::show(hwnd, Some(c)) {
                                    let err = EDITED.with(|e| {
                                        e.borrow()
                                            .as_ref()
                                            .and_then(|v| duplicate_check(v, &updated, Some(idx)))
                                    });
                                    if let Some(msg) = err {
                                        let w = to_wide(msg);
                                        unsafe {
                                            MessageBoxW(hwnd, PCWSTR(w.as_ptr()), w!("Tag"), MB_OK | MB_ICONWARNING);
                                        }
                                    } else {
                                        EDITED.with(|e| {
                                            if let Some(defs) = e.borrow_mut().as_mut() {
                                                defs[idx] = updated;
                                            }
                                        });
                                        refresh_list(hwnd);
                                    }
                                }
                            }
                        }
                    }
                    ID_DEL => {
                        if let Some(idx) = selected_index(hwnd) {
                            EDITED.with(|e| {
                                if let Some(defs) = e.borrow_mut().as_mut() {
                                    if idx < defs.len() {
                                        defs.remove(idx);
                                    }
                                }
                            });
                            refresh_list(hwnd);
                        }
                    }
                    ID_OK => {
                        SAVED.with(|s| *s.borrow_mut() = true);
                        let _ = DestroyWindow(hwnd);
                    }
                    ID_CANCEL => {
                        SAVED.with(|s| *s.borrow_mut() = false);
                        let _ = DestroyWindow(hwnd);
                    }
                    _ => return DefWindowProcW(hwnd, msg, wp, lp),
                }
                LRESULT(0)
            }
            WM_NOTIFY => {
                let nmhdr = &*(lp.0 as *const NMHDR);
                if nmhdr.idFrom == ID_LIST as usize && nmhdr.code == NM_DBLCLK {
                    PostMessageW(
                        hwnd,
                        WM_COMMAND,
                        WPARAM(ID_EDIT as usize),
                        LPARAM(0),
                    )
                    .ok();
                }
                LRESULT(0)
            }
            WM_CLOSE => {
                SAVED.with(|s| *s.borrow_mut() = false);
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => LRESULT(0),
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
