use std::path::PathBuf;

use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
    CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::{
    FOS_FORCEFILESYSTEM, FOS_NOCHANGEDIR, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS, FileOpenDialog,
    IFileOpenDialog, SIGDN_FILESYSPATH,
};
use windows::core::PCWSTR;

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Opens the native Windows 11 `IFileOpenDialog` in folder-picker mode (`FOS_PICKFOLDERS`).
/// Must be called off the GPUI UI thread so the modal dialog never freezes rendering.
pub fn pick_folder_dialog(title: &str) -> Option<PathBuf> {
    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let should_uninit = hr.is_ok();

        let result = (|| -> Option<PathBuf> {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
            let opts = dialog.GetOptions().ok()?;
            dialog
                .SetOptions(
                    opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST | FOS_NOCHANGEDIR,
                )
                .ok()?;
            let title_w = to_wide_null(title);
            let _ = dialog.SetTitle(PCWSTR(title_w.as_ptr()));

            dialog.Show(None).ok()?;
            let item = dialog.GetResult().ok()?;
            let display_name = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path_str = display_name.to_string().ok();
            CoTaskMemFree(Some(display_name.0 as *const _));
            path_str.map(PathBuf::from)
        })();

        if should_uninit {
            CoUninitialize();
        }
        result
    }
}
