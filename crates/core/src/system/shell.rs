//! Runs other programs: always hidden, always with a time limit.
use anyhow::{anyhow, bail, ensure, Context, Result};
use base64::{prelude::BASE64_STANDARD, Engine};
use std::{
    ffi::OsStr,
    io::Read,
    os::windows::{io::AsRawHandle, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};
use windows::{
    core::{Interface, BSTR, HSTRING, PCWSTR},
    Win32::{
        Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0},
        Globalization::{MultiByteToWideChar, CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS},
        System::{
            Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, IDispatch, IServiceProvider, CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED},
            Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS},
            Threading::WaitForSingleObject,
            Variant::VARIANT,
        },
        UI::{
            Shell::{IShellBrowser, IShellDispatch2, IShellFolderViewDual, IShellWindows, SID_STopLevelBrowser, ShellExecuteW, ShellWindows, SVGIO_BACKGROUND, SWC_DESKTOP, SWFO_NEEDDISPATCH},
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    },
};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn windows_dir() -> PathBuf {
    std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| r"C:\Windows".into())
}

/// Bare tool names always resolve to System32, never to a file sitting next to Vector.exe (it runs as administrator).
fn resolve(exe: &str) -> PathBuf {
    if exe.contains(['\\', '/']) {
        return exe.into();
    }
    let sys = windows_dir().join("System32");
    match exe {
        "powershell" | "powershell.exe" => sys.join(r"WindowsPowerShell\v1.0\powershell.exe"),
        _ => sys.join(exe).with_extension("exe"),
    }
}

/// Console tools print in the OEM code page (850 on Swedish Windows, for example).
fn from_oem(bytes: &[u8]) -> String {
    let mut wide = vec![0u16; bytes.len()];
    let n = unsafe { MultiByteToWideChar(CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), bytes, Some(&mut wide)) };
    String::from_utf16_lossy(&wide[..n.max(0) as usize])
}

/// Runs a program and returns what it printed. A non-zero exit code is an error carrying its message.
pub fn run(exe: &str, args: &[&str], timeout: Duration) -> Result<String> {
    let path = resolve(exe);
    let mut child = Command::new(&path)
        .args(args)
        .current_dir(windows_dir().join("System32"))
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("Can't start {}", path.display()))?;
    fn drain(pipe: Option<impl Read + Send + 'static>) -> std::thread::JoinHandle<Vec<u8>> {
        std::thread::spawn(move || {
            let mut buf = vec![];
            if let Some(mut p) = pipe {
                let _ = p.read_to_end(&mut buf);
            }
            buf
        })
    }
    let (out, err) = (drain(child.stdout.take()), drain(child.stderr.take()));
    if unsafe { WaitForSingleObject(HANDLE(child.as_raw_handle()), timeout.as_millis() as u32) } != WAIT_OBJECT_0 {
        let _ = child.kill();
        bail!("{exe} took too long");
    }
    let decode = |h: std::thread::JoinHandle<Vec<u8>>| {
        let bytes = h.join().unwrap_or_default();
        if path.ends_with("powershell.exe") { String::from_utf8_lossy(&bytes).into_owned() } else { from_oem(&bytes) }
    };
    let (out, err, code) = (decode(out), decode(err), child.wait()?.code().unwrap_or(-1));
    if code != 0 {
        let text = if err.trim().is_empty() { &out } else { &err };
        bail!("{} ({exe}, code {code})", text.trim().lines().next().unwrap_or("Unknown error"));
    }
    Ok(out)
}

/// Runs a Windows PowerShell 5.1 script (it has the Defender, NetQos, NetAdapter and restore point commands).
pub fn powershell(script: &str, timeout: Duration) -> Result<String> {
    // Errors are printed as plain text: the default stderr format of a hidden PowerShell is XML.
    let script = format!(
        "[Console]::OutputEncoding=[Text.Encoding]::UTF8;$ProgressPreference='SilentlyContinue';$ErrorActionPreference='Stop';\
         try{{{script}}}catch{{[Console]::Error.WriteLine($_.Exception.Message);exit 1}}"
    );
    let encoded = BASE64_STANDARD.encode(script.encode_utf16().flat_map(u16::to_le_bytes).collect::<Vec<_>>());
    run("powershell", &["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand", &encoded], timeout)
}

/// Quotes text for PowerShell.
pub fn quote(s: &str) -> String {
    // PowerShell also treats typographic quotes as quote characters.
    let escaped: String = s.chars().flat_map(|c| std::iter::repeat_n(c, if matches!(c, '\'' | '‘' | '’' | '‚' | '‛') { 2 } else { 1 })).collect();
    format!("'{escaped}'")
}

/// Starts a program, folder or link as the signed-in user, without Vector's administrator rights.
pub fn start_unelevated(path: impl AsRef<OsStr>) -> Result<()> {
    start_unelevated_with(path, "")
}

pub fn start_unelevated_with(path: impl AsRef<OsStr>, args: &str) -> Result<()> {
    let path = path.as_ref();
    ensure!(!path.to_string_lossy().contains('"'), "Not a valid path");
    if args.is_empty() {
        // Explorer hands the request to the running desktop, which isn't elevated.
        let mut quoted = std::ffi::OsString::from("\"");
        quoted.push(path);
        quoted.push("\"");
        let explorer = Command::new(windows_dir().join("explorer.exe")).raw_arg(quoted).spawn();
        if explorer.is_ok() {
            return Ok(());
        }
    } else if desktop_execute(path, args).is_ok() {
        return Ok(());
    }
    let dir = Path::new(path).parent().map(HSTRING::from).unwrap_or_default();
    let code = unsafe { ShellExecuteW(None, PCWSTR::null(), &HSTRING::from(path), &HSTRING::from(args), &dir, SW_SHOWNORMAL) }.0 as usize;
    ensure!(code > 32, "Windows couldn't start {}", path.to_string_lossy());
    Ok(())
}

/// Asks the desktop's own window to start the program, so it runs with the desktop's rights.
fn desktop_execute(path: &OsStr, args: &str) -> Result<()> {
    let (path, args) = (path.to_owned(), args.to_owned());
    // Its own thread, so the COM mode the caller chose doesn't matter.
    std::thread::spawn(move || unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let result = (|| {
            let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
            let mut hwnd = 0;
            let desktop = windows.FindWindowSW(&VARIANT::from(0i32), &VARIANT::default(), SWC_DESKTOP, &mut hwnd, SWFO_NEEDDISPATCH)?;
            let browser: IShellBrowser = desktop.cast::<IServiceProvider>()?.QueryService(&SID_STopLevelBrowser)?;
            let folder: IDispatch = browser.QueryActiveShellView()?.GetItemObject(SVGIO_BACKGROUND)?;
            let shell: IShellDispatch2 = folder.cast::<IShellFolderViewDual>()?.Application()?.cast()?;
            let text = |s: &OsStr| VARIANT::from(BSTR::from(s.to_string_lossy().as_ref()));
            let dir = Path::new(&path).parent().map(|d| text(d.as_os_str())).unwrap_or_default();
            shell.ShellExecute(&BSTR::from(path.to_string_lossy().as_ref()), &text(args.as_ref()), &dir, &text("open".as_ref()), &VARIANT::from(1i32))
        })();
        CoUninitialize();
        result
    })
    .join()
    .map_err(|_| anyhow!("The desktop didn't answer"))?
    .context("The desktop couldn't start it")
}

/// Is a program with this file name running?
pub fn is_running(exe_name: &str) -> bool {
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return false };
        let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snap, &mut e).is_ok();
        let mut found = false;
        while more && !found {
            found = from_wide(&e.szExeFile).eq_ignore_ascii_case(exe_name);
            more = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
        found
    }
}

/// Text from a fixed, NUL-terminated Windows buffer.
pub(crate) fn from_wide(buf: &[u16]) -> String {
    String::from_utf16_lossy(buf.split(|c| *c == 0).next().unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captures_output_and_errors() {
        let t = Duration::from_secs(20);
        assert_eq!(powershell("'håll'+(1+1)", t).unwrap().trim(), "håll2");
        assert_eq!(powershell("throw 'nope'", t).unwrap_err().to_string(), "nope (powershell, code 1)");
        assert!(run("cmd", &["/c", "exit 3"], t).unwrap_err().to_string().contains("code 3"));
        assert!(powershell("Start-Sleep 5", Duration::from_millis(300)).unwrap_err().to_string().contains("too long"));
    }

    #[test]
    fn quoting() {
        assert_eq!(quote("Tom's ’PC"), "'Tom''s ’’PC'");
    }

    #[test]
    fn finds_processes() {
        assert!(is_running(&std::env::current_exe().unwrap().file_name().unwrap().to_string_lossy()));
        assert!(!is_running("no-such-program.exe"));
    }
}
