//! Tiny CPU rasterizer for egui's tessellated meshes.
//!
//! egui hands the backend anti-aliased triangles (edge feathering is baked
//! into the vertex colours/alpha) textured only with the font atlas. Drawing
//! them on the CPU into a `softbuffer` frame removes the OpenGL/Vulkan driver
//! completely — no GPU driver heap, no shader cache, a fraction of the memory —
//! while producing the same pixels at this window size.

use egui::epaint::image::ImageData;
use egui::epaint::textures::TexturesDelta;
use egui::epaint::{ClippedPrimitive, Primitive, Vertex};
use egui::TextureId;

/// Premultiplied sRGBA packed as `R | G<<8 | B<<16 | A<<24`.
#[inline]
fn pack_premul(c: egui::Color32) -> u32 {
    c.r() as u32 | (c.g() as u32) << 8 | (c.b() as u32) << 16 | (c.a() as u32) << 24
}

pub struct SoftRenderer {
    atlas: Vec<u32>,
    atlas_w: usize,
    atlas_h: usize,
}

impl SoftRenderer {
    pub fn new() -> Self {
        Self {
            atlas: Vec::new(),
            atlas_w: 0,
            atlas_h: 0,
        }
    }

    /// Apply egui texture updates. Only the managed font atlas (id 0) exists
    /// in this app; every mesh samples it (solid shapes sample its white
    /// texel).
    pub fn apply_textures(&mut self, delta: &TexturesDelta) {
        for (id, image_delta) in &delta.set {
            if *id != TextureId::Managed(0) {
                continue;
            }
            let [w, h] = image_delta.image.size();
            let pixels: Vec<u32> = match &image_delta.image {
                ImageData::Font(font) => font.srgba_pixels(None).map(pack_premul).collect(),
                ImageData::Color(image) => image.pixels.iter().copied().map(pack_premul).collect(),
            };
            if let Some([x, y]) = image_delta.pos {
                // Partial glyph-atlas patch.
                if x + w > self.atlas_w || y + h > self.atlas_h {
                    continue;
                }
                for row in 0..h {
                    let dst = (y + row) * self.atlas_w + x;
                    self.atlas[dst..dst + w].copy_from_slice(&pixels[row * w..(row + 1) * w]);
                }
            } else if pixels.len() == w * h {
                self.atlas_w = w;
                self.atlas_h = h;
                self.atlas = pixels;
            }
        }
    }

    /// Draw one frame: clear to `bg_rgb` then rasterize every clipped mesh.
    /// `buffer` is the softbuffer `0x00RRGGBB` pixel buffer.
    pub fn render(
        &self,
        buffer: &mut [u32],
        width: usize,
        height: usize,
        primitives: &[ClippedPrimitive],
        pixels_per_point: f32,
        bg_rgb: [u8; 3],
    ) {
        let clear = (bg_rgb[0] as u32) << 16 | (bg_rgb[1] as u32) << 8 | bg_rgb[2] as u32;
        buffer[..width * height].fill(clear);

        for primitive in primitives {
            let Primitive::Mesh(mesh) = &primitive.primitive else {
                continue;
            };
            if mesh.indices.is_empty() || mesh.vertices.is_empty() {
                continue;
            }
            let clip = primitive.clip_rect;
            let cx0 = (clip.min.x * pixels_per_point).floor().max(0.0) as i32;
            let cy0 = (clip.min.y * pixels_per_point).floor().max(0.0) as i32;
            let cx1 = (clip.max.x * pixels_per_point).ceil().min(width as f32) as i32;
            let cy1 = (clip.max.y * pixels_per_point).ceil().min(height as f32) as i32;
            if cx1 <= cx0 || cy1 <= cy0 {
                continue;
            }
            let textured = mesh.texture_id == TextureId::Managed(0) && self.atlas_w > 0;
            for tri in mesh.indices.chunks_exact(3) {
                let (Some(a), Some(b), Some(c)) = (
                    mesh.vertices.get(tri[0] as usize),
                    mesh.vertices.get(tri[1] as usize),
                    mesh.vertices.get(tri[2] as usize),
                ) else {
                    continue;
                };
                // Solid fills sample the atlas's single white texel at every
                // vertex — skip texture sampling entirely for those.
                let tri_textured = textured && !(a.uv == b.uv && b.uv == c.uv);
                self.raster_triangle(
                    buffer,
                    width,
                    [cx0, cy0, cx1, cy1],
                    pixels_per_point,
                    [a, b, c],
                    tri_textured,
                );
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn raster_triangle(
        &self,
        buffer: &mut [u32],
        width: usize,
        clip: [i32; 4],
        ppp: f32,
        v: [&Vertex; 3],
        textured: bool,
    ) {
        let (a, b, c) = (v[0], v[1], v[2]);
        let ax = a.pos.x * ppp;
        let ay = a.pos.y * ppp;
        let bx = b.pos.x * ppp;
        let by = b.pos.y * ppp;
        let cx = c.pos.x * ppp;
        let cy = c.pos.y * ppp;

        let area = (bx - ax) * (cy - ay) - (by - ay) * (cx - ax);
        if !area.is_finite() || area.abs() < 1e-4 {
            return;
        }
        let inv_area = 1.0 / area;

        let min_x = (ax.min(bx).min(cx).floor() as i32).max(clip[0]);
        let max_x = (ax.max(bx).max(cx).ceil() as i32).min(clip[2]);
        let min_y = (ay.min(by).min(cy).floor() as i32).max(clip[1]);
        let max_y = (ay.max(by).max(cy).ceil() as i32).min(clip[3]);
        if min_x >= max_x || min_y >= max_y {
            return;
        }

        // Premultiplied vertex colours (0..255 as f32).
        let (ar, ag, ab, aa) = color_f32(a.color);
        let (br, bg, bb, ba) = color_f32(b.color);
        let (cr, cg, cb, ca) = color_f32(c.color);

        // UVs pre-scaled to atlas texels, minus half a texel for bilinear.
        let aw = self.atlas_w as f32;
        let ah = self.atlas_h as f32;
        let (au, av) = (a.uv.x * aw - 0.5, a.uv.y * ah - 0.5);
        let (bu, bv) = (b.uv.x * aw - 0.5, b.uv.y * ah - 0.5);
        let (cu, cv) = (c.uv.x * aw - 0.5, c.uv.y * ah - 0.5);

        let dw0 = (by - cy) * inv_area;
        let dw1 = (cy - ay) * inv_area;

        // Fast path: untextured triangle with one flat colour (every solid
        // interior fill): no per-pixel interpolation beyond coverage.
        let flat = !textured && a.color == b.color && b.color == c.color;
        let fr = ar;
        let fg = ag;
        let fb = ab;
        let fa = aa * (1.0 / 255.0);

        for py in min_y..max_y {
            let fy = py as f32 + 0.5;
            let row = py as usize * width;
            let fx0 = min_x as f32 + 0.5;
            let mut w0 = ((bx - fx0) * (cy - fy) - (by - fy) * (cx - fx0)) * inv_area;
            let mut w1 = ((cx - fx0) * (ay - fy) - (cy - fy) * (ax - fx0)) * inv_area;
            for px in min_x..max_x {
                let w2 = 1.0 - w0 - w1;
                let inside = w0 >= 0.0 && w1 >= 0.0 && w2 >= 0.0;
                let (w0v, w1v) = (w0, w1);
                w0 += dw0;
                w1 += dw1;
                if !inside {
                    continue;
                }
                let idx = row + px as usize;

                if flat {
                    let dst = buffer[idx];
                    let inv = 1.0 - fa;
                    let dr = ((dst >> 16) & 0xff) as f32 * inv;
                    let dg = ((dst >> 8) & 0xff) as f32 * inv;
                    let db = (dst & 0xff) as f32 * inv;
                    let rr = (fr + dr).round().clamp(0.0, 255.0) as u32;
                    let gg = (fg + dg).round().clamp(0.0, 255.0) as u32;
                    let bb = (fb + db).round().clamp(0.0, 255.0) as u32;
                    buffer[idx] = (rr << 16) | (gg << 8) | bb;
                    continue;
                }

                let (w0, w1, w2) = (w0v, w1v, w2);
                let mut r = w0 * ar + w1 * br + w2 * cr;
                let mut g = w0 * ag + w1 * bg + w2 * cg;
                let mut bl = w0 * ab + w1 * bb + w2 * cb;
                let mut al = w0 * aa + w1 * ba + w2 * ca;

                if textured {
                    let u = w0 * au + w1 * bu + w2 * cu;
                    let vv = w0 * av + w1 * bv + w2 * cv;
                    let (tr, tg, tb, ta) = self.sample(u, vv);
                    r = r * tr * (1.0 / 255.0);
                    g = g * tg * (1.0 / 255.0);
                    bl = bl * tb * (1.0 / 255.0);
                    al = al * ta * (1.0 / 255.0);
                }

                // Premultiplied "over" onto the opaque frame buffer.
                let dst = buffer[idx];
                let inv = 1.0 - al * (1.0 / 255.0);
                let dr = ((dst >> 16) & 0xff) as f32;
                let dg = ((dst >> 8) & 0xff) as f32;
                let db = (dst & 0xff) as f32;
                let rr = (r + dr * inv).round().clamp(0.0, 255.0) as u32;
                let gg = (g + dg * inv).round().clamp(0.0, 255.0) as u32;
                let bb = (bl + db * inv).round().clamp(0.0, 255.0) as u32;
                buffer[idx] = (rr << 16) | (gg << 8) | bb;
            }
        }
    }

    /// Bilinear sample of the premultiplied font atlas.
    #[inline]
    fn sample(&self, u: f32, v: f32) -> (f32, f32, f32, f32) {
        let aw = self.atlas_w as i32;
        let ah = self.atlas_h as i32;
        if aw <= 0 || ah <= 0 {
            return (255.0, 255.0, 255.0, 255.0);
        }
        let xf = u.floor();
        let yf = v.floor();
        let tx = u - xf;
        let ty = v - yf;
        let x0 = (xf as i32).clamp(0, aw - 1) as usize;
        let x1 = (xf as i32 + 1).clamp(0, aw - 1) as usize;
        let y0 = (yf as i32).clamp(0, ah - 1) as usize;
        let y1 = (yf as i32 + 1).clamp(0, ah - 1) as usize;
        let awu = aw as usize;
        let p00 = self.atlas[y0 * awu + x0];
        let p10 = self.atlas[y0 * awu + x1];
        let p01 = self.atlas[y1 * awu + x0];
        let p11 = self.atlas[y1 * awu + x1];
        let w00 = (1.0 - tx) * (1.0 - ty);
        let w10 = tx * (1.0 - ty);
        let w01 = (1.0 - tx) * ty;
        let w11 = tx * ty;
        let ch = |p: u32, shift: u32| ((p >> shift) & 0xff) as f32;
        (
            ch(p00, 0) * w00 + ch(p10, 0) * w10 + ch(p01, 0) * w01 + ch(p11, 0) * w11,
            ch(p00, 8) * w00 + ch(p10, 8) * w10 + ch(p01, 8) * w01 + ch(p11, 8) * w11,
            ch(p00, 16) * w00 + ch(p10, 16) * w10 + ch(p01, 16) * w01 + ch(p11, 16) * w11,
            ch(p00, 24) * w00 + ch(p10, 24) * w10 + ch(p01, 24) * w01 + ch(p11, 24) * w11,
        )
    }
}

#[inline]
fn color_f32(c: egui::Color32) -> (f32, f32, f32, f32) {
    (c.r() as f32, c.g() as f32, c.b() as f32, c.a() as f32)
}
