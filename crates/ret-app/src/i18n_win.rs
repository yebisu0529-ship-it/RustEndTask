use ret_core::i18n::{resolve_language, Language};
use windows::core::PWSTR;
use windows::Win32::Globalization::{
    GetUserDefaultUILanguage, GetUserPreferredUILanguages, MUI_LANGUAGE_NAME,
};

pub fn query_preferred_ui_languages() -> (Vec<String>, u16) {
    let default_lang_id = unsafe { GetUserDefaultUILanguage() };
    let mut num_langs = 0u32;
    let mut cch = 0u32;
    let ok = unsafe {
        GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &mut num_langs,
            PWSTR::null(),
            &mut cch,
        )
    };
    if ok.is_err() || cch == 0 {
        return (Vec::new(), default_lang_id);
    }
    let mut buf = vec![0u16; cch as usize];
    let ok2 = unsafe {
        GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &mut num_langs,
            PWSTR(buf.as_mut_ptr()),
            &mut cch,
        )
    };
    if ok2.is_err() {
        return (Vec::new(), default_lang_id);
    }
    let mut tags = Vec::new();
    for slice in buf.split(|&c| c == 0) {
        if slice.is_empty() {
            break;
        }
        tags.push(String::from_utf16_lossy(slice));
    }
    (tags, default_lang_id)
}

pub fn detect_windows_ui_language() -> Language {
    let (tags, default_lang_id) = query_preferred_ui_languages();
    resolve_language(&tags, default_lang_id)
}
