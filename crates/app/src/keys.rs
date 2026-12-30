//! Keys that another program has already taken from Windows.
//!
//! Windows gives a key to the first program that asks for it, and then no other program sees
//! it: neither as a key for every program, nor in its own window. A hook sees each key before
//! that. It costs a little on every key press, so it is there only while something needs it.

use std::cell::RefCell;
use std::sync::mpsc;
use windows::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{GetCurrentThread, GetCurrentThreadId, SetThreadPriority, THREAD_PRIORITY_HIGHEST};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VIRTUAL_KEY, VK_CONTROL, VK_LWIN, VK_MENU, VK_RWIN, VK_SHIFT};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetMessageW, HC_ACTION, KBDLLHOOKSTRUCT, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW, SetWindowsHookExW,
    UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_QUIT, WM_SYSKEYDOWN,
};

/// Gets the keys as text, and whether they go down. Its answer to a key that goes down says
/// whether to keep it from every other program. It hears a key come up only if it kept it.
type Hear = Box<dyn Fn(&str, bool) -> bool>;

struct Ear {
    hear: Hear,
    /// The keys that were kept and are still down.
    held: Vec<(u16, String)>,
}

thread_local!(static EAR: RefCell<Option<Ear>> = const { RefCell::new(None) });

/// Hears the keyboard until it is dropped.
pub struct Hook(u32);

impl Hook {
    /// `None` when Windows does not allow it.
    pub fn new(hear: impl Fn(&str, bool) -> bool + Send + 'static) -> Option<Self> {
        let (tell, told) = mpsc::channel();
        // Windows waits for the hook on every key, so it gets a thread that does nothing else.
        std::thread::spawn(move || {
            EAR.set(Some(Ear { hear: Box::new(hear), held: Vec::new() }));
            let mut message = MSG::default();
            // SAFETY: plain calls; the hook is removed on the thread that set it, before it ends.
            unsafe {
                SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST).ok();
                // The thread can be sent messages only after it has looked for one.
                let _ = PeekMessageW(&mut message, None, 0, 0, PM_NOREMOVE);
                let program = GetModuleHandleW(None).ok().map(Into::into);
                let Ok(hook) = SetWindowsHookExW(WH_KEYBOARD_LL, Some(on_event), program, 0) else { return };
                tell.send(GetCurrentThreadId()).ok();
                while GetMessageW(&mut message, None, 0, 0).0 > 0 {}
                UnhookWindowsHookEx(hook).ok();
            }
        });
        told.recv().ok().map(Self)
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        // SAFETY: a message without pointers, to a thread that ends only because of it.
        unsafe { PostThreadMessageW(self.0, WM_QUIT, WPARAM(0), LPARAM(0)).ok() };
    }
}

unsafe extern "system" fn on_event(code: i32, message: WPARAM, event: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        // SAFETY: with this code, Windows passes a pointer that is good for the call.
        let key = unsafe { (*(event.0 as *const KBDLLHOOKSTRUCT)).vkCode } as u16;
        let down = matches!(message.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
        if EAR.with_borrow_mut(|ear| ear.as_mut().is_some_and(|ear| ear.keeps(key, down))) {
            return LRESULT(1);
        }
    }
    // SAFETY: passes on what Windows gave.
    unsafe { CallNextHookEx(None, code, message, event) }
}

impl Ear {
    fn keeps(&mut self, key: u16, down: bool) -> bool {
        if let Some(i) = self.held.iter().position(|h| h.0 == key) {
            // A key that is held goes down again and again. Only the first time counts.
            if !down {
                let (_, keys) = self.held.remove(i);
                (self.hear)(&keys, false);
            }
            return true;
        }
        let Some(keys) = down.then(modifiers).flatten().and_then(|with| combination(key, with)) else { return false };
        let kept = (self.hear)(&keys, true);
        if kept {
            self.held.push((key, keys));
        }
        kept
    }
}

/// Whether Ctrl, Alt and Shift are down. With the Windows key, a combination is for Windows.
fn modifiers() -> Option<[bool; 3]> {
    // SAFETY: a plain call.
    let down = |key: VIRTUAL_KEY| unsafe { GetAsyncKeyState(key.0 as i32) } < 0;
    (!down(VK_LWIN) && !down(VK_RWIN)).then(|| [VK_CONTROL, VK_MENU, VK_SHIFT].map(down))
}

/// The key and its Ctrl, Alt and Shift, as the settings write them. A key that types needs
/// Ctrl or Alt with it, or it could not be typed any more.
fn combination(key: u16, with: [bool; 3]) -> Option<String> {
    let name = match key {
        0x70..=0x87 => format!("f{}", key - 0x6F),
        0x30..=0x39 | 0x41..=0x5A if with[0] || with[1] => (key as u8 as char).to_ascii_lowercase().to_string(),
        0x2C => "printscreen".into(),
        0x2D => "insert".into(),
        _ => return None,
    };
    let words = ["ctrl+", "alt+", "shift+"].into_iter().zip(with).filter_map(|(word, on)| on.then_some(word));
    Some(words.collect::<String>() + &name)
}

/// Whether a hook can hear these keys. The settings file may hold others, written by hand.
pub fn can_hear(keys: &str) -> bool {
    let with = ["ctrl", "alt", "shift"].map(|word| keys.split('+').any(|part| part == word));
    (0..=0xFF).any(|key| combination(key, with).as_deref() == Some(keys))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: [bool; 3] = [false; 3];

    #[test]
    fn a_letter_alone_is_not_a_key_for_every_program() {
        assert_eq!(combination(0x52, NONE), None);
        assert_eq!(combination(0x52, [false, false, true]), None);
        assert_eq!(combination(0x78, NONE).as_deref(), Some("f9"));
        assert_eq!(combination(0x52, [true, false, true]).as_deref(), Some("ctrl+shift+r"));
        assert_eq!(combination(0x2C, [false, false, true]).as_deref(), Some("shift+printscreen"));
    }

    #[test]
    fn a_hook_hears_every_key_that_can_be_chosen_and_windows_knows_it_too() {
        for key in 0..=0xFF {
            for with in [NONE, [true, false, false], [false, true, true], [true; 3]] {
                if let Some(keys) = combination(key, with) {
                    assert!(can_hear(&keys) && keys.parse::<rune::Shortcut>().is_ok(), "{keys}");
                }
            }
        }
        assert!(!can_hear("z") && !can_hear("ctrl+space") && !can_hear("shift+ctrl+r"));
    }

    #[test]
    fn a_held_key_counts_once_and_other_keys_pass() {
        let heard = std::rc::Rc::new(RefCell::new(Vec::new()));
        let log = heard.clone();
        let hear = move |keys: &str, down: bool| {
            log.borrow_mut().push((keys.to_string(), down));
            keys.ends_with("f9")
        };
        let mut ear = Ear { hear: Box::new(hear), held: Vec::new() };
        assert!(ear.keeps(0x78, true) && ear.keeps(0x78, true) && ear.keeps(0x78, false));
        assert!(!ear.keeps(0x77, true) && !ear.keeps(0x77, false));
        let downs: Vec<bool> = heard.borrow().iter().map(|h| h.1).collect();
        assert_eq!(downs, [true, false, true]);
    }
}
