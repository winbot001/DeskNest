//! Outbound OLE drag-and-drop: dragging dock items out to Explorer or other
//! drop targets as shell files (`CF_HDROP` + `Preferred DropEffect`).

use desknest_core::commands::DragOutcome;
use std::os::windows::ffi::OsStrExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use windows::Win32::Foundation::{
    DATA_S_SAMEFORMATETC, DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS,
    DV_E_FORMATETC, E_OUTOFMEMORY, GlobalFree, HANDLE, HGLOBAL, OLE_E_ADVISENOTSUPPORTED, POINT,
    S_OK,
};
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize, DATADIR_GET, DVASPECT_CONTENT,
    FORMATETC, IAdviseSink, IDataObject, IDataObject_Impl, IEnumFORMATETC, IEnumSTATDATA,
    STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalUnlock,
};
use windows::Win32::System::Ole::{
    CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_MOVE, DROPEFFECT_NONE, DoDragDrop,
    IDropSource, IDropSource_Impl, OleInitialize, OleUninitialize, ReleaseStgMedium,
};
use windows::Win32::System::SystemServices::{MK_LBUTTON, MK_RBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Shell::{DROPFILES, DragQueryFileW, HDROP};
use windows_core::{BOOL, HRESULT, Ref, implement, w};

fn preferred_effect_format() -> u16 {
    static FORMAT: std::sync::OnceLock<u16> = std::sync::OnceLock::new();
    *FORMAT.get_or_init(|| unsafe { RegisterClipboardFormatW(w!("Preferred DropEffect")) as u16 })
}

fn format_etc(format: u16) -> FORMATETC {
    FORMATETC {
        cfFormat: format,
        ptd: core::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    }
}

/// Allocates a zero-initialised movable `HGLOBAL` holding `bytes`.
unsafe fn global_from_bytes(bytes: &[u8]) -> Option<HGLOBAL> {
    let handle = unsafe { GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes.len()) }.ok()?;
    let pointer = unsafe { GlobalLock(handle) } as *mut u8;
    if pointer.is_null() {
        let _ = unsafe { GlobalFree(Some(handle)) };
        return None;
    }
    unsafe {
        core::ptr::copy_nonoverlapping(bytes.as_ptr(), pointer, bytes.len());
        let _ = GlobalUnlock(handle);
    }
    Some(handle)
}

/// `DROPFILES` header followed by the double-NUL-terminated wide path list.
fn hdrop_bytes(files: &[PathBuf]) -> Vec<u8> {
    let header = DROPFILES {
        pFiles: core::mem::size_of::<DROPFILES>() as u32,
        pt: POINT { x: 0, y: 0 },
        fNC: BOOL(0),
        fWide: BOOL(1),
    };
    let mut wide: Vec<u16> = Vec::new();
    for file in files {
        wide.extend(file.as_os_str().encode_wide());
        wide.push(0);
    }
    wide.push(0);
    let header_bytes = unsafe {
        core::slice::from_raw_parts(
            &header as *const DROPFILES as *const u8,
            core::mem::size_of::<DROPFILES>(),
        )
    };
    let mut bytes = Vec::with_capacity(header_bytes.len() + wide.len() * 2);
    bytes.extend_from_slice(header_bytes);
    for unit in wide {
        bytes.extend_from_slice(&unit.to_ne_bytes());
    }
    bytes
}

fn global_of(format: &FORMATETC, files: &[PathBuf], preferred: u32) -> Option<HGLOBAL> {
    if format.cfFormat == CF_HDROP.0 {
        unsafe { global_from_bytes(&hdrop_bytes(files)) }
    } else if format.cfFormat == preferred_effect_format() {
        unsafe { global_from_bytes(&preferred.to_ne_bytes()) }
    } else {
        None
    }
}

/// Publishes the selected vault paths to the system clipboard as a file list
/// (`CF_HDROP`). `cut` sets the preferred drop effect to move, mirroring
/// Explorer's Ctrl+X; otherwise it is a normal Ctrl+C copy.
pub fn clipboard_write_files(files: &[PathBuf], cut: bool) -> bool {
    if files.is_empty() {
        return false;
    }
    unsafe {
        if OpenClipboard(None).is_err() {
            return false;
        }
        let mut ok = false;
        if EmptyClipboard().is_ok()
            && let Some(hdrop) = global_from_bytes(&hdrop_bytes(files))
        {
            if SetClipboardData(CF_HDROP.0 as u32, Some(HANDLE(hdrop.0))).is_ok() {
                let effect = if cut {
                    DROPEFFECT_MOVE.0
                } else {
                    DROPEFFECT_COPY.0
                };
                if let Some(handle) = global_from_bytes(&effect.to_ne_bytes()) {
                    if SetClipboardData(preferred_effect_format() as u32, Some(HANDLE(handle.0)))
                        .is_ok()
                    {
                        ok = true;
                    } else {
                        let _ = GlobalFree(Some(handle));
                    }
                }
            } else {
                let _ = GlobalFree(Some(hdrop));
            }
        }
        let _ = CloseClipboard();
        ok
    }
}

/// Reads a file list from the system clipboard. The boolean is true when the
/// source asked for a move (Ctrl+X), false for a copy or an unknown effect.
pub fn clipboard_read_files() -> Option<(Vec<PathBuf>, bool)> {
    unsafe {
        if OpenClipboard(None).is_err() {
            return None;
        }
        let result = (|| -> Option<(Vec<PathBuf>, bool)> {
            if IsClipboardFormatAvailable(CF_HDROP.0 as u32).is_err() {
                return None;
            }
            let handle = GetClipboardData(CF_HDROP.0 as u32).ok()?;
            if handle.0.is_null() {
                return None;
            }
            let hdrop = HDROP(handle.0);
            let count = DragQueryFileW(hdrop, u32::MAX, None);
            let mut files = Vec::new();
            for index in 0..count {
                let len = DragQueryFileW(hdrop, index, None) as usize;
                if len == 0 {
                    continue;
                }
                let mut buffer = vec![0u16; len + 1];
                let written = DragQueryFileW(hdrop, index, Some(buffer.as_mut_slice())) as usize;
                if written > 0 {
                    buffer.truncate(written);
                    files.push(PathBuf::from(String::from_utf16_lossy(&buffer)));
                }
            }
            let mut cut = false;
            let effect_format = preferred_effect_format() as u32;
            if IsClipboardFormatAvailable(effect_format).is_ok()
                && let Ok(effect_handle) = GetClipboardData(effect_format)
                && !effect_handle.0.is_null()
            {
                let pointer = GlobalLock(HGLOBAL(effect_handle.0));
                if !pointer.is_null() {
                    cut = (*(pointer as *const u32) & DROPEFFECT_MOVE.0) != 0;
                    let _ = GlobalUnlock(HGLOBAL(effect_handle.0));
                }
            }
            Some((files, cut))
        })();
        let _ = CloseClipboard();
        result
    }
}

fn supports(format: &FORMATETC) -> bool {
    (format.tymed & TYMED_HGLOBAL.0 as u32) != 0
        && (format.cfFormat == CF_HDROP.0 || format.cfFormat == preferred_effect_format())
}

#[implement(IDataObject)]
struct DragData {
    files: Vec<PathBuf>,
    /// Effect the drag currently advertises as preferred; drop targets
    /// overwrite it through `SetData` when they choose move or copy.
    preferred: Arc<Mutex<u32>>,
}

impl IDataObject_Impl for DragData_Impl {
    fn GetData(&self, pformatetcin: *const FORMATETC) -> windows_core::Result<STGMEDIUM> {
        if pformatetcin.is_null() {
            return Err(DV_E_FORMATETC.into());
        }
        let format = unsafe { &*pformatetcin };
        if !supports(format) {
            return Err(DV_E_FORMATETC.into());
        }
        let preferred = self.preferred.lock().map(|value| *value).unwrap_or(0);
        let Some(handle) = global_of(format, &self.files, preferred) else {
            return Err(E_OUTOFMEMORY.into());
        };
        Ok(STGMEDIUM {
            tymed: TYMED_HGLOBAL.0 as u32,
            u: STGMEDIUM_0 { hGlobal: handle },
            pUnkForRelease: core::mem::ManuallyDrop::new(None),
        })
    }

    fn GetDataHere(
        &self,
        _pformatetc: *const FORMATETC,
        _pmedium: *mut STGMEDIUM,
    ) -> windows_core::Result<()> {
        Err(DV_E_FORMATETC.into())
    }

    fn QueryGetData(&self, pformatetc: *const FORMATETC) -> HRESULT {
        if pformatetc.is_null() {
            return DV_E_FORMATETC;
        }
        let format = unsafe { &*pformatetc };
        if supports(format) && !self.files.is_empty() {
            S_OK
        } else {
            DV_E_FORMATETC
        }
    }

    fn GetCanonicalFormatEtc(
        &self,
        pformatectin: *const FORMATETC,
        pformatetcout: *mut FORMATETC,
    ) -> HRESULT {
        if pformatectin.is_null() || pformatetcout.is_null() {
            return DV_E_FORMATETC;
        }
        unsafe {
            let mut canonical = *pformatectin;
            canonical.ptd = core::ptr::null_mut();
            *pformatetcout = canonical;
        }
        DATA_S_SAMEFORMATETC
    }

    fn SetData(
        &self,
        pformatetc: *const FORMATETC,
        pmedium: *const STGMEDIUM,
        frelease: BOOL,
    ) -> windows_core::Result<()> {
        if pformatetc.is_null() || pmedium.is_null() {
            return Err(DV_E_FORMATETC.into());
        }
        let format = unsafe { &*pformatetc };
        if format.cfFormat != preferred_effect_format() {
            return Err(DV_E_FORMATETC.into());
        }
        let mut medium = unsafe { core::ptr::read(pmedium) };
        let result = if medium.tymed == TYMED_HGLOBAL.0 as u32 {
            let handle = unsafe { medium.u.hGlobal };
            let pointer = unsafe { GlobalLock(handle) } as *const u32;
            if pointer.is_null() {
                Err(DV_E_FORMATETC.into())
            } else {
                let effect = unsafe { pointer.read_unaligned() };
                let _ = unsafe { GlobalUnlock(handle) };
                if let Ok(mut preferred) = self.preferred.lock() {
                    *preferred = effect;
                }
                Ok(())
            }
        } else {
            Err(DV_E_FORMATETC.into())
        };
        if frelease.as_bool() {
            unsafe { ReleaseStgMedium(&mut medium) };
        }
        result
    }

    fn EnumFormatEtc(&self, dwdirection: u32) -> windows_core::Result<IEnumFORMATETC> {
        if dwdirection != DATADIR_GET.0 as u32 {
            return Err(OLE_E_ADVISENOTSUPPORTED.into());
        }
        let formats = [
            format_etc(CF_HDROP.0),
            format_etc(preferred_effect_format()),
        ];
        unsafe { windows::Win32::UI::Shell::SHCreateStdEnumFmtEtc(&formats) }
    }

    fn DAdvise(
        &self,
        _pformatetc: *const FORMATETC,
        _advf: u32,
        _padvsink: Ref<IAdviseSink>,
    ) -> windows_core::Result<u32> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }

    fn DUnadvise(&self, _dwconnection: u32) -> windows_core::Result<()> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }

    fn EnumDAdvise(&self) -> windows_core::Result<IEnumSTATDATA> {
        Err(OLE_E_ADVISENOTSUPPORTED.into())
    }
}

#[implement(IDropSource)]
struct DragSource;

impl IDropSource_Impl for DragSource_Impl {
    fn QueryContinueDrag(&self, fescapepressed: BOOL, grfkeystate: MODIFIERKEYS_FLAGS) -> HRESULT {
        if fescapepressed.as_bool() {
            return DRAGDROP_S_CANCEL;
        }
        let pressed = grfkeystate.0 & (MK_LBUTTON.0 | MK_RBUTTON.0);
        if pressed == 0 {
            DRAGDROP_S_DROP
        } else {
            DRAGDROP_S_USEDEFAULTCURSORS
        }
    }

    fn GiveFeedback(&self, _dweffect: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

fn drag_on_thread(paths: Vec<PathBuf>, copy_only: bool) -> DragOutcome {
    if paths.is_empty() {
        return DragOutcome::Canceled;
    }
    unsafe {
        let mut ole_initialized = false;
        let mut com_initialized = false;
        if OleInitialize(None).is_ok() {
            ole_initialized = true;
        } else if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok() {
            com_initialized = true;
        } else {
            return DragOutcome::Canceled;
        }

        let initial = if copy_only {
            DROPEFFECT_COPY.0
        } else {
            DROPEFFECT_MOVE.0
        };
        let preferred = Arc::new(Mutex::new(initial));
        let data: IDataObject = DragData {
            files: paths,
            preferred: Arc::clone(&preferred),
        }
        .into();
        let source: IDropSource = DragSource.into();
        let allowed = if copy_only {
            DROPEFFECT_COPY
        } else {
            DROPEFFECT_COPY | DROPEFFECT_MOVE
        };
        let mut effect = DROPEFFECT_NONE;
        let result = DoDragDrop(&data, &source, allowed, &mut effect);

        let outcome = if result == DRAGDROP_S_DROP || result == S_OK {
            let preferred = preferred.lock().map(|value| *value).unwrap_or(0);
            let chosen = if preferred & DROPEFFECT_MOVE.0 != 0 && preferred & DROPEFFECT_COPY.0 == 0
            {
                DROPEFFECT_MOVE.0
            } else if preferred & DROPEFFECT_COPY.0 != 0 && preferred & DROPEFFECT_MOVE.0 == 0 {
                DROPEFFECT_COPY.0
            } else {
                effect.0
            };
            if chosen & DROPEFFECT_MOVE.0 != 0 {
                DragOutcome::Move
            } else if chosen & DROPEFFECT_COPY.0 != 0 {
                DragOutcome::Copy
            } else {
                DragOutcome::Canceled
            }
        } else {
            DragOutcome::Canceled
        };

        if ole_initialized {
            OleUninitialize();
        } else if com_initialized {
            CoUninitialize();
        }
        outcome
    }
}

/// Runs an outbound OLE drag of `paths` on a dedicated STA thread and blocks
/// until the user drops or cancels. Call this from a background executor.
pub fn drag_files_out(paths: Vec<PathBuf>, copy_only: bool) -> DragOutcome {
    std::thread::Builder::new()
        .name("desknest-drag".to_owned())
        .spawn(move || drag_on_thread(paths, copy_only))
        .ok()
        .and_then(|handle| handle.join().ok())
        .unwrap_or(DragOutcome::Canceled)
}
