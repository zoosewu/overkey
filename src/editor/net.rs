//! 「關於」頁與更新用到的 HTTP GET；不送出任何使用者資料。

use std::{error::Error, io::Read, time::Duration};
use ureq::{
    Agent,
    tls::{RootCerts, TlsConfig, TlsProvider},
};

pub type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

fn agent(timeout: Duration) -> Agent {
    // 用 Windows 內建的 TLS，憑證跟著系統更新。
    let tls = TlsConfig::builder().provider(TlsProvider::NativeTls).root_certs(RootCerts::PlatformVerifier).build();
    Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(timeout))
        .user_agent(concat!("overkey/", env!("CARGO_PKG_VERSION")))
        .build()
        .new_agent()
}

/// 讀取小檔案；沒有這個網址時為 None。
pub fn get(url: &str) -> Result<Option<Vec<u8>>> {
    const LIMIT: u64 = 2 * 1024 * 1024;
    match agent(Duration::from_secs(30)).get(url).call() {
        Ok(mut response) => Ok(Some(response.body_mut().with_config().limit(LIMIT).read_to_vec()?)),
        Err(ureq::Error::StatusCode(404)) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

/// 下載更新檔。`progress` 收到完成的比例，回傳 false 時取消，結果為 None。
pub fn download(url: &str, mut progress: impl FnMut(f32) -> bool) -> Result<Option<Vec<u8>>> {
    const LIMIT: u64 = 100 * 1024 * 1024;
    let mut response = agent(Duration::from_secs(600)).get(url).call()?;
    let total = response.body().content_length().unwrap_or(0);
    let mut reader = response.body_mut().with_config().limit(LIMIT).reader();
    let mut data = Vec::new();
    let mut buffer = vec![0; 64 * 1024];
    loop {
        let fraction = if total == 0 { 0.0 } else { data.len() as f32 / total as f32 };
        if !progress(fraction.min(1.0)) {
            return Ok(None);
        }
        match reader.read(&mut buffer)? {
            0 => return Ok(Some(data)),
            read => data.extend_from_slice(&buffer[..read]),
        }
    }
}
