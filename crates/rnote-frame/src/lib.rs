//! Display list produced by the Rnote engine and consumed by a frontend.
//!
//! All geometry is in surface coordinates (logical pixels of the canvas widget).

use kurbo::{Affine, Rect};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

/// Stable identity of a texture's pixel data, so frontends upload it only once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TextureId(u64);

impl TextureId {
    pub fn next() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        Self(NEXT.fetch_add(1, Ordering::Relaxed))
    }
}

/// Immutable RGBA8 premultiplied pixel buffer.
///
/// `pixels` holds the `mip_levels` levels one after the other, the largest first.
#[derive(Clone)]
pub struct Texture {
    pub id: TextureId,
    pub width: u32,
    pub height: u32,
    pub mip_levels: u32,
    pub pixels: Arc<[u8]>,
}

impl std::fmt::Debug for Texture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Texture")
            .field("id", &self.id)
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

impl Texture {
    pub fn new(width: u32, height: u32, pixels: Arc<[u8]>) -> Self {
        debug_assert_eq!(pixels.len(), width as usize * height as usize * 4);
        Self {
            id: TextureId::next(),
            width,
            height,
            mip_levels: 1,
            pixels,
        }
    }

    /// A square texture with all its smaller levels, for [Command::Paper]. `size` must be a power of two.
    pub fn mipmapped(size: u32, mut pixels: Vec<u8>) -> Self {
        assert!(size.is_power_of_two() && pixels.len() == size as usize * size as usize * 4);
        let (mut start, mut side) = (0, size as usize);
        while side > 1 {
            let row = side * 4;
            let level = start;
            start = pixels.len();
            for i in 0..(side / 2).pow(2) {
                let first = level + (i / (side / 2) * 2) * row + (i % (side / 2)) * 8;
                for c in first..first + 4 {
                    let sum: u32 = [c, c + 4, c + row, c + row + 4]
                        .map(|j| u32::from(pixels[j]))
                        .iter()
                        .sum();
                    pixels.push(((sum + 2) / 4) as u8);
                }
            }
            side /= 2;
        }
        Self {
            id: TextureId::next(),
            width: size,
            height: size,
            mip_levels: size.ilog2() + 1,
            pixels: pixels.into(),
        }
    }

    /// The width, height and pixels of a level.
    pub fn level(&self, level: u32) -> (u32, u32, &[u8]) {
        let size = |level: u32| ((self.width >> level).max(1), (self.height >> level).max(1));
        let bytes = |level| size(level).0 as usize * size(level).1 as usize * 4;
        let start: usize = (0..level).map(bytes).sum();
        let (width, height) = size(level);
        (width, height, &self.pixels[start..start + bytes(level)])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Blend {
    #[default]
    SourceOver,
    Multiply,
    /// Inverts destination RGB (`1 - dst`) where the source alpha mask is opaque.
    Invert,
}

/// Premultiplied sRGB RGBA, components in `0.0..=1.0`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba(pub [f32; 4]);

#[derive(Debug, Clone)]
pub enum Command {
    /// Draws `texture` stretched over `rect`, then maps it with `transform`.
    Texture {
        texture: Texture,
        rect: Rect,
        transform: Affine,
        blend: Blend,
    },
    /// Lays paper over everything drawn so far, repeating the [mipmapped](Texture::mipmapped)
    /// `texture` over `rect`, as squares with sides of `tile` starting at the origin. `transform`
    /// is applied last.
    ///
    /// The channels of the texture are hollows, highlights and the hairs in dark paint. Expects
    /// opaque colors below and to be the only paper of a frame.
    Paper {
        texture: Texture,
        tile: f64,
        strength: f32,
        rect: Rect,
        transform: Affine,
    },
    Fill {
        rect: Rect,
        transform: Affine,
        color: Rgba,
    },
    /// Intersects the current clip with the axis-aligned `rect`.
    PushClip(Rect),
    PopClip,
}

#[derive(Debug, Clone, Default)]
pub struct Frame {
    pub commands: Vec<Command>,
}

impl Frame {
    pub fn push(&mut self, command: Command) {
        self.commands.push(command);
    }
}
