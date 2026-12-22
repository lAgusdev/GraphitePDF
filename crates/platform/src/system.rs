use windows::{
    Win32::{
        Globalization::GetUserDefaultUILanguage,
        System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW},
    },
    core::w,
};

/// Detecta si el idioma principal de Windows del usuario es español (`PRIMARYLANGID == 0x0A`).
pub fn system_prefers_spanish() -> bool {
    let lang_id = unsafe { GetUserDefaultUILanguage() };
    (lang_id & 0x03FF) == 0x0A
}

/// Detecta si Windows está configurado en modo oscuro para aplicaciones (`AppsUseLightTheme == 0`).
pub fn system_prefers_dark_theme() -> bool {
    let mut value: u32 = 0;
    let mut size: u32 = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some((&mut value as *mut u32).cast()),
            Some(&mut size),
        )
    };
    if status.is_ok() {
        value == 0
    } else {
        true
    }
}

/// Marca el hilo actual como trabajo de fondo: prioridad por debajo de lo normal y EcoQoS.
/// En los Intel Core Ultra (núcleos P/E/LP-E) Windows lo manda a los núcleos de eficiencia,
/// así que guardar, calcular hashes o exportar no le quita tiempo al hilo de la interfaz
/// ni al lápiz. Si el sistema no soporta EcoQoS, solo queda la prioridad baja.
pub fn set_current_thread_background() {
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadInformation, SetThreadPriority, THREAD_POWER_THROTTLING_CURRENT_VERSION,
        THREAD_POWER_THROTTLING_EXECUTION_SPEED, THREAD_POWER_THROTTLING_STATE,
        THREAD_PRIORITY_BELOW_NORMAL, ThreadPowerThrottling,
    };
    unsafe {
        let thread = GetCurrentThread();
        let _ = SetThreadPriority(thread, THREAD_PRIORITY_BELOW_NORMAL);
        let state = THREAD_POWER_THROTTLING_STATE {
            Version: THREAD_POWER_THROTTLING_CURRENT_VERSION,
            ControlMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED,
            StateMask: THREAD_POWER_THROTTLING_EXECUTION_SPEED,
        };
        let _ = SetThreadInformation(
            thread,
            ThreadPowerThrottling,
            (&state as *const THREAD_POWER_THROTTLING_STATE).cast(),
            std::mem::size_of::<THREAD_POWER_THROTTLING_STATE>() as u32,
        );
    }
}
