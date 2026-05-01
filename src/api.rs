use anyhow::{anyhow, bail, Context, Result};
use reqwest::blocking::Client;
use std::time::Duration;

use crate::models::ApiResponse;

const API_ENDPOINT: &str = "https://v1.apizero.cn/videoparse";
const CONNECT_TIMEOUT_SECS: u64 = 8;
const REQUEST_TIMEOUT_SECS: u64 = 20;

#[derive(Clone)]
pub struct VideoParseClient {
    client: Client,
}

impl Default for VideoParseClient {
    fn default() -> Self {
        Self {
            client: Client::builder()
                .user_agent("VideoUnbox/0.1.0")
                .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
                .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
                .build()
                .expect("reqwest client should build"),
        }
    }
}

impl VideoParseClient {
    pub fn parse_video(&self, url: &str, key: Option<&str>) -> Result<ApiResponse> {
        let mut query: Vec<(&str, &str)> = vec![("url", url)];
        if let Some(key) = key.filter(|v| !v.trim().is_empty()) {
            query.push(("key", key));
        }

        let response = self
            .client
            .get(API_ENDPOINT)
            .query(&query)
            .send()
            .context("请求视频解析接口失败")?;

        let status = response.status();
        let text = response.text().context("读取响应内容失败")?;

        if !status.is_success() {
            bail!("接口请求失败: HTTP {} - {}", status.as_u16(), text);
        }

        let payload: ApiResponse = serde_json::from_str(&text)
            .with_context(|| format!("解析 JSON 失败，原始响应: {text}"))?;

        if payload.code != 200 {
            return Err(anyhow!(payload.message_text()));
        }

        if payload.data.is_none() {
            return Err(anyhow!("接口未返回 data 字段"));
        }

        Ok(payload)
    }
}
