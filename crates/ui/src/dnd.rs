use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use windows::core::{implement, HRESULT, PCWSTR};
use windows::Win32::Foundation::{
    BOOL, DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, S_OK,
};
use windows::Win32::System::Com::IDataObject;
use windows::Win32::System::Ole::{
    DoDragDrop, IDropSource, IDropSource_Impl, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK,
};
use windows::Win32::System::SystemServices::{MK_LBUTTON, MK_RBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_DataObject, ILCreateFromPathW, ILFree, IShellItemArray, SHCreateShellItemArrayFromIDLists,
};

#[implement(IDropSource)]
struct SimpleDropSource;

impl IDropSource_Impl for SimpleDropSource_Impl {
    fn QueryContinueDrag(&self, fescapepressed: BOOL, grfkeystate: MODIFIERKEYS_FLAGS) -> HRESULT {
        if fescapepressed.as_bool() || (grfkeystate & MK_RBUTTON).0 != 0 {
            return DRAGDROP_S_CANCEL;
        }
        if (grfkeystate & MK_LBUTTON).0 == 0 {
            return DRAGDROP_S_DROP;
        }
        S_OK
    }

    fn GiveFeedback(&self, _dweffect: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

struct PidlListGuard(Vec<*const ITEMIDLIST>);

impl Drop for PidlListGuard {
    fn drop(&mut self) {
        unsafe {
            for pidl in self.0.drain(..) {
                if !pidl.is_null() {
                    ILFree(Some(pidl));
                }
            }
        }
    }
}

/// Starts a native Win32 outbound OLE Drag & Drop session (`CF_HDROP` + `CFSTR_SHELLIDLIST`)
/// supporting files/folders across arbitrary directories and volumes without move semantics.
/// Caller MUST ensure OLE is initialized (`OleInitialize(None)`) and NO `RefCell` borrow on
/// `RUNTIME` is held while this modal loop runs.
pub fn start_file_drag(paths: &[String]) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    let mut pidls = PidlListGuard(Vec::with_capacity(paths.len()));
    unsafe {
        for path in paths {
            let wide: Vec<u16> = OsStr::new(path)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            let pidl = ILCreateFromPathW(PCWSTR(wide.as_ptr()));
            if !pidl.is_null() {
                pidls.0.push(pidl as *const ITEMIDLIST);
            }
        }
        if pidls.0.is_empty() {
            return Err("No valid files to drag".to_string());
        }
        let array: IShellItemArray = SHCreateShellItemArrayFromIDLists(&pidls.0)
            .map_err(|e| format!("SHCreateShellItemArrayFromIDLists: {e}"))?;
        let data_obj: IDataObject = array
            .BindToHandler(None, &BHID_DataObject)
            .map_err(|e| format!("BindToHandler(BHID_DataObject): {e}"))?;
        let drop_source: IDropSource = SimpleDropSource.into();
        let mut effect = DROPEFFECT(0);
        let _hr = DoDragDrop(
            &data_obj,
            &drop_source,
            DROPEFFECT_COPY | DROPEFFECT_LINK,
            &mut effect,
        );
    }
    Ok(())
}
