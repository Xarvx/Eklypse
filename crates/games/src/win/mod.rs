pub mod desk;
pub mod http;
pub mod icon;
pub mod process;
pub mod stores;

/// Texto terminado en cero para las funciones de Windows.
pub fn wide(text: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    text.as_ref().encode_wide().chain([0]).collect()
}
