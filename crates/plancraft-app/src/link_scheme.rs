//! The `plancraft://` URL scheme registration on Windows (issue #81).
//!
//! Windows ships PlanCraft as a portable zip, with no installer, so nothing registers the
//! scheme: the app does it itself, the first time it runs, in the person's own registry hive
//! (`HKEY_CURRENT_USER\Software\Classes\plancraft`) — no administrator rights, nothing written
//! outside the user's own hive, and it can be taken away again from the AI Agents panel.
//!
//! macOS registers at install time (`CFBundleURLTypes` in `Info.plist`, `xtask/src/mac.rs`),
//! and the Linux packages' desktop entry carries `x-scheme-handler/plancraft` (`xtask/src/
//! linux.rs`), so those need no code here.

/// The registry key that owns the scheme, in the person's own hive.
#[cfg(windows)]
const KEY: &str = "Software\\Classes\\plancraft";
/// The command that opens a link: `"…\plancraft.exe" "%1"`.
#[cfg(windows)]
const COMMAND: &str = "shell\\open\\command";

/// The value of `shell\open\command` that opens links with this copy of PlanCraft.
#[cfg_attr(not(windows), allow(dead_code))]
fn command(exe: &std::path::Path) -> String {
    format!("\"{}\" \"%1\"", exe.display())
}

/// Whether this copy of PlanCraft owns the `plancraft://` scheme (Windows: the registry says so;
/// other systems register through their packaging, which this build is part of).
#[cfg(windows)]
pub fn registered(exe: &std::path::Path) -> bool {
    registry::get(KEY, COMMAND).is_some_and(|c| c.eq_ignore_ascii_case(&command(exe)))
}

/// Registers this copy as the handler of `plancraft://` links (the person's own hive; the first
/// run does this and says so in the status bar). Returns a message on failure; on other systems
/// there is nothing to do.
#[cfg(windows)]
pub fn register(exe: &std::path::Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        registry::set(KEY, "", "URL: PlanCraft plan link")?;
        registry::set(KEY, "URL Protocol", "")?;
        registry::set(KEY, COMMAND, &command(exe))?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = exe;
        Ok(())
    }
}

/// Takes the registration away again (the AI Agents panel's checkbox). Nothing happens on other
/// systems.
#[cfg(windows)]
pub fn unregister() -> Result<(), String> {
    #[cfg(windows)]
    {
        registry::delete_tree(KEY)
    }
    #[cfg(not(windows))]
    {
        Ok(())
    }
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod registry {
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_SZ, RegCloseKey, RegDeleteTreeW, RegOpenKeyExW, RegSetKeyValueW,
    };

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn set_value(key: windows_sys::Win32::System::Registry::HKEY, name: &[u16], value: &str) -> Result<(), String> {
        let v = wide(value);
        let bytes = u32::try_from(v.len().saturating_mul(2)).map_err(|_| "the command is too long".to_string())?;
        // SAFETY: `key` is a live handle opened above; `name` and `v` are NUL-terminated UTF-16
        // buffers that live across the call; `bytes` is the size of `v` in bytes, NUL included.
        let r = unsafe { RegSetKeyValueW(key, std::ptr::null(), name.as_ptr(), REG_SZ, v.as_ptr().cast(), bytes) };
        if r == ERROR_SUCCESS {
            Ok(())
        } else {
            Err(format!("cannot write to the registry ({})", std::io::Error::from_raw_os_error(r as i32)))
        }
    }

    pub fn set(key: &str, name: &str, value: &str) -> Result<(), String> {
        let k = wide(key);
        // SAFETY: `k` is a NUL-terminated UTF-16 buffer that lives across the call; the returned
        // handle is closed below on every path.
        let mut handle = windows_sys::Win32::System::Registry::HKEY::default();
        let r = unsafe {
            windows_sys::Win32::System::Registry::RegCreateKeyExW(
                HKEY_CURRENT_USER,
                k.as_ptr(),
                0,
                std::ptr::null_mut(),
                windows_sys::Win32::System::Registry::REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE | KEY_QUERY_VALUE,
                std::ptr::null(),
                &mut handle,
                std::ptr::null_mut(),
            )
        };
        if r != ERROR_SUCCESS {
            return Err(format!("cannot open the registry ({})", std::io::Error::from_raw_os_error(r as i32)));
        }
        let out = set_value(handle, &wide(name), value);
        // SAFETY: a handle `RegCreateKeyExW` returned, closed exactly once.
        unsafe { RegCloseKey(handle) };
        out
    }

    /// Reads a value back (the command, to see whether this copy still owns the scheme).
    pub fn get(key: &str, name: &str) -> Option<String> {
        let (k, n) = (wide(key), wide(name));
        let mut buf = vec![0u16; 4 * 1024];
        let mut size = u32::try_from(buf.len().saturating_mul(2)).unwrap_or(u32::MAX);
        // SAFETY: the key and name are NUL-terminated UTF-16 buffers; `buf` is writable for
        // `size` bytes, and the call writes at most that many and says how many in `size`.
        let r = unsafe {
            windows_sys::Win32::System::Registry::RegGetValueW(
                HKEY_CURRENT_USER,
                k.as_ptr(),
                n.as_ptr(),
                windows_sys::Win32::System::Registry::RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buf.as_mut_ptr().cast(),
                &mut size,
            )
        };
        if r != ERROR_SUCCESS {
            return None;
        }
        let len = usize::try_from(size / 2).unwrap_or(0).min(buf.len());
        buf.truncate(len);
        while buf.last() == Some(&0) {
            buf.pop();
        }
        Some(String::from_utf16_lossy(&buf))
    }

    /// Removes the whole key (the checkbox's off).
    pub fn delete_tree(key: &str) -> Result<(), String> {
        let k = wide(key);
        // SAFETY: `k` is a NUL-terminated UTF-16 buffer that lives across the call.
        let r = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, k.as_ptr()) };
        if r == ERROR_SUCCESS || r == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(format!("cannot change the registry ({})", std::io::Error::from_raw_os_error(r as i32)))
        }
    }

    /// Silences unused warnings on the query path used only by `get`.
    #[allow(dead_code)]
    pub fn _unused() {
        let _ = (RegOpenKeyExW as usize, KEY_QUERY_VALUE as u32);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_quotes_the_exe_and_the_link() {
        let c = command(std::path::Path::new("C:\\Tools\\Plan Craft\\plancraft.exe"));
        assert_eq!(c, "\"C:\\Tools\\Plan Craft\\plancraft.exe\" \"%1\"");
    }

    #[test]
    fn the_command_is_matched_without_regard_to_case() {
        let exe = std::path::Path::new("C:\\Tools\\plancraft.exe");
        assert!(command(exe).eq_ignore_ascii_case(&command(exe).to_uppercase()));
    }
}
