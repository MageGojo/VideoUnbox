use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct ApiResponse {
    pub code: i32,
    pub data: Option<VideoData>,
    #[serde(default, rename = "type")]
    pub media_type: Option<String>,
    #[serde(default)]
    pub stats: Option<VideoStats>,
    #[serde(default)]
    pub platform: Option<String>,
    #[serde(default)]
    pub video_list: Vec<VideoVariant>,
    #[serde(default)]
    pub msg: Option<String>,
    #[serde(default)]
    pub message: Option<String>,
    #[serde(default)]
    pub login_url: Option<String>,
    #[serde(default)]
    pub require_login: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct VideoData {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub audio_url: Option<String>,
    #[serde(default)]
    pub cover_url: Option<String>,
    #[serde(default)]
    pub imagelist: Vec<String>,
    #[serde(default)]
    pub video_url: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct VideoStats {
    #[serde(default)]
    pub like_count: Option<u64>,
    #[serde(default)]
    pub play_count: Option<u64>,
    #[serde(default)]
    pub author_name: Option<String>,
    #[serde(default)]
    pub share_count: Option<u64>,
    #[serde(default)]
    pub publish_time: Option<String>,
    #[serde(default)]
    pub author_avatar: Option<String>,
    #[serde(default)]
    pub collect_count: Option<u64>,
    #[serde(default)]
    pub comment_count: Option<u64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct VideoVariant {
    pub url: String,
    #[serde(default)]
    pub size: Option<String>,
    #[serde(default)]
    pub quality: Option<String>,
    #[serde(default)]
    pub resolution: Option<String>,
}

impl ApiResponse {
    pub fn message_text(&self) -> String {
        self.msg
            .clone()
            .or_else(|| self.message.clone())
            .unwrap_or_else(|| "未知响应错误".to_string())
    }

    pub fn indicates_login(&self) -> bool {
        let message = self.message_text();
        self.require_login.unwrap_or(false)
            || message.contains("登录")
            || message.to_lowercase().contains("login")
    }
}
