//! 把下載的更新檔換上。執行中的 exe 不能覆寫但可以改名，所以先把舊檔移到旁邊。

use crate::net::Result;
use std::{
    fs,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    time::Duration,
};

/// 更新會換掉的檔案；壓縮檔裡的其他東西不理會。
const FILES: [&str; 3] = ["overkey.exe", "overkey-editor.exe", "overkey-obs.lua"];

fn new_path(folder: &Path, name: &str) -> PathBuf {
    folder.join(format!("{name}.new"))
}

/// 解壓到旁邊等待換上；缺檔案就整個不算。
pub fn stage(folder: &Path, archive: Vec<u8>) -> Result<()> {
    let mut archive = zip::ZipArchive::new(Cursor::new(archive))?;
    for name in FILES {
        let mut data = Vec::new();
        archive.by_name(name)?.read_to_end(&mut data)?;
        fs::write(new_path(folder, name), data)?;
    }
    Ok(())
}

/// 更早的版本可能還在執行而刪不掉，換一個名稱。
fn old_path(folder: &Path, name: &str) -> PathBuf {
    let candidates = (0..).map(|n| folder.join(format!("{name}.old{n}")));
    candidates.into_iter().find(|p| !p.exists() || fs::remove_file(p).is_ok()).unwrap_or_default()
}

/// 全部換上，或全部維持原樣。
pub fn install(folder: &Path) -> Result<()> {
    let mut replaced = Vec::new();
    for name in FILES {
        let (path, old) = (folder.join(name), old_path(folder, name));
        let existed = path.exists();
        let mut result = if existed { fs::rename(&path, &old) } else { Ok(()) };
        if result.is_ok() {
            replaced.push((path.clone(), existed.then_some(old)));
            result = fs::rename(new_path(folder, name), &path);
        }
        if let Err(error) = result {
            for (path, old) in replaced {
                let _ = match old {
                    Some(old) => fs::rename(old, path),
                    None => fs::remove_file(path),
                };
            }
            return Err(error.into());
        }
    }
    Ok(())
}

/// 清掉上次更新留下的檔案。舊的 overlay 可能還在結束，所以在背景多試幾次。
pub fn clean_up(folder: PathBuf) {
    let leftovers: Vec<PathBuf> = fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            let file = entry.file_name();
            let suffix = FILES.iter().find_map(|name| file.to_str()?.strip_prefix(name));
            suffix.is_some_and(|s| s == ".new" || s.starts_with(".old"))
        })
        .map(|entry| entry.path())
        .collect();
    if leftovers.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        for _ in 0..40 {
            if leftovers.iter().filter(|p| fs::remove_file(p).is_err() && p.exists()).count() == 0 {
                return;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn archive(files: &[&str], content: &str) -> Vec<u8> {
        let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
        for name in files {
            writer.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
            write!(writer, "{content} {name}").unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    #[test]
    fn replaces_all_files_or_none() {
        let folder = std::env::temp_dir().join(format!("overkey-install-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        fs::create_dir_all(&folder).unwrap();
        let read = |name: &str| fs::read_to_string(folder.join(name)).unwrap();
        // 使用者沒有放 OBS 腳本。
        for name in &FILES[..2] {
            fs::write(folder.join(name), "舊").unwrap();
        }
        fs::write(folder.join("overkey.ini"), "設定").unwrap();

        assert!(stage(&folder, archive(&FILES[..1], "一")).is_err());
        assert!(stage(&folder, b"not a zip".to_vec()).is_err());
        assert!(install(&folder).is_err(), "缺檔案時不能換");
        assert_eq!((read(FILES[0]), read(FILES[1])), ("舊".into(), "舊".into()));

        for round in ["一", "二"] {
            stage(&folder, archive(&[&FILES[..], &["overkey.ini", "LICENSE"]].concat(), round)).unwrap();
            install(&folder).unwrap();
            FILES.iter().for_each(|name| assert_eq!(read(name), format!("{round} {name}")));
        }
        assert_eq!(read("overkey.ini"), "設定");

        clean_up(folder.clone());
        for _ in 0..40 {
            if fs::read_dir(&folder).unwrap().count() == 4 {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 4);
        fs::remove_dir_all(folder).unwrap();
    }
}
