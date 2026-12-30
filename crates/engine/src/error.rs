use std::fmt;

/// Why a recording or an export stopped, in words a person can read.
#[derive(Clone, Debug, PartialEq)]
pub struct Error(pub String);

pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<windows::core::Error> for Error {
    fn from(e: windows::core::Error) -> Self {
        Self(format!("Windows: {} ({:#x})", e.message(), e.code().0))
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self(format!("File: {e}"))
    }
}

impl From<rusty_nvenc::Error> for Error {
    fn from(e: rusty_nvenc::Error) -> Self {
        Self(format!("NVENC: {e}"))
    }
}

/// `Err` with a message.
pub fn fail<T>(why: impl Into<String>) -> Result<T> {
    Err(Error(why.into()))
}
