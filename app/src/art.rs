//! Cover art: fetched once per URL off the UI thread, decoded by Rune's image cache, kept in a
//! bounded LRU. An image the current view still shows is never evicted, however many there are:
//! a page with more covers than the bound (a 500-song mix) would otherwise evict and fetch them
//! again forever.

use crate::inbox::{Inbox, Msg};
use rune::{Image, ImageCache, Pixels};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

const MAX_IMAGES: usize = 400;

pub struct Art {
    cache: ImageCache,
    /// Each image with the view build that last showed it.
    images: RefCell<HashMap<String, (Image, u64)>>,
    /// The view build in progress, counted by `begin_view`.
    view: Cell<u64>,
    pending: RefCell<HashSet<String>>,
    failed: RefCell<HashSet<String>>,
    /// A vivid colour picked from each image, for album-colour theming and ambient light.
    colors: RefCell<HashMap<String, [f32; 3]>>,
    thumbs: RefCell<HashMap<String, Arc<Vec<u8>>>>,
    inbox: Inbox,
    http: reqwest::Client,
    rt: tokio::runtime::Handle,
}

impl Art {
    pub fn new(waker: rune::Waker, inbox: Inbox, rt: tokio::runtime::Handle) -> Self {
        Self {
            cache: ImageCache::new(waker),
            images: RefCell::default(),
            view: Cell::new(0),
            pending: RefCell::default(),
            failed: RefCell::default(),
            colors: RefCell::default(),
            thumbs: RefCell::default(),
            inbox,
            http: reqwest::Client::builder().user_agent("Prune").build().unwrap_or_default(),
            rt,
        }
    }

    /// Call at the start of every view build: images asked for during it count as shown.
    pub fn begin_view(&self) {
        self.view.set(self.view.get() + 1);
    }

    /// The image for `url` if it's here; otherwise starts fetching it and returns `None`.
    pub fn get(&self, url: &str) -> Option<Pixels> {
        if let Some((img, seen)) = self.images.borrow_mut().get_mut(url) {
            *seen = self.view.get();
            return Some(img.pixels().clone());
        }
        if self.failed.borrow().contains(url) || !self.pending.borrow_mut().insert(url.to_owned()) {
            return None;
        }
        let (http, inbox, url) = (self.http.clone(), self.inbox.clone(), url.to_owned());
        self.rt.spawn(async move {
            let bytes = async {
                let r = http.get(&url).send().await?.error_for_status()?;
                r.bytes().await
            }
            .await;
            let bytes = bytes.ok().map(|b| Arc::<[u8]>::from(&b[..]));
            let color = bytes.as_deref().and_then(vivid_color);
            let thumb = bytes
                .as_deref()
                .and_then(|b| image::load_from_memory(b).ok())
                .map(|i| Arc::new(i.thumbnail_exact(64, 64).to_rgba8().into_raw()));
            inbox.send(Msg::Art(url, bytes, color, thumb));
        });
        None
    }

    /// The colour picked from `url`'s image once it has loaded (sRGB 0..1).
    pub fn color(&self, url: &str) -> Option<[f32; 3]> {
        self.colors.borrow().get(url).copied()
    }

    /// A 64×64 RGBA thumbnail of `url`'s image, once loaded.
    pub fn thumb(&self, url: &str) -> Option<Arc<Vec<u8>>> {
        self.thumbs.borrow().get(url).cloned()
    }

    pub fn landed(
        &self,
        url: String,
        bytes: Option<Arc<[u8]>>,
        color: Option<[f32; 3]>,
        thumb: Option<Arc<Vec<u8>>>,
        scale: f32,
    ) {
        if let Some(t) = thumb {
            let mut th = self.thumbs.borrow_mut();
            if th.len() > 200 {
                th.clear();
            }
            th.insert(url.clone(), t);
        }
        self.pending.borrow_mut().remove(&url);
        let Some(bytes) = bytes else {
            self.failed.borrow_mut().insert(url);
            return;
        };
        if let Some(c) = color {
            self.colors.borrow_mut().insert(url.clone(), c);
        }
        let img = self.cache.load_scaled(bytes, 320.0, scale);
        let now = self.view.get();
        let mut images = self.images.borrow_mut();
        images.insert(url, (img, now));
        if images.len() > MAX_IMAGES {
            // Least recently shown first, down to a tenth under the bound so this doesn't run on
            // every landing; never one the current view shows.
            let mut old: Vec<(u64, String)> =
                images.iter().filter(|(_, (_, seen))| *seen < now).map(|(u, (_, seen))| (*seen, u.clone())).collect();
            old.sort_unstable();
            let excess = images.len() - MAX_IMAGES * 9 / 10;
            for (_, u) in old.into_iter().take(excess) {
                images.remove(&u);
            }
        }
    }
}

/// Picks a vivid, representative colour: a saturation-weighted average of a small thumbnail.
pub fn vivid_color(bytes: &[u8]) -> Option<[f32; 3]> {
    let img = image::load_from_memory(bytes).ok()?.thumbnail(32, 32).to_rgb8();
    let (mut r, mut g, mut b, mut w) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
    for p in img.pixels() {
        let [pr, pg, pb] = p.0.map(|v| f32::from(v) / 255.0);
        let max = pr.max(pg).max(pb);
        let min = pr.min(pg).min(pb);
        let sat = if max > 0.0 { (max - min) / max } else { 0.0 };
        // Prefer colourful, mid-bright pixels; ignore near-black and near-white.
        let weight = sat * sat * (1.0 - (max - 0.6).abs()) + 0.002;
        r += pr * weight;
        g += pg * weight;
        b += pb * weight;
        w += weight;
    }
    (w > 0.0).then(|| [r / w, g / w, b / w])
}
