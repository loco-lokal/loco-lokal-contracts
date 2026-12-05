//! PDF rendering, modification, and signing. Replaces `lib/pdfium.rb`, `lib/pdf_utils.rb`,
//! and the `HexaPDF` usage in `lib/submissions/`.

pub mod acroform;
pub mod cms;
pub mod edit;
pub mod image_page;
pub mod jpeg;
pub mod modify;
pub mod pages;
pub mod pkcs12;
pub mod signatures;
pub mod text;
pub mod text_image;
pub mod upload;

use std::path::{Path, PathBuf};

pub use pdfium_render::prelude::Pdfium;
use pdfium_render::prelude::PdfiumError;

#[derive(Debug, thiserror::Error)]
pub enum PdfError {
    #[error("unable to load libpdfium from {path}: {source}")]
    Load { path: PathBuf, source: PdfiumError },
    #[error(transparent)]
    Pdfium(#[from] PdfiumError),
    #[error("{0}")]
    Unavailable(String),
}

/// Directory holding libpdfium: `PDFIUM_LIB_DIR`, else `rust/vendor/pdfium/lib`
/// (populated by `rust/scripts/fetch-pdfium.sh`).
#[must_use]
pub fn default_library_dir() -> PathBuf {
    std::env::var_os("PDFIUM_LIB_DIR").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vendor/pdfium/lib"),
        PathBuf::from,
    )
}

pub fn load_pdfium(dir: &Path) -> Result<Pdfium, PdfError> {
    let path = Pdfium::pdfium_platform_library_name_at_path(dir);
    let bindings = Pdfium::bind_to_library(&path).map_err(|source| PdfError::Load {
        path: path.clone(),
        source,
    })?;

    Ok(Pdfium::new(bindings))
}

static SHARED: std::sync::OnceLock<Result<Pdfium, String>> = std::sync::OnceLock::new();
/// `PDFium` is not thread-safe: calls through [`with_shared`] run one at a time.
static SHARED_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Runs `f` with the process-wide `PDFium` instance (loaded from [`default_library_dir`]
/// on first use), holding a lock so that only one caller uses the library at a time.
pub fn with_shared<R>(f: impl FnOnce(&Pdfium) -> R) -> Result<R, PdfError> {
    let pdfium = SHARED
        .get_or_init(|| load_pdfium(&default_library_dir()).map_err(|e| e.to_string()))
        .as_ref()
        .map_err(|e| PdfError::Unavailable(e.clone()))?;
    let _guard = SHARED_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    Ok(f(pdfium))
}

/// Number of pages in a PDF document.
pub fn page_count(pdfium: &Pdfium, bytes: &[u8]) -> Result<usize, PdfError> {
    let document = pdfium.load_pdf_from_byte_slice(bytes, None)?;

    Ok(usize::try_from(document.pages().len()).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_sample_fixture() {
        let pdfium = load_pdfium(&default_library_dir()).expect("run rust/scripts/fetch-pdfium.sh");
        let bytes = std::fs::read(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../../spec/fixtures/sample-document.pdf"),
        )
        .unwrap();

        assert!(page_count(&pdfium, &bytes).unwrap() >= 1);
    }
}
