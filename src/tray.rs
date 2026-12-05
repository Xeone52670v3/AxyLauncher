#[cfg(target_os = "linux")]
mod linux_tray {
    use crate::icon::render_logo_argb32_be;
    use ksni::blocking::TrayMethods;
    use std::sync::{Arc, Mutex};

    #[derive(Clone)]
    struct LauncherTray {
        status_label: String,
        icon_64: Vec<u8>,
        icon_32: Vec<u8>,
        on_activate: Arc<dyn Fn() + Send + Sync>,
    }

    impl ksni::Tray for LauncherTray {
        fn id(&self) -> String {
            "axylauncher".to_string()
        }

        fn category(&self) -> ksni::Category {
            ksni::Category::ApplicationStatus
        }

        fn title(&self) -> String {
            "AxyLauncher".to_string()
        }

        // Leave `icon_name` empty so all Linux StatusNotifierItem panels (KDE Plasma, Waybar,
        // GNOME AppIndicator, XFCE, Cinnamon) always render `icon_pixmap` directly!
        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            vec![
                ksni::Icon {
                    width: 64,
                    height: 64,
                    data: self.icon_64.clone(),
                },
                ksni::Icon {
                    width: 32,
                    height: 32,
                    data: self.icon_32.clone(),
                },
            ]
        }

        fn activate(&mut self, _x: i32, _y: i32) {
            (self.on_activate)();
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            use ksni::menu::*;
            let header = if self.status_label.trim().is_empty() {
                "AxyLauncher".to_string()
            } else {
                format!("AxyLauncher — {}", self.status_label)
            };
            let open_label = crate::i18n::translate_current("Открыть AxyLauncher").to_string();
            let quit_label = crate::i18n::translate_current("Выход").to_string();
            vec![
                StandardItem {
                    label: header,
                    enabled: false,
                    ..Default::default()
                }
                .into(),
                MenuItem::Separator,
                StandardItem {
                    label: open_label,
                    activate: Box::new(|this: &mut Self| {
                        (this.on_activate)();
                    }),
                    ..Default::default()
                }
                .into(),
                StandardItem {
                    label: quit_label,
                    activate: Box::new(|_this: &mut Self| {
                        let _ = slint::invoke_from_event_loop(|| {
                            let _ = slint::quit_event_loop();
                        });
                    }),
                    ..Default::default()
                }
                .into(),
            ]
        }
    }

    #[derive(Clone)]
    pub struct TrayController {
        handle: Arc<Mutex<Option<ksni::blocking::Handle<LauncherTray>>>>,
        on_activate: Arc<dyn Fn() + Send + Sync>,
    }

    impl TrayController {
        pub fn new(enabled: bool, on_activate: Arc<dyn Fn() + Send + Sync>) -> Self {
            let ctrl = Self {
                handle: Arc::new(Mutex::new(None)),
                on_activate,
            };
            ctrl.set_enabled(enabled, crate::i18n::translate_current("Готов"));
            ctrl
        }

        pub fn set_enabled(&self, enabled: bool, status_label: &str) {
            let mut guard = self.handle.lock().unwrap();
            if enabled {
                if let Some(ref h) = *guard {
                    if !h.is_closed() {
                        let s = status_label.to_string();
                        let _ = h.update(move |t| {
                            t.status_label = s;
                        });
                        return;
                    }
                }
                let tray = LauncherTray {
                    status_label: status_label.to_string(),
                    icon_64: render_logo_argb32_be(64),
                    icon_32: render_logo_argb32_be(32),
                    on_activate: self.on_activate.clone(),
                };
                let spawned = tray
                    .clone()
                    .spawn()
                    .or_else(|_| tray.disable_dbus_name(true).spawn())
                    .ok();
                *guard = spawned;
            } else if let Some(h) = guard.take() {
                h.shutdown();
            }
        }

        #[allow(dead_code)]
        pub fn update_status(&self, status_label: &str) {
            let guard = self.handle.lock().unwrap();
            if let Some(ref h) = *guard {
                let s = status_label.to_string();
                let _ = h.update(move |t| {
                    t.status_label = s;
                });
            }
        }

        pub fn refresh_labels(&self) {
            let guard = self.handle.lock().unwrap();
            if let Some(ref h) = *guard {
                let ready = crate::i18n::translate_current("Готов").to_string();
                let _ = h.update(move |t| {
                    if t.status_label.trim().is_empty() {
                        t.status_label = ready;
                    }
                });
            }
        }
    }
}

#[cfg(target_os = "windows")]
mod windows_tray {
    use crate::icon::{encode_png_rgba, render_logo_rgba};
    use std::ffi::c_void;
    use std::ptr;
    use std::sync::{Arc, Mutex};

    type Hwnd = *mut c_void;
    type Hinstance = *mut c_void;
    type Hicon = *mut c_void;
    type Hmenu = *mut c_void;
    type Hbrush = *mut c_void;
    type Hcursor = *mut c_void;
    type Wparam = usize;
    type Lparam = isize;
    type Lresult = isize;
    type Bool = i32;
    type Dword = u32;
    type Uint = u32;

    const WM_USER: Uint = 0x0400;
    const WM_TRAYICON: Uint = WM_USER + 1;
    const WM_TRAY_UPDATE: Uint = WM_USER + 2;
    const WM_TRAY_QUIT: Uint = WM_USER + 3;
    const WM_COMMAND: Uint = 0x0111;
    const WM_LBUTTONUP: Uint = 0x0202;
    const WM_LBUTTONDBLCLK: Uint = 0x0203;
    const WM_RBUTTONUP: Uint = 0x0205;
    const WM_CONTEXTMENU: Uint = 0x007B;
    const WM_DESTROY: Uint = 0x0002;
    const WM_NULL: Uint = 0x0000;

    const NIM_ADD: Dword = 0x0000_0000;
    const NIM_MODIFY: Dword = 0x0000_0001;
    const NIM_DELETE: Dword = 0x0000_0002;

    const NIF_MESSAGE: Uint = 0x0000_0001;
    const NIF_ICON: Uint = 0x0000_0002;
    const NIF_TIP: Uint = 0x0000_0004;

    const MF_STRING: Uint = 0x0000_0000;
    const MF_SEPARATOR: Uint = 0x0000_0800;
    const MF_GRAYED: Uint = 0x0000_0001;
    const TPM_RIGHTBUTTON: Uint = 0x0002;
    const TPM_RETURNCMD: Uint = 0x0100;
    const TPM_NONOTIFY: Uint = 0x0080;

    const IDM_OPEN: usize = 1001;
    const IDM_QUIT: usize = 1002;
    const GWLP_USERDATA: i32 = -21;

    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    struct Msg {
        hwnd: Hwnd,
        message: Uint,
        wparam: Wparam,
        lparam: Lparam,
        time: Dword,
        pt: Point,
    }

    #[repr(C)]
    struct WndClassW {
        style: Uint,
        lpfn_wnd_proc: unsafe extern "system" fn(Hwnd, Uint, Wparam, Lparam) -> Lresult,
        cb_cls_extra: i32,
        cb_wnd_extra: i32,
        h_instance: Hinstance,
        h_icon: Hicon,
        h_cursor: Hcursor,
        hbr_background: Hbrush,
        lpsz_menu_name: *const u16,
        lpsz_class_name: *const u16,
    }

    #[repr(C)]
    struct NotifyIconDataW {
        cb_size: Dword,
        hwnd: Hwnd,
        u_id: Uint,
        u_flags: Uint,
        u_callback_message: Uint,
        h_icon: Hicon,
        sz_tip: [u16; 128],
        dw_state: Dword,
        dw_state_mask: Dword,
        sz_info: [u16; 256],
        u_timeout_or_version: Uint,
        sz_info_title: [u16; 64],
        dw_info_flags: Dword,
        guid_item: [u8; 16],
        h_balloon_icon: Hicon,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(lp_module_name: *const u16) -> Hinstance;
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassW(lp_wnd_class: *const WndClassW) -> u16;
        fn CreateWindowExW(
            dw_ex_style: Dword,
            lp_class_name: *const u16,
            lp_window_name: *const u16,
            dw_style: Dword,
            x: i32,
            y: i32,
            n_width: i32,
            n_height: i32,
            h_wnd_parent: Hwnd,
            h_menu: Hmenu,
            h_instance: Hinstance,
            lp_param: *mut c_void,
        ) -> Hwnd;
        fn DestroyWindow(hwnd: Hwnd) -> Bool;
        fn DefWindowProcW(hwnd: Hwnd, msg: Uint, wparam: Wparam, lparam: Lparam) -> Lresult;
        fn GetMessageW(lp_msg: *mut Msg, hwnd: Hwnd, w_msg_filter_min: Uint, w_msg_filter_max: Uint) -> Bool;
        fn TranslateMessage(lp_msg: *const Msg) -> Bool;
        fn DispatchMessageW(lp_msg: *const Msg) -> Lresult;
        fn PostMessageW(hwnd: Hwnd, msg: Uint, wparam: Wparam, lparam: Lparam) -> Bool;
        fn PostQuitMessage(n_exit_code: i32);
        fn SetWindowLongPtrW(hwnd: Hwnd, n_index: i32, dw_new_long: isize) -> isize;
        fn GetWindowLongPtrW(hwnd: Hwnd, n_index: i32) -> isize;
        fn CreatePopupMenu() -> Hmenu;
        fn AppendMenuW(h_menu: Hmenu, u_flags: Uint, u_id_new_item: usize, lp_new_item: *const u16) -> Bool;
        fn TrackPopupMenu(
            h_menu: Hmenu,
            u_flags: Uint,
            x: i32,
            y: i32,
            n_reserved: i32,
            hwnd: Hwnd,
            prc_rect: *const c_void,
        ) -> Bool;
        fn DestroyMenu(h_menu: Hmenu) -> Bool;
        fn GetCursorPos(lp_point: *mut Point) -> Bool;
        fn SetForegroundWindow(hwnd: Hwnd) -> Bool;
        fn CreateIconFromResourceEx(
            presbits: *const u8,
            dw_res_size: Dword,
            f_icon: Bool,
            dw_ver: Dword,
            cx_desired: i32,
            cy_desired: i32,
            flags: Uint,
        ) -> Hicon;
        fn DestroyIcon(h_icon: Hicon) -> Bool;
    }

    #[link(name = "shell32")]
    extern "system" {
        fn Shell_NotifyIconW(dw_message: Dword, lp_data: *mut NotifyIconDataW) -> Bool;
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn fill_tip(buf: &mut [u16; 128], text: &str) {
        buf.fill(0);
        for (i, ch) in text.encode_utf16().take(127).enumerate() {
            buf[i] = ch;
        }
    }

    struct SharedTrayState {
        status_label: Mutex<String>,
        on_activate: Arc<dyn Fn() + Send + Sync>,
    }

    struct WinTrayContext {
        state: Arc<SharedTrayState>,
        nid: NotifyIconDataW,
    }

    unsafe extern "system" fn tray_wnd_proc(
        hwnd: Hwnd,
        msg: Uint,
        wparam: Wparam,
        lparam: Lparam,
    ) -> Lresult {
        let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WinTrayContext;
        if msg == WM_TRAYICON && !ptr.is_null() {
            let ctx = &*ptr;
            let event = (lparam as u32) & 0xFFFF;
            if event == WM_LBUTTONUP || event == WM_LBUTTONDBLCLK {
                (ctx.state.on_activate)();
                return 0;
            }
            if event == WM_RBUTTONUP || event == WM_CONTEXTMENU {
                let hmenu = CreatePopupMenu();
                if !hmenu.is_null() {
                    let status = ctx.state.status_label.lock().unwrap().clone();
                    let header = if status.trim().is_empty() {
                        "AxyLauncher".to_string()
                    } else {
                        format!("AxyLauncher — {}", status)
                    };
                    let open_label =
                        crate::i18n::translate_current("Открыть AxyLauncher").to_string();
                    let quit_label = crate::i18n::translate_current("Выход").to_string();

                    let w_header = to_wide(&header);
                    let w_open = to_wide(&open_label);
                    let w_quit = to_wide(&quit_label);

                    AppendMenuW(hmenu, MF_STRING | MF_GRAYED, 0, w_header.as_ptr());
                    AppendMenuW(hmenu, MF_SEPARATOR, 0, ptr::null());
                    AppendMenuW(hmenu, MF_STRING, IDM_OPEN, w_open.as_ptr());
                    AppendMenuW(hmenu, MF_STRING, IDM_QUIT, w_quit.as_ptr());

                    let mut pt = Point { x: 0, y: 0 };
                    GetCursorPos(&mut pt);
                    SetForegroundWindow(hwnd);
                    let cmd = TrackPopupMenu(
                        hmenu,
                        TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY,
                        pt.x,
                        pt.y,
                        0,
                        hwnd,
                        ptr::null(),
                    );
                    PostMessageW(hwnd, WM_NULL, 0, 0);
                    DestroyMenu(hmenu);

                    if cmd as usize == IDM_OPEN {
                        (ctx.state.on_activate)();
                    } else if cmd as usize == IDM_QUIT {
                        let _ = slint::invoke_from_event_loop(|| {
                            let _ = slint::quit_event_loop();
                        });
                    }
                }
                return 0;
            }
        } else if msg == WM_TRAY_UPDATE && !ptr.is_null() {
            let ctx = &mut *ptr;
            let status = ctx.state.status_label.lock().unwrap().clone();
            let tip = if status.trim().is_empty() {
                "AxyLauncher".to_string()
            } else {
                format!("AxyLauncher — {}", status)
            };
            ctx.nid.u_flags = NIF_TIP;
            fill_tip(&mut ctx.nid.sz_tip, &tip);
            Shell_NotifyIconW(NIM_MODIFY, &mut ctx.nid);
            return 0;
        } else if msg == WM_TRAY_QUIT {
            DestroyWindow(hwnd);
            return 0;
        } else if msg == WM_COMMAND && !ptr.is_null() {
            let ctx = &*ptr;
            let id = wparam & 0xFFFF;
            if id == IDM_OPEN {
                (ctx.state.on_activate)();
            } else if id == IDM_QUIT {
                let _ = slint::invoke_from_event_loop(|| {
                    let _ = slint::quit_event_loop();
                });
            }
            return 0;
        } else if msg == WM_DESTROY {
            if !ptr.is_null() {
                let mut ctx = Box::from_raw(ptr);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                Shell_NotifyIconW(NIM_DELETE, &mut ctx.nid);
                if !ctx.nid.h_icon.is_null() {
                    DestroyIcon(ctx.nid.h_icon);
                }
            }
            PostQuitMessage(0);
            return 0;
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    struct ActiveTray {
        hwnd: usize,
        state: Arc<SharedTrayState>,
    }

    impl Drop for ActiveTray {
        fn drop(&mut self) {
            if self.hwnd != 0 {
                unsafe {
                    PostMessageW(self.hwnd as Hwnd, WM_TRAY_QUIT, 0, 0);
                }
            }
        }
    }

    #[derive(Clone)]
    pub struct TrayController {
        active: Arc<Mutex<Option<ActiveTray>>>,
        on_activate: Arc<dyn Fn() + Send + Sync>,
    }

    impl TrayController {
        pub fn new(enabled: bool, on_activate: Arc<dyn Fn() + Send + Sync>) -> Self {
            let ctrl = Self {
                active: Arc::new(Mutex::new(None)),
                on_activate,
            };
            ctrl.set_enabled(enabled, crate::i18n::translate_current("Готов"));
            ctrl
        }

        pub fn set_enabled(&self, enabled: bool, status_label: &str) {
            let mut guard = self.active.lock().unwrap();
            if enabled {
                if let Some(ref tray) = *guard {
                    *tray.state.status_label.lock().unwrap() = status_label.to_string();
                    unsafe {
                        PostMessageW(tray.hwnd as Hwnd, WM_TRAY_UPDATE, 0, 0);
                    }
                    return;
                }

                let state = Arc::new(SharedTrayState {
                    status_label: Mutex::new(status_label.to_string()),
                    on_activate: self.on_activate.clone(),
                });
                let state_thread = state.clone();
                let (tx, rx) = std::sync::mpsc::channel::<usize>();

                let _ = std::thread::Builder::new()
                    .name("axylauncher-win-tray".to_string())
                    .spawn(move || unsafe {
                        let hinst = GetModuleHandleW(ptr::null());
                        let class_name = to_wide("AxyLauncherTrayWndClass");
                        let wc = WndClassW {
                            style: 0,
                            lpfn_wnd_proc: tray_wnd_proc,
                            cb_cls_extra: 0,
                            cb_wnd_extra: 0,
                            h_instance: hinst,
                            h_icon: ptr::null_mut(),
                            h_cursor: ptr::null_mut(),
                            hbr_background: ptr::null_mut(),
                            lpsz_menu_name: ptr::null(),
                            lpsz_class_name: class_name.as_ptr(),
                        };
                        RegisterClassW(&wc);

                        let hwnd = CreateWindowExW(
                            0,
                            class_name.as_ptr(),
                            class_name.as_ptr(),
                            0,
                            0,
                            0,
                            0,
                            0,
                            ptr::null_mut(),
                            ptr::null_mut(),
                            hinst,
                            ptr::null_mut(),
                        );
                        if hwnd.is_null() {
                            let _ = tx.send(0);
                            return;
                        }

                        // Create HICON from PNG bytes (supported natively on Windows Vista+)
                        let png_bytes = encode_png_rgba(64, 64, &render_logo_rgba(64));
                        let hicon = CreateIconFromResourceEx(
                            png_bytes.as_ptr(),
                            png_bytes.len() as Dword,
                            1,
                            0x0003_0000,
                            32,
                            32,
                            0,
                        );

                        let mut nid: NotifyIconDataW = std::mem::zeroed();
                        nid.cb_size = std::mem::size_of::<NotifyIconDataW>() as Dword;
                        nid.hwnd = hwnd;
                        nid.u_id = 1;
                        nid.u_flags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
                        nid.u_callback_message = WM_TRAYICON;
                        nid.h_icon = hicon;

                        let initial_status = state_thread.status_label.lock().unwrap().clone();
                        let tip = if initial_status.trim().is_empty() {
                            "AxyLauncher".to_string()
                        } else {
                            format!("AxyLauncher — {}", initial_status)
                        };
                        fill_tip(&mut nid.sz_tip, &tip);

                        Shell_NotifyIconW(NIM_ADD, &mut nid);

                        let ctx = Box::new(WinTrayContext {
                            state: state_thread,
                            nid,
                        });
                        SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(ctx) as isize);

                        let _ = tx.send(hwnd as usize);

                        let mut msg: Msg = std::mem::zeroed();
                        while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
                            TranslateMessage(&msg);
                            DispatchMessageW(&msg);
                        }
                    });

                if let Ok(hwnd) = rx.recv_timeout(std::time::Duration::from_secs(2)) {
                    if hwnd != 0 {
                        *guard = Some(ActiveTray { hwnd, state });
                    }
                }
            } else {
                // Dropping ActiveTray posts WM_TRAY_QUIT which deletes the icon and exits the thread
                guard.take();
            }
        }

        #[allow(dead_code)]
        pub fn update_status(&self, status_label: &str) {
            let guard = self.active.lock().unwrap();
            if let Some(ref tray) = *guard {
                *tray.state.status_label.lock().unwrap() = status_label.to_string();
                unsafe {
                    PostMessageW(tray.hwnd as Hwnd, WM_TRAY_UPDATE, 0, 0);
                }
            }
        }

        pub fn refresh_labels(&self) {
            let guard = self.active.lock().unwrap();
            if let Some(ref tray) = *guard {
                let ready = crate::i18n::translate_current("Готов").to_string();
                {
                    let mut st = tray.state.status_label.lock().unwrap();
                    if st.trim().is_empty() {
                        *st = ready;
                    }
                }
                unsafe {
                    PostMessageW(tray.hwnd as Hwnd, WM_TRAY_UPDATE, 0, 0);
                }
            }
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
mod other_tray {
    use std::sync::Arc;

    #[derive(Clone)]
    pub struct TrayController;

    impl TrayController {
        pub fn new(_enabled: bool, _on_activate: Arc<dyn Fn() + Send + Sync>) -> Self {
            Self
        }
        pub fn set_enabled(&self, _enabled: bool, _status_label: &str) {}
        #[allow(dead_code)]
        pub fn update_status(&self, _status_label: &str) {}
        pub fn refresh_labels(&self) {}
    }
}

#[cfg(target_os = "linux")]
pub use linux_tray::TrayController;
#[cfg(target_os = "windows")]
pub use windows_tray::TrayController;
#[cfg(not(any(target_os = "linux", target_os = "windows")))]
pub use other_tray::TrayController;
