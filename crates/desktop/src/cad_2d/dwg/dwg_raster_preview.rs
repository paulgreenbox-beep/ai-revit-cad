//! Read bounded PNG underlays from the selected DWG's own image bundle.

use crate::file_guard::FilePolicy;
use cad_interop::acadsharp_viewport::{CadLinkedPaperImage, CadPaperRaster, CadViewportComposition, CadViewportWarning};
use makepad_widgets::ImageBuffer;
use std::fs;
use std::path::{Path, PathBuf};

const IMAGE_BYTES_LIMIT: u64 = 16 * 1024 * 1024;
const IMAGE_PIXEL_LIMIT: usize = 16 * 1024 * 1024;
const LAYOUT_PIXEL_LIMIT: usize = 32 * 1024 * 1024;
const DISPLAY_EDGE_LIMIT: usize = 2048;

fn bundled_png_name(path: &str) -> Option<&str> {
    let mut parts = path.split(['/', '\\']);
    let directory = parts.next()?;
    let name = parts.next()?;
    if parts.next().is_some() || !directory.eq_ignore_ascii_case("images")
        || name.len() < 5 || name.len() > 112 || name.starts_with('.')
        || !name.as_bytes().iter().all(|ch| ch.is_ascii_alphanumeric() || b"._-".contains(ch))
        || !name.to_ascii_lowercase().ends_with(".png")
    {
        return None;
    }
    Some(name)
}

fn regular_asset(path: &Path, directory: bool) -> bool {
    fs::symlink_metadata(path).is_ok_and(|info| {
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if info.file_attributes() & 0x400 != 0 { return false; }
        }
        !info.file_type().is_symlink() && if directory { info.is_dir() } else { info.is_file() }
    })
}

fn static_png_size(data: &[u8]) -> Option<(usize, usize)> {
    if data.get(..16)? != b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR" { return None; }
    let width = u32::from_be_bytes(data.get(16..20)?.try_into().ok()?) as usize;
    let height = u32::from_be_bytes(data.get(20..24)?.try_into().ok()?) as usize;
    let pixels = width.checked_mul(height)?;
    if width == 0 || height == 0 || width > 8192 || height > 8192 || pixels > IMAGE_PIXEL_LIMIT { return None; }
    let mut cursor = 8usize;
    while cursor < data.len() {
        let length = u32::from_be_bytes(data.get(cursor..cursor + 4)?.try_into().ok()?) as usize;
        let kind = data.get(cursor + 4..cursor + 8)?;
        if kind == b"acTL" { return None; }
        cursor = cursor.checked_add(12)?.checked_add(length)?;
        if cursor > data.len() { return None; }
        if kind == b"IEND" { return Some((width, height)); }
    }
    None
}

fn load_png(policy: &FilePolicy, directory: &Path, reference: &CadLinkedPaperImage,
            remaining_pixels: &mut usize) -> Option<CadPaperRaster> {
    let source = directory.join(bundled_png_name(&reference.relative_path)?);
    if !regular_asset(&source, false) { return None; }
    let canonical = policy.input(&source, IMAGE_BYTES_LIMIT).ok()?;
    if canonical.parent()? != directory { return None; }
    let (actual, bytes) = policy.read(&canonical, IMAGE_BYTES_LIMIT).ok()?;
    if actual != canonical { return None; }
    let (width, height) = static_png_size(&bytes)?;
    if (width, height) != (reference.pixel_width, reference.pixel_height) { return None; }
    let count = width.checked_mul(height)?;
    if count > *remaining_pixels { return None; }
    *remaining_pixels -= count;
    let png = ImageBuffer::from_png(&bytes).ok()?;
    if (png.width, png.height, png.data.len()) != (width, height, count) { return None; }
    let step = width.max(height).div_ceil(DISPLAY_EDGE_LIMIT);
    let (display_width, display_height) = (width.div_ceil(step), height.div_ceil(step));
    let pixels = if step == 1 { png.data } else {
        let mut result = Vec::with_capacity(display_width * display_height);
        for y in (0..height).step_by(step) {
            for x in (0..width).step_by(step) { result.push(png.data[y * width + x]); }
        }
        result
    };
    Some(CadPaperRaster { bounds: reference.bounds, source_handle: reference.source_handle.clone(),
                         width: display_width, height: display_height, pixels: pixels.into() })
}

pub(crate) fn load_linked_paper_images(source: &Path, composition: &mut CadViewportComposition) {
    if composition.linked_paper_images.is_empty() { return; }
    let policy = FilePolicy::from_environment().ok();
    let directory: Option<PathBuf> = policy.as_ref()
        .and_then(|policy| policy.input(source, 128 * 1024 * 1024).ok())
        .and_then(|path| Some(path.parent()?.join("images")))
        .filter(|path| regular_asset(path, true));
    let mut remaining_pixels = LAYOUT_PIXEL_LIMIT;
    for reference in &composition.linked_paper_images {
        let raster = policy.as_ref().zip(directory.as_deref())
            .and_then(|(policy, dir)| load_png(policy, dir, reference, &mut remaining_pixels));
        if let Some(raster) = raster {
            composition.paper_rasters.push(raster);
        } else {
            const CODE: &str = "preview_linked_png_unavailable";
            composition.warning_count += 1;
            *composition.warning_counts.entry(CODE).or_default() += 1;
            if composition.warnings.len() < 128 {
                composition.warnings.push(CadViewportWarning {
                    code: CODE, message: "The linked PNG is missing, outside the drawing's images folder, or exceeds preview limits.",
                    viewport_handle: None, source_handle: Some(reference.source_handle.clone()),
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::bundled_png_name;

    #[test]
    fn linked_raster_paths_are_confined_to_the_image_bundle() {
        assert_eq!(bundled_png_name("images\\01-overview.png"), Some("01-overview.png"));
        assert_eq!(bundled_png_name("images/inner/one.png"), None);
        assert_eq!(bundled_png_name("images/../one.png"), None);
        assert_eq!(bundled_png_name("C:/images/one.png"), None);
        assert_eq!(bundled_png_name("images/one.png:stream"), None);
        assert_eq!(bundled_png_name("images/one.jpg"), None);
    }
}
