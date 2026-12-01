//! Read-only FFI against the vendored libarchive headers.

use std::ffi::{c_char, c_int, c_void};

#[repr(C)]
pub struct Archive {
    _private: [u8; 0],
}

#[repr(C)]
pub struct Entry {
    _private: [u8; 0],
}

pub const OK: c_int = 0;
pub const EOF: c_int = 1;

pub type Open = unsafe extern "C" fn(*mut Archive, *mut c_void) -> c_int;
pub type Read = unsafe extern "C" fn(*mut Archive, *mut c_void, *mut *const c_void) -> isize;
pub type Skip = unsafe extern "C" fn(*mut Archive, *mut c_void, i64) -> i64;

unsafe extern "C" {
    pub fn archive_read_new() -> *mut Archive;
    pub fn archive_read_free(archive: *mut Archive) -> c_int;
    pub fn archive_read_support_format_rar(archive: *mut Archive) -> c_int;
    pub fn archive_read_support_format_rar5(archive: *mut Archive) -> c_int;
    pub fn archive_read_open2(
        archive: *mut Archive,
        data: *mut c_void,
        open: Option<Open>,
        read: Option<Read>,
        skip: Option<Skip>,
        close: Option<Open>,
    ) -> c_int;
    pub fn archive_read_next_header(archive: *mut Archive, entry: *mut *mut Entry) -> c_int;
    pub fn archive_read_data(archive: *mut Archive, destination: *mut c_void, len: usize) -> isize;
    pub fn archive_read_has_encrypted_entries(archive: *mut Archive) -> c_int;
    pub fn archive_error_string(archive: *mut Archive) -> *const c_char;
    pub fn archive_entry_pathname_utf8(entry: *mut Entry) -> *const c_char;
    pub fn archive_entry_is_encrypted(entry: *mut Entry) -> c_int;
    pub fn hearth_rar_entry_kind(entry: *mut Entry) -> c_int;
}
