//! The planet and the icons drawn in Photoshop, as raw pictures: no decoder
//! is needed in the engine. Icons are masks and take any colour.

use crate::canvas::Canvas;
use crate::geometry::Rect;
use crate::theme::Rgb;

const SIDE: usize = 64;
const ICONS: &[u8] = include_bytes!("../assets/art/iconos.a8");
const PLANET: &[u8] = include_bytes!("../assets/art/planeta.rgba");
const PLANET_SIZE: (usize, usize) = (136, 96);

/// In the order of `assets/art/iconos.txt`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Gpu,
    Cpu,
    Ram,
    Vram,
    Fps,
    Warning,
    Critical,
    Ok,
    Info,
    Heat,
    Shaders,
    Rays,
    Paths,
    Upscaling,
    FrameGeneration,
    Display,
    Pad,
    Keyboard,
    Advanced,
    Picture,
    Speed,
}

/// The mean of a picture's channel over `[x0, x1) x [y0, y1)`, in its pixels.
fn mean<const N: usize>(size: (usize, usize), x: (f32, f32), y: (f32, f32), at: impl Fn(usize) -> [f32; N]) -> [f32; N] {
    let mut sum = [0.0; N];
    let range = |(a, b): (f32, f32), most: usize| (a.max(0.0) as usize)..(b.ceil().max(0.0) as usize).min(most);
    for row in range(y, size.1) {
        let tall = (y.1.min(row as f32 + 1.0) - y.0.max(row as f32)).max(0.0);
        for column in range(x, size.0) {
            let area = tall * (x.1.min(column as f32 + 1.0) - x.0.max(column as f32)).max(0.0);
            for (total, value) in sum.iter_mut().zip(at(row * size.0 + column)) {
                *total += value * area;
            }
        }
    }
    let whole = ((x.1 - x.0) * (y.1 - y.0)).max(f32::MIN_POSITIVE);
    sum.map(|v| v / whole)
}

/// Every output pixel of `rect` with the part of a `size` picture it shows.
fn each(canvas: &mut Canvas, rect: Rect, size: (usize, usize), mut draw: impl FnMut(&mut Canvas, i32, i32, (f32, f32), (f32, f32))) {
    let s = canvas.scale();
    let (l, t, w, h) = (rect.x * s, rect.y * s, rect.width * s, rect.height * s);
    if ![l, t, w, h].iter().all(|v| v.is_finite()) || w < 1.0 || h < 1.0 || w > 4096.0 || h > 4096.0 {
        return;
    }
    let (across, down) = (size.0 as f32 / w, size.1 as f32 / h);
    for y in t.floor() as i32..(t + h).ceil() as i32 {
        let v = (y as f32 - t) * down;
        for x in l.floor() as i32..(l + w).ceil() as i32 {
            let u = (x as f32 - l) * across;
            draw(canvas, x, y, (u, u + across), (v, v + down));
        }
    }
}

/// `icon` in `colour`, filling `rect`.
pub fn icon(canvas: &mut Canvas, rect: Rect, icon: Icon, colour: Rgb) {
    let first = icon as usize * SIDE * SIDE;
    let mask = &ICONS[first..first + SIDE * SIDE];
    each(canvas, rect, (SIDE, SIDE), |canvas, x, y, u, v| {
        let [cover] = mean((SIDE, SIDE), u, v, |i| [f32::from(mask[i]) / 255.0]);
        canvas.blend(x, y, colour, cover.min(1.0));
    });
}

/// Orion's planet, `width` wide around the middle of `rect`.
pub fn planet(canvas: &mut Canvas, rect: Rect, width: f32) {
    let height = width * PLANET_SIZE.1 as f32 / PLANET_SIZE.0 as f32;
    let middle = rect.center();
    let rect = Rect::new(middle.x - width / 2.0, middle.y - height / 2.0, width, height);
    each(canvas, rect, PLANET_SIZE, |canvas, x, y, u, v| {
        let [r, g, b, a] = mean(PLANET_SIZE, u, v, |i| {
            let p = &PLANET[i * 4..i * 4 + 4];
            let a = f32::from(p[3]) / 255.0;
            [f32::from(p[0]) * a, f32::from(p[1]) * a, f32::from(p[2]) * a, a]
        });
        if a > 0.0 {
            canvas.blend(x, y, Rgb([r, g, b].map(|v| (v / a).round().min(255.0) as u8)), a.min(1.0));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Size;

    #[test]
    fn the_pictures_hold_what_the_names_promise() {
        let names: Vec<_> = include_str!("../assets/art/iconos.txt").lines().collect();
        assert_eq!(names.len(), Icon::Speed as usize + 1);
        assert_eq!(ICONS.len(), names.len() * SIDE * SIDE);
        assert_eq!((names[Icon::Gpu as usize], names[Icon::Critical as usize], names[Icon::Speed as usize]), ("gpu", "critico", "rendimiento"));
        assert_eq!(PLANET.len(), PLANET_SIZE.0 * PLANET_SIZE.1 * 4);
    }

    #[test]
    fn an_icon_stays_in_its_rectangle_at_every_scale_and_leaves_ink() {
        let background = Rgb::hex(0x08050d);
        for scale in [0.8, 1.0, 1.375, 3.0] {
            let mut canvas = Canvas::new(Size::new(40.0, 40.0), scale, background);
            icon(&mut canvas, Rect::new(10.0, 10.0, 20.0, 20.0), Icon::Vram, Rgb::hex(0xffffff));
            let picture = canvas.finish(0.0);
            let (first, last) = ((10.0 * scale) as u32 - 1, (30.0 * scale) as u32 + 1);
            let mut ink = 0;
            for y in 0..picture.height {
                for x in 0..picture.width {
                    if picture.pixels[(y * picture.width + x) as usize] != background.0 {
                        ink += 1;
                        assert!((first..=last).contains(&x) && (first..=last).contains(&y));
                    }
                }
            }
            assert!(ink > 20, "{ink} at {scale}");
        }
    }
}
