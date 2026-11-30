use std::collections::HashMap;
use std::io::Cursor;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;

use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use image::ImageFormat;
use sha1::Digest;

pub struct Covers {
    textures: HashMap<String, TextureHandle>,
    accents: HashMap<String, [u8; 3]>,
    pending: std::collections::HashSet<String>,
    replies: Receiver<CoverReply>,
    tx: Sender<CoverReply>,
    rt: Arc<tokio::runtime::Runtime>,
}

enum CoverReply {
    Ready {
        url: String,
        pixels: Vec<u8>,
        width: u32,
        height: u32,
        accent: [u8; 3],
    },
    Failed {
        url: String,
    },
}

fn file_name(url: &str) -> String {
    let mut hasher = sha1::Sha1::new();
    hasher.update(url.as_bytes());
    let digest = hasher.finalize();
    let hex: String = digest.iter().map(|byte| format!("{:02x}", byte)).collect();
    format!("{}.png", hex)
}

fn decode(png: &[u8]) -> Option<(Vec<u8>, u32, u32)> {
    let image = image::load_from_memory(png).ok()?;
    let scaled = image.thumbnail(128, 128).to_rgba8();
    let (width, height) = scaled.dimensions();
    Some((scaled.into_raw(), width, height))
}

impl Covers {
    pub fn new(rt: Arc<tokio::runtime::Runtime>) -> Self {
        let (tx, replies) = mpsc::channel();
        Self {
            textures: HashMap::new(),
            accents: HashMap::new(),
            pending: std::collections::HashSet::new(),
            replies,
            tx,
            rt,
        }
    }

    pub fn preload(&mut self, ctx: &egui::Context, url: &str) {
        if self.textures.contains_key(url) || url.is_empty() {
            return;
        }
        let name = file_name(url);
        let Some(bytes) = crate::load_cover(&name) else {
            return;
        };
        if let Some((pixels, width, height)) = decode(&bytes) {
            let accent = crate::load_accent(&name).unwrap_or_else(|| {
                crate::ui::logic::accent_from_pixels(&pixels, width as usize, height as usize)
            });
            let image =
                ColorImage::from_rgba_unmultiplied([width as usize, height as usize], &pixels);
            let texture = ctx.load_texture(url, image, TextureOptions::LINEAR);
            self.textures.insert(url.to_owned(), texture);
            self.accents.insert(url.to_owned(), accent);
        }
    }

    pub fn request(&mut self, url: &str) {
        if url.is_empty() || self.textures.contains_key(url) || self.pending.contains(url) {
            return;
        }
        self.pending.insert(url.to_owned());
        let target = url.to_owned();
        let fallback = target.clone();
        let fetch_url = url.to_owned();
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let result = async {
                let response = reqwest::get(&fetch_url).await.map_err(|e| e.to_string())?;
                let bytes = response.bytes().await.map_err(|e| e.to_string())?;
                let image = image::load_from_memory(&bytes).map_err(|e| e.to_string())?;
                let scaled = image.thumbnail(128, 128).to_rgba8();
                let (width, height) = scaled.dimensions();
                let accent =
                    crate::ui::logic::accent_from_pixels(&scaled, width as usize, height as usize);
                let mut png = Vec::new();
                image::DynamicImage::ImageRgba8(scaled.clone())
                    .write_to(&mut Cursor::new(&mut png), ImageFormat::Png)
                    .map_err(|e| e.to_string())?;
                let name = file_name(&target);
                crate::save_cover(&name, &png).map_err(|e| e.to_string())?;
                crate::save_accent(&name, &accent).map_err(|e| e.to_string())?;
                Ok::<_, String>(CoverReply::Ready {
                    url: target,
                    pixels: scaled.into_raw(),
                    width,
                    height,
                    accent,
                })
            }
            .await;
            let _ = tx.send(result.unwrap_or(CoverReply::Failed { url: fallback }));
        });
    }

    pub fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(reply) = self.replies.try_recv() {
            match reply {
                CoverReply::Ready {
                    url,
                    pixels,
                    width,
                    height,
                    accent,
                } => {
                    self.pending.remove(&url);
                    let image = ColorImage::from_rgba_unmultiplied(
                        [width as usize, height as usize],
                        &pixels,
                    );
                    let texture = ctx.load_texture(&url, image, TextureOptions::LINEAR);
                    self.accents.insert(url.clone(), accent);
                    self.textures.insert(url, texture);
                    ctx.request_repaint();
                }
                CoverReply::Failed { url } => {
                    self.pending.remove(&url);
                    let name = file_name(&url);
                    if let Some(bytes) = crate::load_cover(&name) {
                        if let Some((pixels, width, height)) = decode(&bytes) {
                            let accent = crate::load_accent(&name).unwrap_or_else(|| {
                                crate::ui::logic::accent_from_pixels(
                                    &pixels,
                                    width as usize,
                                    height as usize,
                                )
                            });
                            let image = ColorImage::from_rgba_unmultiplied(
                                [width as usize, height as usize],
                                &pixels,
                            );
                            let texture = ctx.load_texture(&url, image, TextureOptions::LINEAR);
                            self.accents.insert(url.clone(), accent);
                            self.textures.insert(url, texture);
                            ctx.request_repaint();
                        }
                    }
                }
            }
        }
    }

    pub fn texture(&self, url: &str) -> Option<&TextureHandle> {
        self.textures.get(url)
    }

    pub fn is_loading(&self, url: &str) -> bool {
        self.pending.contains(url)
    }

    pub fn accent(&self, url: &str) -> Option<[u8; 3]> {
        self.accents.get(url).copied()
    }
}
