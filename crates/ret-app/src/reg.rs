use windows::core::PCWSTR;
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE, REG_DWORD, REG_EXPAND_SZ,
    REG_OPTION_NON_VOLATILE, REG_SZ, REG_VALUE_TYPE,
};

use crate::error::{CliError, CliResult};

pub fn wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

pub fn read_hkcu_string(subkey: &str, name: &str) -> CliResult<Option<(String, u32)>> {
    let sub_w = wide_null(subkey);
    let name_w = wide_null(name);
    let mut hkey = HKEY::default();
    let open = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sub_w.as_ptr()),
            0,
            KEY_READ,
            &mut hkey,
        )
    };
    if open.is_err() {
        if open == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        return Err(CliError::new(format!(
            "RegOpenKeyExW({subkey}) failed: {}",
            open.to_hresult().message()
        )));
    }
    let mut ty = REG_VALUE_TYPE::default();
    let mut buf = [0u16; 4096];
    let mut bytes = (buf.len() * 2) as u32;
    let query = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(name_w.as_ptr()),
            None,
            Some(&mut ty),
            Some(buf.as_mut_ptr().cast()),
            Some(&mut bytes),
        )
    };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if query.is_err() {
        if query == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        return Err(CliError::new(format!(
            "RegQueryValueExW({name}) failed: {}",
            query.to_hresult().message()
        )));
    }
    let chars = (bytes as usize / 2).min(buf.len());
    let slice = &buf[..chars];
    let end = slice.iter().position(|&c| c == 0).unwrap_or(slice.len());
    Ok(Some((String::from_utf16_lossy(&slice[..end]), ty.0)))
}

pub fn read_hkcu_dword(subkey: &str, name: &str) -> CliResult<Option<u32>> {
    let sub_w = wide_null(subkey);
    let name_w = wide_null(name);
    let mut hkey = HKEY::default();
    let open = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sub_w.as_ptr()),
            0,
            KEY_READ,
            &mut hkey,
        )
    };
    if open.is_err() {
        if open == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        return Err(CliError::new(format!(
            "RegOpenKeyExW({subkey}) failed: {}",
            open.to_hresult().message()
        )));
    }
    let mut ty = REG_VALUE_TYPE::default();
    let mut val = 0u32;
    let mut bytes = std::mem::size_of::<u32>() as u32;
    let query = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(name_w.as_ptr()),
            None,
            Some(&mut ty),
            Some((&mut val as *mut u32).cast()),
            Some(&mut bytes),
        )
    };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if query.is_err() {
        if query == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        return Err(CliError::new(format!(
            "RegQueryValueExW({name}) failed: {}",
            query.to_hresult().message()
        )));
    }
    if ty != REG_DWORD {
        return Ok(None);
    }
    Ok(Some(val))
}

pub fn write_hkcu_string(subkey: &str, name: &str, value: &str, expand: bool) -> CliResult<()> {
    let sub_w = wide_null(subkey);
    let name_w = wide_null(name);
    let val_w = wide_null(value);
    let mut hkey = HKEY::default();
    let create = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sub_w.as_ptr()),
            0,
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        )
    };
    if create.is_err() {
        return Err(CliError::new(format!(
            "RegCreateKeyExW({subkey}) failed: {}",
            create.to_hresult().message()
        )));
    }
    let ty = if expand { REG_EXPAND_SZ } else { REG_SZ };
    let byte_slice =
        unsafe { std::slice::from_raw_parts(val_w.as_ptr().cast::<u8>(), val_w.len() * 2) };
    let set = unsafe { RegSetValueExW(hkey, PCWSTR(name_w.as_ptr()), 0, ty, Some(byte_slice)) };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if set.is_err() {
        return Err(CliError::new(format!(
            "RegSetValueExW({name}) failed: {}",
            set.to_hresult().message()
        )));
    }
    Ok(())
}

pub fn delete_hkcu_value(subkey: &str, name: &str) -> CliResult<bool> {
    let sub_w = wide_null(subkey);
    let name_w = wide_null(name);
    let mut hkey = HKEY::default();
    let open = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(sub_w.as_ptr()),
            0,
            KEY_WRITE,
            &mut hkey,
        )
    };
    if open.is_err() {
        if open == ERROR_FILE_NOT_FOUND {
            return Ok(false);
        }
        return Err(CliError::new(format!(
            "RegOpenKeyExW({subkey}) failed: {}",
            open.to_hresult().message()
        )));
    }
    let del = unsafe { RegDeleteValueW(hkey, PCWSTR(name_w.as_ptr())) };
    unsafe {
        let _ = RegCloseKey(hkey);
    }
    if del.is_err() {
        if del == ERROR_FILE_NOT_FOUND {
            return Ok(false);
        }
        return Err(CliError::new(format!(
            "RegDeleteValueW({name}) failed: {}",
            del.to_hresult().message()
        )));
    }
    Ok(true)
}
