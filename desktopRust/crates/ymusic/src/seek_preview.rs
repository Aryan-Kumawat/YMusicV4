use std::sync::{Arc, OnceLock};
use std::time::Duration;

use gpui_kit::RenderImage;
use image::{Frame, ImageReader, Limits, RgbaImage};
use reqwest::{Client, Url};
use serde_json::Value;

#[derive(Clone)]
pub struct Storyboard {
    url: String,
    level: usize,
    name: String,
    signature: String,
    width: u32,
    height: u32,
    count: u32,
    columns: u32,
    rows: u32,
    interval: u64,
}

impl Storyboard {
    fn parse(spec: &str) -> Option<Self> {
        let (url, levels) = spec.split_once('|')?;
        levels
            .split('|')
            .enumerate()
            .filter_map(|(level, fields)| {
                let fields: Vec<_> = fields.split('#').collect();
                let [width, height, count, columns, rows, interval, name, signature] = fields.as_slice() else {
                    return None;
                };
                let (width, height, count, columns, rows, interval) = (
                    width.parse().ok()?,
                    height.parse().ok()?,
                    count.parse().ok()?,
                    columns.parse().ok()?,
                    rows.parse().ok()?,
                    interval.parse().ok()?,
                );
                if !(48..=320).contains(&width)
                    || !(24..=180).contains(&height)
                    || count == 0
                    || !(1..=16).contains(&columns)
                    || !(1..=16).contains(&rows)
                    || interval == 0
                    || width * columns > 2048
                    || height * rows > 2048
                {
                    return None;
                }
                Some(Self {
                    url: url.to_owned(),
                    level,
                    name: (*name).to_owned(),
                    signature: (*signature).to_owned(),
                    width,
                    height,
                    count,
                    columns,
                    rows,
                    interval,
                })
            })
            .min_by_key(|board| board.width.abs_diff(160))
    }

    pub fn frame(&self, time_ms: i64) -> (u32, u32) {
        let index = (time_ms.max(0) as u64 / self.interval).min(u64::from(self.count - 1)) as u32;
        let per_sheet = self.columns * self.rows;
        (index / per_sheet, index % per_sheet)
    }

    pub fn tile(&self, image: &RgbaImage, index: u32) -> Option<Arc<RenderImage>> {
        let left = (index % self.columns) * self.width;
        let top = (index / self.columns) * self.height;
        if left + self.width > image.width() || top + self.height > image.height() {
            return None;
        }
        let mut tile = image::imageops::crop_imm(image, left, top, self.width, self.height).to_image();
        for pixel in tile.pixels_mut() {
            pixel.0.swap(0, 2);
        }
        Some(Arc::new(RenderImage::new(vec![Frame::new(tile)])))
    }

    pub async fn sheet(&self, index: u32) -> Option<RgbaImage> {
        let name = self.name.replace("$M", &index.to_string());
        let address =
            self.url.replace("$L", &self.level.to_string()).replace("$N", &name).replace("$M", &index.to_string());
        let mut url = Url::parse(&address).ok()?;
        if url.scheme() != "https"
            || !matches!(url.host_str(), Some("i.ytimg.com" | "i9.ytimg.com"))
            || url.port().is_some()
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return None;
        }
        url.query_pairs_mut().append_pair("sigh", &self.signature);
        let bytes = body(url, 2 * 1024 * 1024).await?;
        tokio::task::spawn_blocking(move || {
            let mut reader = ImageReader::with_format(std::io::Cursor::new(bytes), image::ImageFormat::Jpeg);
            let mut limits = Limits::default();
            limits.max_image_width = Some(2048);
            limits.max_image_height = Some(2048);
            limits.max_alloc = Some(20 * 1024 * 1024);
            reader.limits(limits);
            reader.decode().ok().map(|image| image.into_rgba8())
        })
        .await
        .ok()
        .flatten()
    }
}

async fn body(url: Url, limit: usize) -> Option<Vec<u8>> {
    static CLIENT: OnceLock<Option<Client>> = OnceLock::new();
    let client = CLIENT
        .get_or_init(|| {
            Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(8)).build().ok()
        })
        .as_ref()?;
    let mut response = client.get(url).send().await.ok()?.error_for_status().ok()?;
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        if bytes.len() + chunk.len() > limit {
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    Some(bytes)
}

pub async fn storyboard(video_id: &str) -> Option<Storyboard> {
    let mut url = Url::parse("https://www.youtube.com/watch").ok()?;
    url.query_pairs_mut().append_pair("v", video_id);
    let bytes = body(url, 4 * 1024 * 1024).await?;
    let html = std::str::from_utf8(&bytes).ok()?;
    let (_, script) = html.split_once("ytInitialPlayerResponse =")?;
    let player = serde_json::Deserializer::from_str(script.trim_start()).into_iter::<Value>().next()?.ok()?;
    if player.pointer("/videoDetails/videoId")?.as_str()? != video_id {
        return None;
    }
    Storyboard::parse(player.pointer("/storyboards/playerStoryboardSpecRenderer/spec")?.as_str()?)
}
