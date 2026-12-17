// SPDX-License-Identifier: AGPL-3.0-only

//! Render static map images from [OpenFreeMap](https://openfreemap.org/) styles.
//!
//! The crate can be used as a library, without the HTTP server:
//!
//! ```no_run
//! use rustaticmap::Request;
//!
//! # async fn run() -> rustaticmap::Result<()> {
//! let png = rustaticmap::render(Request {
//!     zoom: Some(12.0),
//!     ..Request::at(52.52, 13.405)
//! })
//! .await?;
//! # let _ = png;
//! # Ok(())
//! # }
//! ```
//!
//! [`Renderer`] lets you choose how many renders may run at once; the free
//! [`render`] and [`render_image`] functions use a shared renderer that renders
//! one image at a time.
//!
//! Rendering is CPU/GPU heavy and runs on a blocking thread, so the async API
//! must be called from inside a Tokio runtime.
//!
//! On headless hosts, mln-rs picks Mesa's surfaceless EGL platform when
//! available; setting `EGL_PLATFORM=surfaceless` before the first render (and
//! optionally `XDG_CACHE_HOME` for Mesa's shader cache) helps on older Mesa
//! builds, as the HTTP server does in its `main`.

mod error;
mod renderer;
mod request;
mod style;

use std::sync::{Arc, OnceLock};

use tokio::sync::Semaphore;

pub use error::{Error, Result};
pub use image::RgbaImage;
pub use renderer::{OutputFormat, RenderOptions, encode, render_blocking};
pub use request::Request;
pub use style::{OpenFreeMapStyle, UnknownStyle};

/// Renders static map images, limiting how many renders run at once.
///
/// MapLibre renders are heavy, so the default is one at a time. Use
/// [`with_concurrency`](Self::with_concurrency) to allow more.
pub struct Renderer {
    render_slots: Arc<Semaphore>,
}

impl Renderer {
    /// Creates a renderer that renders one image at a time.
    pub fn new() -> Self {
        Self::with_concurrency(1)
    }

    /// Creates a renderer that allows up to `max_concurrent` simultaneous renders.
    ///
    /// Values below 1 are treated as 1.
    pub fn with_concurrency(max_concurrent: usize) -> Self {
        Self {
            render_slots: Arc::new(Semaphore::new(max_concurrent.max(1))),
        }
    }

    /// Renders one image and encodes it in the request's format.
    pub async fn render(&self, request: Request) -> Result<Vec<u8>> {
        let (options, format) = request.prepare()?;
        self.run(move || {
            let image = render_blocking(&options)?;
            encode(image, format)
        })
        .await
    }

    /// Renders one image without encoding it.
    pub async fn render_image(&self, request: Request) -> Result<RgbaImage> {
        let (options, _) = request.prepare()?;
        self.run(move || render_blocking(&options)).await
    }

    /// Runs `task` on a blocking thread while holding one render slot.
    async fn run<T, F>(&self, task: F) -> Result<T>
    where
        T: Send + 'static,
        F: FnOnce() -> Result<T> + Send + 'static,
    {
        let permit = self
            .render_slots
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| Error::Internal("render semaphore is closed".to_owned()))?;
        // The permit moves into the blocking task so it is held for the whole
        // render, even if the caller stops waiting.
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            task()
        })
        .await
        .map_err(|error| Error::Internal(format!("render worker failed: {error}")))?
    }
}

impl Default for Renderer {
    fn default() -> Self {
        Self::new()
    }
}

/// Renders one image with a shared renderer that draws one image at a time.
pub async fn render(request: Request) -> Result<Vec<u8>> {
    global().render(request).await
}

/// Renders one image without encoding it, using a shared renderer.
pub async fn render_image(request: Request) -> Result<RgbaImage> {
    global().render_image(request).await
}

fn global() -> &'static Renderer {
    static GLOBAL: OnceLock<Renderer> = OnceLock::new();
    GLOBAL.get_or_init(Renderer::new)
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn zero_concurrency_still_renders_one_at_a_time() {
        let renderer = Renderer::with_concurrency(0);
        assert_eq!(renderer.render_slots.available_permits(), 1);
    }

    #[test]
    fn concurrency_sets_the_number_of_permitted_renders() {
        let renderer = Renderer::with_concurrency(4);
        assert_eq!(renderer.render_slots.available_permits(), 4);
    }
}
