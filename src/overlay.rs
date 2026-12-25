//! Corrección del parpadeo de la ventana completa en Windows 11 (24H2/25H2).
//!
//! En Windows 11 24H2/25H2, el compositor (DWM) usa una ruta rápida de
//! presentación («independent flip» / MPO) cuando una ventana sin bordes cubre
//! todo el monitor y nada la solapa. Con ciertas GPU (por ejemplo Intel Arc) esa
//! ruta provoca que la ventana entera parpadee al repintarse, que es justo lo
//! que ocurre al mover el ratón por encima de la interfaz.
//!
//! Mantener una ventanita auxiliar de 4×4 px, translúcida (≈2 % de opacidad),
//! clicable-a-través, sin foco y siempre encima obliga a DWM a componer la
//! pantalla por la ruta normal, sin parpadeos. Es la misma solución descrita
//! en <https://github.com/microsoft/Windows-Dev-Performance/issues/136>.
//! No aparece en la barra de tareas ni en Alt+Tab, no recibe clics y su
//! mancha negra al 2 % en la esquina superior izquierda es inapreciable.

/// Crea la ventanita auxiliar en un hilo propio. No hace nada fuera de Windows.
#[cfg(windows)]
pub fn spawn() {
    use std::mem::size_of;
    use std::ptr::null;
    use std::thread;

    use windows_sys::Win32::Foundation::HWND;
    use windows_sys::Win32::Graphics::Gdi::{BLACK_BRUSH, GetStockObject};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DefWindowProcW, DispatchMessageW, GetMessageW, LWA_ALPHA, MSG,
        RegisterClassExW, SW_SHOWNOACTIVATE, SetLayeredWindowAttributes, ShowWindow,
        TranslateMessage, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
    };

    // Si el hilo no se puede crear (caso rarísimo), la app sigue funcionando
    // igual que antes: simplemente no tendría el parche anti-parpadeo.
    let _ = thread::Builder::new()
        .name("markets-anti-flicker".to_string())
        .spawn(|| unsafe {
            let class_name: Vec<u16> = "MarketsAntiFlickerOverlay\0".encode_utf16().collect();
            let window_name: Vec<u16> = "MarketsAntiFlickerOverlay\0".encode_utf16().collect();
            let hinstance = GetModuleHandleW(null());

            let wc = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                style: 0,
                lpfnWndProc: Some(DefWindowProcW),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinstance,
                hIcon: null::<core::ffi::c_void>() as _,
                hCursor: null::<core::ffi::c_void>() as _,
                hbrBackground: GetStockObject(BLACK_BRUSH) as _,
                lpszMenuName: null(),
                lpszClassName: class_name.as_ptr(),
                hIconSm: null::<core::ffi::c_void>() as _,
            };
            if RegisterClassExW(&wc) == 0 {
                return;
            }

            let hwnd: HWND = CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOPMOST,
                class_name.as_ptr(),
                window_name.as_ptr(),
                WS_POPUP,
                0,
                0,
                4,
                4,
                null::<core::ffi::c_void>() as _,
                null::<core::ffi::c_void>() as _,
                hinstance,
                null(),
            );
            if hwnd.is_null() {
                return;
            }

            // 5/255 ≈ 2 % de opacidad: invisible en la práctica, pero la ventana
            // sigue contando como solape para el compositor de Windows.
            SetLayeredWindowAttributes(hwnd, 0, 5, LWA_ALPHA);
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, null::<core::ffi::c_void>() as _, 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        });
}

#[cfg(not(windows))]
pub fn spawn() {}
