//! Starting UxPlay, whichever Windows build of it is installed.
//!
//! * 1.x (`uxplay.exe`) is a console program that takes its options on the
//!   command line.
//! * 2.x (`uxplay-windows.exe`) has the same receiver built into a small tray
//!   app. It takes no options: it reads them from `arguments.txt` in its own
//!   folder under the Windows profile. Mirr points it at a profile folder of
//!   its own, so the settings of someone who also uses UxPlay by itself stay
//!   as they are.
//!
//! Both are separate GPL programs that Mirr only runs.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// The tray app of UxPlay for Windows 2.
pub const APP_EXE: &str = "uxplay-windows.exe";

pub fn is_app(exe: &Path) -> bool {
    exe.file_name().is_some_and(|n| n.eq_ignore_ascii_case(APP_EXE))
}

/// Where UxPlay for Windows 2 installs itself.
pub fn find_app() -> Option<PathBuf> {
    ["ProgramW6432", "ProgramFiles", "ProgramFiles(x86)"]
        .iter()
        .filter_map(std::env::var_os)
        .map(|dir| PathBuf::from(dir).join("uxplay-windows").join(APP_EXE))
        .find(|exe| exe.is_file())
}

/// The options of UxPlay 1.x as the one line that version 2 reads.
///
/// It cuts that line at every space and knows no quotes, so nothing in it may
/// hold one: the name gets no-break spaces (they look the same on the phone),
/// the sound output gets tabs, and files go by name alone, which works because
/// the app is started in their folder. Its GStreamer has `wasapi2sink` only,
/// and it takes the picture's window from its own settings, never from `-vs`.
pub fn options_line(args: &[String], sound_output_is_there: bool) -> String {
    let mut line: Vec<String> = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-vs" => {
                args.next();
            }
            "-n" => {
                line.push(arg.clone());
                line.extend(args.next().map(|name| name.replace(' ', "\u{a0}")));
            }
            "-as" => {
                let sink = args.next().map(String::as_str).unwrap_or_default();
                let device = sink.split_once(' ').map(|(_, rest)| rest).filter(|_| sound_output_is_there);
                line.push(arg.clone());
                line.push(match device {
                    Some(device) => format!("wasapi2sink\t{}", device.replace(' ', "\t")),
                    None => "wasapi2sink".into(),
                });
            }
            "-md" | "-ca" | "-dacp" => {
                line.push(arg.clone());
                line.extend(args.next().map(|file| file.rsplit(['\\', '/']).next().unwrap_or(file).to_string()));
            }
            _ => line.push(arg.clone()),
        }
    }
    line.join(" ")
}

/// Whether Windows finds the roaming folder through the profile, as it does
/// unless somebody moved it. Only then can UxPlay 2 be given one of its own.
pub fn profile_can_move(profile: Option<OsString>, roaming: Option<OsString>) -> bool {
    match (profile, roaming) {
        (Some(profile), Some(roaming)) => {
            let lower = |s: OsString| PathBuf::from(s.to_string_lossy().to_lowercase());
            lower(roaming).starts_with(lower(profile))
        }
        _ => true,
    }
}

/// Puts the options where UxPlay 2 looks for them when `home` is its Windows profile.
pub fn write_options(home: &Path, line: &str) -> std::io::Result<()> {
    let dir = home.join("AppData").join("Roaming").join("leapbtw").join("uxplay-windows");
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join("arguments.txt"), line)
}

/// One command line out of separate arguments, by the rules that the C runtime reads it with.
pub fn command_line(exe: &OsStr, args: &[OsString]) -> String {
    let mut out = format!("\"{}\"", exe.to_string_lossy());
    for arg in args {
        let arg = arg.to_string_lossy();
        out.push(' ');
        if !arg.is_empty() && !arg.contains([' ', '\t', '\n', '"']) {
            out.push_str(&arg);
            continue;
        }
        out.push('"');
        let mut slashes = 0;
        for c in arg.chars() {
            if c == '\\' {
                slashes += 1;
                continue;
            }
            // backslashes count double only in front of a quote
            out.push_str(&"\\".repeat(if c == '"' { slashes * 2 + 1 } else { slashes }));
            slashes = 0;
            out.push(c);
        }
        out.push_str(&"\\".repeat(slashes * 2));
        out.push('"');
    }
    out
}

#[cfg(windows)]
pub use process::{bonjour_installed, plain_path, spawn, Engine};

#[cfg(windows)]
mod process {
    use std::ffi::OsString;
    use std::fs::File;
    use std::io;
    use std::mem::{size_of, size_of_val};
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::sync::Arc;

    use windows::core::{w, BOOL, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{
        SetHandleInformation, HANDLE, HANDLE_FLAG_INHERIT, HWND, LPARAM, WAIT_OBJECT_0,
    };
    use windows::Win32::Storage::FileSystem::GetShortPathNameW;
    use windows::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, TerminateJobObject,
    };
    use windows::Win32::System::Pipes::CreatePipe;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, HKEY, HKEY_LOCAL_MACHINE, KEY_READ,
    };
    use windows::Win32::System::Threading::{
        CreateProcessW, DeleteProcThreadAttributeList, GetExitCodeProcess,
        InitializeProcThreadAttributeList, ResumeThread, UpdateProcThreadAttribute,
        WaitForSingleObject, CREATE_NO_WINDOW, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT,
        EXTENDED_STARTUPINFO_PRESENT, INFINITE, LPPROC_THREAD_ATTRIBUTE_LIST,
        PROCESS_INFORMATION, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, STARTF_USESTDHANDLES,
        STARTUPINFOEXW,
    };
    use windows::Win32::UI::Shell::{Shell_NotifyIconW, NIM_DELETE, NOTIFYICONDATAW};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetClassNameW, GetWindowThreadProcessId,
    };

    /// The same folder by its short name, when its own has letters that UxPlay
    /// can't open files with, such as those of somebody's name.
    pub fn plain_path(path: &Path) -> PathBuf {
        if path.to_string_lossy().is_ascii() {
            return path.to_path_buf();
        }
        let mut short = [0u16; 1024];
        let n = unsafe { GetShortPathNameW(PCWSTR(wide(path.as_os_str()).as_ptr()), Some(&mut short)) } as usize;
        if n == 0 || n >= short.len() {
            return path.to_path_buf();
        }
        OsString::from_wide(&short[..n]).into()
    }

    /// Apple's service that UxPlay is found through on the network. Version 2
    /// offers to install it when it's missing, and won't start without it.
    pub fn bonjour_installed() -> bool {
        let mut key = HKEY::default();
        let path = w!(r"SYSTEM\CurrentControlSet\Services\Bonjour Service");
        let found = unsafe { RegOpenKeyExW(HKEY_LOCAL_MACHINE, path, None, KEY_READ, &mut key) }.is_ok();
        if found {
            let _ = unsafe { RegCloseKey(key) };
        }
        found
    }

    /// Takes away the icon by the clock that version 2 shows. Windows would
    /// keep it there after the program is ended from outside, until the mouse
    /// passes over it.
    fn remove_tray_icon(pid: u32) {
        unsafe extern "system" fn each(hwnd: HWND, pid: LPARAM) -> BOOL {
            let (mut owner, mut class) = (0u32, [0u16; 64]);
            unsafe { GetWindowThreadProcessId(hwnd, Some(&mut owner)) };
            if owner as isize == pid.0 {
                let n = unsafe { GetClassNameW(hwnd, &mut class) } as usize;
                if String::from_utf16_lossy(&class[..n]).contains("TrayIconMessageWindow") {
                    let icon = NOTIFYICONDATAW {
                        cbSize: size_of::<NOTIFYICONDATAW>() as u32,
                        hWnd: hwnd,
                        ..Default::default()
                    };
                    let _ = unsafe { Shell_NotifyIconW(NIM_DELETE, &icon) };
                }
            }
            BOOL(1)
        }
        let _ = unsafe { EnumWindows(Some(each), LPARAM(pid as isize)) };
    }

    /// UxPlay while it runs, with every helper that it started.
    pub struct Engine {
        inner: Arc<Inner>,
        id: u32,
    }

    struct Inner {
        process: OwnedHandle,
        job: OwnedHandle,
    }

    fn raw(h: &impl AsRawHandle) -> HANDLE {
        HANDLE(h.as_raw_handle())
    }

    impl Engine {
        pub fn id(&self) -> u32 {
            self.id
        }

        /// The exit code, once it has ended.
        pub fn try_wait(&self) -> io::Result<Option<i32>> {
            if unsafe { WaitForSingleObject(raw(&self.inner.process), 0) } != WAIT_OBJECT_0 {
                return Ok(None);
            }
            self.wait().map(Some)
        }

        pub fn wait(&self) -> io::Result<i32> {
            let mut code = 0u32;
            unsafe {
                WaitForSingleObject(raw(&self.inner.process), INFINITE);
                GetExitCodeProcess(raw(&self.inner.process), &mut code)?;
            }
            Ok(code as i32)
        }

        pub fn kill(&self) -> io::Result<()> {
            remove_tray_icon(self.id);
            Ok(unsafe { TerminateJobObject(raw(&self.inner.job), 1) }?)
        }
    }

    /// A pipe whose far end the engine may inherit: (its end, ours).
    fn pipe() -> io::Result<(OwnedHandle, File)> {
        let (mut read, mut write) = (HANDLE::default(), HANDLE::default());
        unsafe {
            CreatePipe(&mut read, &mut write, None, 0)?;
            let ends = (OwnedHandle::from_raw_handle(write.0), File::from_raw_handle(read.0));
            SetHandleInformation(write, HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT)?;
            Ok(ends)
        }
    }

    fn wide(s: impl Into<OsString>) -> Vec<u16> {
        s.into().encode_wide().chain([0]).collect()
    }

    /// Mirr's own environment with the changes that `cmd` asks for.
    fn environment(cmd: &Command) -> Vec<u16> {
        let same = |a: &OsString, b: &OsString| a.eq_ignore_ascii_case(b);
        let mut vars: Vec<(OsString, OsString)> = std::env::vars_os().collect();
        for (key, value) in cmd.get_envs() {
            let key = key.to_os_string();
            vars.retain(|(k, _)| !same(k, &key));
            if let Some(value) = value {
                vars.push((key, value.to_os_string()));
            }
        }
        vars.sort_by_key(|(k, _)| k.to_ascii_uppercase());
        let mut block = Vec::new();
        for (key, value) in vars {
            block.extend(key.encode_wide());
            block.push(b'=' as u16);
            block.extend(value.encode_wide().chain([0]));
        }
        block.push(0);
        block
    }

    /// Starts `cmd` hidden and returns it with its two outputs.
    ///
    /// `Command::spawn` won't do: with the log level that Mirr needs, UxPlay
    /// holds its output back until 4 KB have come together, so a turned phone
    /// or a volume change would show up late. The C runtime writes each line at
    /// once when it takes the output for a screen, and it believes what the
    /// starting program says about the handles it passes on.
    pub fn spawn(cmd: &Command) -> io::Result<(Engine, File, File)> {
        const OPEN_DEVICE_TEXT: u8 = 0x01 | 0x40 | 0x80;
        let args: Vec<OsString> = cmd.get_args().map(|a| a.to_os_string()).collect();
        let mut line = wide(OsString::from(super::command_line(cmd.get_program(), &args)));
        let program = wide(cmd.get_program());
        let dir = cmd.get_current_dir().map(|d| wide(d.as_os_str()));
        let env = environment(cmd);

        let (out, out_ours) = pipe()?;
        let (err, err_ours) = pipe()?;
        let nul = File::open("NUL")?;
        unsafe { SetHandleInformation(raw(&nul), HANDLE_FLAG_INHERIT.0, HANDLE_FLAG_INHERIT)? };
        let handles = [raw(&nul), raw(&out), raw(&err)];

        // count, a byte of flags for each, then the handles, all without gaps
        let mut table = (handles.len() as i32).to_ne_bytes().to_vec();
        table.extend([OPEN_DEVICE_TEXT; 3]);
        handles.iter().for_each(|h| table.extend((h.0 as usize).to_ne_bytes()));

        let job = unsafe { OwnedHandle::from_raw_handle(CreateJobObjectW(None, PCWSTR::null())?.0) };

        // only these three handles go over, whatever else Mirr has open
        let mut size = 0;
        let _ = unsafe { InitializeProcThreadAttributeList(None, 1, None, &mut size) };
        let mut list = vec![0usize; size.div_ceil(size_of::<usize>())];
        let list = LPPROC_THREAD_ATTRIBUTE_LIST(list.as_mut_ptr().cast());
        let mut info = STARTUPINFOEXW::default();
        info.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        info.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        info.StartupInfo.hStdInput = handles[0];
        info.StartupInfo.hStdOutput = handles[1];
        info.StartupInfo.hStdError = handles[2];
        info.StartupInfo.cbReserved2 = table.len() as u16;
        info.StartupInfo.lpReserved2 = table.as_mut_ptr();
        info.lpAttributeList = list;
        let mut started = PROCESS_INFORMATION::default();
        unsafe {
            InitializeProcThreadAttributeList(Some(list), 1, None, &mut size)?;
            let made = UpdateProcThreadAttribute(
                list,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                Some(handles.as_ptr().cast()),
                size_of_val(&handles),
                None,
                None,
            )
            .and_then(|()| {
                CreateProcessW(
                    PCWSTR(program.as_ptr()),
                    Some(PWSTR(line.as_mut_ptr())),
                    None,
                    None,
                    true,
                    CREATE_NO_WINDOW | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT,
                    Some(env.as_ptr().cast()),
                    dir.as_ref().map_or(PCWSTR::null(), |d| PCWSTR(d.as_ptr())),
                    &info.StartupInfo,
                    &mut started,
                )
            });
            DeleteProcThreadAttributeList(list);
            made?;
        }
        let (process, thread) = unsafe {
            (OwnedHandle::from_raw_handle(started.hProcess.0), OwnedHandle::from_raw_handle(started.hThread.0))
        };
        // The job for "Mirr is gone" first: it holds the one for this start.
        crate::engines::job::assign(&process);
        unsafe {
            let _ = AssignProcessToJobObject(raw(&job), raw(&process));
            ResumeThread(raw(&thread));
        }

        let inner = Arc::new(Inner { process, job });
        // Version 2 has a Bluetooth helper that would outlive it and hold the
        // outputs open, and then nobody would notice that it has ended.
        let watched = inner.clone();
        std::thread::Builder::new().name("airplay-helpers".into()).spawn(move || unsafe {
            WaitForSingleObject(raw(&watched.process), INFINITE);
            let _ = TerminateJobObject(raw(&watched.job), 1);
        })?;
        Ok((Engine { inner, id: started.dwProcessId }, out_ours, err_ours))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|a| a.to_string()).collect()
    }

    #[test]
    fn version_2_gets_options_without_spaces_inside() {
        let args = strings(&[
            "-n", "Living room PC", "-nh", "-p", "7100", "-vsync", "no",
            "-as", "wasapisink device=\"{0.0.0.00000000}.{ab-cd}\"",
            "-md", r"C:\Users\Some One\AppData\Local\Mirr\nowplaying\metadata.txt",
            "-vd", "d3d11h264dec", "-vs", "d3d11videosink",
        ]);
        let line = options_line(&args, true);
        assert_eq!(
            line.split(' ').collect::<Vec<_>>(),
            [
                "-n", "Living\u{a0}room\u{a0}PC", "-nh", "-p", "7100", "-vsync", "no",
                "-as", "wasapi2sink\tdevice=\"{0.0.0.00000000}.{ab-cd}\"",
                "-md", "metadata.txt", "-vd", "d3d11h264dec",
            ]
        );
        assert!(options_line(&args, false).contains(" -as wasapi2sink -md "), "an output that's gone means the default one");
        assert_eq!(options_line(&strings(&["-as", "wasapisink"]), true), "-as wasapi2sink");
    }

    #[test]
    fn a_moved_roaming_folder_is_noticed() {
        let some = |s: &str| Some(OsString::from(s));
        let me = r"C:\Users\Some One";
        if cfg!(windows) {
            assert!(profile_can_move(some(me), some(r"c:\users\some one\AppData\Roaming")));
        }
        assert!(!profile_can_move(some(me), some(r"\\server\profiles\one\AppData")));
        assert!(profile_can_move(some(me), None));
    }

    #[test]
    fn tells_the_two_versions_apart() {
        assert!(is_app(Path::new("/x/UxPlay-Windows.exe")));
        assert!(!is_app(Path::new("/x/uxplay.exe")));
    }

    #[test]
    fn command_line_keeps_each_argument_whole() {
        let args: Vec<OsString> = ["-n", "Living room", "", "a\"b", r"C:\my dir\", r"C:\plain\"].iter().map(OsString::from).collect();
        assert_eq!(
            command_line(OsStr::new(r"C:\Program Files\u.exe"), &args),
            r#""C:\Program Files\u.exe" -n "Living room" "" "a\"b" "C:\my dir\\" C:\plain\"#
        );
    }

    #[cfg(windows)]
    #[test]
    fn a_started_program_answers_and_ends() {
        use std::io::Read;
        let mut cmd = std::process::Command::new(r"C:\Windows\System32\cmd.exe");
        cmd.args(["/d", "/c", "echo %MIRR_TEST%&echo two 1>&2&exit 7"]).env("MIRR_TEST", "one");
        let (engine, mut out, mut err) = spawn(&cmd).unwrap();
        let (mut a, mut b) = (String::new(), String::new());
        out.read_to_string(&mut a).unwrap();
        err.read_to_string(&mut b).unwrap();
        assert_eq!((a.trim(), b.trim(), engine.wait().unwrap()), ("one", "two", 7));
    }
}
