//! Explorer context menu handler for the batch-rename feature.
//!
//! Implements the `IExplorerCommand` ({A08CE4D0-FA25-44AB-B57C-C7B1C323E0B9})
//! shell verb interface — the one Windows 11's *new* context menu requires
//! (registry `*\shell` verbs only ever appear under "Show more options", and
//! their `SubCommands` cascades render as empty popups there). A handler
//! registered under `*\ShellEx\ContextMenuHandler` shows the cascade in both
//! the new menu and the classic one.
//!
//! The object is stateless: Explorer passes the current selection as an
//! `IShellItemArray` to `GetState`/`Invoke`, so nothing has to be cached.
//! Leaf commands launch `imageedit.exe --batch-rename=<mode> <paths...>`
//! (the exe lives next to this DLL); the app's IPC handoff merges repeated
//! invocations into the one open rename window.

use std::cell::Cell;
use std::sync::Mutex;

use windows::core::{
    implement, Error, IUnknown, Interface, Ref, Result, BOOL, GUID, HRESULT, PCWSTR, PWSTR,
};
use windows::Win32::Foundation::{
    CLASS_E_NOAGGREGATION, E_INVALIDARG, E_NOINTERFACE, E_NOTIMPL, E_POINTER, S_FALSE, S_OK,
};
use windows::Win32::System::Com::{
    CoTaskMemAlloc, CoTaskMemFree, IBindCtx, IClassFactory, IClassFactory_Impl, IDataObject,
    IServiceProvider,
};
use windows::Win32::System::Ole::{IObjectWithSite, IObjectWithSite_Impl};
use windows::Win32::System::Registry::HKEY;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    IContextMenu, IContextMenu_Impl, IEnumExplorerCommand, IEnumExplorerCommand_Impl,
    IExplorerCommand, IExplorerCommand_Impl, IFolderView2, IShellBrowser, IShellExtInit,
    IShellExtInit_Impl, IShellItem, IShellItemArray, IShellView,
    SHCreateShellItemArrayFromDataObject, CMINVOKECOMMANDINFO, SIGDN_FILESYSPATH,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, InsertMenuW, HMENU, MF_BYPOSITION, MF_POPUP, MF_STRING,
};

/// CLSID of `ImageEdit.BatchRenameMenu`. Keep in sync with
/// `installer/imageedit.nsi` (CTX_CLSID) and `crates/ui/src/rename/mod.rs`.
pub const CLSID_CTXMENU_STR: &str = "{9F3D2A7C-5B1E-4C8A-A6D0-7E2F4B9C1D58}";
pub const CLSID_CTXMENU: GUID = GUID::from_u128(0x9f3d2a7c_5b1e_4c8a_a6d0_7e2f4b9c1d58);

struct CmdDef {
    title: &'static str,
    tooltip: &'static str,
    /// "" for the root (cascade) command.
    mode: &'static str,
    guid: GUID,
}

const ROOT: CmdDef = CmdDef {
    title: "批量重命名",
    tooltip: "按规则批量重命名选中的文件",
    mode: "",
    guid: CLSID_CTXMENU,
};

const SUBS: [CmdDef; 4] = [
    CmdDef {
        title: "数字序列",
        tooltip: "按序号重命名（IMG_001、IMG_002…）",
        mode: "sort",
        guid: GUID::from_u128(0x9f3d2a7c_5b1e_4c8a_a6d0_7e2f4b9c1d59),
    },
    CmdDef {
        title: "加前缀",
        tooltip: "为文件名添加统一前缀",
        mode: "prefix",
        guid: GUID::from_u128(0x9f3d2a7c_5b1e_4c8a_a6d0_7e2f4b9c1d5a),
    },
    CmdDef {
        title: "加后缀",
        tooltip: "为文件名添加统一后缀",
        mode: "suffix",
        guid: GUID::from_u128(0x9f3d2a7c_5b1e_4c8a_a6d0_7e2f4b9c1d5b),
    },
    CmdDef {
        title: "正则匹配替换命名",
        tooltip: "用正则表达式匹配并替换文件名",
        mode: "regex",
        guid: GUID::from_u128(0x9f3d2a7c_5b1e_4c8a_a6d0_7e2f4b9c1d5c),
    },
];

// ---------------------------------------------------------------------------
// IExplorerCommand
// ---------------------------------------------------------------------------

#[implement(IExplorerCommand, IContextMenu, IObjectWithSite, IShellExtInit)]
pub struct Cmd {
    def: &'static CmdDef,
    site: Mutex<Option<IUnknown>>,
    /// Selection data object handed to us by the classic menu via
    /// `IShellExtInit::Initialize` before `QueryContextMenu`/`InvokeCommand`.
    dataobj: Mutex<Option<IDataObject>>,
    /// `idcmdfirst` from the last `QueryContextMenu`; menu ids we append
    /// are `verb_base + i + 1` and the shell hands that id back verbatim.
    verb_base: Cell<u32>,
}

impl Cmd {
    pub fn root() -> Self {
        Self {
            def: &ROOT,
            site: Mutex::new(None),
            dataobj: Mutex::new(None),
            verb_base: Cell::new(0),
        }
    }
    fn of(def: &'static CmdDef) -> Self {
        Self {
            def,
            site: Mutex::new(None),
            dataobj: Mutex::new(None),
            verb_base: Cell::new(0),
        }
    }
}

fn cmdlog(s: &str) {
    crate::log_line(&format!("[ctxmenu] {s}"));
}

impl IExplorerCommand_Impl for Cmd_Impl {
    fn GetTitle(&self, _psiitemarray: Ref<'_, IShellItemArray>) -> Result<PWSTR> {
        cmdlog(&format!("GetTitle({})", self.def.mode));
        Ok(alloc_pwstr(self.def.title))
    }

    fn GetIcon(&self, _psiitemarray: Ref<'_, IShellItemArray>) -> Result<PWSTR> {
        // "path,index" resource string; empty when the exe is not beside us.
        let s = match exe_path() {
            Some(exe) => format!("{exe},0"),
            None => String::new(),
        };
        Ok(alloc_pwstr(&s))
    }

    fn GetToolTip(&self, _psiitemarray: Ref<'_, IShellItemArray>) -> Result<PWSTR> {
        Ok(alloc_pwstr(self.def.tooltip))
    }

    fn GetCanonicalName(&self) -> Result<GUID> {
        cmdlog(&format!(
            "GetCanonicalName({}) -> {:?}",
            self.def.mode, self.def.guid
        ));
        Ok(self.def.guid)
    }

    fn GetState(&self, _psiitemarray: Ref<'_, IShellItemArray>, _foktobeslow: BOOL) -> Result<u32> {
        // ECS_ENABLED: the window is always available once the exe is there.
        cmdlog(&format!("GetState({}) -> 0", self.def.mode));
        Ok(0)
    }

    fn Invoke(
        &self,
        psiitemarray: Ref<'_, IShellItemArray>,
        _pbc: Ref<'_, IBindCtx>,
    ) -> Result<()> {
        cmdlog(&format!("Invoke({})", self.def.mode));
        if self.def.mode.is_empty() {
            // The root command only cascades; Explorer never invokes it.
            return Err(Error::from_hresult(E_NOTIMPL));
        }
        let array = psiitemarray.ok()?;
        let paths = collect_paths(&array)?;
        launch(&paths, self.def.mode);
        Ok(())
    }

    fn GetFlags(&self) -> Result<u32> {
        // The root cascades: without ECF_HASSUBCOMMANDS (0x1) Explorer
        // renders it as a leaf and never calls EnumSubCommands.
        let flags = if self.def.mode.is_empty() { 0x1 } else { 0 };
        cmdlog(&format!("GetFlags({}) -> {:#x}", self.def.mode, flags));
        Ok(flags)
    }

    fn EnumSubCommands(&self) -> Result<IEnumExplorerCommand> {
        cmdlog(&format!("EnumSubCommands({})", self.def.mode));
        if !self.def.mode.is_empty() {
            return Err(Error::from_hresult(E_NOTIMPL)); // leaf
        }
        let items: Vec<IExplorerCommand> = SUBS.iter().map(|d| Cmd::of(d).into()).collect();
        Ok(CmdEnum {
            items,
            pos: Cell::new(0),
        }
        .into())
    }
}

// ---------------------------------------------------------------------------
// IShellExtInit — the classic menu calls Initialize (passing the selection
// as a data object) *before* QueryContextMenu; handlers lacking this
// interface are loaded, probed, and then dropped without a menu call.
// ---------------------------------------------------------------------------

impl IShellExtInit_Impl for Cmd_Impl {
    fn Initialize(
        &self,
        _pidlfolder: *const ITEMIDLIST,
        pdtobj: Ref<'_, IDataObject>,
        _hkeyprogid: HKEY,
    ) -> Result<()> {
        cmdlog("IShellExtInit::Initialize");
        let obj = pdtobj.ok().ok().cloned();
        *self.dataobj.lock().unwrap() = obj;
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// IObjectWithSite — the shell hands us the folder view site; the classic
// menu's IContextMenu path needs it to recover the current selection.
// ---------------------------------------------------------------------------

impl IObjectWithSite_Impl for Cmd_Impl {
    fn SetSite(&self, punksite: Ref<'_, IUnknown>) -> Result<()> {
        cmdlog(&format!("SetSite({})", self.def.mode));
        let site = punksite.ok().ok().cloned();
        *self.site.lock().unwrap() = site;
        Ok(())
    }

    fn GetSite(&self, riid: *const GUID, ppvsite: *mut *mut core::ffi::c_void) -> Result<()> {
        let site = self.site.lock().unwrap().clone();
        match site {
            Some(s) => unsafe { s.query(riid, ppvsite) }.ok()?,
            None => return Err(Error::from_hresult(E_NOINTERFACE)),
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// IContextMenu — the classic ("Show more options") menu QIs this interface
// first for `ContextMenuHandlers` slots; without it the handler is dropped.
// ---------------------------------------------------------------------------

impl IContextMenu_Impl for Cmd_Impl {
    fn QueryContextMenu(
        &self,
        hmenu: HMENU,
        indexmenu: u32,
        idcmdfirst: u32,
        _idcmdlast: u32,
        uflags: u32,
    ) -> HRESULT {
        cmdlog(&format!(
            "QueryContextMenu(idx={indexmenu}, first={idcmdfirst})"
        ));
        if !self.def.mode.is_empty() {
            return S_OK; // child objects never serve the classic menu
        }
        self.verb_base.set(idcmdfirst);
        unsafe {
            let popup = match CreatePopupMenu() {
                Ok(p) => p,
                Err(_) => return S_OK,
            };
            for (i, s) in SUBS.iter().enumerate() {
                let w = wide(&s.title);
                // Menu ids must start at idcmdfirst + 1 (idcmdfirst itself
                // is reserved by the host); the shell later hands this exact
                // id back as the verb in InvokeCommand.
                let _ = AppendMenuW(
                    popup,
                    MF_STRING,
                    (idcmdfirst as usize) + i + 1,
                    PCWSTR(w.as_ptr()),
                );
            }
            let w = wide(ROOT.title);
            let _ = InsertMenuW(
                hmenu,
                indexmenu,
                MF_BYPOSITION | MF_POPUP,
                popup.0 as usize,
                PCWSTR(w.as_ptr()),
            );
        }
        // MAKE_HRESULT(SEVERITY_SUCCESS, 0, next free verb id)
        HRESULT(((idcmdfirst + SUBS.len() as u32 + 1) & 0xFFFF) as i32)
    }

    fn InvokeCommand(&self, pici: *const CMINVOKECOMMANDINFO) -> Result<()> {
        cmdlog("IContextMenu::InvokeCommand");
        if pici.is_null() {
            return Err(Error::from_hresult(E_INVALIDARG));
        }
        let info = unsafe { &*pici };
        let verb = info.lpVerb.0 as usize;
        if verb >> 16 != 0 {
            return Err(Error::from_hresult(E_INVALIDARG)); // string verbs unused
        }
        let v = verb & 0xFFFF;
        let base = self.verb_base.get() as usize;
        // Explorer hands back the offset from idcmdfirst (1-based, since our
        // ids are base+1..base+N); some hosts pass the raw menu id instead.
        let idx = if v > base {
            v - base - 1
        } else {
            v.wrapping_sub(1)
        };
        let Some(sub) = SUBS.get(idx) else {
            cmdlog(&format!("InvokeCommand: bad verb {verb} (base {base})"));
            return Err(Error::from_hresult(E_INVALIDARG));
        };
        // C5：崩溃域隔离 —— 这个 DLL 被加载进 explorer.exe，任何 panic 冒泡
        // 都会把资源管理器整个带走。selection / launch 全部包在 catch_unwind
        // 里，异常转成 E_FAIL 并记日志，explorer 只看到一次失败的菜单调用。
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let paths = self
                .selection_from_dataobj()
                .or_else(|_| self.selection_paths())
                .unwrap_or_default();
            launch(&paths, sub.mode);
        }));
        if outcome.is_err() {
            cmdlog("InvokeCommand: panic caught (explorer protected)");
            return Err(Error::from_hresult(windows::core::HRESULT(
                0x8000_4005u32 as i32,
            ))); // E_FAIL
        }
        Ok(())
    }

    fn GetCommandString(
        &self,
        idcmd: usize,
        uflags: u32,
        _pwreserved: *const u32,
        csz: windows::core::PSTR,
        cchmax: u32,
    ) -> Result<()> {
        if !self.def.mode.is_empty() {
            return Err(Error::from_hresult(E_NOTIMPL));
        }
        let base = self.verb_base.get() as usize;
        let idx = if idcmd > base {
            idcmd - base - 1
        } else {
            idcmd.wrapping_sub(1)
        };
        let Some(sub) = SUBS.get(idx) else {
            return Err(Error::from_hresult(E_INVALIDARG));
        };
        match uflags {
            0 => write_ansi(csz, cchmax, sub.mode),  // GCS_VERBA
            1 => write_ansi(csz, cchmax, sub.title), // GCS_HELPTEXTA (ASCII-ish)
            4 => write_wide(csz, cchmax, sub.mode),  // GCS_VERBW
            5 => write_wide(csz, cchmax, sub.title), // GCS_HELPTEXTW
            _ => Err(Error::from_hresult(E_NOTIMPL)),
        }
    }
}

// ---------------------------------------------------------------------------
// IEnumExplorerCommand
// ---------------------------------------------------------------------------

#[implement(IEnumExplorerCommand)]
struct CmdEnum {
    items: Vec<IExplorerCommand>,
    pos: Cell<u32>,
}

impl IEnumExplorerCommand_Impl for CmdEnum_Impl {
    fn Next(
        &self,
        celt: u32,
        puicommand: *mut Option<IExplorerCommand>,
        pceltfetched: *mut u32,
    ) -> HRESULT {
        if puicommand.is_null() {
            return E_POINTER;
        }
        let mut fetched = 0u32;
        while fetched < celt {
            let i = self.pos.get() as usize;
            let Some(item) = self.items.get(i) else { break };
            // write() transfers a new owned reference to the caller.
            unsafe { puicommand.add(fetched as usize).write(Some(item.clone())) };
            self.pos.set(i as u32 + 1);
            fetched += 1;
        }
        if !pceltfetched.is_null() {
            unsafe { *pceltfetched = fetched };
        }
        if fetched == celt {
            S_OK
        } else {
            S_FALSE
        }
    }

    fn Skip(&self, celt: u32) -> Result<()> {
        self.pos.set(self.pos.get() + celt);
        Ok(())
    }

    fn Reset(&self) -> Result<()> {
        self.pos.set(0);
        Ok(())
    }

    fn Clone(&self) -> Result<IEnumExplorerCommand> {
        Ok(CmdEnum {
            items: self.items.clone(),
            pos: Cell::new(self.pos.get()),
        }
        .into())
    }
}

// ---------------------------------------------------------------------------
// Class factory (created by Explorer via CoCreateInstance on CLSID_CTXMENU)
// ---------------------------------------------------------------------------

#[implement(IClassFactory)]
pub struct CtxFactory;

impl IClassFactory_Impl for CtxFactory_Impl {
    fn CreateInstance(
        &self,
        punkouter: Ref<'_, windows::core::IUnknown>,
        riid: *const GUID,
        ppvobject: *mut *mut core::ffi::c_void,
    ) -> Result<()> {
        if punkouter.ok().is_ok() {
            return Err(Error::from_hresult(CLASS_E_NOAGGREGATION));
        }
        cmdlog(&format!("CreateInstance riid={:?}", unsafe { *riid }));
        let unknown: windows::core::IUnknown = Cmd::root().into();
        let hr = unsafe { unknown.query(riid, ppvobject) };
        cmdlog(&format!("CreateInstance QI -> {hr:?}"));
        hr.ok()?;
        Ok(())
    }

    fn LockServer(&self, _flock: BOOL) -> Result<()> {
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Copy a Rust string into a `CoTaskMemAlloc` buffer (the shell frees it).
fn alloc_pwstr(s: &str) -> PWSTR {
    let wide = wide(s);
    unsafe {
        let p = CoTaskMemAlloc(wide.len() * 2) as *mut u16;
        if p.is_null() {
            return PWSTR::null();
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
        PWSTR(p)
    }
}

/// UTF-16 with trailing NUL.
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn write_wide(csz: windows::core::PSTR, cchmax: u32, s: &str) -> Result<()> {
    let dst = csz.0 as *mut u16;
    if dst.is_null() || cchmax == 0 {
        return Err(Error::from_hresult(E_POINTER));
    }
    let src: Vec<u16> = s.encode_utf16().collect();
    let n = src.len().min(cchmax as usize - 1);
    unsafe {
        std::ptr::copy_nonoverlapping(src.as_ptr(), dst, n);
        *dst.add(n) = 0;
    }
    Ok(())
}

fn write_ansi(csz: windows::core::PSTR, cchmax: u32, s: &str) -> Result<()> {
    if csz.0.is_null() || cchmax == 0 {
        return Err(Error::from_hresult(E_POINTER));
    }
    let src = s.as_bytes();
    let n = src.len().min(cchmax as usize - 1);
    unsafe {
        std::ptr::copy_nonoverlapping(src.as_ptr(), csz.0, n);
        *csz.0.add(n) = 0;
    }
    Ok(())
}

impl Cmd {
    /// The selection the classic menu passed to `IShellExtInit::Initialize`.
    fn selection_from_dataobj(&self) -> Result<Vec<String>> {
        let obj = self
            .dataobj
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| Error::from_hresult(E_NOINTERFACE))?;
        let array = unsafe { SHCreateShellItemArrayFromDataObject(&obj) }?;
        collect_paths(&array)
    }

    /// Recover the current selection through the site the shell gave us:
    /// IServiceProvider -> SID_IShellBrowser -> IShellView::GetSelection.
    fn selection_paths(&self) -> Result<Vec<String>> {
        let site = self
            .site
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| Error::from_hresult(E_NOINTERFACE))?;
        let sp: IServiceProvider = site.cast()?;
        let browser: IShellBrowser = unsafe { sp.QueryService(&IShellBrowser::IID) }?;
        let view: IShellView = unsafe { browser.QueryActiveShellView()? };
        let fv2: IFolderView2 = view.cast()?;
        let array: IShellItemArray = unsafe { fv2.GetSelection(false)? };
        collect_paths(&array)
    }
}

fn collect_paths(array: &IShellItemArray) -> Result<Vec<String>> {
    let count = unsafe { array.GetCount()? };
    let mut out = Vec::with_capacity(count as usize);
    for i in 0..count {
        let item: IShellItem = unsafe { array.GetItemAt(i)? };
        let name = unsafe { item.GetDisplayName(SIGDN_FILESYSPATH)? };
        let s = unsafe { name.to_string() };
        unsafe { CoTaskMemFree(Some(name.as_ptr() as *const core::ffi::c_void)) };
        if let Ok(s) = s {
            if !s.is_empty() {
                out.push(s);
            }
        }
    }
    Ok(out)
}

fn exe_path() -> Option<String> {
    let dll = crate::current_dll_path()?;
    let dir = std::path::Path::new(&dll).parent()?;
    let exe = dir.join("imageedit.exe");
    exe.exists().then(|| exe.to_string_lossy().to_string())
}

fn launch(paths: &[String], mode: &str) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let Some(exe) = exe_path() else {
        cmdlog("launch: no exe_path");
        return;
    };
    cmdlog(&format!(
        "launch: {exe} --batch-rename={mode} ({} paths)",
        paths.len()
    ));
    let mut cmd = std::process::Command::new(&exe);
    cmd.creation_flags(CREATE_NO_WINDOW)
        .arg(format!("--batch-rename={mode}"));
    for p in paths {
        cmd.arg(p);
    }
    // Detached spawn; failures are invisible by design (the app itself
    // reports anything the user needs to know about).
    if let Err(e) = cmd.spawn() {
        cmdlog(&format!("launch failed: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn title(cmd: &IExplorerCommand) -> String {
        unsafe {
            let p = cmd.GetTitle(None::<&IShellItemArray>).unwrap();
            let s = p.to_string().unwrap();
            CoTaskMemFree(Some(p.as_ptr() as *const core::ffi::c_void));
            s
        }
    }

    #[test]
    fn root_cascades_four_subcommands() {
        let cmd: IExplorerCommand = Cmd::root().into();
        assert_eq!(title(&cmd), "批量重命名");
        let state = unsafe { cmd.GetState(None::<&IShellItemArray>, false) }.unwrap();
        assert_eq!(state, 0); // ECS_ENABLED

        let enum_ = unsafe { cmd.EnumSubCommands() }.unwrap();
        let mut got: Vec<String> = Vec::new();
        loop {
            let mut slot: [Option<IExplorerCommand>; 1] = [None];
            let hr = unsafe { enum_.Next(&mut slot, None) };
            match slot[0].take() {
                Some(c) => got.push(title(&c)),
                None => {
                    let _ = hr;
                    break;
                }
            }
        }
        assert_eq!(
            got,
            vec!["数字序列", "加前缀", "加后缀", "正则匹配替换命名"]
        );
    }

    #[test]
    fn leaf_has_no_subcommands() {
        let cmd: IExplorerCommand = Cmd::of(&SUBS[0]).into();
        assert_eq!(title(&cmd), "数字序列");
        assert!(unsafe { cmd.EnumSubCommands() }.is_err());
    }

    #[test]
    fn canonical_names_are_unique() {
        let root: IExplorerCommand = Cmd::root().into();
        let mut guids = vec![unsafe { root.GetCanonicalName() }.unwrap()];
        for d in SUBS.iter() {
            let c: IExplorerCommand = Cmd::of(d).into();
            guids.push(unsafe { c.GetCanonicalName() }.unwrap());
        }
        for i in 0..guids.len() {
            for j in i + 1..guids.len() {
                assert_ne!(guids[i], guids[j]);
            }
        }
    }
}
