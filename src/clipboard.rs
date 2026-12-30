use crate::{Command, Content, smart::Prepared};
use anyhow::{Context, Result, bail, ensure};
use image::{DynamicImage, ImageDecoder, ImageFormat, codecs::bmp::BmpDecoder};
use std::{
    io::Cursor,
    ptr::{null, null_mut},
    sync::{
        Arc, Mutex,
        mpsc::{self, SyncSender},
    },
    thread,
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::{GlobalFree, LocalFree},
    Security::Cryptography::*,
    System::{DataExchange::*, Memory::*, Ole::*, Threading::GetCurrentThreadId},
    UI::{Shell::DragQueryFileW, WindowsAndMessaging::*},
};

pub struct Watch {
    thread: u32,
    pending: Arc<Mutex<Option<u32>>>,
}

fn schedule(pending: &Mutex<Option<u32>>, tx: &SyncSender<Command>, sequence: u32) {
    let mut latest = pending.lock().unwrap();
    if latest.replace(sequence).is_none() && tx.try_send(Command::Capture).is_err() {
        *latest = None;
    }
}

impl Watch {
    pub fn start(send: SyncSender<Command>, owner: isize) -> Result<Self> {
        let (init, ready) = mpsc::sync_channel(1);
        let pending = Arc::new(Mutex::new(None));
        let queue = pending.clone();
        thread::Builder::new()
            .name("Clipboard events".into())
            .spawn(move || unsafe {
                let hwnd = CreateWindowExW(
                    0,
                    windows_sys::w!("STATIC"),
                    null(),
                    0,
                    0,
                    0,
                    0,
                    0,
                    HWND_MESSAGE,
                    null_mut(),
                    null_mut(),
                    null(),
                );
                if hwnd.is_null() || AddClipboardFormatListener(hwnd) == 0 {
                    let _ = init.send(Err(std::io::Error::last_os_error()));
                    if !hwnd.is_null() {
                        DestroyWindow(hwnd);
                    }
                    return;
                }
                let _ = init.send(Ok(GetCurrentThreadId()));
                let mut msg = MSG::default();
                while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                    if msg.message == WM_CLIPBOARDUPDATE {
                        if GetClipboardOwner() as isize != owner {
                            schedule(&queue, &send, GetClipboardSequenceNumber());
                        }
                    } else {
                        DispatchMessageW(&msg);
                    }
                }
                RemoveClipboardFormatListener(hwnd);
                DestroyWindow(hwnd);
            })?;
        Ok(Self {
            thread: ready.recv()??,
            pending,
        })
    }
    pub fn take(&self) -> Option<u32> {
        self.pending.lock().unwrap().take()
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        unsafe {
            PostThreadMessageW(self.thread, WM_QUIT, 0, 0);
        }
    }
}

struct Open;
impl Open {
    fn new(hwnd: isize) -> Result<Self> {
        for _ in 0..8 {
            if unsafe { OpenClipboard(hwnd as _) } != 0 {
                return Ok(Self);
            }
            thread::sleep(Duration::from_millis(12));
        }
        bail!("Another app is using the clipboard. Try again.")
    }
}
impl Drop for Open {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}

fn format(name: &str) -> u32 {
    let wide = name.encode_utf16().chain([0]).collect::<Vec<_>>();
    unsafe { RegisterClipboardFormatW(wide.as_ptr()) }
}
fn has(id: u32) -> bool {
    id != 0 && unsafe { IsClipboardFormatAvailable(id) != 0 }
}

struct Formats {
    excluded: [u32; 3],
    history: u32,
    png: u32,
    html: u32,
}
fn formats() -> &'static Formats {
    static IDS: std::sync::OnceLock<Formats> = std::sync::OnceLock::new();
    IDS.get_or_init(|| Formats {
        excluded: [
            "ExcludeClipboardContentFromMonitorProcessing",
            "Clipboard Viewer Ignore",
            "Clipboard History Exclusion",
        ]
        .map(format),
        history: format("CanIncludeInClipboardHistory"),
        png: format("PNG"),
        html: format("HTML Format"),
    })
}

fn get(id: u32, limit: usize) -> Result<Vec<u8>> {
    unsafe {
        let handle = GetClipboardData(id);
        let n = GlobalSize(handle);
        ensure!(
            (1..=limit).contains(&n),
            "Skipped an empty or oversized clipboard item."
        );
        let bytes = GlobalLock(handle);
        ensure!(!bytes.is_null(), "The clipboard format is unreadable.");
        let data = std::slice::from_raw_parts(bytes.cast::<u8>(), n).to_vec();
        GlobalUnlock(handle);
        Ok(data)
    }
}

pub fn picture(png: bool, bytes: &[u8]) -> Result<DynamicImage> {
    fn decode(decoder: impl ImageDecoder) -> Result<DynamicImage> {
        let (w, h) = decoder.dimensions();
        ensure!(
            w as u64 * h as u64 <= 12_000_000 && decoder.total_bytes() <= 64 << 20,
            "Images are limited to 12 megapixels."
        );
        Ok(DynamicImage::from_decoder(decoder)?)
    }
    let bytes = Cursor::new(bytes);
    if png {
        decode(image::codecs::png::PngDecoder::new(bytes)?)
    } else {
        decode(BmpDecoder::new_without_file_header(bytes)?)
    }
}

pub fn capture(sequence: u32, owner: isize) -> Result<Option<Content>> {
    if unsafe { GetClipboardSequenceNumber() } != sequence {
        return Ok(None);
    }
    let guard = Open::new(owner)?;
    if unsafe { GetClipboardSequenceNumber() } != sequence
        || unsafe { GetClipboardOwner() } as isize == owner
    {
        return Ok(None);
    }
    let ids = formats();
    if ids.excluded.iter().any(|&id| id == 0 || has(id)) || ids.history == 0 {
        return Ok(None);
    }
    let history = ids.history;
    if has(history) && !get(history, 64).is_ok_and(|v| v.starts_with(&1u32.to_le_bytes())) {
        return Ok(None);
    }
    if has(CF_HDROP as u32) {
        let files = unsafe {
            let handle = GetClipboardData(CF_HDROP as u32);
            ensure!(!handle.is_null(), "File list unavailable.");
            let n = DragQueryFileW(handle, u32::MAX, null_mut(), 0);
            ensure!(
                (1..=256).contains(&n),
                "File lists can contain up to 256 paths."
            );
            let mut files = Vec::with_capacity(n as usize);
            for i in 0..n {
                let len = DragQueryFileW(handle, i, null_mut(), 0);
                ensure!(
                    (1..=32767).contains(&len),
                    "An invalid file path was skipped."
                );
                let mut path = vec![0u16; len as usize + 1];
                ensure!(
                    DragQueryFileW(handle, i, path.as_mut_ptr(), len + 1) == len,
                    "File list changed."
                );
                let file = String::from_utf16(&path[..len as usize])?;
                ensure!(
                    std::path::Path::new(&file).is_absolute(),
                    "File paths must be absolute."
                );
                files.push(file);
            }
            files
        };
        return Ok(Some(Content::Files(files)));
    }
    let png = ids.png;
    if let Some(id) = [png, CF_DIBV5 as u32, CF_DIB as u32]
        .into_iter()
        .find(|&id| has(id))
    {
        let data = get(id, 52 << 20)?;
        drop(guard);
        let img = picture(id == png, &data)?;
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, ImageFormat::Png)?;
        ensure!(
            out.position() <= 16 << 20,
            "Compressed images are limited to 16 MiB."
        );
        return Ok(Some(Content::Image {
            w: img.width(),
            h: img.height(),
            png: out.into_inner(),
        }));
    }
    if has(CF_UNICODETEXT as u32) {
        let bytes = get(CF_UNICODETEXT as u32, 2 << 20)?;
        drop(guard);
        let text: String = char::decode_utf16(
            bytes
                .as_chunks::<2>()
                .0
                .iter()
                .copied()
                .map(u16::from_le_bytes)
                .take_while(|&v| v != 0),
        )
        .collect::<Result<_, _>>()?;
        if !text.trim().is_empty() {
            ensure!(
                text.len() <= crate::library::TEXT_LIMIT,
                "Text is limited to 1 MiB."
            );
            return Ok(Some(Content::Text(text)));
        }
    }
    Ok(None)
}

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

fn cf_html(fragment: &str) -> Vec<u8> {
    const START: &str = "<html><head><meta charset=\"utf-8\"></head><body><!--StartFragment-->";
    const END: &str = "<!--EndFragment--></body></html>";
    let header = |html, end, first, last| {
        format!(
            "Version:1.0\r\nStartHTML:{html:010}\r\nEndHTML:{end:010}\r\n\
             StartFragment:{first:010}\r\nEndFragment:{last:010}\r\n"
        )
    };
    // CF_HTML counts UTF-8 bytes from the start of the header, excluding the trailing NUL.
    let html = header(0, 0, 0, 0).len();
    let first = html + START.len();
    let last = first + fragment.len();
    let mut data = header(html, last + END.len(), first, last);
    data.push_str(START);
    data.push_str(fragment);
    data.push_str(END);
    data.push('\0');
    data.into_bytes()
}

fn file_drop(paths: &[String]) -> Vec<u8> {
    let mut data = [20u32, 0, 0, 0, 1]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect::<Vec<_>>();
    for path in paths {
        data.extend(utf16(path));
    }
    data.extend([0, 0]);
    data
}

struct Block(*mut std::ffi::c_void);
impl Block {
    fn new(data: &[u8]) -> Result<Self> {
        unsafe {
            let block = Self(GlobalAlloc(GMEM_MOVEABLE, data.len()));
            ensure!(!block.0.is_null(), "Not enough clipboard memory.");
            let memory = GlobalLock(block.0);
            ensure!(!memory.is_null(), "Could not lock clipboard memory.");
            std::ptr::copy_nonoverlapping(data.as_ptr(), memory.cast(), data.len());
            GlobalUnlock(block.0);
            Ok(block)
        }
    }
    fn publish(self, id: u32) -> Result<()> {
        ensure!(
            !unsafe { SetClipboardData(id, self.0) }.is_null(),
            "Windows rejected this clipboard format."
        );
        std::mem::forget(self);
        Ok(())
    }
}
impl Drop for Block {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                GlobalFree(self.0);
            }
        }
    }
}

pub fn copy_smart(data: &Prepared, hwnd: isize) -> Result<()> {
    let text = Block::new(&utf16(&data.plain))?;
    let rich = data
        .html
        .as_deref()
        .map(|html| {
            ensure!(
                formats().html != 0,
                "Windows HTML format is unavailable. Use Copy instead."
            );
            Block::new(&cf_html(html))
        })
        .transpose()?;
    let _open = Open::new(hwnd)?;
    ensure!(unsafe { EmptyClipboard() } != 0, "Clipboard is busy.");
    // Publish the most descriptive format first, while still offering text on HTML failure.
    let html_result = rich.map(|block| block.publish(formats().html));
    text.publish(CF_UNICODETEXT as u32)
        .context("Windows rejected the plain-text clipboard format.")?;
    if let Some(result) = html_result {
        result.context("Copied plain text only. Windows rejected HTML.")?;
    }
    Ok(())
}

pub fn copy(content: &Content, hwnd: isize) -> Result<()> {
    let (id, block) = match content {
        Content::Text(s) | Content::Snippet(s) => (CF_UNICODETEXT as u32, Block::new(&utf16(s))?),
        Content::Files(paths) => {
            for file in paths {
                let path = std::path::Path::new(file);
                ensure!(
                    path.is_absolute() && path.try_exists()?,
                    "Cannot find {file}. The clipboard has not been changed."
                );
            }
            (CF_HDROP as u32, Block::new(&file_drop(paths))?)
        }
        Content::Image { png, .. } => {
            let mut data = Cursor::new(Vec::new());
            picture(true, png)?.write_to(&mut data, ImageFormat::Bmp)?;
            (CF_DIB as u32, Block::new(&data.into_inner()[14..])?)
        }
    };
    let _open = Open::new(hwnd)?;
    ensure!(unsafe { EmptyClipboard() } != 0, "Clipboard is busy.");
    block.publish(id)?;
    if let Content::Image { png, .. } = content {
        let _ = Block::new(png).and_then(|b| b.publish(formats().png));
    }
    Ok(())
}

pub fn protect(bytes: &[u8], encrypt: bool) -> Result<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len().try_into()?,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        let ok = if encrypt {
            CryptProtectData(
                &input,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &input,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error()).context("Windows data protection failed");
        }
        let result = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        LocalFree(out.pbData.cast());
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn office_clipboard_offsets_and_utf16_fallback_round_trip_unicode() {
        let data = crate::smart::prepare(
            "## Résumé 📝\n\nProduct | Cost\n---|---\n東京 | €42",
            crate::smart::Destination::Outlook,
        )
        .unwrap();
        let fragment = data.html.unwrap();
        let bytes = cf_html(&fragment);
        let packet = std::str::from_utf8(&bytes).unwrap();
        let offset = |name: &str| -> usize {
            packet
                .lines()
                .find_map(|line| line.strip_prefix(name))
                .unwrap()
                .parse()
                .unwrap()
        };
        let start = offset("StartHTML:");
        let end = offset("EndHTML:");
        let first = offset("StartFragment:");
        let last = offset("EndFragment:");
        assert!(packet[start..first].starts_with("<html>"));
        assert!(packet[start..first].ends_with("<!--StartFragment-->"));
        assert_eq!(&bytes[first..last], fragment.as_bytes());
        assert_eq!(&packet[last..end], "<!--EndFragment--></body></html>");
        assert_eq!(&bytes[end..], &[0]);
        let fallback = utf16(&data.plain);
        let units = fallback
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect::<Vec<_>>();
        assert_eq!(
            String::from_utf16(&units).unwrap(),
            "Résumé 📝\r\n\r\nProduct\tCost\r\n東京\t€42\0"
        );
    }

    #[test]
    fn a_burst_only_schedules_the_newest_copy_and_recovers_from_a_full_channel() {
        let (tx, rx) = mpsc::sync_channel(1);
        let pending = Mutex::new(None);
        for sequence in 1..=100 {
            schedule(&pending, &tx, sequence);
        }
        assert!(matches!(rx.try_recv(), Ok(Command::Capture)));
        assert_eq!(pending.lock().unwrap().take(), Some(100));
        assert!(rx.try_recv().is_err());
        tx.try_send(Command::Clear).unwrap();
        schedule(&pending, &tx, 101);
        assert!(matches!(rx.try_recv(), Ok(Command::Clear)));
        schedule(&pending, &tx, 102);
        assert!(matches!(rx.try_recv(), Ok(Command::Capture)));
        assert_eq!(pending.lock().unwrap().take(), Some(102));
    }

    #[test]
    fn file_lists_and_images_round_trip_without_changing_the_system_clipboard() {
        let names = [
            r"C:\one.txt".to_owned(),
            "D:\\\u{6d4b}\u{8bd5}.jpg".to_owned(),
        ];
        let drop = Block::new(&file_drop(&names)).unwrap();
        unsafe {
            assert_eq!(DragQueryFileW(drop.0, u32::MAX, null_mut(), 0), 2);
            let mut path = [0; 256];
            let n = DragQueryFileW(drop.0, 1, path.as_mut_ptr(), path.len() as u32);
            assert_eq!(String::from_utf16(&path[..n as usize]).unwrap(), names[1]);
        }
        let image = DynamicImage::new_rgb8(13, 7);
        for format in [ImageFormat::Bmp, ImageFormat::Png] {
            let mut file = Cursor::new(Vec::new());
            image.write_to(&mut file, format).unwrap();
            let png = format == ImageFormat::Png;
            let preview = picture(png, &file.get_ref()[if png { 0 } else { 14 }..]).unwrap();
            assert_eq!((preview.width(), preview.height()), (13, 7));
        }
    }

    #[test]
    fn private_storage_round_trips_unicode_file_lists_without_plaintext() {
        let raw = file_drop(&[r"C:\a.txt".into(), "C:\\\u{4e00}.png".into()]);
        let encrypted = protect(&raw, true).unwrap();
        assert_ne!(raw, encrypted);
        assert_eq!(protect(&encrypted, false).unwrap(), raw);
        assert!(raw.ends_with(&[0; 4]));
    }
}
