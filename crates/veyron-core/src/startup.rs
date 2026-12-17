//! Programs that run at sign-in, from the sources Task Manager reads: the Run
//! keys (current user, all users, 32-bit all users) and the Startup folders
//! (current user, all users). Each entry's enabled state is Task Manager's
//! own, the `Explorer\StartupApproved` values, so a switch here shows up
//! there and back.

use std::path::Path;

use windows::Win32::Foundation::{ERROR_SUCCESS, FILETIME};
use windows::Win32::Storage::FileSystem::WIN32_FIND_DATAW;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IPersistFile, STGM_READ};
use windows::Win32::System::Environment::ExpandEnvironmentStringsW;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, KEY_SET_VALUE, REG_BINARY, REG_EXPAND_SZ,
    REG_OPTION_NON_VOLATILE, REG_SAM_FLAGS, REG_SZ, REG_VALUE_TYPE, RegCloseKey, RegCreateKeyExW, RegEnumValueW,
    RegOpenKeyExW, RegQueryValueExW, RegSetValueExW,
};
use windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime;
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::core::{Interface, PCWSTR, PWSTR};

use crate::meta::version_strings;

const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Location {
    UserRun,
    MachineRun,
    MachineRun32,
    UserFolder,
    CommonFolder,
}

impl Location {
    pub const ALL: [Location; 5] = [Self::UserRun, Self::MachineRun, Self::MachineRun32, Self::UserFolder, Self::CommonFolder];

    pub fn label(self) -> &'static str {
        match self {
            Self::UserRun => "Registry (current user)",
            Self::MachineRun => "Registry (all users)",
            Self::MachineRun32 => "Registry (all users, 32-bit)",
            Self::UserFolder => "Startup folder (current user)",
            Self::CommonFolder => "Startup folder (all users)",
        }
    }

    /// Changing an all-users entry needs administrator rights.
    pub fn machine(self) -> bool {
        !matches!(self, Self::UserRun | Self::UserFolder)
    }

    fn root(self) -> HKEY {
        if self.machine() { HKEY_LOCAL_MACHINE } else { HKEY_CURRENT_USER }
    }

    fn run_key(self) -> Option<&'static str> {
        match self {
            Self::UserRun | Self::MachineRun => Some(r"Software\Microsoft\Windows\CurrentVersion\Run"),
            Self::MachineRun32 => Some(r"Software\WOW6432Node\Microsoft\Windows\CurrentVersion\Run"),
            _ => None,
        }
    }

    /// The folder, relative to an environment variable.
    fn folder(self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::UserFolder => Some(("APPDATA", r"Microsoft\Windows\Start Menu\Programs\Startup")),
            Self::CommonFolder => Some(("ProgramData", r"Microsoft\Windows\Start Menu\Programs\StartUp")),
            _ => None,
        }
    }

    /// Subkey of `StartupApproved` that holds this location's switches.
    fn approved(self) -> &'static str {
        match self {
            Self::UserRun | Self::MachineRun => "Run",
            Self::MachineRun32 => "Run32",
            Self::UserFolder | Self::CommonFolder => "StartupFolder",
        }
    }
}

#[derive(Clone, Debug)]
pub struct StartupItem {
    /// Description, file name or entry name, in that order of preference.
    pub name: String,
    /// The registry value name or the file name in the Startup folder.
    pub entry: String,
    pub command: String,
    /// The executable the command runs, when it could be resolved.
    pub path: Option<String>,
    pub location: Location,
    pub enabled: bool,
    /// False when the target executable no longer exists.
    pub exists: bool,
    pub publisher: Option<String>,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn from_wide(buf: &[u16]) -> String {
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..end])
}

/// Closes a registry key on drop.
struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            let _ = RegCloseKey(self.0);
        }
    }
}

fn open_key(root: HKEY, path: &str, access: REG_SAM_FLAGS) -> Option<Key> {
    let w = wide(path);
    let mut key = HKEY::default();
    (unsafe { RegOpenKeyExW(root, PCWSTR(w.as_ptr()), None, access, &mut key) } == ERROR_SUCCESS).then_some(Key(key))
}

fn expand(s: &str) -> String {
    if !s.contains('%') {
        return s.to_owned();
    }
    let w = wide(s);
    let mut buf = vec![0u16; 4096];
    let n = unsafe { ExpandEnvironmentStringsW(PCWSTR(w.as_ptr()), Some(&mut buf)) };
    if n == 0 || n as usize > buf.len() { s.to_owned() } else { from_wide(&buf) }
}

/// The executable a command line runs. A quoted path is taken as is; an
/// unquoted one is tried at each space, the way CreateProcess resolves
/// `C:\Program Files\App\app.exe -x`; a bare name is searched for in
/// System32 and PATH.
fn exe_from_command(command: &str) -> Option<String> {
    let cmd = command.trim();
    // Some installers (Realtek's audio service) write the path in doubled
    // quotes, `""C:\...exe""`; CreateProcess still runs it (Argus #361).
    let first = if cmd.starts_with('"') {
        let rest = cmd.trim_start_matches('"');
        rest.split('"').next().map(str::trim).filter(|s| !s.is_empty())?.to_string()
    } else {
        let candidates = cmd.match_indices([' ', '\t']).map(|(i, _)| &cmd[..i]).chain(std::iter::once(cmd));
        let mut first = None;
        for c in candidates {
            first.get_or_insert(c);
            if Path::new(c).is_file() {
                return Some(c.to_owned());
            }
            if !c.to_ascii_lowercase().ends_with(".exe") && Path::new(&format!("{c}.exe")).is_file() {
                return Some(format!("{c}.exe"));
            }
        }
        first?.to_string()
    };
    if !first.contains(['\\', '/', ':']) {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let path = std::env::var_os("PATH");
        let dirs = std::iter::once(Path::new(&root).join("System32"))
            .chain(path.iter().flat_map(std::env::split_paths));
        let with_exe = Path::new(&first).extension().is_none().then(|| format!("{first}.exe"));
        for dir in dirs {
            for name in std::iter::once(first.as_str()).chain(with_exe.as_deref()) {
                let file = dir.join(name);
                if file.is_file() {
                    return Some(file.to_string_lossy().into_owned());
                }
            }
        }
    }
    Some(first)
}

/// Target and arguments of a `.lnk` shortcut.
fn resolve_shortcut(path: &str) -> Option<(String, String)> {
    unsafe {
        // Harmless if COM is already set up on this thread.
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let file: IPersistFile = link.cast().ok()?;
        let w = wide(path);
        file.Load(PCWSTR(w.as_ptr()), STGM_READ).ok()?;
        let mut target = vec![0u16; 1024];
        let mut find = WIN32_FIND_DATAW::default();
        link.GetPath(&mut target, &mut find, 0).ok()?;
        let mut args = vec![0u16; 4096];
        let _ = link.GetArguments(&mut args);
        let target = from_wide(&target);
        (!target.is_empty()).then(|| (target, from_wide(&args)))
    }
}

/// (entry, command, executable) for each value of a Run key.
fn registry_entries(root: HKEY, path: &str) -> Vec<(String, String, Option<String>)> {
    let Some(key) = open_key(root, path, KEY_READ) else { return Vec::new() };
    let mut out = Vec::new();
    let mut name = vec![0u16; 16384];
    let mut data = vec![0u16; 32 * 1024];
    for index in 0.. {
        let mut name_len = name.len() as u32;
        let mut data_len = (data.len() * 2) as u32;
        let mut kind = 0u32;
        let r = unsafe {
            RegEnumValueW(
                key.0,
                index,
                Some(PWSTR(name.as_mut_ptr())),
                &mut name_len,
                None,
                Some(&mut kind),
                Some(data.as_mut_ptr().cast()),
                Some(&mut data_len),
            )
        };
        if r != ERROR_SUCCESS {
            break; // no more values
        }
        if kind != REG_SZ.0 && kind != REG_EXPAND_SZ.0 {
            continue;
        }
        let command = expand(from_wide(&data[..data_len as usize / 2]).trim());
        if command.is_empty() {
            continue;
        }
        let exe = exe_from_command(&command);
        out.push((String::from_utf16_lossy(&name[..name_len as usize]), command, exe));
    }
    out
}

fn folder_entries((var, rel): (&str, &str)) -> Vec<(String, String, Option<String>)> {
    let Ok(base) = std::env::var(var) else { return Vec::new() };
    let Ok(read) = std::fs::read_dir(Path::new(&base).join(rel)) else { return Vec::new() };
    let mut out = Vec::new();
    for entry in read.flatten() {
        let file = entry.file_name().to_string_lossy().into_owned();
        if file.eq_ignore_ascii_case("desktop.ini") || !entry.path().is_file() {
            continue;
        }
        let full = entry.path().to_string_lossy().into_owned();
        let (command, exe) = if file.to_lowercase().ends_with(".lnk") {
            match resolve_shortcut(&full) {
                Some((target, args)) if args.trim().is_empty() => (format!("\"{target}\""), Some(target)),
                Some((target, args)) => (format!("\"{target}\" {args}"), Some(target)),
                None => (full.clone(), None),
            }
        } else {
            (format!("\"{full}\""), Some(full.clone()))
        };
        out.push((file, command, exe));
    }
    out
}

/// `StartupApproved` values are 12 bytes; an odd first byte means disabled.
/// No value means enabled.
fn is_enabled(approved: Option<&Key>, name: &str) -> bool {
    let Some(key) = approved else { return true };
    let w = wide(name);
    let mut data = [0u8; 12];
    let mut len = data.len() as u32;
    let mut kind = REG_VALUE_TYPE::default();
    let r = unsafe { RegQueryValueExW(key.0, PCWSTR(w.as_ptr()), None, Some(&mut kind), Some(data.as_mut_ptr()), Some(&mut len)) };
    r != ERROR_SUCCESS || len == 0 || data[0] & 1 == 0
}

pub fn list() -> Vec<StartupItem> {
    let mut out = Vec::new();
    for loc in Location::ALL {
        let entries = match (loc.run_key(), loc.folder()) {
            (Some(key), _) => registry_entries(loc.root(), key),
            (None, Some(folder)) => folder_entries(folder),
            _ => Vec::new(),
        };
        let approved = open_key(loc.root(), &format!(r"{APPROVED}\{}", loc.approved()), KEY_READ);
        for (entry, command, path) in entries {
            let exists = path.as_deref().is_some_and(|p| Path::new(p).is_file());
            let (description, publisher) = match path.as_deref().filter(|_| exists) {
                Some(p) => {
                    let mut v = version_strings(p, &["FileDescription", "CompanyName"]).into_iter();
                    (v.next().flatten(), v.next().flatten())
                }
                None => (None, None),
            };
            // Shortcuts keep their own name; Run entries prefer the program's
            // description, then its file name, then the value name.
            let name = if loc.folder().is_some() {
                entry.strip_suffix(".lnk").or_else(|| entry.strip_suffix(".LNK")).unwrap_or(&entry).to_owned()
            } else {
                description
                    .clone()
                    .or_else(|| path.as_deref().and_then(|p| Path::new(p).file_name()).map(|s| s.to_string_lossy().into_owned()))
                    .unwrap_or_else(|| entry.clone())
            };
            out.push(StartupItem {
                enabled: is_enabled(approved.as_ref(), &entry),
                name,
                entry,
                command,
                path,
                location: loc,
                exists,
                publisher,
            });
        }
    }
    out.sort_by_cached_key(|i| i.name.to_lowercase());
    out
}

/// Enables or disables an entry the way Task Manager does: by writing its
/// `StartupApproved` value, never touching the entry itself. Disabled
/// entries record when they were disabled (the FILETIME in bytes 4..12).
pub fn set_enabled(location: Location, entry: &str, enabled: bool) -> windows::core::Result<()> {
    let mut data = [0u8; 12];
    if enabled {
        data[0] = 0x02;
    } else {
        data[0] = 0x03;
        let ft: FILETIME = unsafe { GetSystemTimeAsFileTime() };
        data[4..8].copy_from_slice(&ft.dwLowDateTime.to_le_bytes());
        data[8..12].copy_from_slice(&ft.dwHighDateTime.to_le_bytes());
    }
    let path = wide(&format!(r"{APPROVED}\{}", location.approved()));
    let mut key = HKEY::default();
    unsafe {
        RegCreateKeyExW(
            location.root(),
            PCWSTR(path.as_ptr()),
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut key,
            None,
        )
    }
    .ok()?;
    let key = Key(key);
    let value = wide(entry);
    unsafe { RegSetValueExW(key.0, PCWSTR(value.as_ptr()), None, REG_BINARY, Some(&data)) }.ok()
}

#[cfg(test)]
mod tests {
    use super::exe_from_command;

    #[test]
    fn doubled_quotes_still_give_the_path() {
        assert_eq!(exe_from_command(r#"""C:\Windows\System32\notepad.exe"""#).as_deref(), Some(r"C:\Windows\System32\notepad.exe"));
        assert_eq!(exe_from_command(r#"""C:\Program Files\App\app.exe"" -s"#).as_deref(), Some(r"C:\Program Files\App\app.exe"));
    }

    #[test]
    fn bare_names_are_found_on_path() {
        let p = exe_from_command("cmd /c echo").unwrap().to_lowercase();
        assert!(p.ends_with(r"system32\cmd.exe"), "{p}");
    }

    #[test]
    fn quoted_commands_keep_the_quoted_path() {
        assert_eq!(exe_from_command(r#""C:\Program Files\App\app.exe" --min"#).as_deref(), Some(r"C:\Program Files\App\app.exe"));
    }

    #[test]
    fn bare_names_are_found_in_system32() {
        let p = exe_from_command("notepad").unwrap().to_lowercase();
        assert!(p.ends_with(r"system32\notepad.exe"), "{p}");
    }
}
