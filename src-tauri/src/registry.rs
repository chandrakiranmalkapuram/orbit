use crate::engines::pdf_tools::libreoffice_path;
use crate::models::{
    ActionCategory, ActionDefinition, ActionParameterType, ChoiceOption, FileKind, FileMetadata,
};

/// Compact constructor for the PDF tool definitions below.
fn pdf_tool(
    id: &str,
    label: &str,
    detail: &str,
    symbol: &str,
    category: ActionCategory,
    output_format: Option<&str>,
    naming: &str,
    parameter: Option<ActionParameterType>,
    is_primary: bool,
    limitations: Option<&str>,
) -> ActionDefinition {
    ActionDefinition {
        id: id.into(),
        label: label.into(),
        detail: detail.into(),
        symbol: symbol.into(),
        category,
        engine: "lopdf".into(),
        input_formats: vec!["pdf".into()],
        output_format: output_format.map(Into::into),
        available: true,
        limitations: limitations.map(Into::into),
        supports_batch: true,
        supports_progress: false,
        output_naming_rule: naming.into(),
        parameter,
        is_primary,
    }
}

fn text_param(label: &str, placeholder: &str, default: &str, secret: bool) -> Option<ActionParameterType> {
    Some(ActionParameterType::Text {
        label: label.into(),
        placeholder: placeholder.into(),
        default: default.into(),
        secret,
    })
}

fn choice_param(label: &str, options: &[(&str, &str)], default: &str) -> Option<ActionParameterType> {
    Some(ActionParameterType::Choice {
        label: label.into(),
        options: options.iter().map(|(v, l)| ChoiceOption::new(v, l)).collect(),
        default: default.into(),
    })
}

/// Tools that work on each PDF independently, so they apply to one file or a batch.
fn pdf_batch_tools() -> Vec<ActionDefinition> {
    use ActionCategory::*;
    vec![
        pdf_tool("pdf-compress", "Compress", "Shrink PDF size by re-encoding photos and packing data", "⇣", Optimize,
            Some("pdf"), "stem-compressed.pdf",
            choice_param("Compression", &[("extreme", "Extreme"), ("recommended", "Recommended"), ("low", "Less")], "recommended"),
            true, Some("Photos stored as JPEG are re-encoded; vector text and line art are already compact")),
        pdf_tool("pdf-repair", "Repair", "Rebuild a damaged PDF's structure", "✚", Optimize,
            Some("pdf"), "stem-repaired.pdf", None, false,
            Some("Recovers files with broken cross-reference tables; badly truncated files may not load")),
        pdf_tool("pdf-rotate", "Rotate", "Rotate every page", "↻", Edit,
            Some("pdf"), "stem-rotated.pdf",
            choice_param("Rotate", &[("90", "90° right"), ("180", "180°"), ("270", "90° left")], "90"),
            false, None),
        pdf_tool("pdf-page-numbers", "Page Numbers", "Stamp page numbers on every page", "#", Edit,
            Some("pdf"), "stem-numbered.pdf",
            choice_param("Position", &[
                ("bottom-center", "Bottom ·"), ("bottom-right", "Bottom ›"), ("bottom-left", "‹ Bottom"),
                ("top-center", "Top ·"), ("top-right", "Top ›"), ("top-left", "‹ Top"),
            ], "bottom-center"),
            false, None),
        pdf_tool("pdf-watermark", "Watermark", "Stamp diagonal text across every page", "⧉", Edit,
            Some("pdf"), "stem-watermarked.pdf",
            text_param("Watermark text", "CONFIDENTIAL", "CONFIDENTIAL", false),
            false, Some("Latin characters only")),
        pdf_tool("pdf-crop", "Crop Margins", "Trim the same margin from every page edge", "⌗", Edit,
            Some("pdf"), "stem-cropped.pdf",
            choice_param("Trim each edge", &[("5", "5%"), ("10", "10%"), ("15", "15%"), ("20", "20%")], "10"),
            false, None),
        pdf_tool("pdf-protect", "Protect", "Lock with a password (AES-256)", "🔒", Security,
            Some("pdf"), "stem-protected.pdf",
            text_param("Password", "Choose a password", "", true),
            false, None),
        pdf_tool("pdf-unlock", "Unlock", "Remove the password from a PDF", "🔓", Security,
            Some("pdf"), "stem-unlocked.pdf",
            text_param("Current password", "Leave empty if it opens without one", "", true),
            false, Some("You need the password; Orbit does not crack PDFs")),
    ]
}

/// Tools that need a single PDF (page choices depend on that file).
fn pdf_single_tools() -> Vec<ActionDefinition> {
    use ActionCategory::*;
    vec![
        pdf_tool("pdf-remove-pages", "Remove Pages", "Delete the pages you list", "✂", Organize,
            Some("pdf"), "stem-edited.pdf",
            text_param("Pages to remove", "e.g. 2, 5-7", "", false), false, None),
        pdf_tool("pdf-extract-pages", "Extract Pages", "Keep only the pages you list, in that order", "⇱", Organize,
            Some("pdf"), "stem-extract.pdf",
            text_param("Pages to keep", "e.g. 1-3, 8", "", false), false, None),
        pdf_tool("pdf-reorder", "Reorder", "Put pages in a new order", "⇅", Organize,
            Some("pdf"), "stem-reordered.pdf",
            text_param("New page order", "e.g. 3, 1, 2  or  reverse", "reverse", false), false,
            Some("Pages you leave out are kept at the end in their original order")),
        pdf_tool("pdf-split-ranges", "Split by Range", "One PDF per range you list", "⎘", Organize,
            Some("pdf"), "stem_pages_A-B.pdf",
            text_param("Ranges", "e.g. 1-3, 4-6, 7-", "", false), false, None),
        pdf_tool("pdf-split-every", "Split Every N", "Cut into files of N pages each", "☰", Organize,
            Some("pdf"), "stem_pages_A-B.pdf",
            choice_param("Pages per file", &[("2", "2"), ("3", "3"), ("5", "5"), ("10", "10"), ("20", "20")], "2"),
            false, None),
        pdf_tool("pdf-extract-images", "Extract Images", "Save the pictures inside the PDF", "▣", Format,
            None, "stem_images/", None, false,
            Some("Unusual image encodings (CMYK raw, 1-bit scans) are skipped")),
    ]
}

pub struct CapabilityRegistry;

impl CapabilityRegistry {
    pub fn get_available_actions(file: &FileMetadata) -> Vec<ActionDefinition> {
        let mut actions = Vec::new();
        let mime = file.mime.as_str();
        let ext = file.extension.to_ascii_lowercase();

        match file.kind {
            FileKind::Image => {
                // 1. Format Conversions
                if mime != "image/png" {
                    actions.push(ActionDefinition {
                        id: "to-png".into(),
                        label: "PNG".into(),
                        detail: "Convert to lossless PNG image".into(),
                        symbol: "◈".into(),
                        category: ActionCategory::Format,
                        engine: "image-rs".into(),
                        input_formats: vec!["jpg".into(), "jpeg".into(), "webp".into(), "bmp".into(), "tiff".into(), "gif".into()],
                        output_format: Some("png".into()),
                        available: true,
                        limitations: None,
                        supports_batch: true,
                        supports_progress: false,
                        output_naming_rule: "stem.png".into(),
                        parameter: None,
                        is_primary: true,
                    });
                }

                if mime != "image/jpeg" {
                    actions.push(ActionDefinition {
                        id: "to-jpeg".into(),
                        label: "JPEG".into(),
                        detail: "Convert to standard JPEG image".into(),
                        symbol: "◉".into(),
                        category: ActionCategory::Format,
                        engine: "image-rs".into(),
                        input_formats: vec!["png".into(), "webp".into(), "bmp".into(), "tiff".into(), "gif".into()],
                        output_format: Some("jpg".into()),
                        available: true,
                        limitations: Some("Alpha channel flattened to background color".into()),
                        supports_batch: true,
                        supports_progress: false,
                        output_naming_rule: "stem.jpg".into(),
                        parameter: Some(ActionParameterType::Quality { min: 10, max: 100, default: 85 }),
                        is_primary: true,
                    });
                }

                if mime != "image/webp" {
                    actions.push(ActionDefinition {
                        id: "to-webp".into(),
                        label: "WebP".into(),
                        detail: "Convert to modern WebP image".into(),
                        symbol: "◇".into(),
                        category: ActionCategory::Format,
                        engine: "image-rs".into(),
                        input_formats: vec!["jpg".into(), "jpeg".into(), "png".into(), "bmp".into(), "tiff".into(), "gif".into()],
                        output_format: Some("webp".into()),
                        available: true,
                        limitations: None,
                        supports_batch: true,
                        supports_progress: false,
                        output_naming_rule: "stem.webp".into(),
                        parameter: None,
                        is_primary: true,
                    });
                }

                // Image to PDF (always available)
                actions.push(ActionDefinition {
                    id: "to-pdf".into(),
                    label: "Convert to PDF".into(),
                    detail: "Convert image into a PDF document".into(),
                    symbol: "▤".into(),
                    category: ActionCategory::Format,
                    engine: "pdf-writer".into(),
                    input_formats: vec!["jpg".into(), "jpeg".into(), "png".into(), "webp".into(), "bmp".into(), "tiff".into()],
                    output_format: Some("pdf".into()),
                    available: true,
                    limitations: None,
                    supports_batch: true,
                    supports_progress: false,
                    output_naming_rule: "stem.pdf".into(),
                    parameter: None,
                    is_primary: true,
                });

                if mime != "image/bmp" {
                    actions.push(ActionDefinition {
                        id: "to-bmp".into(),
                        label: "BMP".into(),
                        detail: "Convert to uncompressed Windows BMP".into(),
                        symbol: "▨".into(),
                        category: ActionCategory::Format,
                        engine: "image-rs".into(),
                        input_formats: vec!["jpg".into(), "jpeg".into(), "png".into(), "webp".into(), "tiff".into(), "gif".into()],
                        output_format: Some("bmp".into()),
                        available: true,
                        limitations: None,
                        supports_batch: true,
                        supports_progress: false,
                        output_naming_rule: "stem.bmp".into(),
                        parameter: None,
                        is_primary: false,
                    });
                }

                if mime != "image/tiff" {
                    actions.push(ActionDefinition {
                        id: "to-tiff".into(),
                        label: "TIFF".into(),
                        detail: "Convert to TIFF archival image".into(),
                        symbol: "▩".into(),
                        category: ActionCategory::Format,
                        engine: "image-rs".into(),
                        input_formats: vec!["jpg".into(), "jpeg".into(), "png".into(), "webp".into(), "bmp".into(), "gif".into()],
                        output_format: Some("tiff".into()),
                        available: true,
                        limitations: None,
                        supports_batch: true,
                        supports_progress: false,
                        output_naming_rule: "stem.tiff".into(),
                        parameter: None,
                        is_primary: false,
                    });
                }

                // 2. Optimizations
                actions.push(ActionDefinition {
                    id: "compress-image".into(),
                    label: "Compress".into(),
                    detail: "Optimize quality and file size".into(),
                    symbol: "⇣".into(),
                    category: ActionCategory::Optimize,
                    engine: "image-rs".into(),
                    input_formats: vec!["jpg".into(), "jpeg".into(), "png".into(), "webp".into()],
                    output_format: None,
                    available: true,
                    limitations: None,
                    supports_batch: true,
                    supports_progress: false,
                    output_naming_rule: "stem-compressed.ext".into(),
                    parameter: Some(ActionParameterType::Quality { min: 20, max: 95, default: 75 }),
                    is_primary: true,
                });

                actions.push(ActionDefinition {
                    id: "strip-metadata".into(),
                    label: "Strip EXIF".into(),
                    detail: "Remove camera, GPS, and sensitive metadata".into(),
                    symbol: "⌧".into(),
                    category: ActionCategory::Optimize,
                    engine: "image-rs".into(),
                    input_formats: vec!["jpg".into(), "jpeg".into(), "png".into(), "webp".into(), "tiff".into()],
                    output_format: None,
                    available: true,
                    limitations: None,
                    supports_batch: true,
                    supports_progress: false,
                    output_naming_rule: "stem-clean.ext".into(),
                    parameter: None,
                    is_primary: false,
                });

                // 3. Transformations
                actions.push(ActionDefinition {
                    id: "resize-scale".into(),
                    label: "Resize".into(),
                    detail: "Scale image dimensions (50%, 75%, 150%, 200%)".into(),
                    symbol: "⤢".into(),
                    category: ActionCategory::Transform,
                    engine: "image-rs".into(),
                    input_formats: vec!["jpg".into(), "jpeg".into(), "png".into(), "webp".into(), "bmp".into(), "tiff".into()],
                    output_format: None,
                    available: true,
                    limitations: None,
                    supports_batch: true,
                    supports_progress: false,
                    output_naming_rule: "stem-resized.ext".into(),
                    parameter: Some(ActionParameterType::Scale { presets: vec![25, 50, 75, 150, 200], default: 50 }),
                    is_primary: true,
                });

                actions.push(ActionDefinition {
                    id: "rotate-90".into(),
                    label: "Rotate 90°".into(),
                    detail: "Rotate clockwise 90 degrees".into(),
                    symbol: "↻".into(),
                    category: ActionCategory::Transform,
                    engine: "image-rs".into(),
                    input_formats: vec!["jpg".into(), "jpeg".into(), "png".into(), "webp".into(), "bmp".into(), "tiff".into()],
                    output_format: None,
                    available: true,
                    limitations: None,
                    supports_batch: true,
                    supports_progress: false,
                    output_naming_rule: "stem-rotated-90.ext".into(),
                    parameter: None,
                    is_primary: false,
                });

                actions.push(ActionDefinition {
                    id: "rotate-180".into(),
                    label: "Rotate 180°".into(),
                    detail: "Rotate 180 degrees upside down".into(),
                    symbol: "↷".into(),
                    category: ActionCategory::Transform,
                    engine: "image-rs".into(),
                    input_formats: vec!["jpg".into(), "jpeg".into(), "png".into(), "webp".into(), "bmp".into(), "tiff".into()],
                    output_format: None,
                    available: true,
                    limitations: None,
                    supports_batch: true,
                    supports_progress: false,
                    output_naming_rule: "stem-rotated-180.ext".into(),
                    parameter: None,
                    is_primary: false,
                });

                actions.push(ActionDefinition {
                    id: "rotate-270".into(),
                    label: "Rotate 270°".into(),
                    detail: "Rotate 270 degrees (90° counter-clockwise)".into(),
                    symbol: "↺".into(),
                    category: ActionCategory::Transform,
                    engine: "image-rs".into(),
                    input_formats: vec!["jpg".into(), "jpeg".into(), "png".into(), "webp".into(), "bmp".into(), "tiff".into()],
                    output_format: None,
                    available: true,
                    limitations: None,
                    supports_batch: true,
                    supports_progress: false,
                    output_naming_rule: "stem-rotated-270.ext".into(),
                    parameter: None,
                    is_primary: false,
                });

                actions.push(ActionDefinition {
                    id: "flip-h".into(),
                    label: "Flip H".into(),
                    detail: "Flip image horizontally (mirror)".into(),
                    symbol: "⇄".into(),
                    category: ActionCategory::Transform,
                    engine: "image-rs".into(),
                    input_formats: vec!["jpg".into(), "jpeg".into(), "png".into(), "webp".into(), "bmp".into(), "tiff".into()],
                    output_format: None,
                    available: true,
                    limitations: None,
                    supports_batch: true,
                    supports_progress: false,
                    output_naming_rule: "stem-flipped-h.ext".into(),
                    parameter: None,
                    is_primary: false,
                });

                actions.push(ActionDefinition {
                    id: "flip-v".into(),
                    label: "Flip V".into(),
                    detail: "Flip image vertically".into(),
                    symbol: "⇅".into(),
                    category: ActionCategory::Transform,
                    engine: "image-rs".into(),
                    input_formats: vec!["jpg".into(), "jpeg".into(), "png".into(), "webp".into(), "bmp".into(), "tiff".into()],
                    output_format: None,
                    available: true,
                    limitations: None,
                    supports_batch: true,
                    supports_progress: false,
                    output_naming_rule: "stem-flipped-v.ext".into(),
                    parameter: None,
                    is_primary: false,
                });

                actions.push(ActionDefinition {
                    id: "to-grayscale".into(),
                    label: "Grayscale".into(),
                    detail: "Convert colors to black and white".into(),
                    symbol: "◐".into(),
                    category: ActionCategory::Transform,
                    engine: "image-rs".into(),
                    input_formats: vec!["jpg".into(), "jpeg".into(), "png".into(), "webp".into(), "bmp".into(), "tiff".into()],
                    output_format: None,
                    available: true,
                    limitations: None,
                    supports_batch: true,
                    supports_progress: false,
                    output_naming_rule: "stem-grayscale.ext".into(),
                    parameter: None,
                    is_primary: true,
                });

                actions.push(ActionDefinition {
                    id: "crop-square".into(),
                    label: "Square Crop".into(),
                    detail: "Center crop into a 1:1 square".into(),
                    symbol: "⎕".into(),
                    category: ActionCategory::Transform,
                    engine: "image-rs".into(),
                    input_formats: vec!["jpg".into(), "jpeg".into(), "png".into(), "webp".into(), "bmp".into(), "tiff".into()],
                    output_format: None,
                    available: true,
                    limitations: None,
                    supports_batch: true,
                    supports_progress: false,
                    output_naming_rule: "stem-cropped.ext".into(),
                    parameter: None,
                    is_primary: false,
                });
            }

            FileKind::Archive if ext == "zip" || mime == "application/zip" => {
                actions.push(ActionDefinition {
                    id: "extract-zip".into(),
                    label: "Extract".into(),
                    detail: "Safely extract archive contents to folder".into(),
                    symbol: "↗".into(),
                    category: ActionCategory::Archive,
                    engine: "zip-rs".into(),
                    input_formats: vec!["zip".into()],
                    output_format: None,
                    available: true,
                    limitations: Some("Encrypted/password-protected archives not yet supported".into()),
                    supports_batch: false,
                    supports_progress: false,
                    output_naming_rule: "stem".into(),
                    parameter: None,
                    is_primary: true,
                });

                actions.push(ActionDefinition {
                    id: "preview-zip".into(),
                    label: "Preview".into(),
                    detail: "Inspect filenames and folder hierarchy".into(),
                    symbol: "☷".into(),
                    category: ActionCategory::Archive,
                    engine: "zip-rs".into(),
                    input_formats: vec!["zip".into()],
                    output_format: None,
                    available: true,
                    limitations: Some("Max 10,000 entries".into()),
                    supports_batch: false,
                    supports_progress: false,
                    output_naming_rule: "".into(),
                    parameter: None,
                    is_primary: true,
                });
            }

            FileKind::Pdf => {
                actions.push(ActionDefinition {
                    id: "pdf-to-png".into(),
                    label: "PNG".into(),
                    detail: "Convert PDF page(s) to lossless PNG images".into(),
                    symbol: "◈".into(),
                    category: ActionCategory::Format,
                    engine: "sips".into(),
                    input_formats: vec!["pdf".into()],
                    output_format: Some("png".into()),
                    available: true,
                    limitations: None,
                    supports_batch: true,
                    supports_progress: false,
                    output_naming_rule: "stem.png".into(),
                    parameter: None,
                    is_primary: true,
                });

                actions.push(ActionDefinition {
                    id: "pdf-to-jpeg".into(),
                    label: "JPEG".into(),
                    detail: "Convert PDF page(s) to standard JPEG images".into(),
                    symbol: "◉".into(),
                    category: ActionCategory::Format,
                    engine: "sips".into(),
                    input_formats: vec!["pdf".into()],
                    output_format: Some("jpg".into()),
                    available: true,
                    limitations: None,
                    supports_batch: true,
                    supports_progress: false,
                    output_naming_rule: "stem.jpg".into(),
                    parameter: None,
                    is_primary: true,
                });

                actions.push(ActionDefinition {
                    id: "pdf-extract-text".into(),
                    label: "Extract Text".into(),
                    detail: "Extract all text layers into a .txt file".into(),
                    symbol: "≡".into(),
                    category: ActionCategory::Transform,
                    engine: "lopdf".into(),
                    input_formats: vec!["pdf".into()],
                    output_format: Some("txt".into()),
                    available: true,
                    limitations: Some("Scanned image PDFs without text layer will have no text".into()),
                    supports_batch: true,
                    supports_progress: false,
                    output_naming_rule: "stem.txt".into(),
                    parameter: None,
                    is_primary: true,
                });

                actions.push(ActionDefinition {
                    id: "pdf-split-pages".into(),
                    label: "Split Pages".into(),
                    detail: "Split multipage PDF into individual page files".into(),
                    symbol: "⎘".into(),
                    category: ActionCategory::Transform,
                    engine: "lopdf".into(),
                    input_formats: vec!["pdf".into()],
                    output_format: Some("pdf".into()),
                    available: true,
                    limitations: None,
                    supports_batch: false,
                    supports_progress: false,
                    output_naming_rule: "stem_page_N.pdf".into(),
                    parameter: None,
                    is_primary: true,
                });

                actions.push(ActionDefinition {
                    id: "pdf-info".into(),
                    label: "PDF Info".into(),
                    detail: "Inspect page count, version, and metadata".into(),
                    symbol: "ℹ".into(),
                    category: ActionCategory::Utility,
                    engine: "lopdf".into(),
                    input_formats: vec!["pdf".into()],
                    output_format: None,
                    available: true,
                    limitations: None,
                    supports_batch: false,
                    supports_progress: false,
                    output_naming_rule: "".into(),
                    parameter: None,
                    is_primary: true,
                });

                actions.extend(pdf_batch_tools());
                actions.extend(pdf_single_tools());
            }

            FileKind::Document | FileKind::Spreadsheet | FileKind::Presentation
                if libreoffice_path().is_some() =>
            {
                actions.push(ActionDefinition {
                    id: "office-to-pdf".into(),
                    label: "Convert to PDF".into(),
                    detail: "Convert this document to PDF with LibreOffice".into(),
                    symbol: "▤".into(),
                    category: ActionCategory::Format,
                    engine: "libreoffice".into(),
                    input_formats: vec!["doc".into(), "docx".into(), "odt".into(), "rtf".into(), "txt".into(),
                        "xls".into(), "xlsx".into(), "ods".into(), "csv".into(), "ppt".into(), "pptx".into(), "odp".into()],
                    output_format: Some("pdf".into()),
                    available: true,
                    limitations: Some("Requires LibreOffice; layout follows LibreOffice's rendering".into()),
                    supports_batch: true,
                    supports_progress: false,
                    output_naming_rule: "stem.pdf".into(),
                    parameter: None,
                    is_primary: true,
                });
            }

            _ => {}
        }

        // Common Utilities for every supported file
        if !actions.is_empty() {
            actions.push(ActionDefinition {
                id: "reveal-finder".into(),
                label: "Finder".into(),
                detail: "Highlight original file in Finder".into(),
                symbol: "⌕".into(),
                category: ActionCategory::Utility,
                engine: "system".into(),
                input_formats: vec!["*".into()],
                output_format: None,
                available: true,
                limitations: None,
                supports_batch: false,
                supports_progress: false,
                output_naming_rule: "".into(),
                parameter: None,
                is_primary: false,
            });

            actions.push(ActionDefinition {
                id: "copy-path".into(),
                label: "Copy Path".into(),
                detail: "Copy file path to clipboard".into(),
                symbol: "⎘".into(),
                category: ActionCategory::Utility,
                engine: "system".into(),
                input_formats: vec!["*".into()],
                output_format: None,
                available: true,
                limitations: None,
                supports_batch: false,
                supports_progress: false,
                output_naming_rule: "".into(),
                parameter: None,
                is_primary: false,
            });
        }

        // Only return actions whose implementation is genuinely available
        actions.into_iter().filter(|a| a.available).collect()
    }

    pub fn get_multi_selection_actions(files: &[FileMetadata]) -> Vec<ActionDefinition> {
        let mut actions = Vec::new();
        if files.is_empty() {
            return actions;
        }

        let all_images = files.iter().all(|f| f.kind == FileKind::Image);
        let all_pdfs = files.iter().all(|f| f.kind == FileKind::Pdf);
        let all_images_or_pdfs = files.iter().all(|f| f.kind == FileKind::Image || f.kind == FileKind::Pdf);

        if all_images_or_pdfs {
            let label = if all_pdfs {
                "Merge into one PDF"
            } else {
                "Combine into one PDF"
            };
            let detail = if all_pdfs {
                format!("Merge {} PDF documents into one single PDF", files.len())
            } else {
                format!("Combine {} files (images & PDFs) into one PDF document", files.len())
            };

            // Combine / Merge into one PDF
            actions.push(ActionDefinition {
                id: "combine-pdf".into(),
                label: label.into(),
                detail,
                symbol: "▤".into(),
                category: ActionCategory::Format,
                engine: "pdf-writer".into(),
                input_formats: vec!["jpg".into(), "jpeg".into(), "png".into(), "webp".into(), "bmp".into(), "tiff".into(), "pdf".into()],
                output_format: Some("pdf".into()),
                available: true,
                limitations: None,
                supports_batch: true,
                supports_progress: false,
                output_naming_rule: "Combined.pdf".into(),
                parameter: None,
                is_primary: true,
            });

            // Batch convert to PNG
            actions.push(ActionDefinition {
                id: "batch-to-png".into(),
                label: "Batch to PNG".into(),
                detail: format!("Convert all {} images to PNG format", files.len()),
                symbol: "◈".into(),
                category: ActionCategory::Format,
                engine: "image-rs".into(),
                input_formats: vec!["*".into()],
                output_format: Some("png".into()),
                available: true,
                limitations: None,
                supports_batch: true,
                supports_progress: false,
                output_naming_rule: "stem.png".into(),
                parameter: None,
                is_primary: true,
            });

            // Batch convert to JPEG
            actions.push(ActionDefinition {
                id: "batch-to-jpeg".into(),
                label: "Batch to JPEG".into(),
                detail: format!("Convert all {} images to JPEG format", files.len()),
                symbol: "◉".into(),
                category: ActionCategory::Format,
                engine: "image-rs".into(),
                input_formats: vec!["*".into()],
                output_format: Some("jpg".into()),
                available: true,
                limitations: None,
                supports_batch: true,
                supports_progress: false,
                output_naming_rule: "stem.jpg".into(),
                parameter: Some(ActionParameterType::Quality { min: 10, max: 100, default: 85 }),
                is_primary: true,
            });

            if all_images {
                // Batch convert to WebP
                actions.push(ActionDefinition {
                    id: "batch-to-webp".into(),
                    label: "Batch to WebP".into(),
                    detail: format!("Convert all {} images to WebP format", files.len()),
                    symbol: "◇".into(),
                    category: ActionCategory::Format,
                    engine: "image-rs".into(),
                    input_formats: vec!["*".into()],
                    output_format: Some("webp".into()),
                    available: true,
                    limitations: None,
                    supports_batch: true,
                    supports_progress: false,
                    output_naming_rule: "stem.webp".into(),
                    parameter: None,
                    is_primary: true,
                });
            }
        }

        if all_pdfs {
            if files.len() == 2 {
                actions.push(pdf_tool("pdf-compare", "Compare", "List text differences between the two PDFs", "⇋",
                    ActionCategory::Utility, Some("txt"), "A_vs_B_comparison.txt", None, true,
                    Some("Compares text only, page by page")));
            }
            actions.extend(pdf_batch_tools().into_iter().map(|mut a| {
                a.is_primary = false;
                a.detail = format!("{} ({} files)", a.detail, files.len());
                a
            }));
        }

        let all_office = files.iter().all(|f| {
            matches!(f.kind, FileKind::Document | FileKind::Spreadsheet | FileKind::Presentation)
        });
        if all_office && libreoffice_path().is_some() {
            actions.push(ActionDefinition {
                id: "office-to-pdf".into(),
                label: "Convert to PDF".into(),
                detail: format!("Convert {} documents to PDF with LibreOffice", files.len()),
                symbol: "▤".into(),
                category: ActionCategory::Format,
                engine: "libreoffice".into(),
                input_formats: vec!["*".into()],
                output_format: Some("pdf".into()),
                available: true,
                limitations: Some("Requires LibreOffice".into()),
                supports_batch: true,
                supports_progress: false,
                output_naming_rule: "stem.pdf".into(),
                parameter: None,
                is_primary: true,
            });
        }

        // Common multi-file utilities
        actions.push(ActionDefinition {
            id: "reveal-finder".into(),
            label: "Finder".into(),
            detail: "Reveal first file location in Finder".into(),
            symbol: "⌕".into(),
            category: ActionCategory::Utility,
            engine: "system".into(),
            input_formats: vec!["*".into()],
            output_format: None,
            available: true,
            limitations: None,
            supports_batch: false,
            supports_progress: false,
            output_naming_rule: "".into(),
            parameter: None,
            is_primary: false,
        });

        actions.push(ActionDefinition {
            id: "copy-path".into(),
            label: "Copy Paths".into(),
            detail: "Copy all file paths to clipboard".into(),
            symbol: "⎘".into(),
            category: ActionCategory::Utility,
            engine: "system".into(),
            input_formats: vec!["*".into()],
            output_format: None,
            available: true,
            limitations: None,
            supports_batch: false,
            supports_progress: false,
            output_naming_rule: "".into(),
            parameter: None,
            is_primary: false,
        });

        actions.into_iter().filter(|a| a.available).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn create_test_metadata(kind: FileKind, mime: &str, ext: &str) -> FileMetadata {
        FileMetadata {
            path: format!("/path/to/test.{}", ext),
            name: format!("test.{}", ext),
            extension: ext.to_string(),
            kind,
            mime: mime.to_string(),
            size: 1024,
            width: Some(800),
            height: Some(600),
            format_name: Some(ext.to_uppercase()),
            has_alpha: Some(false),
            actions: vec![],
        }
    }

    #[test]
    fn test_jpeg_actions_registry() {
        let meta = create_test_metadata(FileKind::Image, "image/jpeg", "jpg");
        let actions = CapabilityRegistry::get_available_actions(&meta);

        let ids: Vec<&str> = actions.iter().map(|a| a.id.as_str()).collect();

        // Must contain genuine implemented conversions
        assert!(ids.contains(&"to-png"));
        assert!(ids.contains(&"to-webp"));
        assert!(ids.contains(&"to-pdf"));
        assert!(ids.contains(&"to-bmp"));
        assert!(ids.contains(&"to-tiff"));
        assert!(ids.contains(&"compress-image"));
        assert!(ids.contains(&"resize-scale"));
        assert!(ids.contains(&"rotate-90"));
        assert!(ids.contains(&"rotate-180"));
        assert!(ids.contains(&"rotate-270"));
        assert!(ids.contains(&"flip-h"));
        assert!(ids.contains(&"flip-v"));
        assert!(ids.contains(&"to-grayscale"));
        assert!(ids.contains(&"strip-metadata"));
        assert!(ids.contains(&"crop-square"));
        assert!(ids.contains(&"reveal-finder"));
        assert!(ids.contains(&"copy-path"));

        // Must NOT offer converting JPEG to JPEG format conversion
        assert!(!ids.contains(&"to-jpeg"));

        // Must NOT offer unsupported/unimplemented operations
        assert!(!ids.contains(&"to-heic"));
        assert!(!ids.contains(&"to-svg"));
    }

    #[test]
    fn test_png_actions_registry() {
        let meta = create_test_metadata(FileKind::Image, "image/png", "png");
        let actions = CapabilityRegistry::get_available_actions(&meta);
        let ids: Vec<&str> = actions.iter().map(|a| a.id.as_str()).collect();

        assert!(ids.contains(&"to-jpeg"));
        assert!(ids.contains(&"to-webp"));
        assert!(ids.contains(&"to-pdf"));
        assert!(!ids.contains(&"to-png")); // PNG to PNG redundant
    }

    #[test]
    fn test_zip_actions_registry() {
        let meta = create_test_metadata(FileKind::Archive, "application/zip", "zip");
        let actions = CapabilityRegistry::get_available_actions(&meta);
        let ids: Vec<&str> = actions.iter().map(|a| a.id.as_str()).collect();

        assert!(ids.contains(&"extract-zip"));
        assert!(ids.contains(&"preview-zip"));
        assert!(!ids.contains(&"to-png"));
    }

    #[test]
    fn test_unsupported_file_has_no_actions() {
        let meta = create_test_metadata(FileKind::Unknown, "application/octet-stream", "bin");
        let actions = CapabilityRegistry::get_available_actions(&meta);
        assert!(actions.is_empty());
    }

    #[test]
    fn test_pdf_actions_registry() {
        let meta = create_test_metadata(FileKind::Pdf, "application/pdf", "pdf");
        let actions = CapabilityRegistry::get_available_actions(&meta);
        let ids: Vec<&str> = actions.iter().map(|a| a.id.as_str()).collect();

        assert!(ids.contains(&"pdf-to-png"));
        assert!(ids.contains(&"pdf-to-jpeg"));
        assert!(ids.contains(&"pdf-extract-text"));
        assert!(ids.contains(&"pdf-split-pages"));
        assert!(ids.contains(&"pdf-info"));
        for id in ["pdf-compress", "pdf-repair", "pdf-rotate", "pdf-page-numbers", "pdf-watermark",
                   "pdf-crop", "pdf-protect", "pdf-unlock", "pdf-remove-pages", "pdf-extract-pages",
                   "pdf-reorder", "pdf-split-ranges", "pdf-split-every", "pdf-extract-images"] {
            assert!(ids.contains(&id), "missing {id}");
        }
        assert!(!ids.contains(&"pdf-compare"));
        assert!(ids.contains(&"reveal-finder"));
        assert!(ids.contains(&"copy-path"));
    }

    #[test]
    fn test_multi_pdf_actions_registry() {
        let pdf1 = create_test_metadata(FileKind::Pdf, "application/pdf", "pdf");
        let pdf2 = create_test_metadata(FileKind::Pdf, "application/pdf", "pdf");
        let actions = CapabilityRegistry::get_multi_selection_actions(&[pdf1, pdf2]);
        let ids: Vec<&str> = actions.iter().map(|a| a.id.as_str()).collect();

        assert!(ids.contains(&"combine-pdf"));
        let combine_action = actions.iter().find(|a| a.id == "combine-pdf").unwrap();
        assert_eq!(combine_action.label, "Merge into one PDF");
        assert!(ids.contains(&"pdf-compare"));
        assert!(ids.contains(&"pdf-compress"));
        assert!(!ids.contains(&"pdf-remove-pages"));

        let pdf3 = create_test_metadata(FileKind::Pdf, "application/pdf", "pdf");
        let p1 = create_test_metadata(FileKind::Pdf, "application/pdf", "pdf");
        let p2 = create_test_metadata(FileKind::Pdf, "application/pdf", "pdf");
        let three = CapabilityRegistry::get_multi_selection_actions(&[p1, p2, pdf3]);
        assert!(!three.iter().any(|a| a.id == "pdf-compare"));
    }
}

