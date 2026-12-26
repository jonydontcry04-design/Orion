//! A small open world built on third-party libraries: `glam` does all the
//! 3D mathematics and `miniz_oxide` unpacks the textures, on a heap served by
//! Orion's memory service. A field of textured blocks under a camera the
//! controller flies, with sound, for a set number of frames.
//!
//! It is the lab's external workload: most of the code that runs here was
//! not written for Orion. `data:/world.cfg` holds frames, open flags and the
//! number of blocks.
#![no_std]

extern crate alloc;

use alloc::vec::Vec;
use core::alloc::{GlobalAlloc, Layout};

use glam::{Mat4, Quat, Vec3};
use orion_guest::{Commands, file_mode, gfx::Vertex, gfx::open_flags, gfx::pipeline_flags as pf, pad, say, status, sys};

#[unsafe(no_mangle)]
pub static orion_guest_abi: u32 = orion_guest::abi::ABI_VERSION;

/// The Rust heap on Orion's memory service.
struct OrionHeap;

unsafe impl GlobalAlloc for OrionHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if layout.align() > 16 { core::ptr::null_mut() } else { orion_guest::alloc(layout.size().max(1)) }
    }
    unsafe fn dealloc(&self, block: *mut u8, _layout: Layout) {
        orion_guest::free(block);
    }
}

#[global_allocator]
static HEAP: OrionHeap = OrionHeap;

const VERTEX: &str = "cbuffer C : register(b0) { float4x4 m; };
struct I { float3 p : POSITION; float4 c : COLOR; float2 t : TEXCOORD; };
struct O { float4 p : SV_Position; float4 c : COLOR; float2 t : TEXCOORD; };
O main(I i) { O o; o.p = mul(m, float4(i.p, 1.0)); o.c = i.c; o.t = i.t; return o; }
";
const SURFACE: &str = "Texture2D tex : register(t0); SamplerState smp : register(s0);
struct O { float4 p : SV_Position; float4 c : COLOR; float2 t : TEXCOORD; };
float4 main(O i) : SV_Target { float fog = saturate(i.p.w / 90.0); return lerp(i.c * tex.Sample(smp, i.t), float4(0.05, 0.02, 0.09, 1.0), fog * fog); }
";
const GLOW: &str = "struct O { float4 p : SV_Position; float4 c : COLOR; float2 t : TEXCOORD; };
float4 main(O i) : SV_Target { float d = saturate(1.0 - length(i.t * 2.0 - 1.0)); return float4(i.c.rgb * d * d, 1.0); }
";

const TEXTURES: usize = 24;
const SIDE: usize = 512;
const LIGHTS: u32 = 160;

fn checksum(data: &[u8]) -> u64 {
    data.iter().fold(0xCBF2_9CE4_8422_2325, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01B3))
}

/// One surface: bricks, tinted by its number.
fn paint(index: usize) -> Vec<u8> {
    let mut pixels = Vec::with_capacity(SIDE * SIDE * 4);
    let tint = [90 + (index * 53 % 150) as u32, 60 + (index * 97 % 170) as u32, 110 + (index * 31 % 140) as u32];
    for y in 0..SIDE {
        for x in 0..SIDE {
            let row = y / 64;
            let mortar = y % 64 < 5 || (x + row % 2 * 64) % 128 < 5;
            let grain = ((x * 7 + y * 13 + index * 5) % 23) as u32;
            let light = if mortar { 70 } else { 200 + grain };
            pixels.extend_from_slice(&[(tint[0] * light / 255) as u8, (tint[1] * light / 255) as u8, (tint[2] * light / 255) as u8, 255]);
        }
    }
    pixels
}

fn cube() -> ([Vertex; 24], [u32; 36]) {
    let mut vertices = [Vertex::default(); 24];
    let mut indices = [0u32; 36];
    let faces = [(Vec3::X, Vec3::Y, Vec3::Z), (Vec3::NEG_X, Vec3::Y, Vec3::NEG_Z), (Vec3::Y, Vec3::Z, Vec3::X), (Vec3::NEG_Y, Vec3::X, Vec3::Z), (Vec3::Z, Vec3::X, Vec3::Y), (Vec3::NEG_Z, Vec3::Y, Vec3::X)];
    for (f, (normal, u, v)) in faces.iter().enumerate() {
        // Each face a little lighter or darker, so the blocks read as solid.
        let shade = 0.55 + 0.45 * normal.dot(Vec3::new(0.35, 0.8, -0.5)).max(0.0);
        for (c, (su, sv)) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].into_iter().enumerate() {
            let p = *normal + *u * su + *v * sv;
            vertices[f * 4 + c] = Vertex { position: p.to_array(), color: [shade, shade, shade, 1.0], uv: [(su + 1.0) / 2.0, (sv + 1.0) / 2.0] };
        }
        let base = (f * 4) as u32;
        indices[f * 6..f * 6 + 6].copy_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    (vertices, indices)
}

fn config() -> [u32; 3] {
    let mut values = [1800u32, open_flags::VSYNC, 1500];
    let file = orion_guest::file_open("data:/world.cfg", file_mode::READ);
    if file != 0 {
        let mut text = [0u8; 48];
        let len = orion_guest::file_read(file, &mut text).max(0) as usize;
        orion_guest::close(file);
        let words = text[..len].split(|b| b.is_ascii_whitespace()).filter(|w| !w.is_empty());
        for (slot, word) in values.iter_mut().zip(words) {
            if let Some(value) = core::str::from_utf8(word).ok().and_then(|w| w.parse().ok()) {
                *slot = value;
            }
        }
    }
    [values[0].clamp(1, 10_000_000), values[1], values[2].clamp(1, 20_000)]
}

struct Block {
    at: Vec3,
    size: Vec3,
    spin: f32,
    texture: u32,
}

#[unsafe(no_mangle)]
pub extern "C" fn orion_main() -> i32 {
    let [frames, flags, blocks] = config();
    let opened = unsafe { sys::orion_gfx_open(0, 0, flags) };
    if opened != status::OK {
        say!("world: graphics did not open ({})", status::name(opened));
        return 2;
    }

    // Assets: every texture is packed, then unpacked and checked before it
    // goes to the card, as a game streams its packaged files.
    let started = orion_guest::time_ns();
    let (mut packed_bytes, mut verified) = (0usize, 0usize);
    let mut textures = Vec::with_capacity(TEXTURES);
    for index in 0..TEXTURES {
        let raw = paint(index);
        let expected = checksum(&raw);
        let packed = miniz_oxide::deflate::compress_to_vec(&raw, 6);
        drop(raw);
        packed_bytes += packed.len();
        let Ok(unpacked) = miniz_oxide::inflate::decompress_to_vec_with_limit(&packed, SIDE * SIDE * 4) else {
            say!("world: texture {index} did not unpack");
            return 3;
        };
        if unpacked.len() == SIDE * SIDE * 4 && checksum(&unpacked) == expected {
            verified += 1;
        }
        let id = orion_guest::gfx_texture(SIDE as u32, SIDE as u32, &unpacked);
        if id < 0 {
            say!("world: texture {index} was refused ({})", status::name(id));
            return 3;
        }
        textures.push(id as u32);
    }
    let load_ms = (orion_guest::time_ns() - started) / 1_000_000;
    say!("world: {verified} of {TEXTURES} textures unpacked and verified, {} KiB packed to {} KiB, in {load_ms} ms", TEXTURES * SIDE * SIDE * 4 / 1024, packed_bytes / 1024);

    let surface = orion_guest::gfx_pipeline_with(VERTEX, SURFACE, pf::DEPTH_TEST | pf::DEPTH_WRITE);
    let glow = orion_guest::gfx_pipeline_with(VERTEX, GLOW, pf::DEPTH_TEST | pf::BLEND_ADDITIVE);
    let (cube_vertices, cube_indices) = cube();
    let cube_v = orion_guest::gfx_vertex_buffer(&cube_vertices);
    let cube_i = orion_guest::gfx_index_buffer(&cube_indices);
    let corner = |x: f32, y: f32| Vertex { position: [x, y, 0.0], color: [1.0, 0.55, 0.9, 1.0], uv: [(x + 1.0) / 2.0, (1.0 - y) / 2.0] };
    let quad_v = orion_guest::gfx_vertex_buffer(&[corner(-1.0, -1.0), corner(-1.0, 1.0), corner(1.0, 1.0), corner(1.0, -1.0)]);
    let quad_i = orion_guest::gfx_index_buffer(&[0, 1, 2, 0, 2, 3]);
    if [surface, glow, cube_v, cube_i, quad_v, quad_i].iter().any(|&id| id < 0) {
        say!("world: set-up failed: {surface} {glow} {cube_v} {cube_i} {quad_v} {quad_i}");
        return 4;
    }

    // A city of blocks on a grid, heights from a fixed pattern.
    let mut side = 1u32;
    while side * side < blocks {
        side += 1;
    }
    let mut city = Vec::with_capacity(blocks as usize);
    for i in 0..blocks {
        let (column, row) = ((i % side) as f32, (i / side) as f32);
        let seed = i.wrapping_mul(2_654_435_761) >> 8;
        let height = 0.6 + (seed % 9) as f32 * 0.7;
        city.push(Block {
            at: Vec3::new((column - side as f32 / 2.0) * 3.2, height, (row - side as f32 / 2.0) * 3.2),
            size: Vec3::new(1.0, height, 1.0),
            spin: if seed % 11 == 0 { 0.4 + (seed % 5) as f32 * 0.2 } else { 0.0 },
            texture: textures[seed as usize % TEXTURES],
        });
    }

    let audio = unsafe { sys::orion_audio_open(48_000, 2) } == status::OK;
    let mut samples = [0f32; 960];
    let mut audio_sent = 0u64;
    let mut memory: Vec<u8> = alloc::vec![0; (blocks + LIGHTS) as usize * 100 + 512];
    let projection = Mat4::perspective_lh(1.1, 16.0 / 9.0, 0.3, 140.0);
    let (mut eye, mut heading, mut pitch) = (Vec3::new(0.0, 9.0, -(side as f32) * 1.9), 0.0f32, -0.18f32);
    let (mut shown, mut refused, mut drawn, mut input_changes, mut last_sequence, mut input_source) = (0u32, 0u32, 0u64, 0u32, u32::MAX, 0u32);
    let mut stopped_by = "the frame count";
    let mut last_ns = orion_guest::time_ns();
    for frame in 0..frames {
        let time = frame as f32 / 100.0;
        // The camera moves by the clock, so its path is the same at any frame rate.
        let now_ns = orion_guest::time_ns();
        let dt = ((now_ns - last_ns) as f32 / 1e9).min(0.05);
        last_ns = now_ns;
        // The controller flies the camera; with none it drifts in a circle.
        match orion_guest::input(0).filter(|p| p.connected != 0) {
            Some(p) => {
                if p.sequence != last_sequence {
                    input_changes += 1;
                    last_sequence = p.sequence;
                    input_source = p.source;
                }
                if p.buttons & pad::BACK != 0 {
                    stopped_by = "the BACK button";
                    break;
                }
                heading += p.right_x * 2.0 * dt;
                pitch = (pitch + p.right_y * dt).clamp(-1.2, 0.4);
                let forward = Quat::from_rotation_y(heading) * Vec3::Z;
                let right = Quat::from_rotation_y(heading) * Vec3::X;
                let lift = (if p.buttons & pad::A != 0 { 8.0 } else { 0.0 } - p.left_trigger * 8.0) * dt;
                eye += (forward * p.left_y + right * p.left_x) * 14.0 * dt + Vec3::Y * lift;
            }
            None => heading = time * 0.05,
        }
        let look = Quat::from_rotation_y(heading) * Quat::from_rotation_x(-pitch) * Vec3::Z;
        let view_projection = projection * Mat4::look_to_lh(eye, look, Vec3::Y);

        // What is in front of the camera, nearest first: a fresh list every
        // frame, so the heap is exercised as a game's would be.
        let mut visible: Vec<(f32, u32)> = Vec::with_capacity(city.len());
        for (i, block) in city.iter().enumerate() {
            let toward = block.at - eye;
            if toward.dot(look) > -4.0 {
                visible.push((toward.length_squared(), i as u32));
            }
        }
        visible.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));

        let mut commands = Commands::new(&mut memory);
        commands.clear([0.05, 0.02, 0.09, 1.0]);
        commands.pipeline(surface as u32);
        commands.vertices(cube_v as u32);
        commands.indices(cube_i as u32);
        let mut bound = u32::MAX;
        for &(_, i) in &visible {
            let block = &city[i as usize];
            if block.texture != bound {
                commands.texture(block.texture);
                bound = block.texture;
            }
            let model = Mat4::from_scale_rotation_translation(block.size, Quat::from_rotation_y(block.spin * time), block.at);
            commands.constants(&(view_projection * model).to_cols_array());
            commands.draw_indexed(36, 0, 1, 0);
        }
        // Lights that face the camera, added over the city.
        commands.pipeline(glow as u32);
        commands.vertices(quad_v as u32);
        commands.indices(quad_i as u32);
        let facing = Quat::from_rotation_y(heading) * Quat::from_rotation_x(-pitch);
        for i in 0..LIGHTS {
            let block = &city[(i as usize * 37) % city.len()];
            let pulse = 0.7 + 0.3 * orion_guest::sin_turns(time * 0.4 + i as f32 * 0.07);
            let model = Mat4::from_scale_rotation_translation(Vec3::splat(1.4 * pulse), facing, block.at + Vec3::Y * (block.size.y + 1.0));
            commands.constants(&(view_projection * model).to_cols_array());
            commands.draw_indexed(6, 0, 1, 0);
        }
        drawn += visible.len() as u64 + u64::from(LIGHTS);
        let Some(bytes) = commands.bytes() else { return 5 };
        if orion_guest::gfx_submit(bytes) != status::OK {
            refused += 1;
        }

        if audio && let Some(stats) = orion_guest::audio_stats() {
            let mut rounds = 0;
            while audio_sent - stats.played_frames.min(audio_sent) < 2880 && rounds < 8 {
                for (i, pair) in samples.chunks_exact_mut(2).enumerate() {
                    let t = (audio_sent + i as u64) as f32 / 48_000.0;
                    let voice = 0.03 * orion_guest::sin_turns(t * 110.0) + 0.02 * orion_guest::sin_turns(t * 164.8) * (0.5 + 0.5 * orion_guest::sin_turns(t * 0.5));
                    pair.fill(voice);
                }
                let taken = orion_guest::audio_submit(&samples, 2);
                if taken <= 0 {
                    break;
                }
                audio_sent += taken as u64;
                rounds += 1;
            }
        }
        match orion_guest::gfx_present() {
            Ok(stats) if stats.close_requested != 0 => {
                stopped_by = "the window being closed";
                break;
            }
            Ok(_) => shown += 1,
            Err(code) => {
                say!("world: present failed on frame {frame}: {}", status::name(code));
                return 6;
            }
        }
    }
    let heap = orion_guest::mem_stats();
    say!("world: {shown} frames, {drawn} draws, {refused} refused, {input_changes} input changes from source {input_source}, {} audio frames, heap peak {} KiB, stopped by {stopped_by}", audio_sent, heap.peak_bytes / 1024);
    if refused == 0 && verified == TEXTURES { 0 } else { 7 }
}
