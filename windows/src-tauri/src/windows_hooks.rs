use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use abacus_core::application::ThemeMode;
use serde::Serialize;
use tauri::WebviewWindow;

/// R29: Observable registration state for native Windows tray, global hotkey, and session-lock hooks.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct DesktopHooksStatus {
    pub supported: bool,
    pub tray_active: bool,
    pub hotkey_active: bool,
    pub session_lock_listener_active: bool,
    pub tray_error: Option<String>,
    pub hotkey_error: Option<String>,
    pub session_lock_error: Option<String>,
}

/// R29: Never hide the main window when the tray icon is unavailable.
pub fn should_minimize_to_tray_on_close(setting: bool, status: &DesktopHooksStatus) -> bool {
    setting && status.tray_active
}

#[derive(Default)]
struct DesktopHooksErrors {
    tray_error: Option<String>,
    hotkey_error: Option<String>,
    session_lock_error: Option<String>,
}

#[derive(Default)]
pub(crate) struct DesktopHooksRuntimeState {
    pub(crate) supported: AtomicBool,
    pub(crate) tray_active: AtomicBool,
    pub(crate) hotkey_active: AtomicBool,
    pub(crate) session_lock_listener_active: AtomicBool,
    pub(crate) last_requested_hotkey: AtomicBool,
    errors: Mutex<DesktopHooksErrors>,
}

impl DesktopHooksRuntimeState {
    fn from_status(status: DesktopHooksStatus) -> Self {
        Self {
            supported: AtomicBool::new(status.supported),
            tray_active: AtomicBool::new(status.tray_active),
            hotkey_active: AtomicBool::new(status.hotkey_active),
            session_lock_listener_active: AtomicBool::new(status.session_lock_listener_active),
            last_requested_hotkey: AtomicBool::new(false),
            errors: Mutex::new(DesktopHooksErrors {
                tray_error: status.tray_error,
                hotkey_error: status.hotkey_error,
                session_lock_error: status.session_lock_error,
            }),
        }
    }

    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    pub(crate) fn set_tray_status(&self, active: bool, err: Option<String>) {
        self.tray_active.store(active, Ordering::Release);
        if let Ok(mut g) = self.errors.lock() {
            g.tray_error = err;
        }
    }

    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    pub(crate) fn set_hotkey_status(&self, active: bool, err: Option<String>) {
        self.hotkey_active.store(active, Ordering::Release);
        if let Ok(mut g) = self.errors.lock() {
            g.hotkey_error = err;
        }
    }

    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    pub(crate) fn set_session_lock_status(&self, active: bool, err: Option<String>) {
        self.session_lock_listener_active
            .store(active, Ordering::Release);
        if let Ok(mut g) = self.errors.lock() {
            g.session_lock_error = err;
        }
    }

    fn snapshot(&self) -> DesktopHooksStatus {
        let (tray_error, hotkey_error, session_lock_error) = self
            .errors
            .lock()
            .map(|g| {
                (
                    g.tray_error.clone(),
                    g.hotkey_error.clone(),
                    g.session_lock_error.clone(),
                )
            })
            .unwrap_or_default();
        DesktopHooksStatus {
            supported: self.supported.load(Ordering::Acquire),
            tray_active: self.tray_active.load(Ordering::Acquire),
            hotkey_active: self.hotkey_active.load(Ordering::Acquire),
            session_lock_listener_active: self.session_lock_listener_active.load(Ordering::Acquire),
            tray_error,
            hotkey_error,
            session_lock_error,
        }
    }
}

/// Callbacks invoked by the unified Win32 desktop hooks window (zero-polling `GetMessageW` loop).
pub struct DesktopHookCallbacks {
    pub on_session_lock: Box<dyn Fn() + Send + Sync + 'static>,
    pub on_show_main: Box<dyn Fn() + Send + Sync + 'static>,
    pub on_quick_entry: Box<dyn Fn() + Send + Sync + 'static>,
    pub on_manual_lock: Box<dyn Fn() + Send + Sync + 'static>,
    pub on_exit: Box<dyn Fn() + Send + Sync + 'static>,
}

/// Cross-platform single-instance guard preventing concurrent desktop launches (W04).
pub struct SingleInstanceGuard {
    #[cfg(target_os = "windows")]
    handle: isize,
    #[cfg(not(target_os = "windows"))]
    _lock_file: std::fs::File,
}

#[cfg(target_os = "windows")]
fn fnv1a_64(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        hash ^= u64::from(b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

impl SingleInstanceGuard {
    /// Attempts to acquire the per-data-dir single-instance lock.
    /// Returns `None` if another instance already holds it (and brings the existing window forward on Windows).
    pub fn acquire(data_dir: &Path) -> Option<Self> {
        #[cfg(target_os = "windows")]
        {
            use windows::core::{w, HSTRING, PCWSTR};
            use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
            use windows::Win32::System::Threading::CreateMutexW;
            use windows::Win32::UI::WindowsAndMessaging::{
                FindWindowW, SetForegroundWindow, ShowWindow, SW_RESTORE,
            };

            let key = fnv1a_64(data_dir.to_string_lossy().as_bytes());
            let name = HSTRING::from(format!("Local\\AbacusDesktopSingleInstance_{key:016x}"));
            unsafe {
                let Ok(handle) = CreateMutexW(None, false, PCWSTR(name.as_ptr())) else {
                    return None;
                };
                if GetLastError() == ERROR_ALREADY_EXISTS {
                    if let Ok(hwnd) = FindWindowW(PCWSTR::null(), w!("Abacus")) {
                        let _ = ShowWindow(hwnd, SW_RESTORE);
                        let _ = SetForegroundWindow(hwnd);
                    }
                    let _ = windows::Win32::Foundation::CloseHandle(handle);
                    return None;
                }
                Some(Self {
                    handle: handle.0 as isize,
                })
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = std::fs::create_dir_all(data_dir);
            let lock_path = data_dir.join(".abacus-instance.lock");
            let file = std::fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(lock_path)
                .ok()?;
            match file.try_lock() {
                Ok(()) => Some(Self { _lock_file: file }),
                Err(_) => None,
            }
        }
    }
}

#[cfg(target_os = "windows")]
impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if self.handle != 0 {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(
                    windows::Win32::Foundation::HANDLE(self.handle as *mut _),
                );
            }
        }
    }
}

/// Handle to the unified background desktop hooks thread (tray icon, global hotkey, WTS lock).
#[derive(Default)]
pub struct DesktopHooksHandle {
    #[cfg(target_os = "windows")]
    hwnd: std::sync::Arc<std::sync::atomic::AtomicIsize>,
    state: Arc<DesktopHooksRuntimeState>,
}

impl DesktopHooksHandle {
    pub fn new_with_status(status: DesktopHooksStatus) -> Self {
        Self {
            #[cfg(target_os = "windows")]
            hwnd: Arc::new(std::sync::atomic::AtomicIsize::new(0)),
            state: Arc::new(DesktopHooksRuntimeState::from_status(status)),
        }
    }

    pub fn status(&self) -> DesktopHooksStatus {
        self.state.snapshot()
    }

    pub fn is_tray_active(&self) -> bool {
        self.state.tray_active.load(Ordering::Acquire)
    }

    pub fn last_requested_hotkey(&self) -> bool {
        self.state.last_requested_hotkey.load(Ordering::Acquire)
    }

    pub fn set_hotkey_enabled(&self, enabled: bool) {
        self.state
            .last_requested_hotkey
            .store(enabled, Ordering::Release);
        #[cfg(target_os = "windows")]
        {
            use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
            use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
            let raw = self.hwnd.load(std::sync::atomic::Ordering::Acquire);
            if raw != 0 {
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(raw as *mut _)),
                        windows_impl::WM_APP_SET_HOTKEY,
                        WPARAM(usize::from(enabled)),
                        LPARAM(0),
                    );
                }
            }
        }
    }

    pub fn set_tray_theme(&self, theme: ThemeMode) {
        #[cfg(target_os = "windows")]
        {
            use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
            use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
            let code = match theme {
                ThemeMode::System => 0_usize,
                ThemeMode::Warm => 1_usize,
                ThemeMode::Dark => 2_usize,
            };
            let raw = self.hwnd.load(std::sync::atomic::Ordering::Acquire);
            if raw != 0 {
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(raw as *mut _)),
                        windows_impl::WM_APP_UPDATE_TRAY_ICON,
                        WPARAM(code),
                        LPARAM(0),
                    );
                }
            }
        }
        #[cfg(not(target_os = "windows"))]
        {
            let _ = theme;
        }
    }

    pub fn shutdown(&self) {
        #[cfg(target_os = "windows")]
        {
            use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
            use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
            let raw = self.hwnd.swap(0, std::sync::atomic::Ordering::AcqRel);
            if raw != 0 {
                unsafe {
                    let _ = PostMessageW(
                        Some(HWND(raw as *mut _)),
                        windows_impl::WM_APP_SHUTDOWN,
                        WPARAM(0),
                        LPARAM(0),
                    );
                }
            }
        }
    }
}

/// Applies window capture protection (`WDA_EXCLUDEFROMCAPTURE` on Windows; platform equivalent
/// via Tauri's `set_content_protected` elsewhere).
pub fn apply_content_protection(window: &WebviewWindow, protected: bool) {
    let _ = window.set_content_protected(protected);
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Foundation::HWND;
        use windows::Win32::UI::WindowsAndMessaging::{
            SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
        };
        if let Ok(raw_hwnd) = window.hwnd() {
            let hwnd = HWND(raw_hwnd.0);
            let affinity = if protected {
                WDA_EXCLUDEFROMCAPTURE
            } else {
                WDA_NONE
            };
            unsafe {
                let _ = SetWindowDisplayAffinity(hwnd, affinity);
            }
        }
    }
}

#[cfg(target_os = "windows")]
mod windows_impl {
    use std::sync::atomic::{AtomicIsize, Ordering};
    use std::sync::{Arc, OnceLock};

    use abacus_core::application::ThemeMode;
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{
        GetLastError, ERROR_CLASS_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, WPARAM,
    };
    use windows::Win32::System::RemoteDesktop::{
        WTSRegisterSessionNotification, NOTIFY_FOR_THIS_SESSION,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::{
        RegisterHotKey, UnregisterHotKey, MOD_ALT, MOD_NOREPEAT, MOD_SHIFT,
    };
    use windows::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
        NOTIFYICONDATAW,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreateIconFromResourceEx, CreatePopupMenu, CreateWindowExW, DefWindowProcW,
        DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW,
        PostQuitMessage, RegisterClassW, SetForegroundWindow, TrackPopupMenu, TranslateMessage,
        CS_GLOBALCLASS, HICON, LR_DEFAULTCOLOR, MF_SEPARATOR, MF_STRING, MSG, TPM_BOTTOMALIGN,
        TPM_LEFTALIGN, WINDOW_EX_STYLE, WM_APP, WM_COMMAND, WM_DESTROY, WM_HOTKEY,
        WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_RBUTTONUP, WM_WTSSESSION_CHANGE, WNDCLASSW,
        WS_OVERLAPPED, WTS_SESSION_LOCK,
    };

    use super::{DesktopHookCallbacks, DesktopHooksHandle, DesktopHooksRuntimeState};
    use crate::theme_icons::theme_tray_png_bytes;

    pub const WM_APP_TRAY: u32 = WM_APP + 1;
    pub const WM_APP_UPDATE_TRAY_ICON: u32 = WM_APP + 2;
    pub const WM_APP_SET_HOTKEY: u32 = WM_APP + 3;
    pub const WM_APP_SHUTDOWN: u32 = WM_APP + 4;

    const HOTKEY_ID: i32 = 1;
    const VK_K: u32 = 0x4B;
    const TRAY_UID: u32 = 1;
    const CMD_SHOW_MAIN: usize = 1001;
    const CMD_QUICK_ENTRY: usize = 1002;
    const CMD_LOCK_NOW: usize = 1003;
    const CMD_EXIT: usize = 1004;

    static CALLBACKS: OnceLock<Arc<DesktopHookCallbacks>> = OnceLock::new();
    static HOOK_STATE: OnceLock<Arc<DesktopHooksRuntimeState>> = OnceLock::new();

    unsafe fn create_hicon_from_png(theme: ThemeMode) -> HICON {
        let bytes = theme_tray_png_bytes(theme);
        CreateIconFromResourceEx(bytes, true, 0x0003_0000, 32, 32, LR_DEFAULTCOLOR)
            .unwrap_or_default()
    }

    fn build_notify_data(hwnd: HWND, hicon: HICON) -> NOTIFYICONDATAW {
        let mut tip = [0_u16; 128];
        let text = "Abacus - 离线记账";
        for (i, ch) in text.encode_utf16().take(127).enumerate() {
            tip[i] = ch;
        }
        NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_UID,
            uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
            uCallbackMessage: WM_APP_TRAY,
            hIcon: hicon,
            szTip: tip,
            ..Default::default()
        }
    }

    unsafe fn show_tray_menu(hwnd: HWND) {
        let Ok(menu) = CreatePopupMenu() else {
            return;
        };
        let _ = AppendMenuW(menu, MF_STRING, CMD_SHOW_MAIN, w!("显示主窗口"));
        let _ = AppendMenuW(menu, MF_STRING, CMD_QUICK_ENTRY, w!("记一笔 (Alt+Shift+K)"));
        let _ = AppendMenuW(menu, MF_STRING, CMD_LOCK_NOW, w!("立即锁定"));
        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
        let _ = AppendMenuW(menu, MF_STRING, CMD_EXIT, w!("退出"));

        let mut pt = POINT::default();
        let _ = GetCursorPos(&mut pt);
        let _ = SetForegroundWindow(hwnd);
        let _ = TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_BOTTOMALIGN,
            pt.x,
            pt.y,
            None,
            hwnd,
            None,
        );
        let _ = DestroyMenu(menu);
    }

    unsafe extern "system" fn wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_WTSSESSION_CHANGE if wparam.0 as u32 == WTS_SESSION_LOCK => {
                if let Some(cb) = CALLBACKS.get() {
                    (cb.on_session_lock)();
                }
                LRESULT(0)
            }
            WM_HOTKEY if wparam.0 as i32 == HOTKEY_ID => {
                if let Some(cb) = CALLBACKS.get() {
                    (cb.on_quick_entry)();
                }
                LRESULT(0)
            }
            WM_APP_TRAY => {
                let ev = lparam.0 as u32;
                if ev == WM_LBUTTONUP || ev == WM_LBUTTONDBLCLK {
                    if let Some(cb) = CALLBACKS.get() {
                        (cb.on_show_main)();
                    }
                } else if ev == WM_RBUTTONUP {
                    show_tray_menu(hwnd);
                }
                LRESULT(0)
            }
            WM_COMMAND => {
                let cmd = wparam.0 & 0xFFFF;
                if let Some(cb) = CALLBACKS.get() {
                    match cmd {
                        CMD_SHOW_MAIN => (cb.on_show_main)(),
                        CMD_QUICK_ENTRY => (cb.on_quick_entry)(),
                        CMD_LOCK_NOW => (cb.on_manual_lock)(),
                        CMD_EXIT => (cb.on_exit)(),
                        _ => {}
                    }
                }
                LRESULT(0)
            }
            WM_APP_UPDATE_TRAY_ICON => {
                let theme = match wparam.0 {
                    1 => ThemeMode::Warm,
                    2 => ThemeMode::Dark,
                    _ => ThemeMode::System,
                };
                let hicon = create_hicon_from_png(theme);
                let nid = build_notify_data(hwnd, hicon);
                let ok = Shell_NotifyIconW(NIM_MODIFY, &nid).as_bool()
                    || Shell_NotifyIconW(NIM_ADD, &nid).as_bool();
                if let Some(st) = HOOK_STATE.get() {
                    if ok {
                        st.set_tray_status(true, None);
                    } else {
                        st.set_tray_status(
                            false,
                            Some("系统托盘图标更新或重新注册失败".to_owned()),
                        );
                    }
                }
                if !hicon.is_invalid() {
                    let _ = DestroyIcon(hicon);
                }
                LRESULT(0)
            }
            WM_APP_SET_HOTKEY => {
                let enable = wparam.0 != 0;
                let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID);
                if enable {
                    let res = RegisterHotKey(
                        Some(hwnd),
                        HOTKEY_ID,
                        MOD_ALT | MOD_SHIFT | MOD_NOREPEAT,
                        VK_K,
                    );
                    if let Some(st) = HOOK_STATE.get() {
                        match res {
                            Ok(()) => st.set_hotkey_status(true, None),
                            Err(e) => st.set_hotkey_status(
                                false,
                                Some(format!(
                                    "全局热键 Alt+Shift+K 注册失败（可能被其他程序占用）：{e}"
                                )),
                            ),
                        }
                    }
                } else if let Some(st) = HOOK_STATE.get() {
                    st.set_hotkey_status(false, None);
                }
                LRESULT(0)
            }
            WM_APP_SHUTDOWN => {
                let nid = build_notify_data(hwnd, HICON::default());
                let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
                let _ = UnregisterHotKey(Some(hwnd), HOTKEY_ID);
                if let Some(st) = HOOK_STATE.get() {
                    st.set_tray_status(false, None);
                    st.set_hotkey_status(false, None);
                    st.set_session_lock_status(false, None);
                }
                let _ = DestroyWindow(hwnd);
                LRESULT(0)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    pub fn start(
        initial_theme: ThemeMode,
        initial_hotkey_enabled: bool,
        callbacks: DesktopHookCallbacks,
    ) -> DesktopHooksHandle {
        let _ = CALLBACKS.set(Arc::new(callbacks));
        let state = Arc::new(DesktopHooksRuntimeState::default());
        state.supported.store(true, Ordering::Release);
        state
            .last_requested_hotkey
            .store(initial_hotkey_enabled, Ordering::Release);
        let shared_state = HOOK_STATE.get_or_init(|| Arc::clone(&state)).clone();
        shared_state.supported.store(true, Ordering::Release);
        shared_state
            .last_requested_hotkey
            .store(initial_hotkey_enabled, Ordering::Release);
        let state_writer = Arc::clone(&shared_state);

        let hwnd_slot = Arc::new(AtomicIsize::new(0));
        let hwnd_writer = Arc::clone(&hwnd_slot);

        let _ = std::thread::Builder::new()
            .name("abacus-win32-hooks".to_owned())
            .spawn(move || unsafe {
                let class_name = w!("AbacusDesktopHooksWindow");
                let wc = WNDCLASSW {
                    style: CS_GLOBALCLASS,
                    lpfnWndProc: Some(wnd_proc),
                    lpszClassName: class_name,
                    ..Default::default()
                };
                let atom = RegisterClassW(&wc);
                if atom == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                    let msg = format!("注册桌面钩子窗口类失败：{:?}", GetLastError());
                    state_writer.set_tray_status(false, Some(msg.clone()));
                    state_writer.set_hotkey_status(false, Some(msg.clone()));
                    state_writer.set_session_lock_status(false, Some(msg));
                    return;
                }
                let hwnd = match CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    class_name,
                    class_name,
                    WS_OVERLAPPED,
                    0,
                    0,
                    0,
                    0,
                    None,
                    None,
                    None,
                    None,
                ) {
                    Ok(h) => h,
                    Err(e) => {
                        let msg = format!("创建桌面钩子窗口失败：{e}");
                        state_writer.set_tray_status(false, Some(msg.clone()));
                        state_writer.set_hotkey_status(false, Some(msg.clone()));
                        state_writer.set_session_lock_status(false, Some(msg));
                        return;
                    }
                };
                hwnd_writer.store(hwnd.0 as isize, Ordering::Release);

                match WTSRegisterSessionNotification(hwnd, NOTIFY_FOR_THIS_SESSION) {
                    Ok(()) => state_writer.set_session_lock_status(true, None),
                    Err(e) => state_writer
                        .set_session_lock_status(false, Some(format!("系统锁屏通知注册失败：{e}"))),
                }

                let hicon = create_hicon_from_png(initial_theme);
                let nid = build_notify_data(hwnd, hicon);
                if Shell_NotifyIconW(NIM_ADD, &nid).as_bool() {
                    state_writer.set_tray_status(true, None);
                } else {
                    state_writer.set_tray_status(
                        false,
                        Some("系统托盘图标注册失败，关闭主窗口将直接退出应用".to_owned()),
                    );
                }
                if !hicon.is_invalid() {
                    let _ = DestroyIcon(hicon);
                }

                // R30: Read the latest requested hotkey flag after publishing `hwnd` so an early
                // auto-unlock toggle before `CreateWindowExW` completes is never lost.
                if state_writer.last_requested_hotkey.load(Ordering::Acquire) {
                    match RegisterHotKey(
                        Some(hwnd),
                        HOTKEY_ID,
                        MOD_ALT | MOD_SHIFT | MOD_NOREPEAT,
                        VK_K,
                    ) {
                        Ok(()) => state_writer.set_hotkey_status(true, None),
                        Err(e) => state_writer.set_hotkey_status(
                            false,
                            Some(format!(
                                "全局热键 Alt+Shift+K 注册失败（可能被其他程序占用）：{e}"
                            )),
                        ),
                    }
                } else {
                    state_writer.set_hotkey_status(false, None);
                }

                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            });

        DesktopHooksHandle {
            hwnd: hwnd_slot,
            state: shared_state,
        }
    }
}

pub fn start_desktop_hooks(
    initial_theme: ThemeMode,
    initial_hotkey_enabled: bool,
    callbacks: DesktopHookCallbacks,
) -> DesktopHooksHandle {
    #[cfg(target_os = "windows")]
    {
        windows_impl::start(initial_theme, initial_hotkey_enabled, callbacks)
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (initial_theme, initial_hotkey_enabled, callbacks);
        DesktopHooksHandle::default()
    }
}

/// Opens a native directory picker dialog (Win32 `IFileOpenDialog` on Windows, `osascript` on macOS).
pub fn pick_directory(prompt: &str) -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        use windows::core::PWSTR;
        use windows::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
            COINIT_APARTMENTTHREADED,
        };
        use windows::Win32::UI::Shell::{
            FileOpenDialog, IFileOpenDialog, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS,
            SIGDN_FILESYSPATH,
        };
        let _ = prompt;
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let res: windows::core::Result<Option<String>> = (|| {
                let dialog: IFileOpenDialog =
                    CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
                let mut opts = dialog.GetOptions()?;
                opts |= FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM;
                dialog.SetOptions(opts)?;
                if dialog.Show(None).is_err() {
                    return Ok(None);
                }
                let item = dialog.GetResult()?;
                let raw: PWSTR = item.GetDisplayName(SIGDN_FILESYSPATH)?;
                let s = raw.to_string().ok();
                CoTaskMemFree(Some(raw.0.cast()));
                Ok(s)
            })();
            CoUninitialize();
            res.ok().flatten()
        }
    }
    #[cfg(target_os = "macos")]
    {
        let escaped = prompt.replace('"', "\\\"");
        let script = format!("POSIX path of (choose folder with prompt \"{escaped}\")");
        run_osascript(&script)
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        let _ = prompt;
        None
    }
}

pub fn pick_backup_file(prompt: &str) -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        use windows::core::{w, PWSTR};
        use windows::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
            COINIT_APARTMENTTHREADED,
        };
        use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
        use windows::Win32::UI::Shell::{
            FileOpenDialog, IFileOpenDialog, FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM,
            SIGDN_FILESYSPATH,
        };
        let _ = prompt;
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let res: windows::core::Result<Option<String>> = (|| {
                let dialog: IFileOpenDialog =
                    CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
                let mut opts = dialog.GetOptions()?;
                opts |= FOS_FILEMUSTEXIST | FOS_FORCEFILESYSTEM;
                dialog.SetOptions(opts)?;
                let specs = [COMDLG_FILTERSPEC {
                    pszName: w!("Abacus 加密备份 (*.abacusbackup)"),
                    pszSpec: w!("*.abacusbackup"),
                }];
                let _ = dialog.SetFileTypes(&specs);
                if dialog.Show(None).is_err() {
                    return Ok(None);
                }
                let item = dialog.GetResult()?;
                let raw: PWSTR = item.GetDisplayName(SIGDN_FILESYSPATH)?;
                let s = raw.to_string().ok();
                CoTaskMemFree(Some(raw.0.cast()));
                Ok(s)
            })();
            CoUninitialize();
            res.ok().flatten()
        }
    }
    #[cfg(target_os = "macos")]
    {
        let escaped = prompt.replace('"', "\\\"");
        let script = format!("POSIX path of (choose file with prompt \"{escaped}\")");
        run_osascript(&script)
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        let _ = prompt;
        None
    }
}

pub fn pick_save_file(prompt: &str, default_name: &str) -> Option<String> {
    #[cfg(target_os = "windows")]
    {
        use windows::core::{HSTRING, PWSTR};
        use windows::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
            COINIT_APARTMENTTHREADED,
        };
        use windows::Win32::UI::Shell::{
            FileSaveDialog, IFileSaveDialog, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT,
            SIGDN_FILESYSPATH,
        };
        let _ = prompt;
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let res: windows::core::Result<Option<String>> = (|| {
                let dialog: IFileSaveDialog =
                    CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)?;
                let mut opts = dialog.GetOptions()?;
                opts |= FOS_FORCEFILESYSTEM | FOS_OVERWRITEPROMPT;
                dialog.SetOptions(opts)?;
                let _ = dialog.SetFileName(&HSTRING::from(default_name));
                if dialog.Show(None).is_err() {
                    return Ok(None);
                }
                let item = dialog.GetResult()?;
                let raw: PWSTR = item.GetDisplayName(SIGDN_FILESYSPATH)?;
                let s = raw.to_string().ok();
                CoTaskMemFree(Some(raw.0.cast()));
                Ok(s)
            })();
            CoUninitialize();
            res.ok().flatten()
        }
    }
    #[cfg(target_os = "macos")]
    {
        let ep = prompt.replace('"', "\\\"");
        let en = default_name.replace('"', "\\\"");
        let script =
            format!("POSIX path of (choose file name with prompt \"{ep}\" default name \"{en}\")");
        run_osascript(&script)
    }
    #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
    {
        let _ = (prompt, default_name);
        None
    }
}

#[cfg(target_os = "macos")]
fn run_osascript(script: &str) -> Option<String> {
    let out = std::process::Command::new("osascript")
        .args(["-e", script])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let s = String::from_utf8(out.stdout).ok()?.trim().to_owned();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}
