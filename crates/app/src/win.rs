//! The few things asked of Windows directly.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, POINT, PROPERTYKEY, WAIT_OBJECT_0};
use windows::Win32::System::Com::{CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RegDeleteTreeW};
use windows::Win32::System::Threading::{CreateEventW, GetCurrentProcessId, INFINITE, SetEvent, WaitForSingleObject};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{
    FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT, IShellLinkW, SHFILEOPSTRUCTW, SHFileOperationW, ShellLink,
};
use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetForegroundWindow, GetWindowThreadProcessId};
use windows::core::{GUID, HSTRING, Interface, PCWSTR, w};

/// The first Recordy gets `true`, and then `opened` runs each time another one is started. A
/// later one tells the first to open, and gets `false`.
pub fn first(opened: impl Fn() + Send + 'static) -> bool {
    // SAFETY: the handle stays open for the life of the process, and is used only as an event.
    unsafe {
        // With settings of its own, a Recordy under test runs beside the real one.
        let own = std::env::var("RECORDY_HOME").unwrap_or_default().replace('\\', "/");
        let Ok(event) = CreateEventW(None, false, false, &HSTRING::from(format!("Local\\Recordy.Open{own}"))) else { return true };
        if GetLastError() == ERROR_ALREADY_EXISTS {
            SetEvent(event).ok();
            CloseHandle(event).ok();
            return false;
        }
        let event = event.0 as usize;
        std::thread::spawn(move || {
            let event = windows::Win32::Foundation::HANDLE(event as *mut _);
            while WaitForSingleObject(event, INFINITE) == WAIT_OBJECT_0 {
                opened();
            }
        });
    }
    true
}

/// Where the mouse is, in the desktop's real pixels.
pub fn mouse() -> (i32, i32) {
    let mut at = POINT::default();
    // SAFETY: the out pointer lives through the call.
    unsafe { GetCursorPos(&mut at).ok() };
    (at.x, at.y)
}

/// Whether the user works in one of Recordy's own windows.
pub fn in_front() -> bool {
    let mut owner = 0;
    // SAFETY: the out pointer lives through the call.
    unsafe {
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut owner));
        owner == GetCurrentProcessId()
    }
}

/// Opens the Explorer with this file chosen, or a folder.
pub fn reveal(path: &Path) {
    let mut explorer = std::process::Command::new("explorer.exe");
    if path.is_dir() {
        explorer.arg(path);
    } else {
        // The Explorer reads its own way of quoting.
        explorer.raw_arg(format!("/select,\"{}\"", path.display()));
    }
    explorer.spawn().ok();
}

/// Moves files to the Recycle Bin. `false` when Windows did not.
pub fn recycle(paths: &[&Path]) -> bool {
    let mut list: Vec<u16> = Vec::new();
    for path in paths {
        list.extend(path.to_string_lossy().replace('/', "\\").encode_utf16());
        list.push(0);
    }
    list.push(0);
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(list.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_NOERRORUI | FOF_SILENT).0 as u16,
        ..Default::default()
    };
    // SAFETY: `list` ends with two zeros and outlives the call.
    unsafe { SHFileOperationW(&mut op) == 0 && !op.fAnyOperationsAborted.as_bool() }
}

fn programs() -> PathBuf {
    PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("Programs").join("Recordy")
}

fn start_menu() -> PathBuf {
    PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("Microsoft\\Windows\\Start Menu\\Programs\\Recordy.lnk")
}

/// `System.AppUserModel.ID`: the name by which Windows knows a program.
const APP_ID: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x9f4c2855_9f79_4b39_a8d0_e1d42de1d5f3), pid: 5 };

/// Copies this program to the user's programs and puts it into the Start menu.
pub fn install() -> Result<PathBuf, Box<dyn std::error::Error>> {
    let (from, to) = (std::env::current_exe()?, programs().join("Recordy.exe"));
    std::fs::create_dir_all(programs())?;
    if from != to {
        std::fs::copy(from, &to).map_err(|e| format!("{e}. If Recordy is running, quit it from the tray first."))?;
    }
    // SAFETY: plain COM calls; every string outlives the call it is passed to.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let link = || -> windows::core::Result<()> {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_ALL)?;
            link.SetPath(&HSTRING::from(to.as_path()))?;
            link.SetWorkingDirectory(&HSTRING::from(programs().as_path()))?;
            link.SetDescription(w!("Record an area of the screen"))?;
            // Notifications and windows belong to this entry by the same name.
            let store: IPropertyStore = link.cast()?;
            store.SetValue(&APP_ID, &PROPVARIANT::from(crate::notices::id().as_str()))?;
            store.Commit()?;
            link.cast::<IPersistFile>()?.Save(&HSTRING::from(start_menu().as_path()), true)
        };
        let made = link();
        CoUninitialize();
        made?;
    }
    Ok(to)
}

/// Takes Recordy out of the Start menu and the user's programs. Videos and settings stay.
pub fn uninstall() -> std::io::Result<()> {
    if start_menu().exists() {
        std::fs::remove_file(start_menu())?;
    }
    // SAFETY: plain call; the string outlives it. It fails when there were no notifications.
    unsafe { _ = RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(format!("Software\\Classes\\AppUserModelId\\{}", crate::notices::id()))) };
    let exe = programs().join("Recordy.exe");
    if exe.exists() { std::fs::remove_file(exe) } else { Ok(()) }
}
