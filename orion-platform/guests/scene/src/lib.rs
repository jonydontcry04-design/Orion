//! A ring of spinning cubes with glowing halos: solid geometry drawn with a
//! depth buffer, back faces skipped, shared vertices through an index
//! buffer, and translucent halos added on top. The lab's check that depth,
//! blending and indexed drawing work through the whole runtime.
//!
//! `data:/scene.cfg` holds two numbers: frames and open flags. The picture
//! depends only on the frame number, so two runs end on the same image.
#![no_std]

use orion_guest::{Commands, file_mode, gfx::Vertex, gfx::open_flags, gfx::pipeline_flags as pf, say, status, sys};

#[unsafe(no_mangle)]
pub static orion_guest_abi: u32 = orion_guest::abi::ABI_VERSION;

const VERTEX: &str = "cbuffer C : register(b0) { float4x4 m; };
struct I { float3 p : POSITION; float4 c : COLOR; float2 t : TEXCOORD; };
struct O { float4 p : SV_Position; float4 c : COLOR; float2 t : TEXCOORD; };
O main(I i) { O o; o.p = mul(m, float4(i.p, 1.0)); o.c = i.c; o.t = i.t; return o; }
";
const SOLID: &str = "struct O { float4 p : SV_Position; float4 c : COLOR; float2 t : TEXCOORD; };
float4 main(O i) : SV_Target { return i.c; }
";
/// A soft disc: bright in the middle, gone at the edge.
const HALO: &str = "struct O { float4 p : SV_Position; float4 c : COLOR; float2 t : TEXCOORD; };
float4 main(O i) : SV_Target { float d = saturate(1.0 - length(i.t * 2.0 - 1.0)); return float4(i.c.rgb * d * d, 1.0); }
";

type Mat = [f32; 16];

/// Column-major product a·b.
fn mul(a: &Mat, b: &Mat) -> Mat {
    let mut out = [0.0; 16];
    for column in 0..4 {
        for row in 0..4 {
            out[column * 4 + row] = (0..4).map(|k| a[k * 4 + row] * b[column * 4 + k]).sum();
        }
    }
    out
}

fn cos_turns(turns: f32) -> f32 {
    orion_guest::sin_turns(turns + 0.25)
}

/// Scale, turn about Y then X, then move.
fn model(scale: f32, turn_y: f32, turn_x: f32, at: [f32; 3]) -> Mat {
    let (sy, cy, sx, cx) = (orion_guest::sin_turns(turn_y), cos_turns(turn_y), orion_guest::sin_turns(turn_x), cos_turns(turn_x));
    let y: Mat = [cy, 0.0, -sy, 0.0, 0.0, 1.0, 0.0, 0.0, sy, 0.0, cy, 0.0, 0.0, 0.0, 0.0, 1.0];
    let x: Mat = [1.0, 0.0, 0.0, 0.0, 0.0, cx, sx, 0.0, 0.0, -sx, cx, 0.0, 0.0, 0.0, 0.0, 1.0];
    let mut m = mul(&x, &y);
    m.iter_mut().take(12).for_each(|v| *v *= scale);
    m[12..15].copy_from_slice(&at);
    m
}

/// A camera at the origin looking down +z: depth 0 at `near`, 1 at `far`.
fn projection(aspect: f32, near: f32, far: f32) -> Mat {
    let focal = 1.8;
    let q = far / (far - near);
    [focal / aspect, 0.0, 0.0, 0.0, 0.0, focal, 0.0, 0.0, 0.0, 0.0, q, 1.0, 0.0, 0.0, -near * q, 0.0]
}

fn config() -> (u32, u32) {
    let mut values = [600u32, open_flags::VSYNC];
    let file = orion_guest::file_open("data:/scene.cfg", file_mode::READ);
    if file != 0 {
        let mut text = [0u8; 32];
        let len = orion_guest::file_read(file, &mut text).max(0) as usize;
        orion_guest::close(file);
        let words = text[..len].split(|b| b.is_ascii_whitespace()).filter(|w| !w.is_empty());
        for (slot, word) in values.iter_mut().zip(words) {
            if let Some(value) = core::str::from_utf8(word).ok().and_then(|w| w.parse().ok()) {
                *slot = value;
            }
        }
    }
    (values[0].clamp(1, 1_000_000), values[1])
}

const CUBES: u32 = 12;

#[unsafe(no_mangle)]
pub extern "C" fn orion_main() -> i32 {
    let (frames, flags) = config();
    let opened = unsafe { sys::orion_gfx_open(0, 0, flags) };
    if opened != status::OK {
        say!("scene: graphics did not open ({})", status::name(opened));
        return 2;
    }
    let solid = orion_guest::gfx_pipeline_with(VERTEX, SOLID, pf::DEPTH_TEST | pf::DEPTH_WRITE | pf::CULL_BACK);
    // Halos are hidden by nearer cubes but never hide anything themselves.
    let halo = orion_guest::gfx_pipeline_with(VERTEX, HALO, pf::DEPTH_TEST | pf::BLEND_ADDITIVE);

    // Eight corners shared by twelve triangles.
    let mut corners = [Vertex::default(); 8];
    for (i, corner) in corners.iter_mut().enumerate() {
        let bit = |n: usize| if i >> n & 1 == 1 { 1.0 } else { -1.0 };
        corner.position = [bit(0), bit(1), bit(2)];
        corner.color = [0.35 + 0.3 * (bit(0) + 1.0), 0.15 + 0.2 * (bit(1) + 1.0), 0.6 + 0.2 * (bit(2) + 1.0), 1.0];
    }
    // Clockwise seen from outside.
    let faces: [u32; 36] = [0, 2, 3, 0, 3, 1, 4, 5, 7, 4, 7, 6, 0, 4, 6, 0, 6, 2, 1, 3, 7, 1, 7, 5, 0, 1, 5, 0, 5, 4, 2, 6, 7, 2, 7, 3];
    let quad = [0u32, 1, 2, 0, 2, 3];
    let corner = |x: f32, y: f32| Vertex { position: [x, y, 0.0], color: [0.75, 0.2, 1.0, 1.0], uv: [(x + 1.0) / 2.0, (1.0 - y) / 2.0] };
    let cube_vertices = orion_guest::gfx_vertex_buffer(&corners);
    let cube_indices = orion_guest::gfx_index_buffer(&faces);
    let quad_vertices = orion_guest::gfx_vertex_buffer(&[corner(-1.0, -1.0), corner(-1.0, 1.0), corner(1.0, 1.0), corner(1.0, -1.0)]);
    let quad_indices = orion_guest::gfx_index_buffer(&quad);
    if [solid, halo, cube_vertices, cube_indices, quad_vertices, quad_indices].iter().any(|&id| id < 0) {
        say!("scene: set-up failed: pipelines {solid} {halo}, buffers {cube_vertices} {cube_indices} {quad_vertices} {quad_indices}");
        return 3;
    }
    let Some(memory) = orion_guest::alloc_slice::<u8>(CUBES as usize * 2 * 100 + 256) else { return 4 };

    let view = projection(16.0 / 9.0, 0.5, 40.0);
    let (mut shown, mut failed, mut stopped_by) = (0u32, 0u32, "the frame count");
    for frame in 0..frames {
        let beat = frame as f32 / 600.0;
        let mut commands = Commands::new(memory);
        commands.clear([0.024, 0.016, 0.043, 1.0]);
        commands.pipeline(solid as u32);
        commands.vertices(cube_vertices as u32);
        commands.indices(cube_indices as u32);
        // The cubes circle the middle of the scene, so the near ones pass in
        // front of the far ones.
        let place = |i: u32| {
            let around = beat + i as f32 / CUBES as f32;
            [4.2 * orion_guest::sin_turns(around), 1.1 * orion_guest::sin_turns(around * 2.0 + 0.1), 9.0 + 4.2 * cos_turns(around)]
        };
        for i in 0..CUBES {
            commands.constants(&mul(&view, &model(0.62, beat * 3.0 + i as f32 * 0.21, beat * 2.0 + i as f32 * 0.13, place(i))));
            commands.draw_indexed(36, 0, 1, 0);
        }
        commands.pipeline(halo as u32);
        commands.vertices(quad_vertices as u32);
        commands.indices(quad_indices as u32);
        for i in 0..CUBES {
            commands.constants(&mul(&view, &model(1.7, 0.0, 0.0, place(i))));
            commands.draw_indexed(6, 0, 1, 0);
        }
        let Some(bytes) = commands.bytes() else { return 5 };
        if orion_guest::gfx_submit(bytes) != status::OK {
            failed += 1;
        }
        match orion_guest::gfx_present() {
            Ok(stats) if stats.close_requested != 0 => {
                stopped_by = "the window being closed";
                break;
            }
            Ok(_) => shown += 1,
            Err(code) => {
                say!("scene: present failed on frame {frame}: {}", status::name(code));
                return 6;
            }
        }
        if orion_guest::input(0).is_some_and(|state| state.buttons & orion_guest::pad::BACK != 0) {
            stopped_by = "the BACK button";
            break;
        }
    }
    orion_guest::free_slice(memory);
    say!("scene: {shown} frames of {CUBES} cubes and {CUBES} halos, {failed} refused, stopped by {stopped_by}");
    if failed == 0 { 0 } else { 7 }
}
