//! 作者的其他專案，來自 apex-code 的 API：
//! <https://github.com/zoosewu/apex-code/blob/main/docs/API.md>

use crate::net::Result;
use serde_json::Value;
use std::{
    collections::HashSet,
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    time::Duration,
};

const LIST_URL: &str = "https://zoosewu.github.io/apex-code/api/v1/projects.json";
pub const ALL_URL: &str = "https://zoosewu.github.io/apex-code/";
/// 這個專案在 API 裡的 id，不列在清單中。
const SELF_ID: &str = "overkey";
const MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Debug, Clone, PartialEq)]
pub struct Project {
    pub name: String,
    pub tagline: String,
    pub repo: String,
    pub cover: Option<String>,
    /// 例如「Windows · macOS」。
    pub platforms: String,
}

/// 之後新增的平台不認得，略過。
fn platform_name(id: &str) -> Option<&'static str> {
    Some(match id {
        "windows" => "Windows",
        "macos" => "macOS",
        "linux" => "Linux",
        "browser" => "瀏覽器",
        "vscode" => "VS Code",
        "docker" => "Docker",
        _ => return None,
    })
}

/// 照 API 的要求，不認得的欄位與值略過，順序不變。
fn parse(json: &str) -> Result<Vec<Project>> {
    let root: Value = serde_json::from_str(json)?;
    let projects = root["projects"].as_array().ok_or("沒有 projects")?;
    let text = |v: &Value| v["zh-TW"].as_str().or(v["en"].as_str()).unwrap_or_default().to_owned();
    let parse_one = |p: &Value| {
        let platforms = p["platforms"].as_array().into_iter().flatten();
        Some(Project {
            name: p["name"].as_str()?.to_owned(),
            tagline: text(&p["tagline"]),
            repo: p["links"]["repo"].as_str().filter(|url| url.starts_with("https://"))?.to_owned(),
            cover: Some(text(&p["thumbnail"]["src"])).filter(|url| !url.is_empty()),
            platforms: platforms.filter_map(|id| platform_name(id.as_str()?)).collect::<Vec<_>>().join(" · "),
        })
    };
    Ok(projects.iter().filter(|p| p["id"].as_str() != Some(SELF_ID)).filter_map(parse_one).collect())
}

/// 上次讀到的清單與小圖；整個資料夾刪掉也只是重新下載。
#[derive(Clone)]
pub struct Cache {
    folder: PathBuf,
}

impl Cache {
    pub fn new(folder: PathBuf) -> Self {
        Self { folder }
    }

    fn list_path(&self) -> PathBuf {
        self.folder.join("projects.json")
    }

    /// 網址變了就是新圖，所以檔名取自完整網址。
    fn cover_path(&self, url: &str) -> PathBuf {
        let mut hasher = DefaultHasher::new();
        url.hash(&mut hasher);
        self.folder.join(format!("{:016x}.jpg", hasher.finish()))
    }

    /// 不管多舊都能用；沒有快取時是空的。
    pub fn projects(&self) -> Vec<Project> {
        fs::read_to_string(self.list_path()).ok().and_then(|json| parse(&json).ok()).unwrap_or_default()
    }

    pub fn cover(&self, url: &str) -> Option<image::RgbaImage> {
        Some(image::load_from_memory(&fs::read(self.cover_path(url)).ok()?).ok()?.to_rgba8())
    }

    fn is_stale(&self) -> bool {
        let modified = fs::metadata(self.list_path()).and_then(|m| m.modified()).ok();
        modified.and_then(|t| t.elapsed().ok()).is_none_or(|age| age > MAX_AGE) || self.projects().is_empty()
    }

    fn missing_covers(&self) -> Vec<String> {
        let covers = self.projects().into_iter().filter_map(|p| p.cover);
        covers.filter(|url| !self.cover_path(url).exists()).collect()
    }

    pub fn needs_update(&self) -> bool {
        self.is_stale() || !self.missing_covers().is_empty()
    }

    /// 讀不到或內容不對時保留原本的快取。
    pub fn update(&self, fetch: impl Fn(&str) -> Result<Vec<u8>>) -> Result<()> {
        if self.is_stale() {
            let json = String::from_utf8(fetch(LIST_URL)?)?;
            parse(&json)?;
            self.store(&self.list_path(), json.as_bytes())?;
        }
        for url in self.missing_covers() {
            let data = fetch(&url)?;
            image::load_from_memory(&data)?;
            self.store(&self.cover_path(&url), &data)?;
        }
        let listed: HashSet<PathBuf> =
            self.projects().into_iter().filter_map(|p| Some(self.cover_path(&p.cover?))).collect();
        for path in fs::read_dir(&self.folder)?.flatten().map(|file| file.path()) {
            if path.extension().is_some_and(|e| e == "jpg") && !listed.contains(&path) {
                let _ = fs::remove_file(path);
            }
        }
        Ok(())
    }

    /// 先寫到旁邊再換上，中途當機才不會留下半個檔案。
    fn store(&self, path: &Path, data: &[u8]) -> Result<()> {
        fs::create_dir_all(&self.folder)?;
        let new = path.with_extension("new");
        fs::write(&new, data)?;
        Ok(fs::rename(new, path)?)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::time::SystemTime;

    const JSON: &str = r#"{"future": 1, "projects": [
        {"id": "overkey", "name": "Overkey", "links": {"repo": "https://github.com/zoosewu/overkey"}},
        {"id": "zing", "name": "Zing", "platforms": ["windows", "fridge", "browser"],
         "tagline": {"zh-TW": "檔案總管", "en": "Files"}, "links": {"repo": "https://github.com/zoosewu/zing"},
         "thumbnail": {"src": {"zh-TW": "https://x/zing.jpg?v=1"}}},
        {"id": "plain", "name": "Plain", "tagline": {"en": "Only English"}, "thumbnail": null,
         "links": {"repo": "https://github.com/zoosewu/plain"}},
        {"id": "broken"}
    ]}"#;

    pub fn online(url: &str) -> Result<Vec<u8>> {
        if url == LIST_URL {
            return Ok(JSON.into());
        }
        let mut jpeg = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(32, 20, image::Rgb([90, 120, 200])).write_to(&mut jpeg, image::ImageFormat::Jpeg)?;
        Ok(jpeg.into_inner())
    }

    fn offline(_: &str) -> Result<Vec<u8>> {
        Err("離線".into())
    }

    #[test]
    fn shows_the_cache_whatever_its_age() {
        let folder = std::env::temp_dir().join(format!("overkey-projects-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        let cache = Cache::new(folder.clone());
        assert!(cache.update(offline).is_err());
        assert!(cache.projects().is_empty() && cache.needs_update(), "沒有快取又離線時不顯示");

        cache.update(online).unwrap();
        let projects = cache.projects();
        let names: Vec<_> = projects.iter().map(|p| (p.name.as_str(), p.tagline.as_str(), p.platforms.as_str())).collect();
        assert_eq!(names, [("Zing", "檔案總管", "Windows · 瀏覽器"), ("Plain", "Only English", "")]);
        assert!(cache.cover("https://x/zing.jpg?v=1").is_some() && !cache.needs_update());
        cache.update(offline).unwrap();

        let list = fs::File::options().write(true).open(cache.list_path()).unwrap();
        list.set_modified(SystemTime::now() - MAX_AGE * 30).unwrap();
        drop(list);
        assert!(cache.needs_update() && cache.update(offline).is_err());
        assert_eq!(cache.projects(), projects);
        assert!(cache.update(|_| Ok("<html>".into())).is_err());
        assert_eq!(cache.projects(), projects);

        // 圖片的網址變了才重抓，舊圖刪掉。
        let changed = |url: &str| if url == LIST_URL { Ok(JSON.replace("v=1", "v=2").into()) } else { online(url) };
        cache.update(changed).unwrap();
        assert!(cache.cover("https://x/zing.jpg?v=2").is_some() && cache.cover("https://x/zing.jpg?v=1").is_none());
        fs::remove_dir_all(folder).unwrap();
    }
}
