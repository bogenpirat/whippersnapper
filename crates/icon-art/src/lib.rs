//! Draws the Whippersnapper glyph: two windows whose edges snap together.
//!
//! Output is 32-bit BGRA with straight (non-premultiplied) alpha, top-down
//! rows, which is what both `CreateIconIndirect` (after flipping) and ICO
//! entries expect.

/// Colour scheme of the glyph.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// Full-colour application icon.
    Color,
    /// White glyph for dark taskbars.
    Light,
    /// Black glyph for light taskbars.
    Dark,
}

#[derive(Clone, Copy)]
struct Rgba(f32, f32, f32, f32);

#[derive(Clone, Copy)]
struct Win {
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
}

const LEFT: Win = Win { x0: 0.05, y0: 0.14, x1: 0.50, y1: 0.72 };
const RIGHT: Win = Win { x0: 0.50, y0: 0.30, x1: 0.95, y1: 0.88 };

fn palette(style: Style) -> (Rgba, Rgba, Rgba, Rgba) {
    // (left accent, right accent, body, seam)
    match style {
        Style::Color => (
            Rgba(0.16, 0.45, 0.95, 1.0),
            Rgba(0.98, 0.60, 0.10, 1.0),
            Rgba(1.0, 1.0, 1.0, 0.92),
            Rgba(0.10, 0.10, 0.12, 1.0),
        ),
        Style::Light => (Rgba(1.0, 1.0, 1.0, 1.0), Rgba(1.0, 1.0, 1.0, 1.0), Rgba(1.0, 1.0, 1.0, 0.28), Rgba(1.0, 1.0, 1.0, 1.0)),
        Style::Dark => (Rgba(0.0, 0.0, 0.0, 1.0), Rgba(0.0, 0.0, 0.0, 1.0), Rgba(0.0, 0.0, 0.0, 0.22), Rgba(0.0, 0.0, 0.0, 1.0)),
    }
}

/// Renders the glyph at `size`×`size` pixels. `opacity` dims the whole icon
/// (used for the "snapping disabled" tray state).
pub fn render(size: u32, style: Style, opacity: f32) -> Vec<u8> {
    let n = size as usize;
    let mut out = vec![0u8; n * n * 4];
    let (left_c, right_c, body_c, _seam) = palette(style);
    // Stroke and title-bar thickness in pixels, kept crisp at small sizes.
    let px = 1.0 / size as f32;
    let stroke = (size as f32 / 16.0).round().max(1.0) * px;
    let title = (size as f32 * 0.16).round().max(2.0) * px;
    const SS: usize = 4;

    for y in 0..n {
        for x in 0..n {
            let mut acc = [0f32; 4];
            for sy in 0..SS {
                for sx in 0..SS {
                    let u = (x as f32 + (sx as f32 + 0.5) / SS as f32) * px;
                    let v = (y as f32 + (sy as f32 + 0.5) / SS as f32) * px;
                    let c = sample(u, v, stroke, title, left_c, right_c, body_c);
                    // Accumulate premultiplied.
                    acc[0] += c.0 * c.3;
                    acc[1] += c.1 * c.3;
                    acc[2] += c.2 * c.3;
                    acc[3] += c.3;
                }
            }
            let samples = (SS * SS) as f32;
            let a = acc[3] / samples;
            let i = (y * n + x) * 4;
            if a > 0.0 {
                let r = acc[0] / acc[3];
                let g = acc[1] / acc[3];
                let b = acc[2] / acc[3];
                out[i] = to_u8(b);
                out[i + 1] = to_u8(g);
                out[i + 2] = to_u8(r);
                out[i + 3] = to_u8(a * opacity);
            }
        }
    }
    out
}

fn to_u8(v: f32) -> u8 {
    (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

fn sample(u: f32, v: f32, stroke: f32, title: f32, left_c: Rgba, right_c: Rgba, body_c: Rgba) -> Rgba {
    // Right window is drawn on top of the left one; the shared edge at x=0.5
    // is the "snap" seam.
    for (w, accent) in [(RIGHT, right_c), (LEFT, left_c)] {
        if u >= w.x0 && u < w.x1 && v >= w.y0 && v < w.y1 {
            let border = u < w.x0 + stroke || u >= w.x1 - stroke || v >= w.y1 - stroke;
            if v < w.y0 + title || border {
                return accent;
            }
            return body_c;
        }
    }
    Rgba(0.0, 0.0, 0.0, 0.0)
}

/// Builds a multi-resolution `.ico` file (BMP entries) from `sizes`.
pub fn ico(sizes: &[u32], style: Style) -> Vec<u8> {
    let mut images = Vec::new();
    for &s in sizes {
        images.push((s, bmp_entry(s, &render(s, style, 1.0))));
    }
    let mut out = Vec::new();
    out.extend_from_slice(&[0, 0, 1, 0]);
    out.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len() as u32;
    for (s, data) in &images {
        let dim = if *s >= 256 { 0 } else { *s as u8 };
        out.extend_from_slice(&[dim, dim, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes()); // planes
        out.extend_from_slice(&32u16.to_le_bytes()); // bpp
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += data.len() as u32;
    }
    for (_, data) in &images {
        out.extend_from_slice(data);
    }
    out
}

/// One ICO image: BITMAPINFOHEADER, bottom-up BGRA pixels, empty AND mask.
fn bmp_entry(size: u32, bgra_top_down: &[u8]) -> Vec<u8> {
    let n = size as usize;
    let mask_row = n.div_ceil(32) * 4;
    let mut out = Vec::with_capacity(40 + n * n * 4 + mask_row * n);
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(size as i32).to_le_bytes());
    out.extend_from_slice(&((size * 2) as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&[0u8; 24]); // compression .. clr_important
    for y in (0..n).rev() {
        out.extend_from_slice(&bgra_top_down[y * n * 4..(y + 1) * n * 4]);
    }
    out.extend(std::iter::repeat_n(0u8, mask_row * n));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_opaque_glyph_and_transparent_corners() {
        let px = render(16, Style::Color, 1.0);
        assert_eq!(px.len(), 16 * 16 * 4);
        assert_eq!(px[3], 0, "top-left corner is transparent");
        let centre = (8 * 16 + 4) * 4;
        assert!(px[centre + 3] > 200, "left window body is opaque");
    }

    #[test]
    fn opacity_dims_alpha() {
        let full = render(16, Style::Light, 1.0);
        let dim = render(16, Style::Light, 0.5);
        let i = (8 * 16 + 4) * 4 + 3;
        assert!(dim[i] < full[i]);
    }

    #[test]
    fn ico_header_lists_every_size() {
        let data = ico(&[16, 32, 48], Style::Color);
        assert_eq!(&data[..4], &[0, 0, 1, 0]);
        assert_eq!(u16::from_le_bytes([data[4], data[5]]), 3);
        assert_eq!(data[6], 16);
        assert_eq!(data[6 + 16], 32);
    }
}
