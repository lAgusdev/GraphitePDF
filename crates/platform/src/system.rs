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
