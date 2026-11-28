//! Deterministic PDF 1.4 writer for the ephemeral paper-space display list.
//! The built-in Helvetica font covers printable ASCII only. Any other text is
//! visibly omitted and reported before output is allocated.

use crate::{
    CompiledSheet, CompiledSheetSet, ExportStatus, MAX_PAPER_DIMENSION_MM, MAX_PDF_BYTES,
    MAX_PRIMITIVES, MAX_SHEETS, MAX_TEXT_BYTES, MAX_VIEWPORTS_PER_SHEET, MM_TO_PDF_POINT,
    PaperPrimitive, PaperPrimitiveGeometry, PaperRect, PdfExport, PdfOptions, PrintStyle,
    SheetLoss, SheetsError, SheetsResult,
};
use drafting_core::Point2;
use crate::font::{FontCatalog, FontSet, GlyphMetrics, MAX_FONT_CIDS_PER_FACE};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::{FRAC_PI_4, TAU};

const MAX_PAPER_COORDINATE_MM: f64 = crate::MAX_MODEL_COORDINATE_M * 1000.0;
const MIN_PRINT_DIMENSION_MM: f64 = 0.000001;
const OMITTED_TEXT: &str = "[TEXT OMITTED]";
const MAX_LOSS_MESSAGE_BYTES: usize = MAX_TEXT_BYTES + 1024;

pub(crate) fn export_compiled_pdf(
    compiled: &CompiledSheetSet,
    options: &PdfOptions,
) -> SheetsResult<PdfExport> {
    let losses = preflight(compiled)?;
    // The strict path refuses every recorded loss before constructing PDF bytes.
    if !options.allow_lossy && !losses.is_empty() {
        return Err(SheetsError::LossRefused { losses });
    }

    let page_count = compiled.pages.len();
    let mut pdf = PdfWriter::new();
    pdf.bytes.push(b"%PDF-1.4\n")?;
    pdf.object(1, b"<< /Type /Catalog /Pages 2 0 R >>\n")?;

    let mut pages = String::from("<< /Type /Pages /Kids [");
    for index in 0..page_count {
        pages.push_str(&format!(" {} 0 R", 4 + 2 * index));
    }
    pages.push_str(&format!(" ] /Count {page_count} >>\n"));
    pdf.object(2, pages.as_bytes())?;
    pdf.object(3, b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\n")?;

    for (index, page) in compiled.pages.iter().enumerate() {
        let page_object = 4 + 2 * index;
        let content_object = page_object + 1;
        let width_pt = number(pt(page.paper_width_mm));
        let height_pt = number(pt(page.paper_height_mm));
        let body = format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {width_pt} {height_pt}] \
             /Resources << /Font << /F1 3 0 R >> >> /Contents {content_object} 0 R >>\n"
        );
        pdf.object(page_object, body.as_bytes())?;
        let content = render_page(page)?;
        pdf.stream_object(content_object, &content)?;
    }

    pdf.finish()?;
    let bytes = pdf.bytes.into_inner();
    let pdf_sha256 = format!("{:x}", Sha256::digest(&bytes));
    Ok(PdfExport {
        bytes,
        status: if losses.is_empty() {
            ExportStatus::Complete
        } else {
            ExportStatus::Partial
        },
        losses,
        source_bindings: compiled.source_bindings.clone(),
        sheet_set_fingerprint: compiled.sheet_set_fingerprint.clone(),
        pdf_sha256,
        page_count,
    })
}

fn preflight(compiled: &CompiledSheetSet) -> SheetsResult<Vec<SheetLoss>> {
    preflight_with_policy(compiled, true)
}

fn preflight_with_policy(compiled: &CompiledSheetSet, check_helvetica: bool) -> SheetsResult<Vec<SheetLoss>> {
    if compiled.pages.is_empty() {
        return invalid("pages".into(), "PDF export requires at least one printable sheet");
    }
    if compiled.pages.len() > MAX_SHEETS {
        return limit("too many PDF pages");
    }
    if compiled.source_bindings.len() > MAX_SHEETS * MAX_VIEWPORTS_PER_SHEET {
        return limit("too many source bindings");
    }
    if compiled.losses.len() > MAX_PRIMITIVES {
        return limit("too many export losses");
    }
    bounded_text(&compiled.sheet_set_fingerprint, "sheet_set_fingerprint")?;
    for binding in &compiled.source_bindings {
        bounded_text(&binding.document_id, "source_bindings.document_id")?;
        bounded_text(&binding.source_fingerprint, "source_bindings.source_fingerprint")?;
    }
    for loss in &compiled.losses {
        bounded_text(&loss.code, "losses.code")?;
        if loss.message.len() > MAX_LOSS_MESSAGE_BYTES {
            return limit("losses.message exceeds the supported report length");
        }
    }

    let mut losses = compiled.losses.clone();
    let mut sheet_ids = BTreeSet::new();
    let mut primitive_count = 0usize;
    for (page_index, page) in compiled.pages.iter().enumerate() {
        if page.sheet_id.get() == 0 || !sheet_ids.insert(page.sheet_id) {
            return invalid(format!("pages[{page_index}].sheet_id"), "zero or duplicate sheet ID");
        }
        valid_paper_dimension(page.paper_width_mm, format!("pages[{page_index}].paper_width_mm"))?;
        valid_paper_dimension(page.paper_height_mm, format!("pages[{page_index}].paper_height_mm"))?;
        primitive_count = primitive_count
            .checked_add(page.primitives.len())
            .ok_or_else(|| SheetsError::ResourceLimit { message: "primitive count overflow".into() })?;
        if primitive_count > MAX_PRIMITIVES {
            return limit("too many PDF primitives");
        }

        let mut has_unsupported_text = false;
        let mut has_arc = false;
        for (primitive_index, primitive) in page.primitives.iter().enumerate() {
            let path = format!("pages[{page_index}].primitives[{primitive_index}]");
            valid_style(&primitive.style, &format!("{path}.style"))?;
            if let Some(clip) = &primitive.clip_mm {
                valid_clip(clip, page, &format!("{path}.clip_mm"))?;
            }
            match &primitive.geometry {
                PaperPrimitiveGeometry::Fill { points_mm } => {
                    if !(3..=4).contains(&points_mm.len()) { return invalid(path, "fill must have three or four points"); }
                    for point in points_mm { valid_point(*point, &format!("{path}.points_mm"))?; }
                }
                PaperPrimitiveGeometry::Line { start_mm, end_mm } => {
                    valid_point(*start_mm, &format!("{path}.start_mm"))?;
                    valid_point(*end_mm, &format!("{path}.end_mm"))?;
                }
                PaperPrimitiveGeometry::Arc {
                    center_mm, radius_mm, start_angle_rad, sweep_angle_rad,
                } => {
                    valid_point(*center_mm, &format!("{path}.center_mm"))?;
                    if !radius_mm.is_finite() || *radius_mm <= 0.0 || *radius_mm > MAX_PAPER_COORDINATE_MM {
                        return invalid(format!("{path}.radius_mm"), "arc radius must be finite and positive");
                    }
                    if !start_angle_rad.is_finite()
                        || !sweep_angle_rad.is_finite()
                        || *sweep_angle_rad == 0.0
                        || sweep_angle_rad.abs() > TAU + 1.0e-9
                    {
                        return invalid(format!("{path}.angles"), "arc angles must be finite with a nonzero sweep up to one turn");
                    }
                    // Cubic segments of at most 45 degrees approximate the analytic arc.
                    has_arc = true;
                }
                PaperPrimitiveGeometry::Text { origin_mm, text, height_mm, rotation_rad } => {
                    valid_point(*origin_mm, &format!("{path}.origin_mm"))?;
                    if !height_mm.is_finite()
                        || *height_mm < MIN_PRINT_DIMENSION_MM
                        || *height_mm > MAX_PAPER_DIMENSION_MM
                    {
                        return invalid(format!("{path}.height_mm"), "text height is outside the printable range");
                    }
                    if !rotation_rad.is_finite() {
                        return invalid(format!("{path}.rotation_rad"), "text rotation must be finite");
                    }
                    bounded_text(text, &format!("{path}.text"))?;
                    has_unsupported_text |= check_helvetica && !printable_ascii(text);
                }
            }
        }
        if has_unsupported_text {
            append_page_loss_if_absent(
                &mut losses,
                page,
                "unicode_text_omitted",
                "PDF Helvetica cannot represent one or more text items; [TEXT OMITTED] is printed",
            )?;
        }
        if has_arc {
            append_page_loss_if_absent(
                &mut losses,
                page,
                "arc_vector_approximation",
                "Circular arcs are represented by cubic Bezier segments of at most 45 degrees",
            )?;
        }
    }
    Ok(losses)
}

fn append_page_loss_if_absent(
    losses: &mut Vec<SheetLoss>,
    page: &CompiledSheet,
    code: &str,
    message: &str,
) -> SheetsResult<()> {
    if losses.iter().any(|loss| loss.code == code && loss.sheet_id == Some(page.sheet_id)) {
        return Ok(());
    }
    if losses.len() >= MAX_PRIMITIVES {
        return limit("too many export losses");
    }
    losses.push(SheetLoss {
        code: code.into(),
        message: message.into(),
        sheet_id: Some(page.sheet_id),
        viewport_id: None,
    });
    Ok(())
}

fn bounded_text(value: &str, path: &str) -> SheetsResult<()> {
    if value.len() > MAX_TEXT_BYTES {
        return limit(&format!("{path} exceeds {MAX_TEXT_BYTES} UTF-8 bytes"));
    }
    Ok(())
}

fn valid_paper_dimension(value: f64, path: String) -> SheetsResult<()> {
    if !value.is_finite() || !(MIN_PRINT_DIMENSION_MM..=MAX_PAPER_DIMENSION_MM).contains(&value) {
        return invalid(path, "paper dimension is outside the supported finite range");
    }
    Ok(())
}

fn valid_point(point: Point2, path: &str) -> SheetsResult<()> {
    if !point.is_finite()
        || point.x.abs() > MAX_PAPER_COORDINATE_MM
        || point.y.abs() > MAX_PAPER_COORDINATE_MM
    {
        return invalid(path.into(), "paper coordinate must be finite and bounded");
    }
    Ok(())
}

fn valid_style(style: &PrintStyle, path: &str) -> SheetsResult<()> {
    if !style.line_width_mm.is_finite()
        || !(MIN_PRINT_DIMENSION_MM..=MAX_PAPER_DIMENSION_MM).contains(&style.line_width_mm)
        || style.color_rgb.iter().any(|v| !v.is_finite() || !(0.0..=1.0).contains(v))
    {
        return invalid(path.into(), "print width or RGB color is outside the supported finite range");
    }
    Ok(())
}

fn valid_clip(clip: &PaperRect, page: &CompiledSheet, path: &str) -> SheetsResult<()> {
    if !clip.x_mm.is_finite()
        || !clip.y_mm.is_finite()
        || !clip.width_mm.is_finite()
        || !clip.height_mm.is_finite()
        || clip.x_mm < 0.0
        || clip.y_mm < 0.0
        || clip.width_mm < MIN_PRINT_DIMENSION_MM
        || clip.height_mm < MIN_PRINT_DIMENSION_MM
        || clip.x_mm + clip.width_mm > page.paper_width_mm + 1.0e-9
        || clip.y_mm + clip.height_mm > page.paper_height_mm + 1.0e-9
    {
        return invalid(path.into(), "clip rectangle must be finite, positive, and inside the page");
    }
    Ok(())
}

fn printable_ascii(text: &str) -> bool {
    text.as_bytes().iter().all(|byte| (b' '..=b'~').contains(byte))
}

fn render_page(page: &CompiledSheet) -> SheetsResult<Vec<u8>> {
    let mut stream = LimitedBytes::new();
    stream.push(format!("q\n0 0 {} {} re W n\n", number(pt(page.paper_width_mm)), number(pt(page.paper_height_mm))).as_bytes())?;
    for primitive in &page.primitives {
        render_primitive(&mut stream, primitive)?;
    }
    stream.push(b"Q\n")?;
    Ok(stream.into_inner())
}

fn render_primitive(stream: &mut LimitedBytes, primitive: &PaperPrimitive) -> SheetsResult<()> {
    stream.push(b"q\n")?;
    if let Some(clip) = primitive.clip_mm {
        stream.push(
            format!(
                "{} {} {} {} re W n\n",
                number(pt(clip.x_mm)),
                number(pt(clip.y_mm)),
                number(pt(clip.width_mm)),
                number(pt(clip.height_mm)),
            )
            .as_bytes(),
        )?;
    }
    let [red, green, blue] = primitive.style.color_rgb.map(number);
    match &primitive.geometry {
        PaperPrimitiveGeometry::Fill { points_mm } => {
            let Some((first, rest))=points_mm.split_first() else { return invalid("fill".into(), "fill has no points"); };
            stream.push(format!("{red} {green} {blue} rg\n{} {} m\n", number(pt(first.x)), number(pt(first.y))).as_bytes())?;
            for point in rest {
                stream.push(format!("{} {} l\n", number(pt(point.x)), number(pt(point.y))).as_bytes())?;
            }
            stream.push(b"h f\n")?;
        }
        PaperPrimitiveGeometry::Line { start_mm, end_mm } => {
            stream.push(
                format!(
                    "{red} {green} {blue} RG\n{} w\n{} {} m\n{} {} l\nS\n",
                    number(pt(primitive.style.line_width_mm)),
                    number(pt(start_mm.x)), number(pt(start_mm.y)),
                    number(pt(end_mm.x)), number(pt(end_mm.y)),
                )
                .as_bytes(),
            )?;
        }
        PaperPrimitiveGeometry::Arc {
            center_mm, radius_mm, start_angle_rad, sweep_angle_rad,
        } => {
            stream.push(
                format!("{red} {green} {blue} RG\n{} w\n", number(pt(primitive.style.line_width_mm))).as_bytes(),
            )?;
            render_arc(stream, *center_mm, *radius_mm, *start_angle_rad, *sweep_angle_rad)?;
        }
        PaperPrimitiveGeometry::Text { origin_mm, text, height_mm, rotation_rad } => {
            let rendered_text = if printable_ascii(text) { text.as_str() } else { OMITTED_TEXT };
            let angle = rotation_rad.rem_euclid(TAU);
            let (sin, cos) = angle.sin_cos();
            stream.push(
                format!(
                    "{red} {green} {blue} rg\nBT\n/F1 {} Tf\n{} {} {} {} {} {} Tm\n({}) Tj\nET\n",
                    number(pt(*height_mm)), number(cos), number(sin), number(-sin), number(cos),
                    number(pt(origin_mm.x)), number(pt(origin_mm.y)), escape_literal(rendered_text),
                )
                .as_bytes(),
            )?;
        }
    }
    stream.push(b"Q\n")?;
    Ok(())
}

fn render_arc(
    stream: &mut LimitedBytes,
    center: Point2,
    radius: f64,
    start: f64,
    sweep: f64,
) -> SheetsResult<()> {
    let segment_count = (sweep.abs() / FRAC_PI_4).ceil().max(1.0) as usize;
    let delta = sweep / segment_count as f64;
    let first = start.rem_euclid(TAU);
    let start_x = center.x + radius * first.cos();
    let start_y = center.y + radius * first.sin();
    stream.push(format!("{} {} m\n", number(pt(start_x)), number(pt(start_y))).as_bytes())?;
    for index in 0..segment_count {
        let a0 = first + index as f64 * delta;
        let a1 = a0 + delta;
        let factor = (4.0 / 3.0) * (delta / 4.0).tan();
        let x1 = center.x + radius * (a0.cos() - factor * a0.sin());
        let y1 = center.y + radius * (a0.sin() + factor * a0.cos());
        let x2 = center.x + radius * (a1.cos() + factor * a1.sin());
        let y2 = center.y + radius * (a1.sin() - factor * a1.cos());
        let x3 = center.x + radius * a1.cos();
        let y3 = center.y + radius * a1.sin();
        stream.push(
            format!(
                "{} {} {} {} {} {} c\n",
                number(pt(x1)), number(pt(y1)), number(pt(x2)), number(pt(y2)),
                number(pt(x3)), number(pt(y3)),
            )
            .as_bytes(),
        )?;
    }
    stream.push(b"S\n")?;
    Ok(())
}

fn escape_literal(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '(' | ')' | '\\' => { escaped.push('\\'); escaped.push(ch); }
            _ => escaped.push(ch),
        }
    }
    escaped
}

fn pt(mm: f64) -> f64 { mm * MM_TO_PDF_POINT }

fn number(value: f64) -> String {
    let mut text = format!("{value:.6}");
    if text.contains('.') {
        while text.ends_with('0') { text.pop(); }
        if text.ends_with('.') { text.pop(); }
    }
    if text == "-0" { "0".into() } else { text }
}

fn invalid<T>(path: String, message: &str) -> SheetsResult<T> {
    Err(SheetsError::InvalidInput { path, message: message.into() })
}

fn limit<T>(message: &str) -> SheetsResult<T> {
    Err(SheetsError::ResourceLimit { message: message.into() })
}

struct LimitedBytes(Vec<u8>);
impl LimitedBytes {
    fn new() -> Self { Self(Vec::new()) }
    fn len(&self) -> usize { self.0.len() }
    fn push(&mut self, bytes: &[u8]) -> SheetsResult<()> {
        let next = self.0.len().checked_add(bytes.len())
            .ok_or_else(|| SheetsError::ResourceLimit { message: "PDF byte count overflow".into() })?;
        if next > MAX_PDF_BYTES { return limit("PDF exceeds maximum byte length"); }
        self.0.extend_from_slice(bytes);
        Ok(())
    }
    fn into_inner(self) -> Vec<u8> { self.0 }
}

struct PdfWriter {
    bytes: LimitedBytes,
    offsets: Vec<usize>,
}
impl PdfWriter {
    fn new() -> Self { Self { bytes: LimitedBytes::new(), offsets: Vec::new() } }
    fn begin_object(&mut self, id: usize) -> SheetsResult<()> {
        if id != self.offsets.len() + 1 {
            return Err(SheetsError::Serialization { message: "nonsequential PDF object ID".into() });
        }
        self.offsets.push(self.bytes.len());
        self.bytes.push(format!("{id} 0 obj\n").as_bytes())
    }
    fn object(&mut self, id: usize, body: &[u8]) -> SheetsResult<()> {
        self.begin_object(id)?;
        self.bytes.push(body)?;
        self.bytes.push(b"endobj\n")
    }
    fn stream_object(&mut self, id: usize, content: &[u8]) -> SheetsResult<()> {
        self.begin_object(id)?;
        self.bytes.push(format!("<< /Length {} >>\nstream\n", content.len()).as_bytes())?;
        self.bytes.push(content)?;
        // The separator after exactly /Length content bytes is not part of the stream.
        self.bytes.push(b"\nendstream\nendobj\n")
    }
    fn finish(&mut self) -> SheetsResult<()> {
        let xref_offset = self.bytes.len();
        self.bytes.push(format!("xref\n0 {}\n0000000000 65535 f \n", self.offsets.len() + 1).as_bytes())?;
        for offset in &self.offsets {
            self.bytes.push(format!("{offset:010} 00000 n \n").as_bytes())?;
        }
        self.bytes.push(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
                self.offsets.len() + 1,
            )
            .as_bytes(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{CompiledSheetSet, SheetId};

    fn page(id: u64) -> CompiledSheet {
        CompiledSheet { sheet_id: SheetId::new(id), paper_width_mm: 420.0, paper_height_mm: 297.0, primitives: vec![] }
    }
    fn set(pages: Vec<CompiledSheet>) -> CompiledSheetSet {
        CompiledSheetSet {
            pages, source_bindings: vec![], losses: vec![], sheet_set_fingerprint: "fixture".into(),
        }
    }
    fn permissive() -> PdfOptions { PdfOptions { allow_lossy: true } }
    fn as_text(bytes: &[u8]) -> String { String::from_utf8_lossy(bytes).into_owned() }

    #[test]
    fn a3_media_box_and_physical_100_mm_line() {
        let mut sheet = page(1);
        sheet.primitives.push(PaperPrimitive {
            geometry: PaperPrimitiveGeometry::Line {
                start_mm: Point2::new(0.0, 0.0), end_mm: Point2::new(100.0, 0.0),
            },
            style: PrintStyle { color_rgb: [0.0; 3], line_width_mm: 0.35 },
            clip_mm: None,
        });
        let export = export_compiled_pdf(&set(vec![sheet]), &PdfOptions::default()).unwrap();
        assert_eq!(export.status, ExportStatus::Complete);
        let pdf = as_text(&export.bytes);
        assert!(pdf.contains("/MediaBox [0 0 1190.551181 841.889764]"));
        assert!(pdf.contains("0 0 m\n283.464567 0 l\nS"));
        assert!(pdf.contains("0.992126 w"));
    }

    #[test]
    fn page_tree_xref_stream_length_and_hash_are_stable() {
        let source = set(vec![page(1), page(2)]);
        let first = export_compiled_pdf(&source, &PdfOptions::default()).unwrap();
        let second = export_compiled_pdf(&source, &PdfOptions::default()).unwrap();
        assert_eq!(first.bytes, second.bytes);
        assert_eq!(first.pdf_sha256, second.pdf_sha256);
        assert_eq!(first.page_count, 2);
        let bytes = &first.bytes;
        let pdf = as_text(bytes);
        assert!(pdf.contains("/Kids [ 4 0 R 6 0 R ] /Count 2"));
        let xref = pdf.rfind("xref\n0 8\n").unwrap();
        let startxref = pdf.rfind("startxref\n").unwrap();
        let tail = &pdf[startxref + "startxref\n".len()..];
        assert_eq!(tail.lines().next().unwrap().parse::<usize>().unwrap(), xref);
        let entries: Vec<&str> = pdf[xref..].lines().skip(3).take(7).collect();
        for (index, entry) in entries.iter().enumerate() {
            let offset = entry[..10].parse::<usize>().unwrap();
            assert!(bytes[offset..].starts_with(format!("{} 0 obj\n", index + 1).as_bytes()));
        }
        let marker = b"stream\n";
        let mut position = 0;
        while let Some(rel) = bytes[position..].windows(marker.len()).position(|w| w == marker) {
            let start = position + rel + marker.len();
            let header = &pdf[..start];
            let length_pos = header.rfind("/Length ").unwrap() + "/Length ".len();
            let length = header[length_pos..].split_whitespace().next().unwrap().parse::<usize>().unwrap();
            assert!(bytes[start + length..].starts_with(b"\nendstream\n"));
            position = start + length + b"\nendstream\n".len();
        }
    }

    #[test]
    fn every_primitive_has_graphics_state_and_viewport_clip() {
        let mut sheet = page(1);
        sheet.primitives.push(PaperPrimitive {
            geometry: PaperPrimitiveGeometry::Line {
                start_mm: Point2::new(10.0, 10.0), end_mm: Point2::new(90.0, 90.0),
            }, style: PrintStyle::default(),
            clip_mm: Some(PaperRect { x_mm: 10.0, y_mm: 20.0, width_mm: 100.0, height_mm: 50.0 }),
        });
        let export = export_compiled_pdf(&set(vec![sheet]), &PdfOptions::default()).unwrap();
        let pdf = as_text(&export.bytes);
        assert!(pdf.contains("q\n0 0 1190.551181 841.889764 re W n\nq\n28.346457 56.692913 283.464567 141.732283 re W n\n"));
        assert!(pdf.contains("S\nQ\nQ\n\nendstream"));
    }

    #[test]
    fn literal_escaping_and_unsupported_text_are_explicit() {
        let mut sheet = page(1);
        let text = |value: &str| PaperPrimitive {
            geometry: PaperPrimitiveGeometry::Text {
                origin_mm: Point2::new(10.0, 10.0), text: value.into(),
                height_mm: 3.0, rotation_rad: 0.0,
            }, style: PrintStyle::default(), clip_mm: None,
        };
        sheet.primitives.push(text("A (B) \\ C"));
        sheet.primitives.push(text("Привет"));
        sheet.primitives.push(text("line\nbreak"));
        let source = set(vec![sheet]);
        let refused = export_compiled_pdf(&source, &PdfOptions::default()).unwrap_err();
        assert!(matches!(refused, SheetsError::LossRefused { .. }));
        let export = export_compiled_pdf(&source, &permissive()).unwrap();
        assert_eq!(export.status, ExportStatus::Partial);
        assert!(export.losses.iter().any(|loss| loss.code == "unicode_text_omitted"));
        let pdf = as_text(&export.bytes);
        assert!(pdf.contains("(A \\(B\\) \\\\ C) Tj"));
        assert_eq!(pdf.matches("([TEXT OMITTED]) Tj").count(), 2);
        assert!(!pdf.contains("Привет"));
        assert!(!pdf.contains("line\nbreak"));
    }

    #[test]
    fn arc_is_cubic_and_reported_once_per_page() {
        let mut sheet = page(1);
        sheet.primitives.push(PaperPrimitive {
            geometry: PaperPrimitiveGeometry::Arc {
                center_mm: Point2::new(100.0, 100.0), radius_mm: 50.0,
                start_angle_rad: 0.0, sweep_angle_rad: std::f64::consts::FRAC_PI_2,
            }, style: PrintStyle::default(), clip_mm: None,
        });
        let source = set(vec![sheet]);
        assert!(matches!(export_compiled_pdf(&source, &PdfOptions::default()), Err(SheetsError::LossRefused { .. })));
        let export = export_compiled_pdf(&source, &permissive()).unwrap();
        assert_eq!(export.losses.iter().filter(|loss| loss.code == "arc_vector_approximation").count(), 1);
        assert_eq!(as_text(&export.bytes).matches(" c\n").count(), 2);
    }

    #[test]
    fn invalid_geometry_style_clip_and_limits_are_rejected() {
        assert!(matches!(
            export_compiled_pdf(&set(vec![]), &permissive()),
            Err(SheetsError::InvalidInput { path, .. }) if path == "pages"
        ));
        let mut bad_geometry = page(1);
        bad_geometry.primitives.push(PaperPrimitive {
            geometry: PaperPrimitiveGeometry::Line {
                start_mm: Point2::new(f64::NAN, 0.0), end_mm: Point2::new(1.0, 1.0),
            }, style: PrintStyle::default(), clip_mm: None,
        });
        assert!(matches!(export_compiled_pdf(&set(vec![bad_geometry]), &permissive()), Err(SheetsError::InvalidInput { .. })));
        let mut bad_style = page(1);
        bad_style.primitives.push(PaperPrimitive {
            geometry: PaperPrimitiveGeometry::Line {
                start_mm: Point2::new(0.0, 0.0), end_mm: Point2::new(1.0, 1.0),
            }, style: PrintStyle { color_rgb: [1.1, 0.0, 0.0], line_width_mm: 0.35 },
            clip_mm: None,
        });
        assert!(matches!(export_compiled_pdf(&set(vec![bad_style]), &permissive()), Err(SheetsError::InvalidInput { .. })));
        let mut bad_clip = page(1);
        bad_clip.primitives.push(PaperPrimitive {
            geometry: PaperPrimitiveGeometry::Line {
                start_mm: Point2::new(0.0, 0.0), end_mm: Point2::new(1.0, 1.0),
            }, style: PrintStyle::default(),
            clip_mm: Some(PaperRect { x_mm: 400.0, y_mm: 0.0, width_mm: 30.0, height_mm: 10.0 }),
        });
        assert!(matches!(export_compiled_pdf(&set(vec![bad_clip]), &permissive()), Err(SheetsError::InvalidInput { .. })));
        let many_pages = (1..=65).map(page).collect();
        assert!(matches!(export_compiled_pdf(&set(many_pages), &permissive()), Err(SheetsError::ResourceLimit { .. })));
        let mut long_text = page(1);
        long_text.primitives.push(PaperPrimitive {
            geometry: PaperPrimitiveGeometry::Text {
                origin_mm: Point2::new(0.0, 0.0), text: "X".repeat(MAX_TEXT_BYTES + 1),
                height_mm: 3.0, rotation_rad: 0.0,
            }, style: PrintStyle::default(), clip_mm: None,
        });
        assert!(matches!(export_compiled_pdf(&set(vec![long_text]), &permissive()), Err(SheetsError::ResourceLimit { .. })));
    }
}

// Font-aware export is additive. It retains the legacy writer above unchanged.
const MAX_FONT_GLYPH_VISITS: usize = 1_000_000;

struct PdfFaceMap {
    by_char: BTreeMap<char, (u16, GlyphMetrics)>,
}

pub(crate) fn export_compiled_pdf_with_fonts(
    compiled: &CompiledSheetSet,
    fonts: &FontSet,
    options: &PdfOptions,
) -> SheetsResult<PdfExport> {
    // Suppress only this PDF backend's Helvetica check, not upstream losses.
    let losses = preflight_with_policy(compiled, false)?;
    if !options.allow_lossy && !losses.is_empty() {
        return Err(SheetsError::LossRefused { losses });
    }
    let catalog = FontCatalog::new(fonts)?;
    let face_maps = build_pdf_face_maps(compiled, &catalog)?;
    let page_count = compiled.pages.len();
    let first_page = 3 + 6 * face_maps.len();
    let mut pdf = PdfWriter::new();
    pdf.bytes.push(b"%PDF-1.4\n")?;
    pdf.object(1, b"<< /Type /Catalog /Pages 2 0 R >>\n")?;
    let mut pages = String::from("<< /Type /Pages /Kids [");
    for index in 0..page_count { pages.push_str(&format!(" {} 0 R", first_page + 2 * index)); }
    pages.push_str(&format!(" ] /Count {page_count} >>\n"));
    pdf.object(2, pages.as_bytes())?;
    for (index, map) in face_maps.iter().enumerate() {
        write_pdf_font(&mut pdf, &catalog, index, map, 3 + 6 * index)?;
    }
    let mut resources = String::from("<< /Font <<");
    for index in 0..face_maps.len() {
        resources.push_str(&format!(" /F{} {} 0 R", index + 1, 3 + 6 * index));
    }
    resources.push_str(" >> >>");
    for (index, page) in compiled.pages.iter().enumerate() {
        let page_object = first_page + 2 * index;
        let content_object = page_object + 1;
        let body = format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {} {}] /Resources {} /Contents {} 0 R >>\n",
            number(pt(page.paper_width_mm)), number(pt(page.paper_height_mm)), resources, content_object);
        pdf.object(page_object, body.as_bytes())?;
        let content = render_font_page(page, &catalog, &face_maps)?;
        pdf.stream_object(content_object, &content)?;
    }
    pdf.finish()?;
    let bytes = pdf.bytes.into_inner();
    let pdf_sha256 = format!("{:x}", Sha256::digest(&bytes));
    Ok(PdfExport { bytes, status: if losses.is_empty() { ExportStatus::Complete } else { ExportStatus::Partial },
        losses, source_bindings: compiled.source_bindings.clone(),
        sheet_set_fingerprint: compiled.sheet_set_fingerprint.clone(), pdf_sha256, page_count })
}

fn build_pdf_face_maps(compiled: &CompiledSheetSet, catalog: &FontCatalog<'_>) -> SheetsResult<Vec<PdfFaceMap>> {
    let mut glyphs: Vec<BTreeMap<char, GlyphMetrics>> = (0..catalog.font_count()).map(|_| BTreeMap::new()).collect();
    let mut visits = 0usize;
    for page in &compiled.pages {
        for primitive in &page.primitives {
            if let PaperPrimitiveGeometry::Text { text, .. } = &primitive.geometry {
                visits = visits.checked_add(text.chars().count()).ok_or_else(|| SheetsError::ResourceLimit { message: "PDF glyph work overflow".into() })?;
                if visits > MAX_FONT_GLYPH_VISITS { return limit("PDF glyph work exceeds maximum"); }
                let layout = catalog.layout(text).map_err(|e| SheetsError::InvalidInput {
                    path: "pdf.text".into(), message: format!("unsupported or unavailable font text: {e:?}")
                })?;
                for glyph in layout.glyphs {
                    let face = glyphs.get_mut(glyph.metrics.font_index).ok_or_else(|| SheetsError::Serialization { message: "invalid glyph face index".into() })?;
                    face.insert(glyph.character, glyph.metrics);
                    if face.len() > MAX_FONT_CIDS_PER_FACE { return limit("PDF font CID count exceeds maximum"); }
                }
            }
        }
    }
    let mut maps = Vec::with_capacity(glyphs.len());
    for face in glyphs {
        let mut by_char = BTreeMap::new();
        for (index, (ch, metrics)) in face.into_iter().enumerate() {
            let cid = u16::try_from(index + 1).map_err(|_| SheetsError::ResourceLimit { message: "PDF font CID overflow".into() })?;
            by_char.insert(ch, (cid, metrics));
        }
        maps.push(PdfFaceMap { by_char });
    }
    Ok(maps)
}

fn pdf_font_name(catalog: &FontCatalog<'_>, index: usize) -> SheetsResult<String> {
    let face = catalog.face(index);
    let name = face.names().into_iter().filter(|n| n.name_id == ttf_parser::name_id::POST_SCRIPT_NAME)
        .filter_map(|n| n.to_string()).find(|n| !n.is_empty() && n.len() <= 127 && n.bytes().all(|b|
            (33..=126).contains(&b) && !b"()<>[]{}/%#".contains(&b)));
    name.ok_or_else(|| SheetsError::InvalidInput { path: format!("fonts[{index}].postscript_name"),
        message: "font requires a bounded ASCII PostScript name".into() })
}

fn write_pdf_font(pdf: &mut PdfWriter, catalog: &FontCatalog<'_>, index: usize,
                  map: &PdfFaceMap, first: usize) -> SheetsResult<()> {
    let name = pdf_font_name(catalog, index)?;
    let face = catalog.face(index);
    let em = f64::from(face.units_per_em());
    let scale = 1000.0 / em;
    let bbox = face.global_bounding_box();
    let asc = f64::from(face.ascender()) * scale;
    let desc = f64::from(face.descender()) * scale;
    let cap = f64::from(face.capital_height().unwrap_or(face.ascender())) * scale;
    let italic = f64::from(face.italic_angle().unwrap_or(0.0));
    if !italic.is_finite() { return invalid(format!("fonts[{index}].italic_angle"), "font italic angle is non-finite"); }
    let flags = 4 | if face.is_monospaced() { 1 } else { 0 } | if face.is_italic() { 64 } else { 0 };
    let type0 = format!("<< /Type /Font /Subtype /Type0 /BaseFont /{name} /Encoding /Identity-H /DescendantFonts [{} 0 R] /ToUnicode {} 0 R >>\n", first+1, first+5);
    pdf.object(first, type0.as_bytes())?;
    let mut widths = String::from("[");
    if !map.by_char.is_empty() {
        widths.push_str(" 1 [");
        for (_, metrics) in map.by_char.values() {
            widths.push_str(&format!(" {}", number(f64::from(metrics.advance_units) * 1000.0 / f64::from(metrics.units_per_em))));
        }
        widths.push_str(" ]");
    }
    widths.push_str(" ]");
    let cidfont = format!("<< /Type /Font /Subtype /CIDFontType2 /BaseFont /{name} /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor {} 0 R /DW 1000 /W {} /CIDToGIDMap {} 0 R >>\n", first+2, widths, first+4);
    pdf.object(first+1, cidfont.as_bytes())?;
    let descriptor = format!("<< /Type /FontDescriptor /FontName /{name} /Flags {flags} /FontBBox [{} {} {} {}] /ItalicAngle {} /Ascent {} /Descent {} /CapHeight {} /StemV 80 /FontFile2 {} 0 R >>\n",
        number(f64::from(bbox.x_min)*scale), number(f64::from(bbox.y_min)*scale), number(f64::from(bbox.x_max)*scale), number(f64::from(bbox.y_max)*scale),
        number(italic), number(asc), number(desc), number(cap), first+3);
    pdf.object(first+2, descriptor.as_bytes())?;
    let bytes = catalog.font_bytes(index);
    pdf.begin_object(first+3)?;
    pdf.bytes.push(format!("<< /Length {} /Length1 {} >>\nstream\n",bytes.len(),bytes.len()).as_bytes())?;
    pdf.bytes.push(bytes)?;
    pdf.bytes.push(b"\nendstream\nendobj\n")?;
    let mut cid_to_gid = Vec::with_capacity((map.by_char.len()+1)*2);
    cid_to_gid.extend_from_slice(&0u16.to_be_bytes());
    for (_, metrics) in map.by_char.values() { cid_to_gid.extend_from_slice(&metrics.glyph_id.to_be_bytes()); }
    pdf.stream_object(first+4, &cid_to_gid)?;
    let cmap = make_to_unicode(map)?;
    pdf.stream_object(first+5, &cmap)?;
    Ok(())
}

fn make_to_unicode(map: &PdfFaceMap) -> SheetsResult<Vec<u8>> {
    let mut out = LimitedBytes::new();
    out.push(b"/CIDInit /ProcSet findresource begin\n12 dict begin\nbegincmap\n/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def\n/CMapName /Adobe-Identity-UCS def\n/CMapType 2 def\n1 begincodespacerange\n<0000> <FFFF>\nendcodespacerange\n")?;
    let entries: Vec<_> = map.by_char.iter().collect();
    for chunk in entries.chunks(100) {
        out.push(format!("{} beginbfchar\n",chunk.len()).as_bytes())?;
        for (ch, (cid, _)) in chunk {
            let mut buf = [0u16;2];
            let utf16 = ch.encode_utf16(&mut buf);
            let mut code = String::new();
            for unit in utf16 { code.push_str(&format!("{unit:04X}")); }
            out.push(format!("<{cid:04X}> <{code}>\n").as_bytes())?;
        }
        out.push(b"endbfchar\n")?;
    }
    out.push(b"endcmap\nCMapName currentdict /CMap defineresource pop\nend\nend\n")?;
    Ok(out.into_inner())
}

fn render_font_page(page: &CompiledSheet, catalog: &FontCatalog<'_>, maps: &[PdfFaceMap]) -> SheetsResult<Vec<u8>> {
    let mut stream = LimitedBytes::new();
    stream.push(format!("q\n0 0 {} {} re W n\n", number(pt(page.paper_width_mm)), number(pt(page.paper_height_mm))).as_bytes())?;
    for primitive in &page.primitives {
        if let PaperPrimitiveGeometry::Text { origin_mm, text, height_mm, rotation_rad } = &primitive.geometry {
            let layout = catalog.layout(text).map_err(|e| SheetsError::InvalidInput { path:"pdf.text".into(), message:format!("unsupported or unavailable font text: {e:?}") })?;
            stream.push(b"q\n")?;
            if let Some(clip) = primitive.clip_mm {
                stream.push(format!("{} {} {} {} re W n\n", number(pt(clip.x_mm)), number(pt(clip.y_mm)), number(pt(clip.width_mm)), number(pt(clip.height_mm))).as_bytes())?;
            }
            let [red,green,blue] = primitive.style.color_rgb.map(number);
            let (sin,cos)=rotation_rad.rem_euclid(TAU).sin_cos();
            stream.push(format!("{red} {green} {blue} rg\nBT\n{} {} {} {} {} {} Tm\n",number(cos),number(sin),number(-sin),number(cos),number(pt(origin_mm.x)),number(pt(origin_mm.y))).as_bytes())?;
            let mut current = None;
            let mut encoded = String::new();
            for glyph in layout.glyphs {
                let index=glyph.metrics.font_index;
                let (cid, _) = maps.get(index).and_then(|m| m.by_char.get(&glyph.character)).ok_or_else(|| SheetsError::Serialization { message:"glyph missing from PDF CID map".into() })?;
                if current != Some(index) {
                    if !encoded.is_empty() { stream.push(format!("<{encoded}> Tj\n").as_bytes())?; encoded.clear(); }
                    stream.push(format!("/F{} {} Tf\n",index+1,number(pt(*height_mm))).as_bytes())?;
                    current=Some(index);
                }
                encoded.push_str(&format!("{cid:04X}"));
            }
            if !encoded.is_empty() { stream.push(format!("<{encoded}> Tj\n").as_bytes())?; }
            stream.push(b"ET\nQ\n")?;
        } else {
            render_primitive(&mut stream, primitive)?;
        }
    }
    stream.push(b"Q\n")?;
    Ok(stream.into_inner())
}

#[cfg(test)]
mod staged_unicode_pdf_tests {
    use super::*;
    use crate::{FontFaceInput, SheetId};
    const FONT: &[u8] = include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../third_party/fonts/ibm-plex-sans/IBMPlexSans-Regular.ttf"));
    fn fonts() -> FontSet {
        FontSet::new(vec![FontFaceInput { id:"ibm_plex_sans_regular".into(), bytes:FONT.to_vec(),
            face_index:0, expected_sha256:"975dcda37d80f038dcd143c22e33ca2d97a0cc5a929aace1c749153b0fe1afa5".into() }]).unwrap()
    }
    fn page_with_text(text: &str) -> CompiledSheetSet {
        CompiledSheetSet { pages:vec![CompiledSheet { sheet_id:SheetId::new(1), paper_width_mm:420.0,
            paper_height_mm:297.0, primitives:vec![PaperPrimitive { geometry:PaperPrimitiveGeometry::Text {
                origin_mm:Point2::new(30.0,30.0), text:text.into(), height_mm:3.0, rotation_rad:0.0 },
                style:PrintStyle::default(), clip_mm:None }] }], source_bindings:vec![], losses:vec![],
            sheet_set_fingerprint:"fixture".into() }
    }
    #[test]
    fn cyrillic_is_bound_to_cids_and_tounicode_without_helvetica_loss() {
        let set=page_with_text("КМ-01 Ёж Й № Ø ± 0,30 м");
        let a=export_compiled_pdf_with_fonts(&set,&fonts(),&PdfOptions::default()).unwrap();
        let b=export_compiled_pdf_with_fonts(&set,&fonts(),&PdfOptions::default()).unwrap();
        assert_eq!(a.bytes,b.bytes);
        assert!(a.losses.is_empty());
        let pdf=String::from_utf8_lossy(&a.bytes);
        assert!(pdf.contains("/Subtype /CIDFontType2"));
        assert!(pdf.contains("/CIDToGIDMap"));
        assert!(pdf.contains("/FontFile2"));
        assert!(pdf.contains("/ToUnicode"));
        assert!(pdf.contains("> <041A>"));
        assert!(pdf.contains("> <0401>"));
    }
    #[test]
    fn compiled_unicode_loss_is_not_erased_by_font_path() {
        let mut set=page_with_text("[TEXT OMITTED]");
        set.losses.push(SheetLoss { code:"unicode_text_omitted".into(), message:"from compiler".into(),
            sheet_id:Some(SheetId::new(1)), viewport_id:None });
        assert!(matches!(export_compiled_pdf_with_fonts(&set,&fonts(),&PdfOptions::default()), Err(SheetsError::LossRefused { .. })));
        let result=export_compiled_pdf_with_fonts(&set,&fonts(),&PdfOptions { allow_lossy:true }).unwrap();
        assert_eq!(result.losses.len(),1);
        assert_eq!(result.losses[0].message,"from compiler");
    }
    #[test]
    fn unsupported_direct_compiled_text_is_rejected_even_when_lossy() {
        let set=page_with_text("е\u{0308}");
        assert!(matches!(export_compiled_pdf_with_fonts(&set,&fonts(),&PdfOptions { allow_lossy:true }), Err(SheetsError::InvalidInput { .. })));
    }
}
