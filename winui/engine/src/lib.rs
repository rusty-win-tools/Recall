// Keep the clipboard format/exclusion checks and converters shared with classic Recall.
#[path = r"..\..\..\src\clipboard.rs"]
pub mod clipboard;
#[allow(
    clippy::len_without_is_empty,
    reason = "Classic Compose is now visible through a library crate."
)]
#[path = r"..\..\..\src\compose.rs"]
pub mod compose;
pub mod library;
pub use library::Content;

pub enum Command {
    Capture,
    Clear,
}

pub mod smart {
    mod pulse_ui {
        pub mod native {
            pub fn executable(pid: u32) -> Option<std::path::PathBuf> {
                use windows_sys::Win32::{Foundation::CloseHandle, System::Threading::*};
                if pid == 0 {
                    return None;
                }
                let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
                if handle.is_null() {
                    return None;
                }
                let mut buffer = vec![0; 32768];
                let mut size = buffer.len() as u32;
                let ok = unsafe {
                    QueryFullProcessImageNameW(handle, 0, buffer.as_mut_ptr(), &mut size)
                };
                unsafe { CloseHandle(handle) };
                (ok != 0).then(|| String::from_utf16_lossy(&buffer[..size as usize]).into())
            }
        }
    }
    include!(r"..\..\..\src\smart.rs");
}
