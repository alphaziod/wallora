//! Readers for the file formats used by Wallpaper Engine wallpapers (interoperability).
//!
//! Written from our own study of the files; see the format notes in the project documentation.

mod reader;
pub mod mdl;
pub mod paths;
pub mod pkg;
pub mod tex;

pub use mdl::Model;
pub use pkg::Package;
pub use tex::Texture;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("file truncated at byte {at} (needed {wanted} more bytes)")]
    Truncated { at: usize, wanted: usize },
    #[error("invalid string at byte {at}")]
    BadString { at: usize },
    #[error("at byte {at}: expected a `{expected}NNNN` tag, found `{found}`")]
    BadTag { at: usize, expected: String, found: String },
    #[error("unsupported {what} {value}")]
    Unsupported { what: &'static str, value: String },
    #[error("{0}")]
    Invalid(String),
    #[error("LZ4 decompression failed: {0}")]
    Lz4(#[from] lz4_flex::block::DecompressError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;
