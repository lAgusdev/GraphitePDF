use std::cell::RefCell;

use windows::{
    Win32::{
        Globalization::{ISpellChecker, ISpellCheckerFactory, SpellCheckerFactory},
        System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree},
    },
    core::{PCWSTR, PWSTR, w},
};

thread_local! {
    /// Caché por hilo del `ISpellChecker` nativo de Windows: evita recargar el diccionario en cada tecla.
    static CACHED_CHECKER: RefCell<Option<(bool, ISpellChecker)>> = const { RefCell::new(None) };
}

/// Un error ortográfico detectado por el corrector nativo de Windows 11.
#[derive(Debug, Clone)]
pub struct SpellError {
    /// Índice de inicio en unidades UTF-16 (coincide con índices de `char` para texto BMP/latino).
    pub start: usize,
    pub len: usize,
    pub word: String,
    pub suggestions: Vec<String>,
}

fn get_or_create_checker(prefer_spanish: bool) -> Option<ISpellChecker> {
    CACHED_CHECKER.with(|cell| {
        if let Some((cached_es, ref checker)) = *cell.borrow()
            && cached_es == prefer_spanish
        {
            return Some(checker.clone());
        }
        let factory: ISpellCheckerFactory =
            unsafe { CoCreateInstance(&SpellCheckerFactory, None, CLSCTX_INPROC_SERVER).ok()? };
        let tags: &[PCWSTR] = if prefer_spanish {
            &[w!("es-ES"), w!("es-AR"), w!("es-MX"), w!("es"), w!("en-US")]
        } else {
            &[w!("en-US"), w!("en-GB"), w!("en"), w!("es-ES")]
        };
        for &tag in tags {
            if let Ok(supported) = unsafe { factory.IsSupported(tag) }
                && supported.as_bool()
                && let Ok(checker) = unsafe { factory.CreateSpellChecker(tag) }
            {
                *cell.borrow_mut() = Some((prefer_spanish, checker.clone()));
                return Some(checker);
            }
        }
        None
    })
}

/// Revisa la ortografía de `text` usando `ISpellCheckerFactory` nativo de Windows 11 (offline).
/// Devuelve las palabras con error y hasta 3 sugerencias para cada una.
pub fn check_spelling(text: &str, prefer_spanish: bool) -> Vec<SpellError> {
    if text.trim().is_empty() {
        return Vec::new();
    }
    let Some(checker) = get_or_create_checker(prefer_spanish) else {
        return Vec::new();
    };

    let utf16: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let Ok(errors_enum) = (unsafe { checker.Check(PCWSTR(utf16.as_ptr())) }) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    let mut next_err = None;
    while unsafe { errors_enum.Next(&mut next_err) }.is_ok() {
        let Some(err) = next_err.take() else {
            break;
        };
        let start = unsafe { err.StartIndex() }.unwrap_or(0) as usize;
        let len = unsafe { err.Length() }.unwrap_or(0) as usize;
        if len == 0 || start + len >= utf16.len() {
            continue;
        }
        let word = String::from_utf16_lossy(&utf16[start..start + len]);
        let word_u16: Vec<u16> = word.encode_utf16().chain(std::iter::once(0)).collect();

        let mut suggestions = Vec::new();
        if let Ok(sugg_enum) = unsafe { checker.Suggest(PCWSTR(word_u16.as_ptr())) } {
            let mut buf = [PWSTR::null(); 3];
            let mut fetched = 0u32;
            let _ = unsafe { sugg_enum.Next(&mut buf, Some(&mut fetched)) };
            for pw in buf.iter().take(fetched as usize) {
                if !pw.is_null() {
                    if let Ok(s) = unsafe { pw.to_string() } {
                        suggestions.push(s);
                    }
                    unsafe { CoTaskMemFree(Some(pw.0 as *const _)) };
                }
            }
        }

        out.push(SpellError {
            start,
            len,
            word,
            suggestions,
        });
        if out.len() >= 12 {
            break;
        }
    }
    out
}
