//! The settings window may start one take or show its local destination.
//! No executable, command line, or arbitrary path comes from the webview.
use std::{
    fs,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    process::Command,
    sync::Mutex,
};
use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;

const FOLDER: &str = "folder";
static ACCESS: Mutex<()> = Mutex::new(());

fn check_item(path: &Path, dir: bool) -> Result<(), &'static str> {
    let m = fs::symlink_metadata(path).map_err(|_| FOLDER)?;
    if m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 || m.is_dir() != dir {
        return Err(FOLDER);
    }
    Ok(())
}
fn child(root: &Path, name: &str) -> Result<PathBuf, &'static str> {
    let stem = name
        .split('.')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    if name.is_empty()
        || name.trim() != name
        || name.ends_with('.')
        || name.encode_utf16().count() > 60
        || name
            .chars()
            .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
        || matches!(stem.as_str(), "nul" | "prn" | "aux" | "con")
        || ((stem.starts_with("com") || stem.starts_with("lpt"))
            && stem.len() == 4
            && stem.as_bytes()[3].is_ascii_digit())
    {
        return Err(FOLDER);
    }
    let path = root.join(name);
    if !path.try_exists().map_err(|_| FOLDER)? {
        fs::create_dir(&path).map_err(|_| FOLDER)?;
    }
    check_item(&path, true)?;
    Ok(path)
}

fn folder_in(app: &Path) -> Result<PathBuf, &'static str> {
    let root = child(&child(app, "data")?, "Skydive")?;
    let file = root.join("resources.json");
    let path = if file.try_exists().map_err(|_| FOLDER)? {
        file
    } else {
        app.join("resources-default.json")
    };
    check_item(&path, false)?;
    if fs::metadata(&path).map_err(|_| FOLDER)?.len() > 65536 {
        return Err(FOLDER);
    }
    let text = fs::read_to_string(path).map_err(|_| FOLDER)?;
    let v: serde_json::Value =
        serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|_| FOLDER)?;
    if v["version"] != 1 {
        return Err(FOLDER);
    }
    let card = &v["resources"]["fl-studio"];
    let resource = child(&root, card["folder"].as_str().ok_or(FOLDER)?)?;
    child(&resource, card["takes"].as_str().ok_or(FOLDER)?)
}
#[tauri::command]
pub(crate) fn take_folder() -> Result<String, String> {
    let _guard = ACCESS.lock().map_err(|_| FOLDER)?;
    let data = crate::portable::data_dir().ok_or(FOLDER)?;
    folder_in(data.parent().ok_or(FOLDER)?)
        .map(|p| p.to_string_lossy().into_owned())
        .map_err(str::to_owned)
}
#[tauri::command]
pub(crate) fn take_reveal() -> Result<(), String> {
    let folder = take_folder()?;
    let explorer =
        PathBuf::from(std::env::var_os("SystemRoot").ok_or(FOLDER)?).join("explorer.exe");
    Command::new(explorer)
        .arg(folder)
        .spawn()
        .map(|_| ())
        .map_err(|_| FOLDER.to_string())
}
#[tauri::command]
pub(crate) fn take_start(state: tauri::State<'_, crate::state::AppState>) -> Result<(), String> {
    if crate::voice_actions::occupied(&state) {
        return Err("busy".into());
    }
    take_folder()?;
    crate::takes::open()
}

// Only enumerate the recorder's exact filename grammar. The UI cannot supply paths.
fn take_name(name: &str) -> bool {
    let Some(stem) = name
        .strip_prefix("Take-")
        .and_then(|s| s.strip_suffix(".wav"))
    else {
        return false;
    };
    let fields = stem.split('-').collect::<Vec<_>>();
    fields.len() == 4
        && fields
            .iter()
            .zip([8, 6, 3, 6])
            .all(|(field, n)| field.len() == n)
        && fields[..3]
            .iter()
            .all(|v| v.bytes().all(|b| b.is_ascii_digit()))
        && fields[3].bytes().all(|b| b.is_ascii_hexdigit())
}

#[derive(serde::Serialize)]
pub(crate) struct TakeInfo {
    name: String,
    bytes: u64,
    modified: u64,
}

fn take_info(dir: &Path, name: &str) -> Result<TakeInfo, &'static str> {
    if !take_name(name) {
        return Err(FOLDER);
    }
    let path = dir.join(name);
    check_item(&path, false)?;
    let meta = fs::symlink_metadata(&path).map_err(|_| FOLDER)?;
    Ok(TakeInfo {
        name: name.into(),
        bytes: meta.len(),
        modified: meta.last_write_time() / 10000,
    })
}

fn portable_folder() -> Result<PathBuf, &'static str> {
    let data = crate::portable::data_dir().ok_or(FOLDER)?;
    folder_in(data.parent().ok_or(FOLDER)?)
}

#[tauri::command]
pub(crate) fn take_list() -> Result<Vec<TakeInfo>, &'static str> {
    let _guard = ACCESS.lock().map_err(|_| FOLDER)?;
    let dir = portable_folder()?;
    let mut takes = vec![];
    for item in fs::read_dir(&dir).map_err(|_| FOLDER)? {
        let item = item.map_err(|_| FOLDER)?;
        if let Some(name) = item.file_name().to_str() {
            if take_name(name) {
                takes.push(take_info(&dir, name)?);
            }
        }
    }
    takes.sort_by_key(|t| std::cmp::Reverse(t.modified));
    Ok(takes)
}

fn delete_checked(dir: &Path, name: &str, bytes: u64, modified: u64) -> Result<(), &'static str> {
    let info = take_info(dir, name)?;
    if info.bytes != bytes || info.modified != modified {
        return Err(FOLDER);
    }
    fs::remove_file(dir.join(name)).map_err(|_| FOLDER)
}

#[tauri::command]
pub(crate) fn take_delete(name: String, bytes: u64, modified: u64) -> Result<(), &'static str> {
    let _guard = ACCESS.lock().map_err(|_| FOLDER)?;
    delete_checked(&portable_folder()?, &name, bytes, modified)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn delete_only_an_unchanged_user_selected_take() {
        let tmp = tempfile::tempdir().unwrap();
        let name = "Take-20261220-163000-102-abcdef.wav";
        for invalid in [
            "..",
            "../Take-20261220-163000-102-abcdef.wav",
            "song.wav",
            "Take-20261220-163000-102-abcdef.wav.part",
        ] {
            assert!(!take_name(invalid));
        }
        let path = tmp.path().join(name);
        fs::write(&path, b"fixture").unwrap();
        let info = take_info(tmp.path(), name).unwrap();
        assert!(delete_checked(tmp.path(), name, 1, info.modified).is_err());
        assert!(path.exists());
        delete_checked(tmp.path(), name, info.bytes, info.modified).unwrap();
        assert!(!path.exists());
    }
    #[test]
    fn portable_default_and_private_override_are_relative() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let sample =
            r#"{"version":1,"resources":{"fl-studio":{"folder":"FL Studio","takes":"Takes"}}}"#;
        fs::write(root.join("resources-default.json"), sample).unwrap();
        assert_eq!(
            folder_in(root).unwrap(),
            root.join("data/Skydive/FL Studio/Takes")
        );
        let config = root.join("data/Skydive/resources.json");
        fs::write(&config, sample.replace("Takes", "Мои записи")).unwrap();
        assert_eq!(
            folder_in(root).unwrap(),
            root.join("data/Skydive/FL Studio/Мои записи")
        );
        fs::write(&config, "{}").unwrap();
        assert_eq!(folder_in(root), Err(FOLDER));
        for bad in [
            "",
            "..",
            ".",
            "C:",
            r"..\folder",
            "a/b",
            " a",
            "CON",
            "aux.mp3",
            "com1",
            "file.",
            "file:stream",
        ] {
            assert_eq!(child(root, bad), Err(FOLDER));
        }
    }
}
