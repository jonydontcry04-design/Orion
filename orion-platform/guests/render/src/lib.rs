//! Draws an animated field of textured quads for a set number of frames
//! while feeding audio and reading input: the lab's frame-time workload.
//!
//! `data:/render.cfg` holds, as numbers separated by spaces: frames, draws
//! per frame, texture side, open flags. The picture depends only on the frame
//! number, so two runs end on the same image.
#![no_std]

use orion_guest::{Commands, file_mode, gfx::Vertex, pad, say, status, sys};

#[unsafe(no_mangle)]
pub static orion_guest_abi: u32 = orion_guest::abi::ABI_VERSION;

const VERTEX: &str = "cbuffer C : register(b0) { float4 place; float4 tint; float4 unused0; float4 unused1; };
struct I { float3 p : POSITION; float4 c : COLOR; float2 t : TEXCOORD; };
struct O { float4 p : SV_Position; float4 c : COLOR; float2 t : TEXCOORD; };
O main(I i) { O o; o.p = float4(i.p.xy * place.xy + place.zw, 0.0, 1.0); o.c = i.c * tint; o.t = i.t; return o; }
";
const PIXEL: &str = "Texture2D tex : register(t0); SamplerState smp : register(s0);
struct O { float4 p : SV_Position; float4 c : COLOR; float2 t : TEXCOORD; };
float4 main(O i) : SV_Target { return i.c * tex.Sample(smp, i.t); }
";

struct Config {
    frames: u32,
    draws: u32,
    texture: u32,
    flags: u32,
}

fn config() -> Config {
    let mut values = [240u32, 256, 256, 0];
    let file = orion_guest::file_open("data:/render.cfg", file_mode::READ);
    if file != 0 {
        let mut text = [0u8; 64];
        let len = orion_guest::file_read(file, &mut text).max(0) as usize;
        orion_guest::close(file);
        let words = text[..len].split(|b| b.is_ascii_whitespace()).filter(|w| !w.is_empty());
        for (slot, word) in values.iter_mut().zip(words) {
            if let Some(value) = core::str::from_utf8(word).ok().and_then(|w| w.parse().ok()) {
                *slot = value;
            }
        }
    }
    Config { frames: values[0].clamp(1, 1_000_000), draws: values[1].clamp(1, 100_000), texture: values[2].clamp(2, 4096), flags: values[3] }
}

/// A texture from `data:/texture.rgba` when the lab supplies one of the right
/// size, read in the background; otherwise a generated pattern.
fn texture(side: u32) -> i32 {
    let bytes = (side * side * 4) as usize;
    let Some(pixels) = orion_guest::alloc_slice::<u8>(bytes) else { return status::OUT_OF_BUDGET };
    let pending = orion_guest::read_async("data:/texture.rgba");
    let mut streamed = false;
    if pending != 0 {
        let mut state = orion_guest::async_poll(pending);
        let mut waited = 0;
        while state == Err(status::TIMEOUT) && waited < 5000 {
            orion_guest::sleep_ms(1);
            waited += 1;
            state = orion_guest::async_poll(pending);
        }
        streamed = state == Ok(bytes as u64) && orion_guest::async_take(pending, pixels) == bytes as i64;
        orion_guest::close(pending);
    }
    if !streamed {
        for (i, pixel) in pixels.chunks_exact_mut(4).enumerate() {
            let (x, y) = (i as u32 % side, i as u32 / side);
            let light = if (x * 8 / side + y * 8 / side) % 2 == 0 { 255 } else { 150 };
            pixel.copy_from_slice(&[light, (x * 255 / side) as u8 | 0x40, (y * 255 / side) as u8 | 0x40, 255]);
        }
    }
    say!("render: {side}x{side} texture {}", if streamed { "streamed from data:/" } else { "generated" });
    let id = orion_guest::gfx_texture(side, side, pixels);
    orion_guest::free_slice(pixels);
    id
}

fn feed_audio(samples: &mut [f32], sent: &mut u64) {
    const RATE: f32 = 48_000.0;
    let Some(stats) = orion_guest::audio_stats() else { return };
    // Keep about 60 ms queued: enough to ride out a late frame.
    let mut rounds = 0;
    while stats.submitted_frames + (*sent - stats.submitted_frames) - stats.played_frames < 2880 && rounds < 8 {
        for (i, frame) in samples.chunks_exact_mut(2).enumerate() {
            frame.fill(0.04 * orion_guest::sin_turns((*sent + i as u64) as f32 * 330.0 / RATE));
        }
        let taken = orion_guest::audio_submit(samples, 2);
        if taken <= 0 {
            break;
        }
        *sent += taken as u64;
        rounds += 1;
        if *sent - stats.played_frames >= 2880 {
            break;
        }
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn orion_main() -> i32 {
    let config = config();
    let opened = unsafe { sys::orion_gfx_open(0, 0, config.flags) };
    if opened != status::OK {
        say!("render: graphics did not open ({})", status::name(opened));
        return 2;
    }
    let pipeline = orion_guest::gfx_pipeline(VERTEX, PIXEL);
    let corner = |x: f32, y: f32| Vertex { position: [x, y, 0.0], color: [1.0; 4], uv: [x + 0.5, 0.5 - y] };
    let quad = orion_guest::gfx_vertex_buffer(&[corner(-0.5, -0.5), corner(-0.5, 0.5), corner(0.5, 0.5), corner(-0.5, -0.5), corner(0.5, 0.5), corner(0.5, -0.5)]);
    let texture = texture(config.texture);
    if pipeline < 0 || quad < 0 || texture < 0 {
        say!("render: set-up failed: pipeline {pipeline}, vertices {quad}, texture {texture}");
        return 3;
    }

    let audio = unsafe { sys::orion_audio_open(48_000, 2) } == status::OK;
    let (Some(samples), Some(memory)) = (orion_guest::alloc_slice::<f32>(960), orion_guest::alloc_slice::<u8>(config.draws as usize * 84 + 64)) else { return 4 };
    let mut audio_sent = 0u64;

    // The quads sit on a square grid that fills the picture.
    let mut side = 1u32;
    while side * side < config.draws {
        side += 1;
    }
    let cell = 2.0 / side as f32;
    let (mut frames, mut failed, mut worst_ns, mut stopped_by) = (0u32, 0u32, 0u64, "the frame count");
    for frame in 0..config.frames {
        let mut commands = Commands::new(memory);
        commands.clear([0.02, 0.01, 0.05, 1.0]);
        commands.pipeline(pipeline as u32);
        commands.vertices(quad as u32);
        commands.texture(texture as u32);
        let beat = frame as f32 / 120.0;
        for i in 0..config.draws {
            let (column, row) = ((i % side) as f32, (i / side) as f32);
            let phase = beat + i as f32 * 0.013;
            let size = cell * (0.55 + 0.35 * orion_guest::sin_turns(phase));
            let (x, y) = (-1.0 + cell * (column + 0.5), 1.0 - cell * (row + 0.5));
            let wobble = 0.2 * cell * orion_guest::sin_turns(phase * 0.5);
            let mut constants = [0.0f32; 16];
            constants[..4].copy_from_slice(&[size, size, x + wobble, y]);
            constants[4..8].copy_from_slice(&[0.6 + 0.4 * orion_guest::sin_turns(phase + 0.33), 0.5 + 0.5 * column / side as f32, 0.5 + 0.5 * row / side as f32, 1.0]);
            commands.constants(&constants);
            commands.draw(6, 0, 1);
        }
        let Some(bytes) = commands.bytes() else { return 5 };
        if orion_guest::gfx_submit(bytes) != status::OK {
            failed += 1;
        }
        if audio {
            feed_audio(samples, &mut audio_sent);
        }
        match orion_guest::gfx_present() {
            Ok(stats) => {
                frames += 1;
                if frame > 2 {
                    worst_ns = worst_ns.max(stats.last_frame_ns);
                }
                if stats.close_requested != 0 {
                    stopped_by = "the window being closed";
                    break;
                }
            }
            Err(code) => {
                say!("render: present failed on frame {frame}: {}", status::name(code));
                return 6;
            }
        }
        if orion_guest::input(0).is_some_and(|state| state.buttons & pad::BACK != 0) {
            stopped_by = "the BACK button";
            break;
        }
    }
    say!("render: {frames} frames of {} draws, ended by {stopped_by}; worst frame {} us; {failed} buffers refused", config.draws, worst_ns / 1000);
    orion_guest::free_slice(samples);
    orion_guest::free_slice(memory);
    if failed == 0 { 0 } else { 7 }
}
