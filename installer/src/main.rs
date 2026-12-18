#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use flate2::read::DeflateDecoder;
use std::env;
use std::fs;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::Storage::FileSystem::{MOVEFILE_DELAY_UNTIL_REBOOT, MoveFileExW};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize, IPersistFile,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::UI::Shell::{FOLDERID_Desktop, FOLDERID_Programs, IShellLinkW, SHGetKnownFolderPath, ShellLink};
use windows::Win32::UI::WindowsAndMessaging::{
    IDYES, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_YESNO, MESSAGEBOX_STYLE,
    MessageBoxW,
};
use windows_core::{HSTRING, Interface, PCWSTR};
use winreg::RegKey;
use winreg::enums::HKEY_CURRENT_USER;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const PAYLOAD_DEFLATE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/hayabusa-browser.exe.deflate"));
const PAYLOAD_ICO: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/hayabusa.ico"));

fn msg_box(title: &str, body: &str, flags: MESSAGEBOX_STYLE) -> i32 {
    let t: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let b: Vec<u16> = body.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe { MessageBoxW(None, PCWSTR(b.as_ptr()), PCWSTR(t.as_ptr()), flags).0 }
}

fn install_dir() -> PathBuf {
    let local = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    local.join("Programs").join("HayabusaBrowser")
}

fn data_dir() -> PathBuf {
    let local = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    local.join("HayabusaBrowser")
}

fn known_folder(id: &windows_core::GUID) -> Option<PathBuf> {
    unsafe {
        let pwstr = SHGetKnownFolderPath(id, windows::Win32::UI::Shell::KNOWN_FOLDER_FLAG(0), None).ok()?;
        let s = pwstr.to_string().ok();
        CoTaskMemFree(Some(pwstr.0 as _));
        s.map(PathBuf::from)
    }
}

fn start_menu_shortcut_path() -> PathBuf {
    let dir = known_folder(&FOLDERID_Programs).unwrap_or_else(|| {
        let appdata = env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        appdata.join("Microsoft\\Windows\\Start Menu\\Programs")
    });
    dir.join("Hayabusa Browser.lnk")
}

fn desktop_shortcut_path() -> PathBuf {
    let dir = known_folder(&FOLDERID_Desktop).unwrap_or_else(|| {
        let home = env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        home.join("Desktop")
    });
    dir.join("Hayabusa Browser.lnk")
}

fn is_browser_running() -> bool {
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return false;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut found = false;
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let len = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
                if name.eq_ignore_ascii_case("hayabusa-browser.exe") {
                    found = true;
                    break;
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
        found
    }
}

fn create_shortcut(
    lnk_path: &Path,
    target_exe: &Path,
    work_dir: &Path,
    icon_path: &Path,
    desc: &str,
) -> Result<(), String> {
    if let Some(parent) = lnk_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| format!("ShellLink作成エラー: {e}"))?;
        let target_h = HSTRING::from(target_exe.as_os_str());
        let dir_h = HSTRING::from(work_dir.as_os_str());
        let desc_h = HSTRING::from(desc);
        let icon_h = HSTRING::from(icon_path.as_os_str());

        link.SetPath(&target_h).map_err(|e| e.to_string())?;
        link.SetWorkingDirectory(&dir_h).map_err(|e| e.to_string())?;
        link.SetDescription(&desc_h).map_err(|e| e.to_string())?;
        link.SetIconLocation(&icon_h, 0).map_err(|e| e.to_string())?;

        let pf: IPersistFile = link.cast().map_err(|e| e.to_string())?;
        let lnk_h = HSTRING::from(lnk_path.as_os_str());
        pf.Save(&lnk_h, true).map_err(|e| format!("ショートカット保存エラー: {e}"))?;
    }
    Ok(())
}

fn register_windows_browser(
    exe_path: &Path,
    dir: &Path,
    setup_copy: &Path,
) -> Result<(), String> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let exe_str = exe_path.to_string_lossy();
    let dir_str = dir.to_string_lossy();
    let setup_str = setup_copy.to_string_lossy();
    let icon_val = format!("\"{exe_str}\",0");
    let open_val = format!("\"{exe_str}\" \"%1\"");
    let launch_val = format!("\"{exe_str}\"");

    // ProgID: HayabusaBrowserHTML
    let prog_id = "HayabusaBrowserHTML";
    let (prog_key, _) = hkcu
        .create_subkey(format!("Software\\Classes\\{prog_id}"))
        .map_err(|e| e.to_string())?;
    prog_key
        .set_value("", &"Hayabusa Browser Document")
        .map_err(|e| e.to_string())?;
    let (prog_icon, _) = prog_key.create_subkey("DefaultIcon").map_err(|e| e.to_string())?;
    prog_icon.set_value("", &icon_val).map_err(|e| e.to_string())?;
    let (prog_cmd, _) = prog_key
        .create_subkey("shell\\open\\command")
        .map_err(|e| e.to_string())?;
    prog_cmd.set_value("", &open_val).map_err(|e| e.to_string())?;

    // StartMenuInternet\HayabusaBrowser
    let (client_key, _) = hkcu
        .create_subkey("Software\\Clients\\StartMenuInternet\\HayabusaBrowser")
        .map_err(|e| e.to_string())?;
    client_key
        .set_value("", &"Hayabusa Browser")
        .map_err(|e| e.to_string())?;
    let (client_icon, _) = client_key.create_subkey("DefaultIcon").map_err(|e| e.to_string())?;
    client_icon.set_value("", &icon_val).map_err(|e| e.to_string())?;
    let (client_cmd, _) = client_key
        .create_subkey("shell\\open\\command")
        .map_err(|e| e.to_string())?;
    client_cmd.set_value("", &launch_val).map_err(|e| e.to_string())?;

    let (caps, _) = client_key.create_subkey("Capabilities").map_err(|e| e.to_string())?;
    caps.set_value("ApplicationName", &"Hayabusa Browser")
        .map_err(|e| e.to_string())?;
    caps.set_value(
        "ApplicationDescription",
        &"Ultra-lightweight Rust + WebView2 Web Browser",
    )
    .map_err(|e| e.to_string())?;
    caps.set_value("ApplicationIcon", &icon_val)
        .map_err(|e| e.to_string())?;

    let (urls, _) = caps.create_subkey("URLAssociations").map_err(|e| e.to_string())?;
    urls.set_value("http", &prog_id).map_err(|e| e.to_string())?;
    urls.set_value("https", &prog_id).map_err(|e| e.to_string())?;

    let (files, _) = caps.create_subkey("FileAssociations").map_err(|e| e.to_string())?;
    files.set_value(".htm", &prog_id).map_err(|e| e.to_string())?;
    files.set_value(".html", &prog_id).map_err(|e| e.to_string())?;

    let (reg_apps, _) = hkcu
        .create_subkey("Software\\RegisteredApplications")
        .map_err(|e| e.to_string())?;
    reg_apps
        .set_value(
            "Hayabusa Browser",
            &"Software\\Clients\\StartMenuInternet\\HayabusaBrowser\\Capabilities",
        )
        .map_err(|e| e.to_string())?;

    // Installed Apps / Uninstall entry
    let (uninst, _) = hkcu
        .create_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\HayabusaBrowser")
        .map_err(|e| e.to_string())?;
    uninst.set_value("DisplayName", &"Hayabusa Browser").map_err(|e| e.to_string())?;
    uninst.set_value("DisplayIcon", &icon_val).map_err(|e| e.to_string())?;
    uninst.set_value("DisplayVersion", &APP_VERSION).map_err(|e| e.to_string())?;
    uninst.set_value("Publisher", &"Hayabusa Browser").map_err(|e| e.to_string())?;
    uninst.set_value("InstallLocation", &dir_str.as_ref()).map_err(|e| e.to_string())?;
    uninst.set_value("NoModify", &1u32).map_err(|e| e.to_string())?;
    uninst.set_value("NoRepair", &1u32).map_err(|e| e.to_string())?;
    uninst
        .set_value("UninstallString", &format!("\"{setup_str}\" --uninstall"))
        .map_err(|e| e.to_string())?;

    Ok(())
}

fn unregister_windows_browser() {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let _ = hkcu.delete_subkey_all("Software\\Classes\\HayabusaBrowserHTML");
    let _ = hkcu.delete_subkey_all("Software\\Clients\\StartMenuInternet\\HayabusaBrowser");
    if let Ok(reg_apps) = hkcu.open_subkey_with_flags(
        "Software\\RegisteredApplications",
        winreg::enums::KEY_SET_VALUE,
    ) {
        let _ = reg_apps.delete_value("Hayabusa Browser");
    }
    let _ = hkcu.delete_subkey_all(
        "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\HayabusaBrowser",
    );
}

fn do_install(silent: bool, is_update: bool) -> Result<PathBuf, String> {
    if is_browser_running() {
        return Err("Hayabusa Browser が起動中です。閉じてから再度実行してください。".to_string());
    }

    let dir = install_dir();
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;

    let exe_path = dir.join("hayabusa-browser.exe");
    let tmp_exe_path = dir.join("hayabusa-browser.exe.new");
    let ico_path = dir.join("hayabusa.ico");
    let setup_copy = dir.join("hayabusa-setup.exe");

    let mut decoder = DeflateDecoder::new(PAYLOAD_DEFLATE);
    let mut exe_bytes = Vec::new();
    decoder
        .read_to_end(&mut exe_bytes)
        .map_err(|e| format!("展開エラー: {e}"))?;
    fs::write(&tmp_exe_path, exe_bytes).map_err(|e| e.to_string())?;
    if exe_path.exists() {
        fs::remove_file(&exe_path)
            .map_err(|e| format!("旧バージョンの置換に失敗しました: {e}"))?;
    }
    fs::rename(&tmp_exe_path, &exe_path)
        .map_err(|e| format!("実行ファイルの配置に失敗しました: {e}"))?;

    if !PAYLOAD_ICO.is_empty() {
        fs::write(&ico_path, PAYLOAD_ICO).map_err(|e| e.to_string())?;
    }

    if let Ok(cur_exe) = env::current_exe() {
        if cur_exe != setup_copy {
            let _ = fs::copy(&cur_exe, &setup_copy);
        }
    }

    let icon_target = if ico_path.exists() { &ico_path } else { &exe_path };
    let desc = "Hayabusa Browser — Ultra-lightweight Web Browser";
    create_shortcut(&start_menu_shortcut_path(), &exe_path, &dir, icon_target, desc)?;
    create_shortcut(&desktop_shortcut_path(), &exe_path, &dir, icon_target, desc)?;
    register_windows_browser(&exe_path, &dir, &setup_copy)?;

    if !silent {
        let (done_title, done_body) = if is_update {
            (
                "Hayabusa Browser アップデート完了",
                format!(
                    "v{APP_VERSION} へのアップデートが完了しました！\n設定・ブックマーク・履歴・拡張機能・ログイン状態はすべて引き継がれています。\n\n今すぐ Hayabusa Browser を起動しますか？"
                ),
            )
        } else {
            (
                "Hayabusa Browser セットアップ完了",
                format!(
                    "v{APP_VERSION} のインストールが完了しました！\n\n今すぐ Hayabusa Browser を起動しますか？"
                ),
            )
        };
        let launch = msg_box(done_title, &done_body, MB_YESNO | MB_ICONINFORMATION);
        if launch == IDYES.0 {
            let _ = Command::new(&exe_path).spawn();
        }
    }

    Ok(exe_path)
}

fn schedule_delete_on_reboot(path: &Path) {
    let h = HSTRING::from(path.as_os_str());
    unsafe {
        let _ = MoveFileExW(&h, None, MOVEFILE_DELAY_UNTIL_REBOOT);
    }
}

fn do_uninstall(silent: bool) -> Result<(), String> {
    if is_browser_running() {
        return Err("Hayabusa Browser が起動中です。閉じてからアンインストールしてください。".to_string());
    }

    let _ = fs::remove_file(start_menu_shortcut_path());
    let _ = fs::remove_file(desktop_shortcut_path());
    unregister_windows_browser();

    let dir = install_dir();
    let user_data = data_dir();
    let _ = fs::remove_file(dir.join("hayabusa-browser.exe"));
    let _ = fs::remove_file(dir.join("hayabusa.ico"));
    let _ = fs::remove_file(dir.join("uninstall.ps1"));
    let _ = fs::remove_dir_all(&user_data);

    // Try cmd self-cleanup if allowed; fall back cleanly to MoveFileExW if cmd is blocked by policy
    let dir_s = dir.to_string_lossy();
    let data_s = user_data.to_string_lossy();
    let cmd_ok = Command::new("cmd.exe")
        .args([
            "/C",
            &format!(
                "ping 127.0.0.1 -n 2 >nul & rmdir /s /q \"{}\" & rmdir /s /q \"{}\"",
                dir_s, data_s
            ),
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .is_ok();
    if !cmd_ok {
        if let Ok(cur_exe) = env::current_exe() {
            schedule_delete_on_reboot(&cur_exe);
        }
        schedule_delete_on_reboot(&dir);
    }

    if !silent {
        msg_box(
            "Hayabusa Browser アンインストール完了",
            "立つ鳥跡を濁さず！\nHayabusa Browser 本体・ショートカット・レジストリ・キャッシュ・ユーザーデータをすべて削除しました。",
            MB_OK | MB_ICONINFORMATION,
        );
    }
    Ok(())
}

fn main() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }

    let args: Vec<String> = env::args().skip(1).collect();
    let uninstall = args
        .iter()
        .any(|a| a.eq_ignore_ascii_case("--uninstall") || a.eq_ignore_ascii_case("/uninstall"));
    let silent = args.iter().any(|a| {
        a.eq_ignore_ascii_case("--silent")
            || a.eq_ignore_ascii_case("/S")
            || a.eq_ignore_ascii_case("-s")
    });

    if uninstall {
        if !silent {
            let ans = msg_box(
                "Hayabusa Browser アンインストール",
                "Hayabusa Browser を完全にアンインストールしますか？\n（プログラム本体・ショートカット・設定・ブックマーク・キャッシュをすべて削除します）",
                MB_YESNO | MB_ICONQUESTION,
            );
            if ans != IDYES.0 {
                unsafe {
                    CoUninitialize();
                }
                return;
            }
        }
        if let Err(e) = do_uninstall(silent) {
            if !silent {
                msg_box("アンインストールエラー", &e, MB_OK | MB_ICONERROR);
            }
            unsafe {
                CoUninitialize();
            }
            std::process::exit(1);
        }
        unsafe {
            CoUninitialize();
        }
        return;
    }

    let is_update = install_dir().join("hayabusa-browser.exe").exists();

    if !silent {
        let (title, body) = if is_update {
            (
                "Hayabusa Browser アップデート",
                format!(
                    "Hayabusa Browser (v{APP_VERSION}) へアップデートしますか？\n\n・アプリ本体のみを安全に上書き更新します\n・ブックマーク／履歴／設定／拡張機能／WebView2 データ (%LOCALAPPDATA%\\HayabusaBrowser) はすべて引き継がれます"
                ),
            )
        } else {
            (
                "Hayabusa Browser セットアップ",
                format!(
                    "Hayabusa Browser (v{APP_VERSION}) をインストールしますか？\n\n・インストール先: %LOCALAPPDATA%\\Programs\\HayabusaBrowser\n・スタートメニュー＆デスクトップにショートカット作成\n・Windows 既定のブラウザ候補に登録（管理者権限不要）"
                ),
            )
        };
        let ans = msg_box(title, &body, MB_YESNO | MB_ICONQUESTION);
        if ans != IDYES.0 {
            unsafe {
                CoUninitialize();
            }
            return;
        }
    }

    if let Err(e) = do_install(silent, is_update) {
        if !silent {
            msg_box("インストールエラー", &e, MB_OK | MB_ICONERROR);
        }
        unsafe {
            CoUninitialize();
        }
        std::process::exit(1);
    }

    unsafe {
        CoUninitialize();
    }
}
