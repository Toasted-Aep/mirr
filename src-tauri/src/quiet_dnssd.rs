//! Not part of the Mirr program itself: `build.rs` makes a small `dnssd.dll`
//! of this file, and Mirr has UxPlay load it in the place of Bonjour's.
//!
//! It announces nothing. What UxPlay wants to announce goes to Mirr as a line
//! on UxPlay's own output, and Mirr puts it on the network itself, as one
//! entry under one name (see `announce.rs`).
//! It uses nothing but kernel32, so it needs no C runtime.
#![no_std]
#![allow(non_snake_case)]

use core::ffi::{c_char, c_void};
use core::ptr::null_mut;

type Handle = *mut c_void;

#[link(name = "kernel32")]
extern "system" {
    fn GetProcessHeap() -> Handle;
    fn HeapAlloc(heap: Handle, flags: u32, size: usize) -> *mut u8;
    fn HeapFree(heap: Handle, flags: u32, memory: *mut u8) -> i32;
    fn GetStdHandle(which: u32) -> Handle;
    fn lstrlenA(text: *const c_char) -> i32;
    fn RtlMoveMemory(to: *mut c_void, from: *const c_void, size: usize);
    fn WriteFile(file: Handle, data: *const u8, size: u32, written: *mut u32, overlapped: *mut c_void) -> i32;
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {}
}

const NO_ERROR: i32 = 0;
const NO_MEMORY: i32 = -65539;
const BAD_PARAM: i32 = -65540;
/// More than any TXT record of UxPlay, which is about 250 bytes.
const ROOM: usize = 1300;

/// Fits into the 16 bytes that Apple's header sets aside.
#[repr(C)]
pub struct TxtRecord {
    data: *mut u8,
    len: usize,
}

unsafe fn length(text: *const c_char) -> usize {
    lstrlenA(text) as usize // 0 for a null pointer
}

#[no_mangle]
pub unsafe extern "system" fn TXTRecordCreate(txt: *mut TxtRecord, _len: u16, _buffer: *mut c_void) {
    (*txt).data = null_mut();
    (*txt).len = 0;
}

#[no_mangle]
pub unsafe extern "system" fn TXTRecordDeallocate(txt: *mut TxtRecord) {
    if !(*txt).data.is_null() {
        HeapFree(GetProcessHeap(), 0, (*txt).data);
    }
    TXTRecordCreate(txt, 0, null_mut());
}

#[no_mangle]
pub unsafe extern "system" fn TXTRecordSetValue(txt: *mut TxtRecord, key: *const c_char, size: u8, value: *const c_void) -> i32 {
    let (keys, size) = (length(key), size as usize);
    let entry = keys + 1 + size;
    if keys == 0 || entry > 255 || (*txt).len + 1 + entry > ROOM {
        return BAD_PARAM;
    }
    if (*txt).data.is_null() {
        (*txt).data = HeapAlloc(GetProcessHeap(), 0, ROOM);
        if (*txt).data.is_null() {
            return NO_MEMORY;
        }
    }
    let to = (*txt).data.add((*txt).len);
    *to = entry as u8;
    RtlMoveMemory(to.add(1).cast(), key.cast(), keys);
    *to.add(1 + keys) = b'=';
    RtlMoveMemory(to.add(2 + keys).cast(), value, size);
    (*txt).len += 1 + entry;
    NO_ERROR
}

#[no_mangle]
pub unsafe extern "system" fn TXTRecordGetLength(txt: *const TxtRecord) -> u16 {
    (*txt).len as u16
}

#[no_mangle]
pub unsafe extern "system" fn TXTRecordGetBytesPtr(txt: *const TxtRecord) -> *const c_void {
    (*txt).data.cast()
}

/// `mirr-announce <name> <type> <port> <txt>`, all but the port as hex digits.
#[no_mangle]
pub unsafe extern "system" fn DNSServiceRegister(
    service: *mut *mut c_void,
    _flags: u32,
    _interface: u32,
    name: *const c_char,
    kind: *const c_char,
    _domain: *const c_char,
    _host: *const c_char,
    port: u16,
    txt_len: u16,
    txt: *const c_void,
    _callback: *const c_void,
    _context: *mut c_void,
) -> i32 {
    let size = 64 + 2 * (length(name) + length(kind) + txt_len as usize);
    let line = HeapAlloc(GetProcessHeap(), 0, size);
    if line.is_null() {
        return NO_MEMORY;
    }
    let mut n = 0;
    let mut put = |b: u8| {
        *line.add(n) = b;
        n += 1;
    };
    let digit = |d: u8| if d < 10 { b'0' + d } else { b'a' + d - 10 };
    for i in 0..15 {
        put(*b"\nmirr-announce ".as_ptr().add(i));
    }
    for (data, len) in [
        (name.cast::<u8>(), length(name)),
        (kind.cast::<u8>(), length(kind)),
        ((&port as *const u16).cast::<u8>(), 2), // already in network order
        (txt.cast::<u8>(), txt_len as usize),
    ] {
        for i in 0..len {
            let b = *data.add(i);
            put(digit(b >> 4));
            put(digit(b & 15));
        }
        put(b' ');
    }
    put(b'\n');
    let mut written = 0;
    WriteFile(GetStdHandle(-11i32 as u32), line, n as u32, &mut written, null_mut());
    HeapFree(GetProcessHeap(), 0, line);
    *service = 1 as *mut c_void;
    NO_ERROR
}

#[no_mangle]
pub extern "system" fn DNSServiceRefDeallocate(_service: *mut c_void) {}
