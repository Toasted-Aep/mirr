//! The screen entry that phones see is Mirr's, not UxPlay's.
//!
//! An iPhone hides an entry that UxPlay announced itself once UxPlay has been
//! restarted or the network was gone, and one that another program announced
//! with the same data stays. So UxPlay gets a `dnssd.dll` that announces
//! nothing and only tells Mirr what it was asked to (`quiet_dnssd.rs`), and
//! Mirr keeps that on the network for as long as it receives, also while
//! UxPlay is started again.
//!
//! UxPlay 2 has Apple's `dnssd.dll` in its own folder, where Windows looks
//! first. It still announces itself, nothing arrives here, and Mirr adds nothing.
//!
//! Music has an entry of its own (`airplay2`), with the next songs. So the
//! screen entry keeps out of the phone's music list, see `without_music`.

/// What UxPlay wanted to announce.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    name: Vec<u8>,
    kind: Vec<u8>,
    port: u16,
    txt: Vec<u8>,
}

/// Reads a line of `quiet_dnssd.rs`; None for every other line.
pub fn parse(line: &str) -> Option<Entry> {
    let mut parts = line.trim().strip_prefix("mirr-announce ")?.split(' ').map(|hex| {
        let digits: Option<Vec<u8>> = hex.chars().map(|c| c.to_digit(16).map(|d| d as u8)).collect();
        digits.filter(|d| d.len() % 2 == 0).map(|d| d.chunks(2).map(|b| b[0] << 4 | b[1]).collect::<Vec<u8>>())
    });
    let (name, kind, port) = (parts.next()??, parts.next()??, parts.next()??);
    let port = u16::from_be_bytes(port.try_into().ok()?);
    let txt = parts.next().unwrap_or(Some(Vec::new()))?;
    let plain = |s: &[u8]| !s.is_empty() && !s.contains(&0);
    (plain(&name) && plain(&kind) && port != 0).then_some(Entry { name, kind, port, txt })
}

/// The entry without its offer to play music. None for UxPlay's music entry,
/// which isn't announced at all.
pub fn without_music(mut entry: Entry) -> Option<Entry> {
    if entry.kind == b"_raop._tcp" {
        return None;
    }
    if entry.kind != b"_airplay._tcp" {
        return Some(entry);
    }
    let (mut txt, mut rest) = (Vec::new(), &entry.txt[..]);
    while let Some((&len, tail)) = rest.split_first() {
        let (record, tail) = tail.split_at_checked(len as usize)?;
        let record = no_audio_bit(record).unwrap_or_else(|| record.to_vec());
        txt.push(record.len() as u8);
        txt.extend(record);
        rest = tail;
    }
    entry.txt = txt;
    Some(entry)
}

/// "features=0x5A7FFEE6,0x0" without bit 9, which says that it plays audio.
fn no_audio_bit(record: &[u8]) -> Option<Vec<u8>> {
    let value = std::str::from_utf8(record).ok()?.strip_prefix("features=0x")?;
    let (low, high) = value.split_once(',')?;
    let low = u32::from_str_radix(low, 16).ok()? & !(1 << 9);
    Some(format!("features=0x{low:X},{high}").into_bytes())
}

#[cfg(windows)]
pub use bonjour::{announce, clear, quiet_start};

#[cfg(windows)]
mod bonjour {
    use std::ffi::{c_char, c_void, CString};
    use std::os::windows::ffi::OsStrExt;
    use std::ptr::{null, null_mut};
    use std::sync::Mutex;

    use once_cell::sync::Lazy;
    use windows::core::{s, w, PCWSTR};
    use windows::Win32::System::LibraryLoader::{
        GetProcAddress, LoadLibraryExW, SetDllDirectoryW, LOAD_LIBRARY_SEARCH_SYSTEM32,
    };

    use super::Entry;

    static QUIET: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/dnssd.dll"));

    type Register = unsafe extern "system" fn(
        *mut *mut c_void, u32, u32, *const c_char, *const c_char, *const c_char, *const c_char,
        u16, u16, *const c_void, *const c_void, *mut c_void,
    ) -> i32;
    type Deallocate = unsafe extern "system" fn(*mut c_void);

    /// Bonjour's kDNSServiceInterfaceIndexLocalOnly.
    const THIS_PC_ONLY: u32 = u32::MAX;

    /// Apple's own, from the system folder.
    static BONJOUR: Lazy<Option<(Register, Deallocate)>> = Lazy::new(|| unsafe {
        let module = LoadLibraryExW(w!("dnssd.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
        let register = GetProcAddress(module, s!("DNSServiceRegister"))?;
        let deallocate = GetProcAddress(module, s!("DNSServiceRefDeallocate"))?;
        Some((
            std::mem::transmute::<unsafe extern "system" fn() -> isize, Register>(register),
            std::mem::transmute::<unsafe extern "system" fn() -> isize, Deallocate>(deallocate),
        ))
    });

    /// What is on the network now, with Bonjour's handle for each.
    static ENTRIES: Mutex<Vec<(Entry, usize)>> = Mutex::new(Vec::new());

    /// While this lives, a program that Mirr starts finds the quiet `dnssd.dll`.
    pub struct QuietStart(());

    impl Drop for QuietStart {
        fn drop(&mut self) {
            let _ = unsafe { SetDllDirectoryW(PCWSTR::null()) };
        }
    }

    /// None when Mirr can't announce in UxPlay's place; UxPlay then does it itself.
    pub fn quiet_start() -> Option<QuietStart> {
        BONJOUR.as_ref()?;
        let dir = std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA")?).join("Mirr").join("quiet");
        let dll = dir.join("dnssd.dll");
        if std::fs::read(&dll).ok().as_deref() != Some(QUIET) {
            std::fs::create_dir_all(&dir).ok()?;
            std::fs::write(&dll, QUIET).ok()?;
        }
        let dir: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
        unsafe { SetDllDirectoryW(PCWSTR(dir.as_ptr())) }.ok()?;
        Some(QuietStart(()))
    }

    /// Puts `entry` on the network in the place of the last one of its kind.
    /// The same one again, from an UxPlay that was started again, changes nothing.
    pub fn announce(entry: Entry) {
        // Nothing for the network when Mirr is only tried out, see `lib.rs`.
        let interface = if std::env::var_os("MIRR_OFFLINE").is_some() { THIS_PC_ONLY } else { 0 };
        let Some((register, deallocate)) = *BONJOUR else { return };
        let mut entries = ENTRIES.lock().unwrap();
        if entries.iter().any(|(e, _)| *e == entry) {
            return;
        }
        entries.retain(|(e, handle)| {
            let other = e.kind != entry.kind;
            if !other {
                unsafe { deallocate(*handle as *mut c_void) };
            }
            other
        });
        let (Ok(name), Ok(kind)) = (CString::new(entry.name.clone()), CString::new(entry.kind.clone())) else { return };
        let mut handle = null_mut();
        let error = unsafe {
            register(
                &mut handle, 0, interface, name.as_ptr(), kind.as_ptr(), null(), null(),
                entry.port.to_be(), entry.txt.len() as u16, entry.txt.as_ptr().cast(), null(), null_mut(),
            )
        };
        let what = format!("{} {}", kind.to_string_lossy(), name.to_string_lossy());
        if error == 0 {
            println!("[announce] {what}");
            entries.push((entry, handle as usize));
        } else {
            eprintln!("[announce] {what}: Bonjour answered {error}");
        }
    }

    /// Mirr doesn't receive the screen any more: phones shouldn't list it.
    pub fn clear() {
        let Some((_, deallocate)) = *BONJOUR else { return };
        for (_, handle) in ENTRIES.lock().unwrap().drain(..) {
            unsafe { deallocate(handle as *mut c_void) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_what_uxplay_wanted_to_announce() {
        let line = "mirr-announce 4d69727220c3a4 5f616972706c61792e5f746370 1bbd 0870773d66616c7365 ";
        let entry = parse(line).unwrap();
        assert_eq!(entry.name, "Mirr ä".as_bytes());
        assert_eq!(entry.kind, b"_airplay._tcp");
        assert_eq!(entry.port, 7101);
        assert_eq!(entry.txt, b"\x08pw=false");
        assert_eq!(parse("mirr-announce 4d 5f61 1bbd ").unwrap().txt, b"");
    }

    #[test]
    fn keeps_out_of_the_music_list() {
        let entry = |kind: &str| Entry {
            name: b"T".to_vec(),
            kind: kind.as_bytes().to_vec(),
            port: 7100,
            txt: b"\x08pw=false\x17features=0x5A7FFEE6,0x0\x04vv=2".to_vec(),
        };
        let screen = without_music(entry("_airplay._tcp")).unwrap();
        assert_eq!(screen.txt, b"\x08pw=false\x17features=0x5A7FFCE6,0x0\x04vv=2");
        assert_eq!(without_music(entry("_raop._tcp")), None);
        assert_eq!(without_music(entry("_other._tcp")), Some(entry("_other._tcp")));
    }

    #[test]
    fn other_lines_are_not_announcements() {
        for line in [
            "Initialized server socket(s)",
            "mirr-announce ",
            "mirr-announce 4d 5f61",
            "mirr-announce 4d 5f61 0000 ",
            "mirr-announce 4d 5f61 1bbd 0",
            "mirr-announce 4d00 5f61 1bbd ",
            "mirr-announce zz 5f61 1bbd ",
        ] {
            assert_eq!(parse(line), None, "{line}");
        }
    }
}
