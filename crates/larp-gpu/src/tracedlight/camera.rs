//! The block of constants the traced lighting shaders read: the camera, the frame and the scene's
//! reach. Adapted from larp-more-better v0.9.1 (`crates/larp-gpu/src/pt/camera.rs`,
//! GPL-3.0-or-later): the words keep its shaders' places, those of its other passes stay zero.

use super::config::Params;

pub(super) const WORDS: usize = 56;

const DEPTH_INVERTED: u32 = 1;
const FAR_BOUND: u32 = 2;
pub(super) const AO_HISTORY: u32 = 2048;
pub(super) const AO_HISTORY_SHIFT: u32 = 12;
pub(super) const BLOCK_OFFSETS: [[u32; 2]; 4] = [[0, 0], [1, 1], [1, 0], [0, 1]];
/// How much light a surface next to another gives back, for the light an occluded corner keeps.
const ALBEDO: f32 = 0.3;

/// The ray through each pixel and the way back from depth to distance.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Lens {
    pub(super) rays: [[f32; 3]; 3],
    pub(super) depth: [f32; 3],
    pub(super) inv_size: [f32; 2],
    pub(super) jitter: [f32; 2],
}

impl Lens {
    /// Of the title's camera, whose depth is 1 at the near plane. It looks down its third axis
    /// backwards, so the axis is turned round here.
    pub(super) fn of_camera(camera: &crate::dlssfg::Camera, render: [u32; 2], jitter: [f32; 2]) -> Option<Self> {
        let planes = [camera.near, camera.far];
        let view = crate::dlssfg::View::validated(camera, planes, camera.fov_degrees.to_radians(), true)?;
        let up = (f64::from(view.fov) * 0.5).tan();
        let axis = |row: usize, scale: f64| [0, 1, 2].map(|i| (view.to_world[row][i] * scale) as f32);
        let (near, far) = (f64::from(view.near), f64::from(view.far));
        let lens = Self {
            rays: [axis(0, up * f64::from(view.aspect)), axis(1, up), axis(2, -1.0)],
            depth: [near * far / (far - near), 1.0, near / (far - near)].map(|v| v as f32),
            inv_size: render.map(|n| (n as f32).recip()),
            jitter,
        };
        lens.sane().then_some(lens)
    }

    fn sane(&self) -> bool {
        let length = |v: &[f32; 3]| v.iter().map(|x| x * x).sum::<f32>().sqrt();
        self.rays.iter().all(|ray| (1e-3..=1e3).contains(&length(ray)))
            && self.depth.iter().all(|v| v.is_finite() && *v > 0.0)
            && self.jitter.iter().all(|v| v.is_finite())
            && self.inv_size.iter().all(|v| (1.0 / 16384.0..0.1).contains(v))
    }
}

/// How far from the camera the title's near structure is filled.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct NearSphere(f32);

impl NearSphere {
    const UNREADABLE: f32 = 250.0;
    const USABLE: std::ops::RangeInclusive<f32> = 32.0..=4096.0;
    const FADE_SHARE: f32 = 2.0 / 15.0;
    const BIAS_SHARE: f32 = 0.0005 + 0.0018;
    const HORIZON_WIDTH: f32 = 0.1;

    pub(super) fn of_live(radius: f32) -> Self {
        Self(if Self::USABLE.contains(&radius) { radius } else { Self::UNREADABLE })
    }

    /// Where the near structure hands over to the far one.
    fn edge(self) -> [f32; 2] {
        [self.0 * (1.0 - Self::FADE_SHARE), self.0]
    }

    /// Where occlusion rays of length `reach` begin to fade and end, all inside the sphere.
    pub(super) fn fade(self, reach: f32) -> [f32; 3] {
        let end = self.0 * (1.0 - Self::BIAS_SHARE) - reach;
        [end * (1.0 - Self::FADE_SHARE), end, Self::HORIZON_WIDTH]
    }

    pub(super) fn ao_receiver_fade(self, reach: f32, begin: f32, end: f32) -> [f32; 2] {
        let end = end.min(self.fade(reach)[1]).max(1.0);
        [begin.min(end * (1.0 - Self::FADE_SHARE)).max(0.0), end]
    }
}

pub(super) fn block_offset(frame_index: u32) -> [u32; 2] {
    BLOCK_OFFSETS[(frame_index & 3) as usize]
}

pub(super) fn half_size(render: [u32; 2]) -> [u32; 2] {
    render.map(|n| n.div_ceil(2))
}

/// How far the sun's cone of rays reaches below its axis, one long.
pub(super) fn cone_height(radius_deg: f32) -> f32 {
    let half = (f64::from(radius_deg).to_radians() * 0.5).sin();
    (2.0 * half * half) as f32
}

/// The shaders read the last words each in their own way.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Rays {
    Occlusion,
    Contact,
    /// Towards the sun, over both structures.
    Sun([f32; 3]),
}

pub(super) struct Frame<'a> {
    pub(super) rays: Rays,
    pub(super) lens: Lens,
    pub(super) size: [u32; 2],
    pub(super) index: u32,
    pub(super) params: &'a Params,
    pub(super) near: NearSphere,
    /// Frames of history the half-resolution trace may take up.
    pub(super) history: u32,
}

impl Frame<'_> {
    pub(super) fn words(&self) -> [u32; WORDS] {
        let mut words = [0u32; WORDS];
        let mut put = |at: usize, values: &[f32]| {
            for (word, value) in words[at..].iter_mut().zip(values) {
                *word = value.to_bits();
            }
        };
        let (lens, params) = (&self.lens, self.params);
        for (i, ray) in lens.rays.iter().enumerate() {
            put(i * 4, ray);
            put(i * 4 + 3, &[lens.depth[i]]);
        }
        put(12, &lens.inv_size);
        put(14, &lens.jitter);
        put(25, &[params.split_x * self.size[0] as f32, params.gi_radius, params.gi_strength]);
        put(35, &[ALBEDO]);
        let mut spp = params.gi_spp;
        let mut flags = DEPTH_INVERTED;
        match self.rays {
            Rays::Occlusion => {
                put(44, &self.near.fade(params.gi_radius));
                let [begin, end] = [params.ao_receiver_begin, params.ao_receiver_end];
                put(48, &self.near.ao_receiver_fade(params.gi_radius, begin, end));
                words[47] = params.contact_mask;
                words[50..52].copy_from_slice(&half_size(self.size));
                words[52..54].copy_from_slice(&block_offset(self.index));
                if self.history != 0 {
                    flags |= AO_HISTORY | (self.history & 15) << AO_HISTORY_SHIFT;
                }
            }
            Rays::Contact => put(44, &self.near.edge()),
            // No hit record, texture or bias of the title's is told: those words stay zero, and
            // where the shader would need them the title's own shadow is kept.
            Rays::Sun(to_sun) => {
                put(16, &to_sun);
                put(19, &[cone_height(params.sun_radius_deg)]);
                put(44, &self.near.edge());
                spp = params.sun_spp;
                flags |= FAR_BOUND;
            }
        }
        words[20..25].copy_from_slice(&[self.size[0], self.size[1], self.index, flags, spp]);
        words
    }
}
