//! Shell icon extraction: resolves `.lnk` / `.url` icon sources, pulls the
//! best available shell icon (up to 256 px), normalises it to a centred
//! 256x256 RGBA PNG and writes a placeholder when nothing can be extracted.

use crate::wide;
use std::ffi::c_void;
use std::fs::File;
use std::path::Path;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection,
    DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, GetDC, GetObjectW, HGDIOBJ, ReleaseDC,
    SelectObject,
};
use windows::Win32::Storage::FileSystem::WIN32_FIND_DATAW;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, IPersistFile,
    STGM_READ,
};
use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
use windows::Win32::UI::Shell::{
    SHFILEINFOW, SHGFI_ICON, SHGFI_LARGEICON, SHGFI_SYSICONINDEX, SHGetFileInfoW, SHGetImageList,
    SHIL_EXTRALARGE, SHIL_JUMBO, ShellLink,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DI_NORMAL, DestroyIcon, DrawIconEx, GetIconInfo, HICON, ICONINFO,
};

/// Output edge length of the cached icon PNGs.
const OUTPUT_SIZE: usize = 256;
/// Transparent-square placeholder size when extraction fails.
const PLACEHOLDER_SIZE: usize = 128;

/// Target path and icon location of a `.lnk` shortcut as stored in the link.
/// Both may be empty; strings are returned without surrounding quotes.
pub fn shortcut_info(path: &Path) -> (String, String) {
    let file = wide(path.as_os_str());
    unsafe {
        // A failure here (e.g. the thread already uses another apartment
        // model) is harmless: the shell link works with an existing COM
        // apartment just as well.
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let Ok(link) = CoCreateInstance::<_, windows::Win32::UI::Shell::IShellLinkW>(
            &ShellLink,
            None,
            CLSCTX_INPROC_SERVER,
        ) else {
            return (String::new(), String::new());
        };
        use windows::core::Interface as _;
        let Ok(persist) = link.cast::<IPersistFile>() else {
            return (String::new(), String::new());
        };
        if persist
            .Load(windows::core::PCWSTR(file.as_ptr()), STGM_READ)
            .is_err()
        {
            return (String::new(), String::new());
        }
        let mut target_buf = [0u16; 1024];
        let mut find = WIN32_FIND_DATAW::default();
        let target = if link.GetPath(&mut target_buf, &mut find, 0).is_ok() {
            from_wide_buf(&target_buf)
        } else {
            String::new()
        };
        let mut icon_buf = [0u16; 1024];
        let mut index = 0i32;
        let icon = if link.GetIconLocation(&mut icon_buf, &mut index).is_ok() {
            from_wide_buf(&icon_buf)
        } else {
            String::new()
        };
        (target, icon)
    }
}

fn from_wide_buf(buffer: &[u16]) -> String {
    let mut length = 0;
    while length < buffer.len() && buffer[length] != 0 {
        length += 1;
    }
    String::from_utf16_lossy(&buffer[..length])
}

unsafe fn system_icon(path: &Path, use_jumbo: bool) -> Option<HICON> {
    let wide_path = wide(path.as_os_str());
    let mut info = SHFILEINFOW::default();
    let ok = unsafe {
        SHGetFileInfoW(
            windows::core::PCWSTR(wide_path.as_ptr()),
            windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut info),
            core::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_SYSICONINDEX,
        )
    };
    if ok != 0 {
        let list_type = if use_jumbo {
            SHIL_JUMBO
        } else {
            SHIL_EXTRALARGE
        };
        if let Ok(list) = unsafe { SHGetImageList::<IImageList>(list_type as i32) }
            && let Ok(icon) = unsafe { list.GetIcon(info.iIcon, ILD_TRANSPARENT.0) }
            && !icon.0.is_null()
        {
            return Some(icon);
        }
    }
    let mut fallback = SHFILEINFOW::default();
    let ok = unsafe {
        SHGetFileInfoW(
            windows::core::PCWSTR(wide_path.as_ptr()),
            windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES(0),
            Some(&mut fallback),
            core::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_ICON | SHGFI_LARGEICON,
        )
    };
    (ok != 0 && !fallback.hIcon.0.is_null()).then_some(fallback.hIcon)
}

/// Native edge length of an icon (from its colour bitmap), when available.
unsafe fn icon_extent(hicon: HICON) -> Option<(i32, i32)> {
    let mut info = ICONINFO::default();
    unsafe { GetIconInfo(hicon, &mut info) }.ok()?;
    let mut width = 0;
    let mut height = 0;
    if !info.hbmColor.0.is_null() {
        let mut bitmap = BITMAP::default();
        let read = unsafe {
            GetObjectW(
                HGDIOBJ(info.hbmColor.0),
                core::mem::size_of::<BITMAP>() as i32,
                Some(&mut bitmap as *mut BITMAP as *mut c_void),
            )
        };
        if read != 0 {
            width = bitmap.bmWidth;
            height = bitmap.bmHeight;
        }
    }
    if !info.hbmColor.0.is_null() {
        let _ = unsafe { DeleteObject(HGDIOBJ(info.hbmColor.0)) };
    }
    if !info.hbmMask.0.is_null() {
        let _ = unsafe { DeleteObject(HGDIOBJ(info.hbmMask.0)) };
    }
    (width > 0 && height > 0).then_some((width, height))
}

/// Draws `hicon` into a 32bpp top-down DIB and returns RGBA pixels plus the
/// square edge length.
unsafe fn render_icon(hicon: HICON) -> Option<(Vec<u8>, usize)> {
    let (native_w, native_h) = unsafe { icon_extent(hicon) }.unwrap_or((256, 256));
    let extent = native_w.max(native_h).clamp(1, 512);
    let size = extent.min(OUTPUT_SIZE as i32) as usize;
    let draw_w = ((native_w as f32) * size as f32 / extent as f32)
        .round()
        .max(1.0) as i32;
    let draw_h = ((native_h as f32) * size as f32 / extent as f32)
        .round()
        .max(1.0) as i32;
    let offset_x = (size as i32 - draw_w) / 2;
    let offset_y = (size as i32 - draw_h) / 2;

    unsafe {
        let screen = GetDC(None);
        if screen.0.is_null() {
            return None;
        }
        let mem = CreateCompatibleDC(Some(screen));
        if mem.0.is_null() {
            ReleaseDC(None, screen);
            return None;
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: core::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size as i32,
                biHeight: -(size as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = core::ptr::null_mut();
        let Ok(bitmap) = CreateDIBSection(Some(mem), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)
        else {
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
            return None;
        };
        if bits.is_null() {
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
            return None;
        }
        let old = SelectObject(mem, HGDIOBJ(bitmap.0));
        let drawn = DrawIconEx(
            mem, offset_x, offset_y, hicon, draw_w, draw_h, 0, None, DI_NORMAL,
        );
        let _ = GdiFlush();
        let mut rgba = vec![0u8; size * size * 4];
        if drawn.is_ok() {
            // DIB pixels are BGRA with premultiplied-or-straight alpha; icons
            // drawn by DrawIconEx carry straight alpha.
            let source = core::slice::from_raw_parts(bits as *const u8, size * size * 4);
            for (dst, src) in rgba
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(source.as_chunks::<4>().0)
            {
                dst[0] = src[2];
                dst[1] = src[1];
                dst[2] = src[0];
                dst[3] = src[3];
            }
        }
        SelectObject(mem, old);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        if drawn.is_err() {
            return None;
        }
        // Icons without an alpha channel come out fully transparent; treat
        // them as opaque.
        if rgba.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 0) {
            for pixel in rgba.as_chunks_mut::<4>().0 {
                pixel[3] = 255;
            }
        }
        Some((rgba, size))
    }
}

fn alpha_bbox(rgba: &[u8], size: usize) -> Option<(usize, usize, usize, usize)> {
    let mut min_x = usize::MAX;
    let mut min_y = usize::MAX;
    let mut max_x = 0;
    let mut max_y = 0;
    let mut found = false;
    for y in 0..size {
        for x in 0..size {
            if rgba[(y * size + x) * 4 + 3] > 8 {
                found = true;
                min_x = min_x.min(x);
                min_y = min_y.min(y);
                max_x = max_x.max(x);
                max_y = max_y.max(y);
            }
        }
    }
    found.then_some((min_x, min_y, max_x, max_y))
}

/// Crops to the visible content and centres it on a transparent square, the
/// way the Python build normalised icon pixmaps.
fn normalise(rgba: &[u8], size: usize) -> Option<(Vec<u8>, usize)> {
    let (min_x, min_y, max_x, max_y) = alpha_bbox(rgba, size)?;
    let box_w = max_x - min_x + 1;
    let box_h = max_y - min_y + 1;
    if box_w >= size.saturating_sub(4) && box_h >= size.saturating_sub(4) {
        return Some((rgba.to_vec(), size));
    }
    let side = box_w.max(box_h).max(1);
    let mut square = vec![0u8; side * side * 4];
    let offset_x = (side - box_w) / 2;
    let offset_y = (side - box_h) / 2;
    for y in 0..box_h {
        let src_start = ((min_y + y) * size + min_x) * 4;
        let dst_start = ((offset_y + y) * side + offset_x) * 4;
        square[dst_start..dst_start + box_w * 4]
            .copy_from_slice(&rgba[src_start..src_start + box_w * 4]);
    }
    Some((square, side))
}

/// Bilinear resize with premultiplied alpha; output is `dst x dst` RGBA.
fn resize_square(rgba: &[u8], size: usize, dst: usize) -> Vec<u8> {
    if size == dst {
        return rgba.to_vec();
    }
    let mut out = vec![0u8; dst * dst * 4];
    let scale = size as f32 / dst as f32;
    for y in 0..dst {
        let sy = ((y as f32 + 0.5) * scale - 0.5).max(0.0);
        let y0 = sy.floor() as usize;
        let y1 = (y0 + 1).min(size - 1);
        let fy = sy - sy.floor();
        for x in 0..dst {
            let sx = ((x as f32 + 0.5) * scale - 0.5).max(0.0);
            let x0 = sx.floor() as usize;
            let x1 = (x0 + 1).min(size - 1);
            let fx = sx - sx.floor();
            let mut acc = [0f32; 4];
            for (px, wx, py, wy) in [
                (x0, 1.0 - fx, y0, 1.0 - fy),
                (x1, fx, y0, 1.0 - fy),
                (x0, 1.0 - fx, y1, fy),
                (x1, fx, y1, fy),
            ] {
                let weight = wx * wy;
                let index = (py * size + px) * 4;
                let alpha = rgba[index + 3] as f32 / 255.0;
                acc[0] += rgba[index] as f32 * alpha * weight;
                acc[1] += rgba[index + 1] as f32 * alpha * weight;
                acc[2] += rgba[index + 2] as f32 * alpha * weight;
                acc[3] += rgba[index + 3] as f32 * weight;
            }
            let out_index = (y * dst + x) * 4;
            let alpha = acc[3];
            if alpha > 0.0 {
                // acc[0..3] hold colour * alpha (0..1); undo the premultiply.
                let factor = alpha / 255.0;
                out[out_index] = (acc[0] / factor).round().clamp(0.0, 255.0) as u8;
                out[out_index + 1] = (acc[1] / factor).round().clamp(0.0, 255.0) as u8;
                out[out_index + 2] = (acc[2] / factor).round().clamp(0.0, 255.0) as u8;
                out[out_index + 3] = alpha.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

fn write_png(dest: &Path, rgba: &[u8], size: usize) -> bool {
    if let Some(parent) = dest.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let Ok(file) = File::create(dest) else {
        return false;
    };
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), size as u32, size as u32);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let Ok(mut writer) = encoder.write_header() else {
        return false;
    };
    writer.write_image_data(rgba).is_ok()
}

/// Extracts the shell icon of `source` (a file, folder, shortcut or `.exe`)
/// and writes it as a normalised 256x256 RGBA PNG to `dest`. Returns `false`
/// when no icon could be rendered.
pub fn extract_icon_png(source: &Path, dest: &Path) -> bool {
    let icon = unsafe { system_icon(source, true).or_else(|| system_icon(source, false)) };
    let Some(icon) = icon else {
        return false;
    };
    let rendered = unsafe { render_icon(icon) };
    unsafe {
        let _ = DestroyIcon(icon);
    }
    let Some((rgba, size)) = rendered else {
        return false;
    };
    let Some((square, side)) = normalise(&rgba, size) else {
        return false;
    };
    let output = resize_square(&square, side, OUTPUT_SIZE);
    write_png(dest, &output, OUTPUT_SIZE)
}

/// Writes the fallback icon: a dark grey rounded rectangle on transparency.
pub fn write_placeholder_png(dest: &Path) -> bool {
    let size = PLACEHOLDER_SIZE;
    let mut rgba = vec![0u8; size * size * 4];
    // Rounded rect (14, 10, 100, 88) with corner radius 18.
    let (left, top, width, height, radius) = (14.0f32, 10.0f32, 100.0f32, 88.0f32, 18.0f32);
    let half_w = width / 2.0;
    let half_h = height / 2.0;
    let center_x = left + half_w;
    let center_y = top + half_h;
    for y in 0..size {
        for x in 0..size {
            let px = x as f32 + 0.5 - center_x;
            let py = y as f32 + 0.5 - center_y;
            let dx = px.abs() - (half_w - radius);
            let dy = py.abs() - (half_h - radius);
            let outside = dx.max(0.0).powi(2) + dy.max(0.0).powi(2);
            let distance = outside.sqrt() + dx.max(dy).min(0.0) - radius;
            let coverage = (0.5 - distance).clamp(0.0, 1.0);
            if coverage > 0.0 {
                let index = (y * size + x) * 4;
                rgba[index] = 105;
                rgba[index + 1] = 105;
                rgba[index + 2] = 105;
                rgba[index + 3] = (coverage * 255.0).round() as u8;
            }
        }
    }
    write_png(dest, &rgba, size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalise_centres_small_content_on_a_transparent_square() {
        // 8x8 image with a single opaque pixel at (1, 2).
        let mut rgba = vec![0u8; 8 * 8 * 4];
        rgba[(2 * 8 + 1) * 4 + 3] = 255;
        rgba[(2 * 8 + 1) * 4] = 200;
        let (square, side) = normalise(&rgba, 8).expect("bbox");
        assert_eq!(side, 1);
        assert_eq!(&square[..4], &[200, 0, 0, 255]);
    }

    #[test]
    fn normalise_rejects_fully_transparent_images() {
        assert!(normalise(&[0u8; 16], 2).is_none());
    }

    #[test]
    fn resize_keeps_solid_colour() {
        let rgba = [10u8, 20, 30, 255].repeat(4);
        let out = resize_square(&rgba, 2, 4);
        assert!(
            out.as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| *pixel == [10, 20, 30, 255])
        );
    }

    #[test]
    fn placeholder_png_is_written() {
        let dir = std::env::temp_dir().join(format!("desknest-icon-test-{}", std::process::id()));
        let dest = dir.join("placeholder.png");
        assert!(write_placeholder_png(&dest));
        let bytes = std::fs::read(&dest).expect("png");
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
