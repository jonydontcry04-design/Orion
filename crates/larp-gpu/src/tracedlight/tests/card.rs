//! The passes on the card this machine has, over a small made-up scene: a wall ten metres off, and
//! what stands before it. Under `LARP_D3D12_DEBUG=1` the debug layer's errors fail them too.

use super::super::gpu::{Job, Shader, Source, Work};
use super::*;
use crate::hostmem::Pool;
use std::mem::ManuallyDrop;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

const SIDE: usize = 64;
const SIZE: [u32; 2] = [SIDE as u32; 2];
const WALL: f32 = 10.0;
const FLOAT: DXGI_FORMAT = DXGI_FORMAT_R16G16B16A16_FLOAT;
/// As the title packs a normal that faces the camera of `lens`.
const TOWARDS_US: [u8; 4] = [0xAB, 0x00, 0x08, 0x00];
const EMPTY: Triangle = [[900.0, -900.0, 0.0], [901.0, -900.0, 0.0], [900.0, -900.0, 1.0]];

type Triangle = [[f32; 3]; 3];

fn half(value: f32) -> u16 {
    let bits = value.to_bits();
    let exponent = (bits >> 23 & 0xff) as i32 - 112;
    if exponent <= 0 { 0 } else { (exponent as u16) << 10 | (bits >> 13 & 0x3ff) as u16 }
}

fn unhalf(half: u16) -> f32 {
    let (exponent, fraction) = (i32::from(half >> 10 & 0x1f), f32::from(half & 0x3ff));
    if exponent == 0 { fraction * 2f32.powi(-24) } else { (1.0 + fraction / 1024.0) * 2f32.powi(exponent - 15) }
}

fn halves(values: [f32; 4]) -> Vec<u8> {
    values.iter().flat_map(|&v| half(v).to_le_bytes()).collect()
}

/// The title's shared-exponent light.
fn shared([r, g, b]: [u32; 3], exponent: u32) -> Vec<u8> {
    (r | g << 9 | b << 18 | exponent << 27).to_le_bytes().to_vec()
}

fn shows(texture: &ID3D12Resource, format: DXGI_FORMAT) -> Source<'_> {
    Source { resource: texture, format }
}

/// The world's first coordinate where a ray through the middle of `column` meets the wall.
fn at_wall(column: usize) -> f32 {
    ((column as f32 + 0.5) / SIDE as f32 * 2.0 - 1.0) * WALL * 30f32.to_radians().tan()
}

fn depth_at(distance: f32) -> f32 {
    let [num, mul, add] = lens(SIZE).depth;
    (num / distance - add) / mul
}

struct Bench {
    host: &'static crate::host::Host,
    list: crate::host::HostList,
    alive: Vec<ID3D12Resource>,
    work: Work,
}

impl Bench {
    fn new() -> Self {
        let host = crate::host::host().expect("a D3D12 device");
        gpu::supported(&host.device).expect("ray tracing tier 1.1 and shader model 6.6");
        let list = host.new_list().unwrap();
        list.mark_work();
        Self { host, list, alive: Vec::new(), work: Work::new(host, SIZE).unwrap() }
    }

    fn copy(&self, to: &ID3D12Resource, from: &ID3D12Resource, buffer: &ID3D12Resource, format: DXGI_FORMAT, pitch: u32) {
        let place = |resource: &ID3D12Resource| {
            let held = ManuallyDrop::new(Some(resource.clone()));
            if resource == buffer {
                D3D12_TEXTURE_COPY_LOCATION {
                    pResource: held,
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                        PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                            Offset: 0,
                            Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                                Format: format,
                                Width: SIZE[0],
                                Height: SIZE[1],
                                Depth: 1,
                                RowPitch: pitch,
                            },
                        },
                    },
                }
            } else {
                D3D12_TEXTURE_COPY_LOCATION {
                    pResource: held,
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
                }
            }
        };
        let (to, from) = (place(to), place(from));
        // SAFETY: an open list and two live resources of one format and size.
        unsafe { self.list.list.CopyTextureRegion(&to, 0, 0, 0, &from, None) };
        for mut place in [to, from] {
            // SAFETY: each reference made above, given back once.
            unsafe { ManuallyDrop::drop(&mut place.pResource) };
        }
    }

    fn made(&mut self, desc: &D3D12_RESOURCE_DESC, state: D3D12_RESOURCE_STATES) -> ID3D12Resource {
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: a plain creation.
        unsafe { self.host.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, desc, state, None, &mut made) }
            .unwrap();
        let made = made.unwrap();
        self.alive.push(made.clone());
        made
    }

    fn picture(&mut self, format: DXGI_FORMAT, texel: impl Fn(usize, usize) -> Vec<u8>) -> ID3D12Resource {
        let bytes = texel(0, 0).len();
        let pitch = (SIDE * bytes).next_multiple_of(256);
        let (upload, data) = self.host.upload_buffer(Pool::Upload, (pitch * SIDE) as u64).unwrap();
        for y in 0..SIDE {
            let row: Vec<u8> = (0..SIDE).flat_map(|x| texel(x, y)).collect();
            // SAFETY: a row of the mapped buffer.
            unsafe { std::ptr::copy_nonoverlapping(row.as_ptr(), data.add(y * pitch), row.len()) };
        }
        let made = self.made(
            &D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: SIDE as u64,
                Height: SIDE as u32,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            },
            D3D12_RESOURCE_STATE_COPY_DEST,
        );
        self.copy(&made, &upload, &upload, format, pitch as u32);
        let ready = crate::host::transition(&made, D3D12_RESOURCE_STATE_COPY_DEST, gpu::READ);
        // SAFETY: the state the copy left it in.
        unsafe { self.list.list.ResourceBarrier(&[ready]) };
        self.alive.push(upload);
        made
    }

    /// Records the copy of a texture of the passes for [`Bench::finish`].
    fn read(&mut self, picture: &ID3D12Resource, format: DXGI_FORMAT, bytes: usize) -> Reading {
        let pitch = (SIDE * bytes).next_multiple_of(256);
        let (buffer, data) = self.host.shared_buffer(Pool::ReadBack, (pitch * SIDE) as u64).unwrap();
        let copied = D3D12_RESOURCE_STATE_COPY_SOURCE;
        // SAFETY: a texture that rests in `READ`.
        unsafe { self.list.list.ResourceBarrier(&[crate::host::transition(picture, gpu::READ, copied)]) };
        self.copy(&buffer, picture, &buffer, format, pitch as u32);
        // SAFETY: as above.
        unsafe { self.list.list.ResourceBarrier(&[crate::host::transition(picture, copied, gpu::READ)]) };
        self.alive.push(buffer);
        Reading { data, pitch, bytes }
    }

    fn structure(&mut self, inputs: &D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS) -> u64 {
        let device: ID3D12Device5 = self.host.device.cast().unwrap();
        let mut sizes = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
        // SAFETY: complete inputs.
        unsafe { device.GetRaytracingAccelerationStructurePrebuildInfo(inputs, &mut sizes) };
        let made = self.made(
            &D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: sizes.ResultDataMaxSizeInBytes.max(256),
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                ..Default::default()
            },
            D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
        );
        let scratch = self.host.uav_buffer(Pool::Bind, sizes.ScratchDataSizeInBytes.max(256)).unwrap();
        let list: ID3D12GraphicsCommandList4 = self.list.list.cast().unwrap();
        // SAFETY: live buffers of the sizes asked for; the barrier has the next build or ray wait.
        unsafe {
            let at = made.GetGPUVirtualAddress();
            let desc = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                DestAccelerationStructureData: at,
                Inputs: *inputs,
                SourceAccelerationStructureData: 0,
                ScratchAccelerationStructureData: scratch.GetGPUVirtualAddress(),
            };
            list.BuildRaytracingAccelerationStructure(&desc, None);
            list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
                ..Default::default()
            }]);
            self.alive.push(scratch);
            at
        }
    }

    fn filled<T: Copy>(&mut self, data: &[T]) -> u64 {
        let (buffer, to) = self.host.upload_buffer(Pool::Bind, size_of_val(data) as u64).unwrap();
        // SAFETY: a mapped buffer of this size.
        unsafe { std::ptr::copy_nonoverlapping(data.as_ptr().cast::<u8>(), to, size_of_val(data)) };
        // SAFETY: a live buffer.
        let at = unsafe { buffer.GetGPUVirtualAddress() };
        self.alive.push(buffer);
        at
    }

    /// A structure of one opaque instance that rays of `mask` meet.
    fn scene(&mut self, triangles: &[Triangle], mask: u32) -> u64 {
        let geometry = D3D12_RAYTRACING_GEOMETRY_DESC {
            Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
            Flags: D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE,
            Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                    VertexCount: triangles.len() as u32 * 3,
                    VertexFormat: DXGI_FORMAT_R32G32B32_FLOAT,
                    VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE {
                        StartAddress: self.filled(triangles),
                        StrideInBytes: 12,
                    },
                    ..Default::default()
                },
            },
        };
        let inputs = |kind, from| D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
            Type: kind,
            Flags: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE,
            NumDescs: 1,
            DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
            Anonymous: from,
        };
        let bottom = self.structure(&inputs(
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL,
            D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 { pGeometryDescs: &geometry },
        ));
        let one = 1f32.to_bits();
        let mut instance = [0u32; 16];
        [instance[0], instance[5], instance[10]] = [one; 3];
        instance[12] = mask << 24;
        [instance[14], instance[15]] = [bottom as u32, (bottom >> 32) as u32];
        let at = self.filled(&instance);
        self.structure(&inputs(
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL,
            D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 { InstanceDescs: at },
        ))
    }

    fn job<'a>(&'a mut self, reads: [Source<'a>; 3]) -> Job<'a> {
        Job { list: &self.list, host: self.host, work: &mut self.work, reads }
    }

    /// Runs what was recorded, and has the debug layer's say.
    fn finish(self) {
        self.list.close();
        self.host.wait_for_test(&[&self.list]);
        let Ok(queue) = self.host.device.cast::<ID3D12InfoQueue>() else { return };
        // SAFETY: plain queries; the storage is as long as the message.
        unsafe {
            for i in 0..queue.GetNumStoredMessages() {
                let mut len = 0usize;
                let _ = queue.GetMessage(i, None, &mut len);
                let mut storage = vec![0u64; len.div_ceil(8)];
                let message = storage.as_mut_ptr().cast::<D3D12_MESSAGE>();
                if len == 0 || queue.GetMessage(i, Some(message), &mut len).is_err() {
                    continue;
                }
                let grave = [D3D12_MESSAGE_SEVERITY_CORRUPTION, D3D12_MESSAGE_SEVERITY_ERROR];
                let text = std::ffi::CStr::from_ptr((*message).pDescription.cast()).to_string_lossy();
                assert!(!grave.contains(&(*message).Severity), "{text}");
            }
        }
    }
}

struct Reading {
    data: *const u8,
    pitch: usize,
    bytes: usize,
}

impl Reading {
    fn at(&self, x: usize, y: usize) -> Vec<u8> {
        // SAFETY: inside the mapped buffer, after the card filled it.
        unsafe { std::slice::from_raw_parts(self.data.add(y * self.pitch + x * self.bytes), self.bytes) }.to_vec()
    }

    fn halves(&self, x: usize, y: usize) -> Vec<f32> {
        self.at(x, y).chunks_exact(2).map(|b| unhalf(u16::from_le_bytes([b[0], b[1]]))).collect()
    }

    /// The first channel of the rows clear of the borders, at `column`.
    fn down(&self, column: usize) -> Vec<f32> {
        (8..SIDE - 8).map(|y| self.halves(column, y)[0]).collect()
    }
}

fn mean(values: &[f32]) -> f64 {
    values.iter().map(|&v| f64::from(v)).sum::<f64>() / values.len() as f64
}

fn spread(values: &[f32]) -> f64 {
    let middle = mean(values);
    (values.iter().map(|&v| (f64::from(v) - middle).powi(2)).sum::<f64>() / values.len() as f64).sqrt()
}

/// A wall that stands out of the one ten metres off, at `x`.
fn standing_out(x: f32) -> [Triangle; 2] {
    [
        [[x, 0.0, -50.0], [x, 10.5, -50.0], [x, 0.0, 50.0]],
        [[x, 10.5, -50.0], [x, 10.5, 50.0], [x, 0.0, 50.0]],
    ]
}

/// A sheet before the wall that faces it, from `edge` on.
fn sheet(y: f32, edge: f32, to: f32) -> Triangle {
    let [low, high] = if to > edge { [-400.0, 400.0] } else { [400.0, -400.0] };
    [[edge, y, low], [edge, y, high], [to, y, 0.0]]
}

/// A plain wall and its light, which every texel has.
fn wall(bench: &mut Bench, light: [f32; 4]) -> [ID3D12Resource; 3] {
    [
        bench.picture(DXGI_FORMAT_R32_FLOAT, |_, _| depth_at(WALL).to_le_bytes().to_vec()),
        bench.picture(DXGI_FORMAT_R8G8B8A8_UNORM, |_, _| TOWARDS_US.to_vec()),
        bench.picture(FLOAT, |_, _| halves(light)),
    ]
}

fn reads([depth, normal, light]: &[ID3D12Resource; 3]) -> [Source<'_>; 3] {
    [
        shows(depth, DXGI_FORMAT_R32_FLOAT),
        shows(normal, DXGI_FORMAT_R8G8B8A8_UNORM),
        shows(light, FLOAT),
    ]
}

/// The share of the hemisphere's light a wall at `distance` takes away.
fn corner(distance: f64, radius: f64) -> f64 {
    const N: usize = 64;
    let smooth = |a: f64, b: f64, x: f64| {
        let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    let mut sum = 0.0;
    for (i, j) in (0..N).flat_map(|i| (0..N).map(move |j| (i, j))) {
        let u = (i as f64 + 0.5) / N as f64;
        let towards = -u.sqrt() * (std::f64::consts::TAU * (j as f64 + 0.5) / N as f64).cos();
        let t = distance / towards;
        if towards > 1e-9 && t >= 0.02 && t < radius {
            sum += (1.0 - smooth(0.05, radius, t)) * smooth(0.0, 0.1, (1.0 - u).sqrt());
        }
    }
    sum / (N * N) as f64
}

#[test]
#[ignore = "requires a ray tracing tier 1.1 device"]
fn the_titles_light_is_copied_whole_without_a_ray() {
    let mut bench = Bench::new();
    let texel = |x: usize, y: usize| [64 + x as u32 * 6, 128 + y as u32 * 4, 256];
    let format = DXGI_FORMAT_R9G9B9E5_SHAREDEXP;
    let light = bench.picture(format, |x, y| shared(texel(x, y), 18));
    let depth = bench.picture(DXGI_FORMAT_R32_FLOAT, |_, _| vec![0; 4]);
    let normal = bench.picture(DXGI_FORMAT_R8G8B8A8_UNORM, |_, _| vec![0; 4]);
    let mut words = [0; WORDS];
    words[20..22].copy_from_slice(&SIZE);
    let reads = [
        shows(&depth, DXGI_FORMAT_R32_FLOAT),
        shows(&normal, DXGI_FORMAT_R8G8B8A8_UNORM),
        shows(&light, format),
    ];
    let made = bench.job(reads).copy_stock(Image::Light, &words).unwrap();
    let read = bench.read(&made, FLOAT, 8);
    assert_eq!(bench.work.made(), (1, 1), "one slot and one texture");
    bench.finish();
    for (x, y) in (0..SIDE).flat_map(|y| (0..SIDE).map(move |x| (x, y))) {
        let expected = texel(x, y).map(|m| m as f32 * 2f32.powi(18 - 24));
        assert_eq!(read.halves(x, y)[..3], expected, "({x}, {y})");
    }
}

#[test]
#[ignore = "requires a ray tracing tier 1.1 device"]
fn a_plain_wall_keeps_the_titles_light_to_the_last_bit() {
    let mut bench = Bench::new();
    let light = [0.6, 0.4, 0.25, 0.75];
    let wall = wall(&mut bench, light);
    let near = bench.scene(&[sheet(25.0, -50.0, 50.0)], 0xDA);
    let far = bench.scene(&[EMPTY], 0xDA);
    let params = Params::default();
    let words = frame(lens(SIZE), SIZE, &params).words();
    let whole = bench.job(reads(&wall)).full(Shader::Occlusion, [near, far], &words, true).unwrap();
    let whole = bench.read(&whole, FLOAT, 8);
    let (images, _) = bench.work.history.advance(1, 1);
    let words = frame(lens(SIZE), SIZE, &params.at_half()).words();
    let halved = bench.job(reads(&wall)).half_occlusion(near, images, &words).unwrap();
    let halved = bench.read(&halved, FLOAT, 8);
    bench.finish();
    for (x, y) in (0..SIDE).flat_map(|y| (0..SIDE).map(move |x| (x, y))) {
        assert_eq!(whole.at(x, y), halves(light), "whole ({x}, {y})");
        assert_eq!(halved.at(x, y), halves(light), "halved ({x}, {y})");
    }
}

#[test]
#[ignore = "requires a ray tracing tier 1.1 device"]
fn a_corner_darkens_as_much_as_it_should_and_the_filter_calms_it() {
    let x = at_wall(32);
    let column = 35;
    let distance = f64::from(at_wall(column) * 0.9995 - x);
    let mut taken = [const { Vec::<f32>::new() }; 3];
    for index in 0..32 {
        let mut bench = Bench::new();
        let wall = wall(&mut bench, [1.0; 4]);
        let near = bench.scene(&standing_out(x), 0xDA);
        let far = bench.scene(&[EMPTY], 0xDA);
        let params = Params::default();
        let words = Frame { index, ..frame(lens(SIZE), SIZE, &params) }.words();
        let mut readings = Vec::new();
        for filtered in [false, true] {
            let made = bench.job(reads(&wall)).full(Shader::Occlusion, [near, far], &words, filtered).unwrap();
            readings.push(bench.read(&made, FLOAT, 8));
        }
        let (images, _) = bench.work.history.advance(1, 1);
        let words = Frame { index, ..frame(lens(SIZE), SIZE, &params.at_half()) }.words();
        let made = bench.job(reads(&wall)).half_occlusion(near, images, &words).unwrap();
        readings.push(bench.read(&made, FLOAT, 8));
        bench.finish();
        for (all, reading) in taken.iter_mut().zip(readings) {
            all.extend(reading.down(column));
        }
    }
    let [raw, filtered, halved] = taken;
    let expected = corner(distance, 1.5);
    let measured = (1.0 - mean(&halved)) / 0.70;
    assert!((measured - expected).abs() < 0.02, "half resolution: {measured}, expected {expected}");
    // The whole one gives back part of what it takes, as light goes from wall to wall.
    let kept = mean(&raw);
    let least = 1.0 - 0.42 * corner(distance, 1.75);
    assert!(kept > least - 0.01 && kept < 0.99, "whole: {kept}, at least {least}");
    assert!((mean(&filtered) - kept).abs() < 0.02, "the filter keeps the light: {} {kept}", mean(&filtered));
    assert!(spread(&filtered) < 0.5 * spread(&raw), "{} {}", spread(&filtered), spread(&raw));
}

#[test]
#[ignore = "requires a ray tracing tier 1.1 device"]
fn occlusion_does_not_reach_over_an_edge() {
    let mut bench = Bench::new();
    let (near_z, far_z) = (5.0, 10.0);
    let depth = bench.picture(DXGI_FORMAT_R32_FLOAT, |x, y| {
        let alone = x == 48 && y == 32;
        depth_at(if x < 32 || alone { near_z } else { far_z }).to_le_bytes().to_vec()
    });
    let normal = bench.picture(DXGI_FORMAT_R8G8B8A8_UNORM, |_, _| TOWARDS_US.to_vec());
    let light = bench.picture(FLOAT, |_, _| halves([1.0; 4]));
    let surfaces = [depth, normal, light];
    let near = bench.scene(&[sheet(near_z - 0.12, 0.0, -400.0)], 0xDA);
    let far = bench.scene(&[EMPTY], 0xDA);
    let params = Params::default();
    let words = frame(lens(SIZE), SIZE, &params).words();
    let whole = bench.job(reads(&surfaces)).full(Shader::Occlusion, [near, far], &words, true).unwrap();
    let whole = bench.read(&whole, FLOAT, 8);
    let (images, _) = bench.work.history.advance(1, 1);
    let words = frame(lens(SIZE), SIZE, &params.at_half()).words();
    let halved = bench.job(reads(&surfaces)).half_occlusion(near, images, &words).unwrap();
    let halved = bench.read(&halved, FLOAT, 8);
    bench.finish();
    for (name, read) in [("whole", whole), ("halved", halved)] {
        assert!(read.down(32).iter().all(|v| (v - 1.0).abs() < 1e-3), "{name}: over the edge");
        assert!((read.halves(48, 32)[0] - 1.0).abs() < 1e-3, "{name}: the lone pixel");
        assert!(mean(&read.down(20)) < 0.9, "{name}: the near side is dark, {}", mean(&read.down(20)));
    }
}

#[test]
#[ignore = "requires a ray tracing tier 1.1 device"]
fn contact_shading_darkens_a_corner_alone_and_never_all_the_way() {
    let mut bench = Bench::new();
    let light = [0.6, 0.4, 0.25, 0.75];
    let wall = wall(&mut bench, light);
    let near = bench.scene(&standing_out(at_wall(32)), 0x58);
    let far = bench.scene(&[EMPTY], 0x58);
    let params = Params::default();
    let words = Frame { rays: Rays::Contact, ..frame(lens(SIZE), SIZE, &params) }.words();
    let made = bench.job(reads(&wall)).full(Shader::Contact, [near, far], &words, true).unwrap();
    let read = bench.read(&made, FLOAT, 8);
    bench.finish();
    let corner = read.down(33);
    assert!(mean(&corner) < 0.95 * 0.6 && corner.iter().all(|&v| v > 0.59 * 0.6), "{}", mean(&corner));
    for y in 0..SIDE {
        assert_eq!(read.at(60, y), halves(light), "far from it, row {y}");
    }
}

/// Towards us, so that what stands before the wall shades it.
const SUN: [f32; 3] = [0.0, -1.0, 0.0];

#[test]
#[ignore = "requires a ray tracing tier 1.1 device"]
fn the_suns_shadows_come_from_both_structures_and_the_sky_keeps_the_titles() {
    let mut bench = Bench::new();
    let sky = |y: usize| y < 8;
    let stock = |x: usize, y: usize| 40 + ((x + y * SIDE) * 7 % 200) as u8;
    let mask = DXGI_FORMAT_R8_UNORM;
    let depth = bench.picture(DXGI_FORMAT_R32_FLOAT, |_, y| {
        (if sky(y) { 0.0 } else { depth_at(WALL) }).to_le_bytes().to_vec()
    });
    let normal = bench.picture(DXGI_FORMAT_R8G8B8A8_UNORM, |_, _| TOWARDS_US.to_vec());
    let stocks = bench.picture(mask, |x, y| vec![stock(x, y)]);
    let reads = [shows(&depth, DXGI_FORMAT_R32_FLOAT), shows(&normal, DXGI_FORMAT_R8G8B8A8_UNORM), shows(&stocks, mask)];
    // On the left one before the wall; far behind the camera one over the upper half.
    let near = bench.scene(&[sheet(9.0, at_wall(24), -600.0)], 0xA0);
    let far = bench.scene(&[[[-900.0, -200.0, 0.0], [900.0, -200.0, 0.0], [0.0, -200.0, 900.0]]], 0xA0);
    let params = Params::default();
    // The far structure begins where the near one ends, short of what stands in it.
    let near_ends = NearSphere::of_live(150.0);
    let words = Frame { rays: Rays::Sun(SUN), near: near_ends, ..frame(lens(SIZE), SIZE, &params) }.words();
    let made = [false, true].map(|filtered| {
        let made = bench.job(reads).full(Shader::Sun, [near, far], &words, filtered).unwrap();
        bench.read(&made, mask, 1)
    });
    let split = Params { split_x: 0.25, ..params };
    let words = Frame { rays: Rays::Sun(SUN), ..frame(lens(SIZE), SIZE, &split) }.words();
    let halved = bench.job(reads).full(Shader::Sun, [near, far], &words, true).unwrap();
    let halved = bench.read(&halved, mask, 1);
    let kept = bench.job(reads).copy_stock(Image::Sun, &words).unwrap();
    let kept = bench.read(&kept, mask, 1);
    bench.finish();
    for (x, y) in (0..SIDE).flat_map(|y| (0..SIDE).map(move |x| (x, y))) {
        assert_eq!(kept.at(x, y), [stock(x, y)], "copied ({x}, {y})");
        for (filtered, read) in made.iter().enumerate() {
            let found = read.at(x, y)[0];
            match (x, y) {
                _ if sky(y) => assert_eq!(found, stock(x, y), "sky ({x}, {y})"),
                (..22, _) => assert_eq!(found, 0, "behind the near one ({x}, {y}) {filtered}"),
                (28.., ..24) => assert_eq!(found, 0, "behind the far one ({x}, {y}) {filtered}"),
                (28.., 40..) => assert_eq!(found, 255, "in the sun ({x}, {y}) {filtered}"),
                _ => {}
            }
        }
        if x < 16 {
            assert_eq!(halved.at(x, y), [stock(x, y)], "left of the divider ({x}, {y})");
        }
    }
}
