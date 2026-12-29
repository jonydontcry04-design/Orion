//! Adapted from larp-more-better v0.9.1 (`crates/larp-gpu/src/pt/tests.rs`, GPL-3.0-or-later).
//! Those that need a card stand in `card`, run on request like the crate's other ones.

use super::camera::*;
use super::config::Params;
use super::gpu::{self, Image};
use super::{Lane, Mode, Refusal};

mod card;

fn env<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
    |name| pairs.iter().find(|(key, _)| *key == name).map(|(_, value)| value.to_string())
}

const PLANES: [f32; 2] = [0.1, 1000.0];

/// Looks along `forward` with the world's third axis up.
fn camera(forward: [f64; 3], at: [f64; 3], planes: [f32; 2], fov_degrees: f32, aspect: f32) -> crate::dlssfg::Camera {
    let cross = |a: [f64; 3], b: [f64; 3]| {
        [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
    };
    let unit = |v: [f64; 3]| v.map(|x| x / v.iter().map(|x| x * x).sum::<f64>().sqrt());
    let forward = unit(forward);
    let right = unit(cross(forward, [0.0, 0.0, 1.0]));
    let rows = [right, cross(right, forward), forward.map(|x| -x), at];
    let mut matrix = [[0.0; 4]; 4];
    for (row, axis) in matrix.iter_mut().zip(rows) {
        row[..3].copy_from_slice(&axis.map(|x| x as f32));
    }
    matrix[3][3] = 1.0;
    crate::dlssfg::Camera { matrix, near: planes[0], far: planes[1], fov_degrees, aspect }
}

fn lens(size: [u32; 2]) -> Lens {
    Lens::of_camera(&camera([0.0, 1.0, 0.0], [0.0; 3], PLANES, 60.0, 1.0), size, [0.0; 2]).expect("a camera")
}

const RENDER: [u32; 2] = [1536, 1024];

#[test]
fn nothing_is_traced_unless_a_plain_yes_asks_for_it() {
    let at = |pairs: &[(&str, &str)]| Mode::at_start(env(pairs));
    assert_eq!(at(&[]), Mode::Off);
    assert_eq!(at(&[("LARP_RTAO_HALF_RES", "1")]), Mode::Off);
    for no in ["", "0", "off", "2", "maybe"] {
        assert_eq!(at(&[("LARP_STANDALONE_RTAO", no)]), Mode::Off, "{no:?}");
    }
    for yes in ["1", " on ", "TRUE"] {
        assert_eq!(at(&[("LARP_STANDALONE_RTAO", yes)]), Mode::Occlusion);
    }
    assert_eq!(at(&[("LARP_STANDALONE_RTAO", "1"), ("LARP_RTAO_HALF_RES", "1")]), Mode::OcclusionHalf);
    assert_eq!(at(&[("LARP_PT_ENABLE_SUN", "1")]), Mode::Off);
    assert_eq!(at(&[("LARP_PT_LITE", "1"), ("LARP_STANDALONE_RTAO", "1")]), Mode::Contact);
    assert_eq!(at(&[("LARP_PT_LITE", "1"), ("LARP_PT_ENABLE_SUN", "1")]), Mode::ContactAndSun);
}

#[test]
fn only_one_mode_touches_the_suns_shadows() {
    let sun: Vec<_> = Mode::ALL.into_iter().filter(|mode| mode.traces(Lane::Sun)).collect();
    assert_eq!(sun, [Mode::ContactAndSun]);
    assert!(Mode::ALL.into_iter().all(|mode| mode.traces(Lane::Indirect) == (mode != Mode::Off)));
}

#[test]
fn every_mode_and_refusal_has_its_number_and_a_name_that_promises_no_path_tracing() {
    for mode in Mode::ALL {
        assert_eq!(Mode::of(mode as u8), mode);
        assert!(!mode.name().to_lowercase().contains("path"));
    }
    assert_eq!(Mode::of(200), Mode::Off);
    for (i, why) in Refusal::ALL.into_iter().enumerate() {
        assert_eq!(why as usize, i);
        assert!(!why.text().is_empty());
    }
}

#[test]
fn settings_are_kept_in_range_and_unreadable_ones_ignored() {
    let read = env(&[
        ("LARP_PT_SUN_SPP", "0"),
        ("LARP_PT_SUN_RADIUS_DEG", "9"),
        ("LARP_PT_GI_SPP", "99"),
        ("LARP_PT_GI_RADIUS", " 0.01 "),
        ("LARP_PT_GI_STRENGTH", "NaN"),
        ("LARP_PT_CONTACT_MASK", "0x5a"),
        ("LARP_PT_RTAO_RADIUS", "far"),
        ("LARP_PT_SPLIT_X", "0.5"),
        ("LARP_PT_FILTER", "0"),
    ]);
    let expected = Params {
        sun_spp: 1,
        sun_radius_deg: 3.0,
        gi_spp: 8,
        gi_radius: 0.25,
        contact_mask: 0x5A,
        split_x: 0.5,
        filter: false,
        ..Params::default()
    };
    assert_eq!(Params::default().with_env(read), expected);
    for mask in ["0", "0x100", "0x", "-1"] {
        assert_eq!(Params::default().with_env(env(&[("LARP_PT_CONTACT_MASK", mask)])), Params::default());
    }
    let half = Params::default().at_half();
    assert_eq!([half.gi_radius, half.gi_strength], [1.5, 0.70]);
}

struct Shader([u32; WORDS]);

impl Shader {
    fn f(&self, at: usize) -> f64 {
        f64::from(f32::from_bits(self.0[at]))
    }

    /// `Position` of `pt_common.hlsli`, relative to the eye.
    fn position(&self, pixel: [f64; 2], depth: f64) -> [f64; 3] {
        let uv = [0, 1].map(|i| (pixel[i] - self.f(14 + i)) * self.f(12 + i));
        let z = self.f(3) / (self.f(7) * depth + self.f(11));
        [0, 1, 2].map(|i| {
            z * (self.f(i) * (2.0 * uv[0] - 1.0) + self.f(4 + i) * (1.0 - 2.0 * uv[1]) + self.f(8 + i))
        })
    }
}

fn frame(lens: Lens, size: [u32; 2], params: &Params) -> Frame<'_> {
    Frame { rays: Rays::Occlusion, lens, size, index: 77, params, near: NearSphere::of_live(300.0), history: 0 }
}

#[test]
fn the_shaders_rebuild_the_positions_the_camera_projected() {
    let (yaw, pitch) = (0.6f64, -0.2f64);
    let forward = [-yaw.sin() * pitch.cos(), yaw.cos() * pitch.cos(), pitch.sin()];
    let eye = [1500.25, -820.5, 31.75];
    let jitter = [0.375, -0.25];
    let camera = camera(forward, eye, [0.1, 8000.0], 55.0, 1.5);
    let lens = Lens::of_camera(&camera, RENDER, jitter).expect("a camera");
    let params = Params::default();
    let shader = Shader(frame(lens, RENDER, &params).words());
    let axis = |row: usize| [0, 1, 2].map(|i| f64::from(camera.matrix[row][i]));
    let up = 27.5f64.to_radians().tan();
    let (near, far) = (f64::from(camera.near), f64::from(camera.far));
    for z in [2.0, 25.0, 400.0] {
        for (x, y) in [(0.0, 0.0), (-0.3, 0.2), (0.35, -0.25)] {
            let from_eye: [f64; 3] = [0, 1, 2].map(|i| z * (-axis(2)[i] + x * axis(0)[i] + y * axis(1)[i]));
            // The title's depth: 1 at the near plane, 0 at the far one.
            let depth = near * (far / z - 1.0) / (far - near);
            let uv = [(x / (up * 1.5) + 1.0) * 0.5, (1.0 - y / up) * 0.5];
            let pixel = [0, 1].map(|i| uv[i] * f64::from(RENDER[i]) + f64::from(jitter[i]));
            let position = shader.position(pixel, depth);
            for i in 0..3 {
                assert!((position[i] - from_eye[i]).abs() < 2e-4 * z, "{position:?} {from_eye:?}");
            }
        }
    }
}

#[test]
fn a_record_that_is_no_camera_is_refused() {
    let good = camera([0.0, 1.0, 0.0], [0.0; 3], PLANES, 60.0, 1.0);
    let of = |camera, size, jitter| Lens::of_camera(&camera, size, jitter);
    assert!(of(good, RENDER, [0.0; 2]).is_some());
    let bad = [
        crate::dlssfg::Camera { matrix: [[0.0; 4]; 4], ..good },
        crate::dlssfg::Camera { near: 0.0, ..good },
        crate::dlssfg::Camera { far: good.near, ..good },
        crate::dlssfg::Camera { fov_degrees: f32::NAN, ..good },
        crate::dlssfg::Camera { aspect: 0.0, ..good },
    ];
    for camera in bad {
        assert!(of(camera, RENDER, [0.0; 2]).is_none(), "{camera:?}");
    }
    assert!(of(good, [0, 1], [0.0; 2]).is_none());
    assert!(of(good, RENDER, [f32::INFINITY, 0.0]).is_none());
}

#[test]
fn the_words_carry_the_frame_at_the_shaders_offsets() {
    let params = Params { contact_mask: 0x5A, gi_radius: 2.0, split_x: 0.5, ..Params::default() };
    let words = Frame { history: 7, ..frame(lens(RENDER), RENDER, &params) }.words();
    let floats = |at: std::ops::Range<usize>| words[at].iter().map(|&w| f32::from_bits(w)).collect::<Vec<_>>();
    assert_eq!(floats(12..16), [1.0 / 1536.0, 1.0 / 1024.0, 0.0, 0.0]);
    assert_eq!(&words[20..25], &[1536, 1024, 77, 1 | AO_HISTORY | 7 << AO_HISTORY_SHIFT, 2]);
    assert_eq!(floats(25..28), [768.0, 2.0, 0.42]);
    assert_eq!(floats(35..36), [0.3]);
    assert_eq!(floats(44..47), NearSphere::of_live(300.0).fade(2.0));
    assert_eq!(words[47], 0x5A);
    assert_eq!(floats(48..50), [60.0, 90.0]);
    assert_eq!(&words[50..54], &[768, 512, 1, 1]);
    // Of passes that are not here.
    assert!([16..20, 28..35, 36..44, 54..56].into_iter().all(|at| words[at].iter().all(|&w| w == 0)));
}

#[test]
fn the_suns_words_name_nothing_of_the_titles_that_is_not_there() {
    let params = Params { sun_spp: 4, ..Params::default() };
    let of = |rays| Frame { rays, ..frame(lens(RENDER), RENDER, &params) }.words();
    let words = of(Rays::Sun([0.0, -1.0, 0.0]));
    let expected = [0.0, -1.0, 0.0, cone_height(0.27)].map(f32::to_bits);
    assert_eq!(words[16..20], expected);
    assert_eq!(&words[20..25], &[1536, 1024, 77, 1 | 2, 4], "both structures");
    assert_eq!(words[44..46], [260.0f32, 300.0].map(f32::to_bits));
    assert!([28..35, 36..44, 46..56].into_iter().all(|at| words[at].iter().all(|&w| w == 0)));
    let contact = of(Rays::Contact);
    assert_eq!(&contact[16..25], &[0, 0, 0, 0, 1536, 1024, 77, 1, 2]);
    assert_eq!(contact[44..], words[44..]);
}

#[test]
fn the_cone_height_keeps_the_precision_of_a_small_sun() {
    for degrees in [0.05f32, 0.27, 3.0] {
        let exact = 1.0 - f64::from(degrees).to_radians().cos();
        assert!((f64::from(cone_height(degrees)) / exact - 1.0).abs() < 1e-6, "{degrees}");
    }
}

#[test]
fn the_near_fade_follows_the_live_radius_and_ends_inside_it() {
    for reach in [0.25f32, 1.75, 12.0] {
        for radius in [32.0f32, 150.0, 250.0, 600.0, 4096.0] {
            let [begin, end, horizon] = NearSphere::of_live(radius).fade(reach);
            assert!(0.0 < begin && begin < end && horizon > 0.0, "{radius} {reach}: {begin} {end}");
            let farthest_origin = end * 1.0005 + 0.0018 * end + 0.015;
            assert!(farthest_origin + reach <= radius + 0.02, "{radius} {reach}: {end}");
        }
    }
    for unreadable in [f32::NAN, f32::INFINITY, 0.0, -300.0, 1e9] {
        assert_eq!(NearSphere::of_live(unreadable), NearSphere::of_live(250.0), "{unreadable:?}");
    }
    let [begin, end] = NearSphere::of_live(64.0).ao_receiver_fade(1.5, 60.0, 90.0);
    assert!(begin < end && end < 64.0);
}

#[test]
fn four_frames_of_the_half_resolution_trace_cover_every_pixel() {
    let odd = [129u32, 73];
    let blocks = half_size(odd);
    assert_eq!(blocks, [65, 37]);
    let mut covered = vec![false; (odd[0] * odd[1]) as usize];
    for index in 0..4 {
        let [ox, oy] = block_offset(index);
        for (y, x) in (0..blocks[1]).flat_map(|y| (0..blocks[0]).map(move |x| (y, x))) {
            let (px, py) = ((x * 2 + ox).min(odd[0] - 1), (y * 2 + oy).min(odd[1] - 1));
            covered[(py * odd[0] + px) as usize] = true;
        }
    }
    assert!(covered.iter().all(|&c| c));
}

#[test]
fn history_goes_on_only_from_the_frame_before() {
    let mut history = gpu::History::default();
    let (first, none) = history.advance(1, 10);
    let (second, one) = history.advance(1, 11);
    assert_eq!([none, one], [0, 1]);
    assert_eq!([first, second], [[Image::HalfB, Image::HalfA], [Image::HalfA, Image::HalfB]]);
    assert_eq!(history.advance(1, 13).1, 0, "a frame was not traced");
    assert_eq!(history.advance(2, 14).1, 0, "a frame reset went by");
    let counts: Vec<u32> = (15..26).map(|frame| history.advance(2, frame).1).collect();
    assert_eq!(counts, [1, 2, 3, 4, 5, 6, 7, 7, 7, 7, 7]);
}

#[test]
fn only_a_card_with_both_features_is_taken_whoever_made_it() {
    assert_eq!(gpu::verdict(Some(11), Some(0x66)), Ok(()));
    assert_eq!(gpu::verdict(Some(12), Some(0x68)), Ok(()));
    for rays in [None, Some(0), Some(10)] {
        assert_eq!(gpu::verdict(rays, Some(0x66)), Err(gpu::NO_RAYS));
    }
    for model in [None, Some(0x65)] {
        assert_eq!(gpu::verdict(Some(11), model), Err(gpu::NO_MODEL));
    }
}

#[test]
fn the_menu_is_told_what_runs_and_what_stands_in_the_way() {
    use super::state::*;
    let (off, on) = (Mode::Off, Mode::Occlusion);
    let runs = Seen { asked: on, running: on, installed: Ok(()), upscaled: true, traced: true, refused: None };
    let told = |seen: Seen| {
        let State { active, reason, .. } = seen.told();
        (active, reason)
    };
    assert_eq!(told(runs), (on, None));
    let refused = Some(Refusal::NoScene);
    assert_eq!(told(Seen { traced: false, refused, ..runs }), (off, Some(Refusal::NoScene.text())));
    assert_eq!(told(Seen { refused, ..runs }), (on, Some(Refusal::NoScene.text())), "in part");
    assert_eq!(told(Seen { traced: false, ..runs }), (off, Some(NO_FRAME)));
    assert_eq!(told(Seen { upscaled: false, ..runs }), (off, Some(NO_UPSCALER)));
    assert_eq!(told(Seen { asked: Mode::Contact, ..runs }), (on, Some(WAITS)));
    assert_eq!(told(Seen { asked: off, ..runs }), (on, Some(WAITS)));
    let bare = Seen { running: off, installed: Err(gpu::NO_RAYS), traced: false, ..runs };
    assert_eq!(told(bare), (off, Some(gpu::NO_RAYS)));
    assert_eq!(told(Seen { asked: off, ..bare }), (off, None), "off and never asked for");
}

/// The one test that touches what the whole process shares: nothing is placed in a test.
#[test]
fn with_no_hooks_nothing_can_be_asked_and_no_reset_is_wanted() {
    assert_eq!(super::ask(Mode::Occlusion), Err(super::state::NEXT_START));
    super::not_installed(Mode::Contact, gpu::NO_MODEL);
    assert_eq!(super::state(), super::State { asked: Mode::Contact, active: Mode::Off, reason: Some(gpu::NO_MODEL) });
    assert_eq!(super::running(), Mode::Off);
    assert!(!super::wants_reset(), "or every frame would ask the title for one");
    super::ASKED.store(0, std::sync::atomic::Ordering::Release);
}
