//! Page-level PDF tools built on lopdf: organize, edit, optimize and secure.
//!
//! Every function here reads the input, builds a new document in memory and
//! writes it to `output_path`. Callers are responsible for choosing a safe,
//! non-overwriting output path.

use image::{codecs::jpeg::JpegEncoder, DynamicImage, ImageFormat};
use lopdf::{
    encryption::crypt_filters::{Aes256CryptFilter, CryptFilter},
    Dictionary, Document, EncryptionState, EncryptionVersion, Object, ObjectId, Permissions,
    SaveOptions, Stream,
};
use std::{
    collections::BTreeMap,
    io::Cursor,
    path::{Path, PathBuf},
    sync::Arc,
};

// ---------------------------------------------------------------------------
// Loading / saving
// ---------------------------------------------------------------------------

/// Load a PDF, turning lopdf's password errors into a message a person can act on.
pub fn load(path: &Path) -> Result<Document, String> {
    match Document::load(path) {
        // lopdf returns the document still encrypted when the empty password fails.
        Ok(doc) if doc.trailer.has(b"Encrypt") => {
            Err("This PDF is password-protected. Use Unlock first.".into())
        }
        Ok(doc) => Ok(doc),
        Err(e) => {
            let text = e.to_string().to_ascii_lowercase();
            if text.contains("password") || text.contains("decrypt") || text.contains("encrypt") {
                Err("This PDF is password-protected. Use Unlock first.".into())
            } else {
                Err(format!("Could not read PDF '{}': {e}", display_name(path)))
            }
        }
    }
}

fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn save(doc: &mut Document, output_path: &Path) -> Result<(), String> {
    doc.save(output_path)
        .map(|_| ())
        .map_err(|e| format!("Failed writing PDF: {e}"))
}

fn page_count(doc: &Document) -> u32 {
    doc.get_pages().len() as u32
}

fn num(obj: &Object) -> Option<f64> {
    match obj {
        Object::Integer(i) => Some(*i as f64),
        Object::Real(r) => Some(*r as f64),
        _ => None,
    }
}

fn resolve<'a>(doc: &'a Document, obj: &'a Object) -> &'a Object {
    match obj {
        Object::Reference(id) => doc.get_object(*id).unwrap_or(obj),
        _ => obj,
    }
}

/// Read a page attribute, following the /Parent chain for inheritable keys.
fn inherited(doc: &Document, page_id: ObjectId, key: &[u8]) -> Option<Object> {
    let mut current = Some(page_id);
    let mut guard = 0;
    while let Some(id) = current {
        guard += 1;
        if guard > 64 {
            break;
        }
        let dict = doc.get_object(id).ok()?.as_dict().ok()?;
        if let Ok(v) = dict.get(key) {
            return Some(resolve(doc, v).clone());
        }
        current = dict.get(b"Parent").ok().and_then(|p| p.as_reference().ok());
    }
    None
}

fn page_box(doc: &Document, page_id: ObjectId) -> [f64; 4] {
    let read = |key: &[u8]| -> Option<[f64; 4]> {
        let arr = inherited(doc, page_id, key)?;
        let arr = arr.as_array().ok()?;
        if arr.len() != 4 {
            return None;
        }
        let v: Vec<f64> = arr.iter().filter_map(|o| num(resolve(doc, o))).collect();
        if v.len() != 4 {
            return None;
        }
        Some([v[0].min(v[2]), v[1].min(v[3]), v[0].max(v[2]), v[1].max(v[3])])
    };
    read(b"CropBox")
        .or_else(|| read(b"MediaBox"))
        .unwrap_or([0.0, 0.0, 612.0, 792.0])
}

fn page_rotation(doc: &Document, page_id: ObjectId) -> i64 {
    inherited(doc, page_id, b"Rotate")
        .and_then(|o| o.as_i64().ok())
        .map(|r| r.rem_euclid(360))
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Page specs: "1-3, 5, 8-"
// ---------------------------------------------------------------------------

/// Parse a page list such as `1-3, 5, 9-` into 1-based page numbers, in order.
/// `end` or a trailing dash means "to the last page". Duplicates are kept so the
/// caller decides whether they are allowed.
pub fn parse_page_list(spec: &str, total: u32) -> Result<Vec<u32>, String> {
    let groups = parse_page_groups(spec, total)?;
    Ok(groups.into_iter().flatten().collect())
}

/// Parse comma-separated groups; each group (`a-b`, `a`, `a-`) becomes its own list.
pub fn parse_page_groups(spec: &str, total: u32) -> Result<Vec<Vec<u32>>, String> {
    let spec = spec.trim();
    if spec.is_empty() {
        return Err("Enter the pages, for example 1-3, 5.".into());
    }
    let parse_num = |s: &str| -> Result<u32, String> {
        let s = s.trim();
        if s.eq_ignore_ascii_case("end") || s.eq_ignore_ascii_case("last") {
            return Ok(total);
        }
        let n: u32 = s
            .parse()
            .map_err(|_| format!("'{s}' is not a page number."))?;
        if n == 0 || n > total {
            return Err(format!("Page {n} does not exist; this PDF has {total} page(s)."));
        }
        Ok(n)
    };

    let mut groups = Vec::new();
    for part in spec.split([',', ';']) {
        let part = part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((a, b)) = part.split_once('-') {
            let start = if a.trim().is_empty() { 1 } else { parse_num(a)? };
            let end = if b.trim().is_empty() { total } else { parse_num(b)? };
            if start <= end {
                groups.push((start..=end).collect());
            } else {
                groups.push((end..=start).rev().collect());
            }
        } else {
            groups.push(vec![parse_num(part)?]);
        }
    }
    if groups.is_empty() {
        return Err("Enter the pages, for example 1-3, 5.".into());
    }
    Ok(groups)
}

// ---------------------------------------------------------------------------
// Rebuilding the page tree
// ---------------------------------------------------------------------------

/// Return a copy of `doc` whose pages are exactly `page_numbers` (1-based), in that order.
/// Inherited attributes are copied onto each page so nested page trees flatten safely.
fn rebuild_with_pages(doc: &Document, page_numbers: &[u32], keep_navigation: bool) -> Result<Document, String> {
    let pages = doc.get_pages();
    let mut out = doc.clone();

    let root_pages_id = out
        .catalog()
        .ok()
        .and_then(|c| c.get(b"Pages").ok())
        .and_then(|p| p.as_reference().ok())
        .ok_or("PDF is missing its page tree.")?;

    let mut kids = Vec::with_capacity(page_numbers.len());
    let mut seen = std::collections::BTreeSet::new();
    for &n in page_numbers {
        let page_id = *pages
            .get(&n)
            .ok_or_else(|| format!("Page {n} does not exist."))?;
        if !seen.insert(n) {
            return Err(format!("Page {n} is listed more than once."));
        }
        let mut attrs = Vec::new();
        for key in [&b"Resources"[..], b"MediaBox", b"CropBox", b"Rotate"] {
            let has_own = doc
                .get_object(page_id)
                .and_then(|o| o.as_dict())
                .map(|d| d.has(key))
                .unwrap_or(false);
            if !has_own {
                if let Some(v) = inherited(doc, page_id, key) {
                    attrs.push((key.to_vec(), v));
                }
            }
        }
        let dict = out
            .get_object_mut(page_id)
            .and_then(|o| o.as_dict_mut())
            .map_err(|e| format!("Broken page {n}: {e}"))?;
        for (k, v) in attrs {
            dict.set(k, v);
        }
        dict.set("Parent", Object::Reference(root_pages_id));
        kids.push(Object::Reference(page_id));
    }

    let mut root = Dictionary::new();
    root.set("Type", "Pages");
    root.set("Count", kids.len() as i64);
    root.set("Kids", kids);
    out.objects.insert(root_pages_id, Object::Dictionary(root));

    if !keep_navigation {
        if let Ok(cat) = out.catalog_mut() {
            cat.remove(b"Outlines");
            cat.remove(b"PageLabels");
            cat.remove(b"Dests");
            cat.remove(b"OpenAction");
        }
    }

    out.prune_objects();
    out.renumber_objects();
    Ok(out)
}

/// Keep only the listed pages, in the listed order.
pub fn select_pages(input: &Path, spec: &str, output_path: &Path) -> Result<u32, String> {
    let doc = load(input)?;
    let total = page_count(&doc);
    let pages = parse_page_list(spec, total)?;
    let mut out = rebuild_with_pages(&doc, &pages, false)?;
    save(&mut out, output_path)?;
    Ok(pages.len() as u32)
}

/// Remove the listed pages.
pub fn remove_pages(input: &Path, spec: &str, output_path: &Path) -> Result<u32, String> {
    let doc = load(input)?;
    let total = page_count(&doc);
    let drop: std::collections::BTreeSet<u32> = parse_page_list(spec, total)?.into_iter().collect();
    let keep: Vec<u32> = (1..=total).filter(|n| !drop.contains(n)).collect();
    if keep.is_empty() {
        return Err("That would remove every page. Leave at least one.".into());
    }
    let mut out = rebuild_with_pages(&doc, &keep, false)?;
    save(&mut out, output_path)?;
    Ok(drop.len() as u32)
}

/// Reorder pages. `spec` lists the new order (`3,1,2` or `reverse`); pages not
/// mentioned are appended in their original order so nothing is lost.
pub fn reorder_pages(input: &Path, spec: &str, output_path: &Path) -> Result<(), String> {
    let doc = load(input)?;
    let total = page_count(&doc);
    let order: Vec<u32> = if spec.trim().eq_ignore_ascii_case("reverse") {
        (1..=total).rev().collect()
    } else {
        let mut listed = parse_page_list(spec, total)?;
        let mut seen = std::collections::BTreeSet::new();
        listed.retain(|n| seen.insert(*n));
        listed.extend((1..=total).filter(|n| !seen.contains(n)));
        listed
    };
    let mut out = rebuild_with_pages(&doc, &order, true)?;
    save(&mut out, output_path)
}

/// Split into one PDF per comma-separated range (`1-3, 4-6, 7-`).
pub fn split_by_ranges(input: &Path, spec: &str, output_dir: &Path, stem: &str) -> Result<Vec<PathBuf>, String> {
    let doc = load(input)?;
    let total = page_count(&doc);
    let groups = parse_page_groups(spec, total)?;
    write_groups(&doc, &groups, output_dir, stem)
}

/// Split into chunks of `every` pages.
pub fn split_every(input: &Path, every: u32, output_dir: &Path, stem: &str) -> Result<Vec<PathBuf>, String> {
    if every == 0 {
        return Err("Pages per file must be at least 1.".into());
    }
    let doc = load(input)?;
    let total = page_count(&doc);
    let groups: Vec<Vec<u32>> = (1..=total)
        .collect::<Vec<_>>()
        .chunks(every as usize)
        .map(|c| c.to_vec())
        .collect();
    write_groups(&doc, &groups, output_dir, stem)
}

fn write_groups(doc: &Document, groups: &[Vec<u32>], output_dir: &Path, stem: &str) -> Result<Vec<PathBuf>, String> {
    let mut outputs = Vec::new();
    for g in groups {
        let first = g.first().copied().unwrap_or(1);
        let last = g.last().copied().unwrap_or(first);
        let name = if first == last {
            format!("{stem}_page_{first}.pdf")
        } else {
            format!("{stem}_pages_{first}-{last}.pdf")
        };
        let path = crate::output::unique_path(&output_dir.join(name));
        let mut out = rebuild_with_pages(doc, g, false)?;
        save(&mut out, &path)?;
        outputs.push(path);
    }
    Ok(outputs)
}

// ---------------------------------------------------------------------------
// Rotate / crop
// ---------------------------------------------------------------------------

pub fn rotate(input: &Path, degrees: i64, output_path: &Path) -> Result<(), String> {
    let mut doc = load(input)?;
    let pages: Vec<ObjectId> = doc.get_pages().values().copied().collect();
    for id in pages {
        let current = page_rotation(&doc, id);
        let next = (current + degrees).rem_euclid(360);
        if let Ok(d) = doc.get_object_mut(id).and_then(|o| o.as_dict_mut()) {
            d.set("Rotate", next);
        }
    }
    save(&mut doc, output_path)
}

/// Trim `percent` of the visible width/height from every edge.
pub fn crop_margins(input: &Path, percent: f64, output_path: &Path) -> Result<(), String> {
    if !(0.0..45.0).contains(&percent) {
        return Err("Margin must be between 0% and 45%.".into());
    }
    let mut doc = load(input)?;
    let pages: Vec<ObjectId> = doc.get_pages().values().copied().collect();
    for id in pages {
        let [x0, y0, x1, y1] = page_box(&doc, id);
        let dx = (x1 - x0) * percent / 100.0;
        let dy = (y1 - y0) * percent / 100.0;
        let crop: Vec<Object> = [x0 + dx, y0 + dy, x1 - dx, y1 - dy]
            .iter()
            .map(|v| Object::Real(*v as f32))
            .collect();
        if let Ok(d) = doc.get_object_mut(id).and_then(|o| o.as_dict_mut()) {
            d.set("CropBox", crop);
        }
    }
    save(&mut doc, output_path)
}

// ---------------------------------------------------------------------------
// Overlays: page numbers and watermark
// ---------------------------------------------------------------------------

/// Encode text for a WinAnsi standard font as an escaped PDF literal string body.
fn pdf_literal(text: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for ch in text.chars() {
        let code = ch as u32;
        let b = if (0x20..0x7f).contains(&code) || (0xa0..=0xff).contains(&code) {
            code as u8
        } else {
            b'?'
        };
        if matches!(b, b'(' | b')' | b'\\') {
            out.push(b'\\');
        }
        out.push(b);
    }
    out
}

/// Approximate Helvetica advance width in em units (good enough for centering).
fn helvetica_width_em(text: &str, bold: bool) -> f64 {
    text.chars()
        .map(|c| match c {
            ' ' | '/' | '.' | ',' | ':' | ';' | '!' | '|' | 'i' | 'j' | 'l' | 'I' | '\'' => 0.278,
            'f' | 't' | 'r' => if bold { 0.389 } else { 0.333 },
            'm' | 'M' | 'W' => 0.833,
            'w' => if bold { 0.778 } else { 0.722 },
            c if c.is_ascii_uppercase() => 0.722,
            c if c.is_ascii_digit() => 0.556,
            _ => if bold { 0.611 } else { 0.556 },
        })
        .sum()
}

/// Matrix mapping "visual" coordinates (as the reader sees the page, origin at the
/// bottom-left of the visible box) into the page's user space, plus visual size.
fn visual_matrix(doc: &Document, page_id: ObjectId) -> ([f64; 6], f64, f64) {
    let [x0, y0, x1, y1] = page_box(doc, page_id);
    let (w, h) = (x1 - x0, y1 - y0);
    match page_rotation(doc, page_id) {
        90 => ([0.0, 1.0, -1.0, 0.0, x0 + w, y0], h, w),
        180 => ([-1.0, 0.0, 0.0, -1.0, x0 + w, y0 + h], w, h),
        270 => ([0.0, -1.0, 1.0, 0.0, x0, y0 + h], h, w),
        _ => ([1.0, 0.0, 0.0, 1.0, x0, y0], w, h),
    }
}

fn fmt_matrix(m: &[f64; 6]) -> String {
    m.iter().map(|v| format!("{v:.4}")).collect::<Vec<_>>().join(" ")
}

/// Register `value` under `/category/name` in the page's resources, creating
/// whatever dictionaries are missing. Shared resource dictionaries are edited in place.
fn add_resource(doc: &mut Document, page_id: ObjectId, category: &[u8], name: &[u8], value: ObjectId) -> Result<(), String> {
    // Make sure the page has its own /Resources entry (copy inherited ones).
    let own = doc
        .get_object(page_id)
        .and_then(|o| o.as_dict())
        .map(|d| d.get(b"Resources").ok().cloned())
        .map_err(|e| e.to_string())?;
    let resources_ref: Option<ObjectId> = match own {
        Some(Object::Reference(id)) => Some(id),
        Some(_) => None,
        None => {
            let inherited_res = inherited(doc, page_id, b"Resources").unwrap_or(Object::Dictionary(Dictionary::new()));
            let page = doc.get_object_mut(page_id).and_then(|o| o.as_dict_mut()).map_err(|e| e.to_string())?;
            page.set("Resources", inherited_res);
            None
        }
    };

    // Find the category entry (it may itself be a reference).
    let cat_entry = {
        let res = match resources_ref {
            Some(id) => doc.get_object(id).and_then(|o| o.as_dict()),
            None => doc.get_object(page_id).and_then(|o| o.as_dict()).and_then(|d| d.get(b"Resources")).and_then(|r| r.as_dict()),
        }
        .map_err(|e| format!("Unreadable page resources: {e}"))?;
        res.get(category).ok().cloned()
    };

    if let Some(Object::Reference(cat_id)) = cat_entry {
        let d = doc.get_object_mut(cat_id).and_then(|o| o.as_dict_mut()).map_err(|e| e.to_string())?;
        d.set(name.to_vec(), Object::Reference(value));
        return Ok(());
    }

    let res = match resources_ref {
        Some(id) => doc.get_object_mut(id).and_then(|o| o.as_dict_mut()),
        None => doc
            .get_object_mut(page_id)
            .and_then(|o| o.as_dict_mut())
            .and_then(|d| d.get_mut(b"Resources"))
            .and_then(|r| r.as_dict_mut()),
    }
    .map_err(|e| format!("Unreadable page resources: {e}"))?;

    let mut cat = match res.get(category) {
        Ok(Object::Dictionary(d)) => d.clone(),
        _ => Dictionary::new(),
    };
    cat.set(name.to_vec(), Object::Reference(value));
    res.set(category.to_vec(), Object::Dictionary(cat));
    Ok(())
}

/// Wrap the page's existing content in q/Q and draw `ops` on top, in a clean graphics state.
fn overlay(doc: &mut Document, page_id: ObjectId, ops: Vec<u8>) -> Result<(), String> {
    let existing: Vec<Object> = match doc
        .get_object(page_id)
        .and_then(|o| o.as_dict())
        .ok()
        .and_then(|d| d.get(b"Contents").ok().cloned())
    {
        Some(Object::Array(a)) => a,
        Some(Object::Reference(r)) => match doc.get_object(r) {
            Ok(Object::Array(a)) => a.clone(),
            _ => vec![Object::Reference(r)],
        },
        _ => vec![],
    };
    let open = doc.add_object(Stream::new(Dictionary::new(), b"q\n".to_vec()));
    let mut body = b"\nQ\nq\n".to_vec();
    body.extend(ops);
    body.extend(b"\nQ\n");
    let mut stream = Stream::new(Dictionary::new(), body);
    let _ = stream.compress();
    let close = doc.add_object(stream);

    let mut contents = vec![Object::Reference(open)];
    contents.extend(existing);
    contents.push(Object::Reference(close));
    let page = doc.get_object_mut(page_id).and_then(|o| o.as_dict_mut()).map_err(|e| e.to_string())?;
    page.set("Contents", contents);
    Ok(())
}

fn standard_font(doc: &mut Document, base: &str) -> ObjectId {
    let mut f = Dictionary::new();
    f.set("Type", "Font");
    f.set("Subtype", "Type1");
    f.set("BaseFont", base);
    f.set("Encoding", "WinAnsiEncoding");
    doc.add_object(f)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumberPosition {
    BottomCenter,
    BottomRight,
    BottomLeft,
    TopCenter,
    TopRight,
    TopLeft,
}

impl NumberPosition {
    pub fn parse(s: &str) -> Self {
        match s {
            "bottom-right" => Self::BottomRight,
            "bottom-left" => Self::BottomLeft,
            "top-center" => Self::TopCenter,
            "top-right" => Self::TopRight,
            "top-left" => Self::TopLeft,
            _ => Self::BottomCenter,
        }
    }
}

/// Stamp page numbers. `format` may use `{n}` (page number) and `{p}` (total pages).
pub fn add_page_numbers(input: &Path, position: NumberPosition, format: &str, output_path: &Path) -> Result<(), String> {
    let mut doc = load(input)?;
    let pages: Vec<ObjectId> = doc.get_pages().values().copied().collect();
    let total = pages.len();
    let font = standard_font(&mut doc, "Helvetica");

    for (i, page_id) in pages.into_iter().enumerate() {
        add_resource(&mut doc, page_id, b"Font", b"OrbitNum", font)?;
        let (m, vw, vh) = visual_matrix(&doc, page_id);
        let label = format
            .replace("{n}", &(i + 1).to_string())
            .replace("{p}", &total.to_string());
        let size = (vw.min(vh) / 50.0).clamp(8.0, 14.0);
        let tw = helvetica_width_em(&label, false) * size;
        let margin = (vw.min(vh) * 0.04).max(18.0);
        let x = match position {
            NumberPosition::BottomLeft | NumberPosition::TopLeft => margin,
            NumberPosition::BottomRight | NumberPosition::TopRight => vw - margin - tw,
            _ => (vw - tw) / 2.0,
        };
        let y = match position {
            NumberPosition::TopCenter | NumberPosition::TopLeft | NumberPosition::TopRight => vh - margin - size * 0.7,
            _ => margin,
        };
        let mut ops = format!(
            "{} cm\nBT\n0.15 0.15 0.15 rg\n/OrbitNum {size:.2} Tf\n{x:.2} {y:.2} Td\n(",
            fmt_matrix(&m)
        )
        .into_bytes();
        ops.extend(pdf_literal(&label));
        ops.extend(b") Tj\nET");
        overlay(&mut doc, page_id, ops)?;
    }
    save(&mut doc, output_path)
}

/// Draw `text` diagonally across the centre of every page at low opacity.
pub fn add_text_watermark(input: &Path, text: &str, output_path: &Path) -> Result<(), String> {
    let text = text.trim();
    if text.is_empty() {
        return Err("Enter the watermark text.".into());
    }
    let mut doc = load(input)?;
    let pages: Vec<ObjectId> = doc.get_pages().values().copied().collect();
    let font = standard_font(&mut doc, "Helvetica-Bold");
    let mut gs = Dictionary::new();
    gs.set("Type", "ExtGState");
    gs.set("ca", Object::Real(0.22));
    gs.set("CA", Object::Real(0.22));
    let gs = doc.add_object(gs);
    let width_em = helvetica_width_em(text, true).max(0.5);

    for page_id in pages {
        add_resource(&mut doc, page_id, b"Font", b"OrbitWm", font)?;
        add_resource(&mut doc, page_id, b"ExtGState", b"OrbitWmGs", gs)?;
        let (m, vw, vh) = visual_matrix(&doc, page_id);
        let diag = (vw * vw + vh * vh).sqrt();
        let size = (diag * 0.7 / width_em).clamp(12.0, 160.0);
        let angle = vh.atan2(vw);
        let (s, c) = angle.sin_cos();
        let tw = width_em * size;
        // Start point so the text's centre lands on the page centre.
        let (hx, hy) = (tw / 2.0, size * 0.35);
        let x = vw / 2.0 - (c * hx - s * hy);
        let y = vh / 2.0 - (s * hx + c * hy);
        let mut ops = format!(
            "{} cm\n/OrbitWmGs gs\n0.5 0.5 0.5 rg\nBT\n/OrbitWm {size:.2} Tf\n{c:.4} {s:.4} {:.4} {c:.4} {x:.2} {y:.2} Tm\n(",
            fmt_matrix(&m),
            -s
        )
        .into_bytes();
        ops.extend(pdf_literal(text));
        ops.extend(b") Tj\nET");
        overlay(&mut doc, page_id, ops)?;
    }
    save(&mut doc, output_path)
}

// ---------------------------------------------------------------------------
// Compress
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
pub enum CompressLevel {
    Extreme,
    Recommended,
    Low,
}

impl CompressLevel {
    pub fn parse(s: &str) -> Self {
        match s {
            "extreme" => Self::Extreme,
            "low" => Self::Low,
            _ => Self::Recommended,
        }
    }
    fn jpeg_quality(self) -> u8 {
        match self {
            Self::Extreme => 45,
            Self::Recommended => 65,
            Self::Low => 82,
        }
    }
    fn max_dimension(self) -> u32 {
        match self {
            Self::Extreme => 1200,
            Self::Recommended => 2000,
            Self::Low => 3200,
        }
    }
}

fn name_is(obj: Option<&Object>, expected: &[u8]) -> bool {
    match obj {
        Some(Object::Name(n)) => n == expected,
        Some(Object::Array(a)) if a.len() == 1 => matches!(&a[0], Object::Name(n) if n == expected),
        _ => false,
    }
}

/// Re-encode photos, deflate every stream and pack objects. Returns (before, after) bytes.
/// If the result is not smaller, the original bytes are written unchanged.
pub fn compress(input: &Path, level: CompressLevel, output_path: &Path) -> Result<(u64, u64), String> {
    let before = std::fs::metadata(input).map(|m| m.len()).unwrap_or(0);
    let mut doc = load(input)?;

    let ids: Vec<ObjectId> = doc.objects.keys().copied().collect();
    for id in ids {
        let Some(Object::Stream(stream)) = doc.objects.get(&id) else { continue };
        let d = &stream.dict;
        if !name_is(d.get(b"Subtype").ok(), b"Image") || !name_is(d.get(b"Filter").ok(), b"DCTDecode") {
            continue;
        }
        let gray = name_is(d.get(b"ColorSpace").ok(), b"DeviceGray");
        let rgb = name_is(d.get(b"ColorSpace").ok(), b"DeviceRGB");
        if !(gray || rgb) || d.has(b"Decode") {
            continue;
        }
        let Ok(img) = image::load_from_memory_with_format(&stream.content, ImageFormat::Jpeg) else { continue };
        let max = level.max_dimension();
        let img = if img.width().max(img.height()) > max {
            img.resize(max, max, image::imageops::FilterType::Lanczos3)
        } else {
            img
        };
        let img = if gray { DynamicImage::ImageLuma8(img.to_luma8()) } else { DynamicImage::ImageRgb8(img.to_rgb8()) };
        let mut buf = Vec::new();
        if JpegEncoder::new_with_quality(&mut buf, level.jpeg_quality()).encode_image(&img).is_err() {
            continue;
        }
        if buf.len() >= stream.content.len() {
            continue;
        }
        let (w, h) = (img.width(), img.height());
        if let Some(Object::Stream(s)) = doc.objects.get_mut(&id) {
            s.dict.set("Width", w as i64);
            s.dict.set("Height", h as i64);
            s.dict.set("BitsPerComponent", 8);
            s.dict.remove(b"DecodeParms");
            s.set_content(buf);
        }
    }

    doc.delete_zero_length_streams();
    doc.prune_objects();
    doc.compress();
    let options = SaveOptions::builder().use_object_streams(true).use_xref_streams(true).build();
    let mut file = std::fs::File::create(output_path).map_err(|e| format!("Failed writing PDF: {e}"))?;
    doc.save_with_options(&mut file, options)
        .map_err(|e| format!("Failed writing PDF: {e}"))?;
    drop(file);

    let after = std::fs::metadata(output_path).map(|m| m.len()).unwrap_or(0);
    if after == 0 || after >= before {
        std::fs::copy(input, output_path).map_err(|e| format!("Failed writing PDF: {e}"))?;
        return Ok((before, before));
    }
    Ok((before, after))
}

// ---------------------------------------------------------------------------
// Security
// ---------------------------------------------------------------------------

pub fn protect(input: &Path, password: &str, output_path: &Path) -> Result<(), String> {
    if password.is_empty() {
        return Err("Enter a password.".into());
    }
    let mut doc = load(input)?;
    if doc.is_encrypted() {
        return Err("This PDF already has a password. Unlock it first.".into());
    }
    let mut key = [0u8; 32];
    getrandom::fill(&mut key).map_err(|e| format!("No secure random source: {e}"))?;
    let filter: Arc<dyn CryptFilter> = Arc::new(Aes256CryptFilter);
    let version = EncryptionVersion::V5 {
        encrypt_metadata: true,
        crypt_filters: BTreeMap::from([(b"StdCF".to_vec(), filter)]),
        file_encryption_key: &key,
        stream_filter: b"StdCF".to_vec(),
        string_filter: b"StdCF".to_vec(),
        owner_password: password,
        user_password: password,
        permissions: Permissions::all(),
    };
    let state = EncryptionState::try_from(version).map_err(|e| format!("Encryption failed: {e}"))?;
    doc.encrypt(&state).map_err(|e| format!("Encryption failed: {e}"))?;

    // lopdf omits the key lengths; Apple's PDF engine (Preview, Quick Look) refuses
    // an AESV3 crypt filter without them, so add the values the spec gives for AES-256.
    let encrypt_id = doc
        .trailer
        .get(b"Encrypt")
        .and_then(|o| o.as_reference())
        .map_err(|e| format!("Encryption failed: {e}"))?;
    if let Ok(dict) = doc.get_object_mut(encrypt_id).and_then(|o| o.as_dict_mut()) {
        dict.set("Length", 256);
        if let Ok(Object::Dictionary(cf)) = dict.get_mut(b"CF") {
            if let Ok(Object::Dictionary(std_cf)) = cf.get_mut(b"StdCF") {
                std_cf.set("Length", 32);
                std_cf.set("AuthEvent", "DocOpen");
            }
        }
    }
    save(&mut doc, output_path)
}

/// Remove password protection. An empty password works for PDFs that open
/// without one but carry an owner password (printing/copying restrictions).
pub fn unlock(input: &Path, password: &str, output_path: &Path) -> Result<(), String> {
    let protected = match Document::load(input) {
        Ok(d) => d.trailer.has(b"Encrypt") || d.is_encrypted(),
        Err(_) => true,
    };
    if !protected {
        return Err("This PDF is not password-protected.".into());
    }
    let mut doc = match Document::load_with_password(input, password) {
        Ok(d) => d,
        Err(e) => {
            let t = e.to_string().to_ascii_lowercase();
            return Err(if t.contains("password") || t.contains("decrypt") {
                if password.is_empty() {
                    "This PDF needs a password to open. Enter it and try again.".into()
                } else {
                    "Incorrect password.".into()
                }
            } else {
                format!("Could not read PDF: {e}")
            });
        }
    };
    if doc.trailer.has(b"Encrypt") {
        // Still encrypted: the password did not open it.
        return Err(if password.is_empty() {
            "This PDF needs a password to open. Enter it and try again.".into()
        } else {
            "Incorrect password.".into()
        });
    }
    doc.encryption_state = None;
    save(&mut doc, output_path)
}

// ---------------------------------------------------------------------------
// Repair / extract images / compare
// ---------------------------------------------------------------------------

/// Re-read the file (lopdf rebuilds a broken cross-reference table while parsing),
/// drop unreachable and empty objects and write a clean file.
pub fn repair(input: &Path, output_path: &Path) -> Result<u32, String> {
    let mut doc = Document::load(input).map_err(|e| {
        format!("This PDF is too damaged to recover ({e}).")
    })?;
    let pages = page_count(&doc);
    if pages == 0 {
        return Err("No readable pages were found in this PDF.".into());
    }
    doc.delete_zero_length_streams();
    doc.prune_objects();
    doc.renumber_objects();
    save(&mut doc, output_path)?;
    Ok(pages)
}

/// Write every embedded image to `output_dir`. Returns (written, skipped).
pub fn extract_images(input: &Path, output_dir: &Path, stem: &str) -> Result<(Vec<PathBuf>, usize), String> {
    let doc = load(input)?;
    let mut written = Vec::new();
    let mut skipped = 0usize;
    let mut index = 0usize;

    for obj in doc.objects.values() {
        let Object::Stream(stream) = obj else { continue };
        let d = &stream.dict;
        if !name_is(d.get(b"Subtype").ok(), b"Image") {
            continue;
        }
        // Soft masks are alpha channels, not pictures in their own right.
        if d.get(b"ImageMask").and_then(|o| o.as_bool()).unwrap_or(false) {
            continue;
        }
        index += 1;
        let (bytes, ext): (Vec<u8>, &str) = if name_is(d.get(b"Filter").ok(), b"DCTDecode") {
            (stream.content.clone(), "jpg")
        } else if name_is(d.get(b"Filter").ok(), b"JPXDecode") {
            (stream.content.clone(), "jp2")
        } else {
            match raw_image_to_png(&doc, stream) {
                Some(png) => (png, "png"),
                None => {
                    skipped += 1;
                    continue;
                }
            }
        };
        if written.is_empty() {
            std::fs::create_dir_all(output_dir).map_err(|e| format!("Could not create folder: {e}"))?;
        }
        let path = crate::output::unique_path(&output_dir.join(format!("{stem}_image_{index}.{ext}")));
        std::fs::write(&path, bytes).map_err(|e| format!("Failed writing image: {e}"))?;
        written.push(path);
    }
    Ok((written, skipped))
}

fn raw_image_to_png(doc: &Document, stream: &Stream) -> Option<Vec<u8>> {
    let d = &stream.dict;
    let w = d.get(b"Width").ok().and_then(|o| num(resolve(doc, o)))? as u32;
    let h = d.get(b"Height").ok().and_then(|o| num(resolve(doc, o)))? as u32;
    let bpc = d.get(b"BitsPerComponent").ok().and_then(|o| num(resolve(doc, o))).unwrap_or(8.0) as u32;
    if bpc != 8 || w == 0 || h == 0 {
        return None;
    }
    let cs = d.get(b"ColorSpace").ok().map(|o| resolve(doc, o));
    let channels = if name_is(cs, b"DeviceRGB") {
        3
    } else if name_is(cs, b"DeviceGray") {
        1
    } else {
        return None;
    };
    let data = if d.has(b"Filter") { stream.decompressed_content().ok()? } else { stream.content.clone() };
    let expected = (w as usize) * (h as usize) * channels;
    if data.len() < expected {
        return None;
    }
    let img = if channels == 3 {
        DynamicImage::ImageRgb8(image::RgbImage::from_raw(w, h, data[..expected].to_vec())?)
    } else {
        DynamicImage::ImageLuma8(image::GrayImage::from_raw(w, h, data[..expected].to_vec())?)
    };
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

fn page_lines(doc: &Document, page: u32) -> Vec<String> {
    doc.extract_text(&[page])
        .unwrap_or_default()
        .lines()
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|l| !l.is_empty())
        .collect()
}

/// Longest-common-subsequence line diff. Returns (tag, line) with tag ' ', '-', '+'.
fn diff_lines(a: &[String], b: &[String]) -> Vec<(char, String)> {
    let (n, m) = (a.len(), b.len());
    if n * m > 4_000_000 {
        // Too large for a table; report as fully replaced.
        let mut v: Vec<(char, String)> = a.iter().map(|l| ('-', l.clone())).collect();
        v.extend(b.iter().map(|l| ('+', l.clone())));
        return v;
    }
    let mut t = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            t[i][j] = if a[i] == b[j] { t[i + 1][j + 1] + 1 } else { t[i + 1][j].max(t[i][j + 1]) };
        }
    }
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::new();
    while i < n && j < m {
        if a[i] == b[j] {
            out.push((' ', a[i].clone()));
            i += 1;
            j += 1;
        } else if t[i + 1][j] >= t[i][j + 1] {
            out.push(('-', a[i].clone()));
            i += 1;
        } else {
            out.push(('+', b[j].clone()));
            j += 1;
        }
    }
    out.extend(a[i..].iter().map(|l| ('-', l.clone())));
    out.extend(b[j..].iter().map(|l| ('+', l.clone())));
    out
}

/// Compare the text of two PDFs page by page and write a readable report.
/// Returns the number of pages that differ.
pub fn compare(a_path: &Path, b_path: &Path, output_path: &Path) -> Result<usize, String> {
    let a = load(a_path)?;
    let b = load(b_path)?;
    let (na, nb) = (page_count(&a), page_count(&b));
    let (a_name, b_name) = (display_name(a_path), display_name(b_path));

    let mut report = format!(
        "ORBIT PDF comparison\n\n  - {a_name} ({na} page(s))\n  + {b_name} ({nb} page(s))\n\nLines starting with '-' are only in the first file, '+' only in the second.\n"
    );
    let mut changed = 0usize;
    for p in 1..=na.max(nb) {
        let la = if p <= na { page_lines(&a, p) } else { vec![] };
        let lb = if p <= nb { page_lines(&b, p) } else { vec![] };
        if p > na {
            report.push_str(&format!("\n=== Page {p}: only in {b_name} ===\n"));
        } else if p > nb {
            report.push_str(&format!("\n=== Page {p}: only in {a_name} ===\n"));
        } else if la == lb {
            continue;
        } else {
            report.push_str(&format!("\n=== Page {p}: changed ===\n"));
        }
        changed += 1;
        for (tag, line) in diff_lines(&la, &lb) {
            if tag != ' ' {
                report.push_str(&format!("{tag} {line}\n"));
            }
        }
    }
    if changed == 0 {
        report.push_str("\nNo text differences found.\n");
    } else {
        report.push_str(&format!("\n{changed} page(s) differ.\n"));
    }
    report.push_str("\nNote: this compares text only; changes to images or layout are not detected.\n");
    std::fs::write(output_path, report).map_err(|e| format!("Failed writing report: {e}"))?;
    Ok(changed)
}

// ---------------------------------------------------------------------------
// Office documents → PDF (only when LibreOffice is installed)
// ---------------------------------------------------------------------------

pub fn libreoffice_path() -> Option<PathBuf> {
    let mut candidates = vec![PathBuf::from("/Applications/LibreOffice.app/Contents/MacOS/soffice")];
    if let Some(home) = std::env::var_os("HOME") {
        candidates.push(PathBuf::from(home).join("Applications/LibreOffice.app/Contents/MacOS/soffice"));
    }
    candidates.into_iter().find(|p| p.is_file())
}

pub fn office_to_pdf(input: &Path, output_path: &Path) -> Result<(), String> {
    let soffice = libreoffice_path().ok_or("LibreOffice is not installed.")?;
    use std::sync::atomic::{AtomicUsize, Ordering};
    static COUNTER: AtomicUsize = AtomicUsize::new(1);
    let tmp = std::env::temp_dir().join(format!(
        "orbit_office_{}_{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    // A private profile avoids clashing with a LibreOffice window the person has open.
    let profile = format!("-env:UserInstallation=file://{}", tmp.join("profile").display());
    let result = std::process::Command::new(soffice)
        .arg(profile)
        .args(["--headless", "--norestore", "--convert-to", "pdf", "--outdir"])
        .arg(&tmp)
        .arg(input)
        .output()
        .map_err(|e| format!("Could not start LibreOffice: {e}"));
    let produced = input
        .file_stem()
        .map(|s| tmp.join(format!("{}.pdf", s.to_string_lossy())));
    let outcome = match (result, produced) {
        (Ok(out), Some(p)) if out.status.success() && p.is_file() => {
            std::fs::copy(&p, output_path).map(|_| ()).map_err(|e| e.to_string())
        }
        (Ok(out), _) => Err(format!(
            "LibreOffice could not convert this file. {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )),
        (Err(e), _) => Err(e),
    };
    let _ = std::fs::remove_dir_all(&tmp);
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build an N-page PDF whose pages each say "Page k".
    fn make_pdf(path: &Path, pages: u32) {
        let mut doc = Document::with_version("1.5");
        let pages_id = doc.new_object_id();
        let font = standard_font(&mut doc, "Helvetica");
        let mut kids = vec![];
        for k in 1..=pages {
            let content = format!("BT /F1 24 Tf 72 700 Td (Page {k}) Tj ET");
            let c = doc.add_object(Stream::new(Dictionary::new(), content.into_bytes()));
            let mut fonts = Dictionary::new();
            fonts.set("F1", Object::Reference(font));
            let mut res = Dictionary::new();
            res.set("Font", fonts);
            let mut page = Dictionary::new();
            page.set("Type", "Page");
            page.set("Parent", Object::Reference(pages_id));
            page.set("Contents", Object::Reference(c));
            page.set("Resources", res);
            kids.push(Object::Reference(doc.add_object(page)));
        }
        let mut p = Dictionary::new();
        p.set("Type", "Pages");
        p.set("Count", pages as i64);
        p.set("Kids", kids);
        p.set("MediaBox", vec![0.into(), 0.into(), 612.into(), 792.into()]);
        doc.objects.insert(pages_id, Object::Dictionary(p));
        let mut cat = Dictionary::new();
        cat.set("Type", "Catalog");
        cat.set("Pages", Object::Reference(pages_id));
        let cat_id = doc.add_object(cat);
        doc.trailer.set("Root", Object::Reference(cat_id));
        doc.save(path).unwrap();
    }

    fn tmp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("orbit_pdf_tools_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir.join(name)
    }

    fn texts(path: &Path) -> Vec<String> {
        let d = Document::load(path).unwrap();
        (1..=d.get_pages().len() as u32)
            .map(|p| d.extract_text(&[p]).unwrap().trim().to_string())
            .collect()
    }

    /// Runs every tool on a real PDF. Opt-in:
    /// ORBIT_SAMPLE_PDF=/path/in.pdf ORBIT_SAMPLE_OUT=/path/dir cargo test --lib real_pdf -- --ignored
    #[test]
    #[ignore]
    fn real_pdf_smoke() {
        let src = PathBuf::from(std::env::var("ORBIT_SAMPLE_PDF").expect("ORBIT_SAMPLE_PDF"));
        let out = PathBuf::from(std::env::var("ORBIT_SAMPLE_OUT").expect("ORBIT_SAMPLE_OUT"));
        std::fs::create_dir_all(&out).unwrap();
        let o = |n: &str| out.join(n);
        let total = page_count(&load(&src).unwrap());
        let (b, a) = compress(&src, CompressLevel::Extreme, &o("compressed.pdf")).unwrap();
        println!("pages {total}, compress {b} -> {a}");
        rotate(&src, 90, &o("rotated.pdf")).unwrap();
        add_page_numbers(&src, NumberPosition::BottomRight, "{n} / {p}", &o("numbered.pdf")).unwrap();
        add_text_watermark(&src, "CONFIDENTIAL", &o("watermarked.pdf")).unwrap();
        // Overlays must also land upright on a page that is already rotated.
        add_page_numbers(&o("rotated.pdf"), NumberPosition::BottomCenter, "{n} / {p}", &o("rotated_numbered.pdf")).unwrap();
        crop_margins(&src, 10.0, &o("cropped.pdf")).unwrap();
        protect(&src, "pw", &o("protected.pdf")).unwrap();
        unlock(&o("protected.pdf"), "pw", &o("unlocked.pdf")).unwrap();
        repair(&src, &o("repaired.pdf")).unwrap();
        reorder_pages(&src, "reverse", &o("reversed.pdf")).unwrap();
        if total > 1 {
            remove_pages(&src, "1", &o("removed.pdf")).unwrap();
            select_pages(&src, "end, 1", &o("selected.pdf")).unwrap();
            split_every(&src, 2, &out, "split").unwrap();
        }
        let (imgs, skipped) = extract_images(&src, &o("images"), "img").unwrap();
        println!("images {} skipped {skipped}", imgs.len());
        compare(&src, &o("removed.pdf"), &o("compare.txt")).ok();
    }

    #[test]
    fn page_spec_parsing() {
        assert_eq!(parse_page_list("1-3, 5, 8-", 9).unwrap(), vec![1, 2, 3, 5, 8, 9]);
        assert_eq!(parse_page_list("3-1", 5).unwrap(), vec![3, 2, 1]);
        assert_eq!(parse_page_list("end", 4).unwrap(), vec![4]);
        assert!(parse_page_list("0", 4).is_err());
        assert!(parse_page_list("7", 4).is_err());
        assert!(parse_page_list("abc", 4).is_err());
    }

    #[test]
    fn select_remove_reorder_split() {
        let src = tmp("five.pdf");
        make_pdf(&src, 5);

        let out = tmp("sel.pdf");
        select_pages(&src, "4, 2", &out).unwrap();
        assert_eq!(texts(&out), vec!["Page 4", "Page 2"]);

        let out = tmp("rm.pdf");
        remove_pages(&src, "1-2", &out).unwrap();
        assert_eq!(texts(&out), vec!["Page 3", "Page 4", "Page 5"]);
        assert!(remove_pages(&src, "1-5", &tmp("none.pdf")).is_err());

        let out = tmp("rev.pdf");
        reorder_pages(&src, "reverse", &out).unwrap();
        assert_eq!(texts(&out)[0], "Page 5");
        let out = tmp("ord.pdf");
        reorder_pages(&src, "3", &out).unwrap();
        assert_eq!(texts(&out), vec!["Page 3", "Page 1", "Page 2", "Page 4", "Page 5"]);

        let dir = tmp("split_dir");
        std::fs::create_dir_all(&dir).unwrap();
        let parts = split_every(&src, 2, &dir, "five").unwrap();
        assert_eq!(parts.len(), 3);
        assert_eq!(texts(&parts[2]), vec!["Page 5"]);
        let parts = split_by_ranges(&src, "1-2, 3-", &dir, "r").unwrap();
        assert_eq!(parts.len(), 2);
        assert_eq!(texts(&parts[1]).len(), 3);
    }

    #[test]
    fn rotate_crop_and_overlays() {
        let src = tmp("two.pdf");
        make_pdf(&src, 2);

        let out = tmp("rot.pdf");
        rotate(&src, 90, &out).unwrap();
        let d = Document::load(&out).unwrap();
        for id in d.get_pages().values() {
            assert_eq!(page_rotation(&d, *id), 90);
        }

        let out = tmp("crop.pdf");
        crop_margins(&src, 10.0, &out).unwrap();
        let d = Document::load(&out).unwrap();
        let id = *d.get_pages().get(&1).unwrap();
        let b = page_box(&d, id);
        assert!((b[0] - 61.2).abs() < 0.1 && (b[3] - 712.8).abs() < 0.1);

        let out = tmp("num.pdf");
        add_page_numbers(&src, NumberPosition::BottomCenter, "{n} / {p}", &out).unwrap();
        let t = texts(&out);
        assert!(t[1].contains("2 / 2"), "got {:?}", t);

        let out = tmp("wm.pdf");
        add_text_watermark(&src, "DRAFT (v2)", &out).unwrap();
        let t = texts(&out);
        assert!(t[0].contains("DRAFT (v2)") && t[0].contains("Page 1"), "got {:?}", t);
    }

    #[test]
    fn protect_then_unlock() {
        let src = tmp("sec.pdf");
        make_pdf(&src, 1);
        let locked = tmp("locked.pdf");
        protect(&src, "s3cret", &locked).unwrap();
        assert!(Document::load_with_password(&locked, "wrong").is_err());
        assert!(load(&locked).is_err());
        assert!(unlock(&locked, "wrong", &tmp("bad.pdf")).is_err());
        let open = tmp("open.pdf");
        unlock(&locked, "s3cret", &open).unwrap();
        assert_eq!(texts(&open), vec!["Page 1"]);
        assert!(unlock(&open, "", &tmp("again.pdf")).is_err());
    }

    #[test]
    fn compress_repair_compare_images() {
        let src = tmp("c.pdf");
        make_pdf(&src, 3);
        let out = tmp("c_small.pdf");
        let (before, after) = compress(&src, CompressLevel::Recommended, &out).unwrap();
        assert!(after <= before);
        assert_eq!(texts(&out).len(), 3);

        let out = tmp("rep.pdf");
        assert_eq!(repair(&src, &out).unwrap(), 3);

        let other = tmp("c2.pdf");
        make_pdf(&other, 4);
        let report = tmp("cmp.txt");
        assert_eq!(compare(&src, &other, &report).unwrap(), 1);
        assert!(std::fs::read_to_string(&report).unwrap().contains("Page 4: only in"));

        // A PDF made from a JPEG photo: extract and compress it.
        let jpg = tmp("photo.jpg");
        let img = image::RgbImage::from_fn(2400, 1600, |x, y| image::Rgb([(x % 256) as u8, (y % 256) as u8, ((x ^ y) % 256) as u8]));
        DynamicImage::ImageRgb8(img).save(&jpg).unwrap();
        let photo_pdf = tmp("photo.pdf");
        crate::engines::pdf::image_file_to_pdf(&jpg, &photo_pdf).unwrap();
        let dir = tmp("imgs");
        let (written, _) = extract_images(&photo_pdf, &dir, "photo").unwrap();
        assert_eq!(written.len(), 1);
        let out = tmp("photo_small.pdf");
        let (before, after) = compress(&photo_pdf, CompressLevel::Extreme, &out).unwrap();
        assert!(after < before, "{after} !< {before}");
    }
}
