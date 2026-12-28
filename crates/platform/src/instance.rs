use std::path::PathBuf;

use windows::{
    Win32::{
        Foundation::{ERROR_ALREADY_EXISTS, GetLastError, LPARAM, WPARAM},
        System::{DataExchange::COPYDATASTRUCT, Threading::CreateMutexW},
        UI::WindowsAndMessaging::{
            FindWindowW, IsIconic, SMTO_ABORTIFHUNG, SW_RESTORE, SendMessageTimeoutW, SetForegroundWindow,
            ShowWindow, WM_COPYDATA,
        },
    },
    core::w,
};

use crate::window::{COPYDATA_OPEN_PATHS, WINDOW_CLASS};

/// Garantiza una sola instancia de la app por sesión de usuario.
///
/// Si ya hay otra abierta, le reenvía las rutas (`WM_COPYDATA`), la trae al frente y devuelve
/// `true`: el proceso actual debe terminar. Si es la primera, devuelve `false`.
pub fn forward_to_running_instance(paths: &[PathBuf]) -> bool {
    let mutex = unsafe { CreateMutexW(None, false, w!("Local\\GraphitePDF.SingleInstance")) };
    let already = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
    // El handle no se cierra nunca: vive mientras viva el proceso (así se marca la instancia)
    if mutex.is_err() {
        return false;
    }
    if !already {
        return false;
    }

    // La otra instancia puede estar arrancando todavía: esperamos un poco a que cree su ventana
    for _ in 0..30 {
        if let Ok(hwnd) = unsafe { FindWindowW(WINDOW_CLASS, None) } {
            let abs: Vec<PathBuf> = paths
                .iter()
                .map(|p| std::path::absolute(p).unwrap_or_else(|_| p.clone()))
                .collect();
            let mut payload: Vec<u16> = Vec::new();
            for p in &abs {
                payload.extend(p.to_string_lossy().encode_utf16());
                payload.push(0);
            }
            payload.push(0);
            let cds = COPYDATASTRUCT {
                dwData: COPYDATA_OPEN_PATHS,
                cbData: (payload.len() * 2) as u32,
                lpData: payload.as_ptr() as *mut _,
            };
            unsafe {
                if !paths.is_empty() {
                    // Con límite: si la otra instancia está colgada, este proceso no se cuelga con ella
                    SendMessageTimeoutW(
                        hwnd,
                        WM_COPYDATA,
                        WPARAM(0),
                        LPARAM(&cds as *const _ as isize),
                        SMTO_ABORTIFHUNG,
                        10_000,
                        None,
                    );
                }
                if IsIconic(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_RESTORE);
                }
                let _ = SetForegroundWindow(hwnd);
            }
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    false
}
