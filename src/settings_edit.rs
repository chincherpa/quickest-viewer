use windows::Win32::Foundation::HWND;

use crate::tags::TagDef;

pub fn show(_parent: HWND, _current: Option<TagDef>) -> Option<TagDef> {
    None
}
