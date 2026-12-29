use super::memory::Room;
use super::*;
use std::collections::HashMap;

// ---------------------------------------------------------------- the choices

#[test]
fn the_choices_are_told_apart_by_what_they_trace() {
    assert_eq!(Profile::default(), Profile::Off);
    assert_eq!(Profile::ALL.map(Profile::name), ["off", "lite", "balanced", "high", "ultra"]);
    for (i, profile) in Profile::ALL.into_iter().enumerate() {
        assert_eq!((profile as usize, Profile::of(i as u8)), (i, profile));
    }
    assert_eq!(Profile::of(200), Profile::Off);
    // Each step up sends at least as many rays and looks farther, and none is another by name only.
    let work = |p: Profile| {
        let c = p.control();
        let fresh = c.samples * if c.half { 1 } else { 2 };
        (fresh, c.bounces, c.picks, c.cells, c.reach as u32, c.spread)
    };
    for pair in Profile::ALL[1..].windows(2) {
        let (a, b) = (work(pair[0]), work(pair[1]));
        assert!(a.0 <= b.0 && a.1 < b.1 && a.2 <= b.2 && a.3 < b.3 && a.4 < b.4 && a.5 <= b.5, "{pair:?}: {a:?} {b:?}");
    }
    assert!(!Profile::Lite.panes() && Profile::Balanced.panes());
    assert!(Profile::ALL[1..].iter().all(|p| p.control().bounces >= 2), "path tracing bounces");
}

#[test]
fn the_variable_wins_and_a_wrong_one_does_not_count() {
    let with = |value: &'static str| at_start(move |name| (name == "LARP_PATH_TRACING").then(|| value.to_owned()));
    assert_eq!(at_start(|_| None), None);
    assert_eq!(with("lite"), Some(Profile::Lite));
    assert_eq!(with(" Ultra "), Some(Profile::Ultra));
    assert_eq!([with("off"), with("0"), with("")], [Some(Profile::Off); 3]);
    assert_eq!(with("full"), None);
}

#[test]
fn the_variables_for_tests_change_what_they_name() {
    let read = |name: &str| match name {
        "LARP_PT_SPLIT_X" => Some("0.5".to_owned()),
        "LARP_PT_TUNE" => Some("bounces=99 glass=2, sun=0 nonsense=1 reach=nan".to_owned()),
        "LARP_PT_DENOISE" => Some("0".to_owned()),
        _ => None,
    };
    let start = Profile::High.control();
    let c = start.with_env(true, read);
    assert_eq!((c.split, c.bounces, c.glass, c.sun, c.reach, c.spread), (0.5, 8, 2, 0.0, start.reach, 0));
    assert_eq!(start.with_env(false, read).glass, 0, "no memory for glass, no passes over it");
    assert_eq!(start.with_env(true, |_| None), start);
    // Beside the title's own picture all of its light is needed.
    assert_eq!(cut_of(&c, whole_of(&c)), 0);
    assert_eq!(cut_of(&start, whole_of(&start)), 3);
    assert_eq!(cut_of(&start, 0), 0, "nothing of the title's is left out while ours is not there");
}

#[test]
fn a_budget_lowers_the_work_and_gives_it_back() {
    let budget = Some(10.0);
    assert_eq!(config::step_for(0, 9.0, budget), 0);
    assert_eq!(config::step_for(0, 11.0, budget), 1);
    assert_eq!(config::step_for(config::STEPS, 30.0, budget), config::STEPS);
    assert_eq!(config::step_for(2, 7.0, budget), 2, "not at once back to what was too much");
    assert_eq!(config::step_for(2, 5.0, budget), 1);
    assert_eq!(config::step_for(3, 500.0, None), 0);
    for profile in &Profile::ALL[1..] {
        let c = profile.control();
        assert_eq!(c.lowered(0), c);
        let low = c.lowered(config::STEPS);
        assert!(low.bounces >= 2 && low.bounces <= c.bounces && low.samples == 1 && low.half && low.cells < c.cells && low.spread == c.spread);
    }
    assert_eq!((Profile::Lite.budget().is_some(), Profile::Ultra.budget()), (true, None));
}

#[test]
fn the_menu_is_told_why_it_is_not_active() {
    use state::{NO_MEMORY, Seen};
    let seen = Seen { asked: Profile::High, running: Profile::High, armed: Ok(()), traced: true, refused: None };
    let told = seen.told();
    assert_eq!((told.active, told.reason), (Profile::High, None));
    let told = Seen { refused: Some(NO_MEMORY), ..seen }.told();
    assert_eq!((told.active, told.reason), (Profile::Off, Some(NO_MEMORY)));
    assert!(Seen { traced: false, ..seen }.told().reason.is_some());
    assert_eq!(Seen { armed: Err("no card"), traced: false, running: Profile::Off, ..seen }.told().reason, Some("no card"));
    assert_eq!(Seen { asked: Profile::Off, running: Profile::Off, armed: Err("x"), traced: false, refused: None }.told().reason, None);
}

/// Nothing in this process armed it: every hook lets the title's work through.
#[test]
fn off_takes_nothing_and_leaves_nothing_out() {
    assert!(!enabled());
    assert!(!takes_world(GATHER_A) && takes(GATHER_A) && !takes("0000000000000000"));
    assert_eq!(identity(), None);
    assert!(memory::world().is_none());
    assert_eq!(CUT.load(Relaxed) | WHOLE.load(Relaxed), 0);
}

#[test]
fn the_words_are_where_the_shaders_read_them() {
    let c = Profile::Balanced.control();
    let w = words(&c, 15, 3, true);
    assert_eq!((w[0], w[1], w[6] & 255, w[6] >> 16 & 31, w[7]), (4, 1, 15, 3, 1));
    assert_eq!(w[14] & (config::CACHE | config::GRID | config::HINTED | CLEAN | config::HALF), config::CACHE | config::GRID | config::HINTED | CLEAN);
    // (BUDGET: 64 cells a unit, which has to stay below TODO_MAX.)
    assert!(Profile::ALL.iter().all(|p| u64::from(p.control().cells * 16 * 64) <= memory::TODO));
    assert_eq!((w[15] >> 8 & 4095) * 64, c.cells * 1024);
    let trace = include_str!("shaders/trace.hlsl");
    for (name, bit) in [("USE_CACHE", config::CACHE), ("REFERENCE", config::REFERENCE), ("HALF_OF_THEM", config::HALF), ("USE_GRID", config::GRID),
        ("USE_HINTS", config::HINTED), ("USE_CLEAN", CLEAN), ("EARLY", EARLY)] {
        assert!(trace.contains(&format!("#define {name} (tune & {bit:#x}u)")), "{name}");
    }
}

// ----------------------------------------------------------------- the layout

/// The `#define`s and the one-line functions of `shared.hlsli` that say where things lie.
struct Layout {
    names: HashMap<String, (Vec<String>, String)>,
}
impl Layout {
    fn read(room: Room) -> Layout {
        let text = include_str!("shaders/shared.hlsli");
        let mut names = HashMap::new();
        for line in text.lines().map(|l| l.split("//").next().unwrap().trim()) {
            if let Some(rest) = line.strip_prefix("#define ") {
                if let Some((name, body)) = rest.split_once(' ').filter(|(name, _)| !name.contains('(')) {
                    names.insert(name.to_owned(), (Vec::new(), body.trim().to_owned()));
                }
            } else if let Some((name, rest)) = line.strip_prefix("uint ").and_then(|l| l.split_once('('))
                && let Some((args, body)) = rest.split_once(") { return ").and_then(|(a, b)| Some((a, b.strip_suffix("; }")?)))
            {
                let args = args.split(',').map(|a| a.trim().split(' ').next_back().unwrap().to_owned()).collect();
                names.insert(name.to_owned(), (args, body.to_owned()));
            }
        }
        for (name, value) in [("PIXELS", u64::from(room.pixels)), ("CELLS", 1 << room.cells_log2), ("PANES", if room.panes { room.pixels.into() } else { 0 }),
            ("RAYS", u64::from(room.pixels) * if room.word() & 64 != 0 { 4 } else { 2 })] {
            names.insert(name.to_owned(), (Vec::new(), value.to_string()));
        }
        Layout { names }
    }
    fn at(&self, expression: &str) -> u64 {
        let tokens = tokens(expression);
        let mut rest = &tokens[..];
        let value = self.sum(&mut rest, &HashMap::new());
        assert!(rest.is_empty(), "{expression}: {rest:?}");
        value
    }
    fn sum(&self, t: &mut &[String], own: &HashMap<String, u64>) -> u64 {
        let mut value = self.product(t, own);
        while let Some(sign @ ("+" | "-")) = t.first().map(String::as_str) {
            *t = &t[1..];
            let other = self.product(t, own);
            value = if sign == "+" { value + other } else { value - other };
        }
        value
    }
    fn product(&self, t: &mut &[String], own: &HashMap<String, u64>) -> u64 {
        let mut value = self.one(t, own);
        while let Some(sign @ ("*" | "/")) = t.first().map(String::as_str) {
            *t = &t[1..];
            let other = self.one(t, own);
            value = if sign == "*" { value * other } else { value / other };
        }
        value
    }
    fn one(&self, t: &mut &[String], own: &HashMap<String, u64>) -> u64 {
        let word = t[0].clone();
        *t = &t[1..];
        if word == "(" {
            let value = self.sum(t, own);
            assert_eq!(t[0], ")");
            *t = &t[1..];
            return value;
        }
        if word.starts_with(|c: char| c.is_ascii_digit()) {
            let word = word.trim_end_matches('u');
            return word.strip_prefix("0x").map_or_else(|| word.parse(), |hex| u64::from_str_radix(hex, 16)).unwrap();
        }
        if let Some(value) = own.get(&word) {
            return *value;
        }
        let (args, body) = self.names.get(&word).unwrap_or_else(|| panic!("{word} is not told"));
        let mut given = HashMap::new();
        if !args.is_empty() {
            assert_eq!(t[0], "(");
            for arg in args {
                *t = &t[1..];
                given.insert(arg.clone(), self.sum(t, own));
            }
            assert_eq!(t[0], ")");
            *t = &t[1..];
        }
        let tokens = tokens(body);
        let mut rest = &tokens[..];
        let value = self.sum(&mut rest, &given);
        assert!(rest.is_empty(), "{word}: {rest:?}");
        value
    }
}
fn tokens(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut word = false;
    for c in text.chars() {
        let part = c.is_ascii_alphanumeric() || c == '_';
        if part && word {
            out.last_mut().unwrap().push(c);
        } else if !c.is_whitespace() {
            out.push(c.to_string());
        }
        word = part;
    }
    out
}

/// The areas in their order, each with the last byte anything of it takes by the shaders' own
/// functions, and that Rust's length of the buffer is theirs. (After `pt/check.py` of VIPT.)
#[test]
fn the_areas_follow_each_other_and_end_where_the_buffer_does() {
    let sizes = [[640, 360], [1280, 720], [1707, 960], [1920, 1080], [2560, 1440]];
    for (size, profile) in sizes.into_iter().flat_map(|s| Profile::ALL[1..].iter().map(move |p| (s, *p))) {
        let room = profile.room(size).unwrap();
        assert!(size[0].next_multiple_of(8) * size[1].next_multiple_of(8) <= room.pixels);
        let l = Layout::read(room);
        let tiles = u64::from(size[0].div_ceil(8)) * u64::from(size[1].div_ceil(8));
        assert!(tiles <= l.at("PIXELS / 64"));
        let areas = [
            ("OFF_FG", "PIXELS * 16"), ("OFF_LIGHT", "PIXELS * 8"), ("OFF_GLOW", "PIXELS * 8"), ("OFF_THRU", "PIXELS * 4"), ("OFF_SUN", "PIXELS * 4"),
            ("OFF_LEAF", "PIXELS / 16"), ("OFF_GONE", "4096"), ("OFF_CLOUD", "CLOUD_N * CLOUD_N * 8"), ("OFF_FINE", "FINE_N * FINE_N * 8"),
            ("OFF_CLIP", "256 * 256"), ("OFF_FOG", "64 + FOG_CELLS * 16"), ("OFF_GRID", "48 * 48 * 12 * 32"), ("OFF_SLOT", "1088"),
            ("OFF_PATHS", "PIXELS * 32"), ("OFF_ENDS", "PIXELS * 8"), ("OFF_HELD", "PIXELS * 16"), ("OFF_CACHE", "256"), ("OFF_KEY", "CELLS * 4"),
            ("OFF_ASKED", "CELLS * 4"), ("OFF_PLACE", "CELLS * 16"), ("OFF_LIT", "CELLS * 32"), ("OFF_TODO", "TODO_MAX * 4"), ("OFF_RAYS", "64 + RAYS * 16"),
            ("OFF_STUFF", "PIXELS * 4"), ("OFF_HINT", "HINTS * 16"), ("OFF_HINT_WAY", "HINTS * 512"), ("OFF_HINT_NEW", "HINTS * 512"),
            ("OFF_HINTED", "PIXELS * 4"), ("OFF_HINT_CUT", "HINTS * 32"), ("OFF_SEEN", "256 + PIXELS / 64 * 256"), ("OFF_EVEN", "PIXELS / 64 * 48"),
            ("OFF_READY", "17664"), ("OFF_SHORE", "131072"), ("OFF_SHORE_WIDE", "2048"), ("OFF_GLASS", "256 + PANES * 36"), ("OFF_FIT", "PIXELS / 64 * 8"),
            ("OFF_NAME", "4096"), ("OFF_RISE", "16 + PIXELS / 64 * 16"), ("OFF_WATER", "256 + PANES * 16"), ("OFF_FROM", "TODO_MAX * 16"),
            ("OFF_FIRST", "TODO_MAX * 8"), ("OFF_CLEAN", "256"), ("OFF_PAST", "PIXELS * 56"), ("OFF_MOVED", "PIXELS * 8"), ("OFF_SHONE", "PIXELS * 8"), ("OFF_END", "0"),
        ];
        let mut end = 65536;
        for (name, length) in areas {
            let at = l.at(name);
            assert!(at >= end && at.is_multiple_of(4), "{name} at {at} begins before {end} ({room:?})");
            end = at + l.at(length);
        }
        assert_eq!(l.at("OFF_END"), room.bytes(), "{room:?}");
        assert!(room.bytes() < 1 << 32, "a shader's address has 32 bits");
        // The last of each kind lies in its own area.
        for (last, bytes, end) in [
            ("pathAt(PIXELS - 1, 1)", 16, "OFF_ENDS"), ("endAt(PIXELS - 1, 1)", 4, "OFF_HELD"), ("heldAt(PIXELS - 1, 1)", 8, "OFF_CACHE"),
            ("rayAt(RAYS - 1)", 8, "foundAt(0)"), ("foundAt(RAYS - 1)", 8, "OFF_STUFF"), ("stuffAt(PIXELS - 1)", 4, "OFF_HINT"),
            ("cleanAt(PIXELS - 1, 1)", 16, "OFF_STUFF"), ("pastLight(PIXELS - 1, 1)", 8, "pastGlow(0, 0)"), ("pastGlow(PIXELS - 1, 1)", 8, "pastThru(0, 0)"),
            ("pastThru(PIXELS - 1, 1)", 4, "pastSquare(0, 0)"), ("pastSquare(PIXELS - 1, 1)", 4, "pastFace(0, 0)"), ("pastFace(PIXELS - 1, 1)", 4, "OFF_MOVED"),
            ("thruAt(PIXELS - 1, 1)", 4, "OFF_SHONE"), ("shoneAt(PIXELS - 1, 1)", 4, "OFF_END"),
        ] {
            assert!(l.at(last) + bytes <= l.at(end), "{last} runs into {end}");
        }
    }
    let l = Layout::read(Room::of([1280, 720], 18, false, false).unwrap());
    assert_eq!((l.at("TODO_MAX"), l.at("HINTS")), (memory::TODO, memory::HINTS));
}

#[test]
fn memory_goes_by_the_picture() {
    let mb = |size, profile: Profile| profile.room(size).unwrap().bytes() >> 20;
    for profile in &Profile::ALL[1..] {
        eprintln!("{}: {} MB at 1280 x 720, {} MB at 1920 x 1080", profile.name(), mb([1280, 720], *profile), mb([1920, 1080], *profile));
    }
    assert!(mb([1280, 720], Profile::Lite) <= 260, "{}", mb([1280, 720], Profile::Lite));
    assert!(mb([1280, 720], Profile::Ultra) <= 340);
    assert!(mb([1920, 1080], Profile::Ultra) <= 650, "as the option's text says");
    assert_eq!(Room::of([0, 720], 18, false, false), None);
    assert_eq!(Room::of([7680, 4320], 18, false, false), None, "more pixels than a ray's word has bits for");
}

/// `compile_shaders.sh` makes each of the shaders there are, and no other lies about.
#[test]
fn every_shader_is_one_the_script_makes() {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/pathtracing/shaders");
    let script = include_str!("shaders/compile_shaders.sh");
    let list = script.split("jobs='").nth(1).unwrap().split('\'').next().unwrap();
    let built = std::fs::read_dir(&folder).unwrap().filter(|f| f.as_ref().unwrap().path().extension().is_some_and(|e| e == "dxil")).count();
    let jobs: Vec<&str> = list.lines().filter(|l| !l.is_empty()).map(|l| l.split(' ').nth(2).unwrap()).collect();
    assert_eq!(built, jobs.len());
    for name in jobs {
        let code = std::fs::read(folder.join(format!("{name}.dxil"))).unwrap();
        assert_eq!(&code[..4], b"DXBC", "{name}");
    }
}

// ------------------------------------------------------------------- the card

/// Runs lists of ours on the card and waits for each.
struct Bench {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    pool: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList4,
    fence: ID3D12Fence,
    done: u64,
    heap: ID3D12DescriptorHeap,
    queries: ID3D12QueryHeap,
    hz: f64,
}

fn buffer(device: &ID3D12Device, size: u64, heap: D3D12_HEAP_TYPE, flags: D3D12_RESOURCE_FLAGS, state: D3D12_RESOURCE_STATES) -> ID3D12Resource {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain creation.
    unsafe { device.CreateCommittedResource(&D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() }, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made) }.unwrap();
    made.unwrap()
}
fn upload(device: &ID3D12Device, words: &[u32]) -> ID3D12Resource {
    let up = buffer(device, words.len().max(1) as u64 * 4, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_GENERIC_READ);
    let mut at = std::ptr::null_mut();
    // SAFETY: a mapped buffer of that many words.
    unsafe {
        up.Map(0, None, Some(&mut at)).unwrap();
        std::ptr::copy_nonoverlapping(words.as_ptr(), at.cast::<u32>(), words.len());
    }
    up
}
const MARKS: u32 = 128;

impl Bench {
    fn new() -> Bench {
        let host = crate::host::host().expect("D3D12 host");
        let device = host.device.clone();
        // SAFETY: plain creations.
        unsafe {
            let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).unwrap();
            let pool: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
            let list: ID3D12GraphicsCommandList4 = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &pool, None).unwrap();
            list.Close().unwrap();
            let desc = D3D12_DESCRIPTOR_HEAP_DESC {
                Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, NumDescriptors: 64, Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, NodeMask: 0,
            };
            let heap: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&desc).unwrap();
            let mut queries: Option<ID3D12QueryHeap> = None;
            device.CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: MARKS, NodeMask: 0 }, &mut queries).unwrap();
            let hz = queue.GetTimestampFrequency().unwrap() as f64;
            Bench { fence: device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap(), done: 0, device, queue, pool, list, heap, queries: queries.unwrap(), hz }
        }
    }

    /// Records with `work`, runs it and waits; what it took by the names it marks.
    fn go(&mut self, work: impl FnOnce(&ID3D12GraphicsCommandList4, &dyn Fn(&'static str))) -> Vec<(&'static str, f64)> {
        let names = std::cell::RefCell::new(Vec::new());
        let back = buffer(&self.device, u64::from(MARKS) * 8, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST);
        // SAFETY: the last run has been waited for; what is recorded outlives the wait.
        unsafe {
            self.pool.Reset().unwrap();
            self.list.Reset(&self.pool, None).unwrap();
            self.list.SetDescriptorHeaps(&[Some(self.heap.clone())]);
            work(&self.list, &|name| {
                self.list.EndQuery(&self.queries, D3D12_QUERY_TYPE_TIMESTAMP, names.borrow().len() as u32);
                names.borrow_mut().push(name);
            });
            let names = names.into_inner();
            let count = names.len() as u32 + 1;
            self.list.EndQuery(&self.queries, D3D12_QUERY_TYPE_TIMESTAMP, count - 1);
            self.list.ResolveQueryData(&self.queries, D3D12_QUERY_TYPE_TIMESTAMP, 0, count, &back, 0);
            self.list.Close().unwrap();
            self.queue.ExecuteCommandLists(&[Some(self.list.cast().unwrap())]);
            self.done += 1;
            self.queue.Signal(&self.fence, self.done).unwrap();
            self.fence.SetEventOnCompletion(self.done, windows::Win32::Foundation::HANDLE::default()).unwrap();
            self.device.GetDeviceRemovedReason().expect("the card held");
            let mut at = std::ptr::null_mut();
            back.Map(0, None, Some(&mut at)).unwrap();
            let ticks = std::slice::from_raw_parts(at.cast::<u64>(), count as usize);
            names.iter().zip(ticks.windows(2)).map(|(n, t)| (*n, (t[1] - t[0]) as f64 * 1000.0 / self.hz)).collect()
        }
    }

    fn write(&mut self, to: &ID3D12Resource, parts: &[(u64, &[u32])]) {
        let ups: Vec<_> = parts.iter().map(|(at, words)| (*at, upload(&self.device, words), words.len() as u64 * 4)).collect();
        // SAFETY: open list, buffers that outlive the wait.
        self.go(|l, _| ups.iter().for_each(|(at, up, size)| unsafe { l.CopyBufferRegion(to, *at, up, 0, *size) }));
    }
    fn read(&mut self, from: &ID3D12Resource, at: u64, words: usize) -> Vec<u32> {
        let back = buffer(&self.device, words as u64 * 4, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST);
        // SAFETY: as in `write`; the copy is done when it is mapped.
        self.go(|l, _| unsafe { l.CopyBufferRegion(&back, 0, from, at, words as u64 * 4) });
        let mut mapped = std::ptr::null_mut();
        unsafe {
            back.Map(0, None, Some(&mut mapped)).unwrap();
            std::slice::from_raw_parts(mapped.cast::<u32>(), words).to_vec()
        }
    }
}

fn half(v: f32) -> u32 {
    if v <= 0.0 {
        return 0;
    }
    let bits = v.to_bits() as i32;
    let e = (bits >> 23) - 127 + 15;
    if e <= 0 { (v * 16_777_216.0) as u32 } else if e >= 31 { 0x7bff } else { (e as u32) << 10 | (bits as u32 >> 13 & 1023) }
}
fn real(v: u32) -> f32 {
    let (e, m) = (v >> 10 & 31, (v & 1023) as f32);
    let size = if e == 31 { f32::NAN } else if e == 0 { m / 16_777_216.0 } else { (1.0 + m / 1024.0) * (e as f32 - 15.0).exp2() };
    if v & 0x8000 != 0 { -size } else { size }
}
fn halves(rgb: [f32; 3], a: f32) -> [u32; 2] {
    [half(rgb[0]) | half(rgb[1]) << 16, half(rgb[2]) | half(a) << 16]
}
fn lights(words: &[u32]) -> Vec<[f32; 3]> {
    words.chunks_exact(2).map(|v| [real(v[0] & 0xffff), real(v[0] >> 16), real(v[1] & 0xffff)]).collect()
}
fn luminance(c: [f32; 3]) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}
fn normal(n: [f32; 3]) -> u32 {
    let l = n.iter().map(|v| v.abs()).sum::<f32>();
    let n = n.map(|v| v / l);
    let sign = |v: f32| if v >= 0.0 { 1.0 } else { -1.0 };
    let e = if n[2] < 0.0 { [(1.0 - n[1].abs()) * sign(n[0]), (1.0 - n[0].abs()) * sign(n[1])] } else { [n[0], n[1]] };
    let q = e.map(|v| ((v * 0.5 + 0.5).clamp(0.0, 1.0) * 65535.0).round() as u32);
    q[0] | q[1] << 16
}
/// A picture of what the test saw, where `ORION_PT_PICTURES` names a folder.
fn picture_of(name: &str, [w, h]: [u32; 2], pixels: &[[f32; 3]]) {
    let Some(folder) = std::env::var_os("ORION_PT_PICTURES") else { return };
    let row = (w * 3).next_multiple_of(4);
    let mut bytes = Vec::with_capacity((54 + row * h) as usize);
    bytes.extend(b"BM");
    bytes.extend([54 + row * h, 0, 54, 40, w, h, 1 | 24 << 16, 0, row * h, 0, 0, 0, 0].iter().flat_map(|v| v.to_le_bytes()));
    for y in (0..h).rev() {
        let line = &pixels[(y * w) as usize..((y + 1) * w) as usize];
        let tone = |v: f32| ((v / (v + 0.6)).max(0.0).powf(1.0 / 2.2) * 255.0) as u8;
        bytes.extend(line.iter().flat_map(|c| [tone(c[2]), tone(c[1]), tone(c[0])]));
        bytes.resize(bytes.len() + (row - w * 3) as usize, 0);
    }
    std::fs::write(std::path::Path::new(&folder).join(format!("{name}.bmp")), bytes).unwrap();
}

// ---------------------------------------------------- the denoiser, by itself

/// A slab before a wall, seen by a camera that goes sideways or a slab that does: noise that has
/// the right mean falls away, and where the wall comes out from behind the slab it is as bright as
/// the rest of it, without a trail.
#[test]
#[ignore = "run alone on a hardware adapter"]
fn the_denoiser_finds_the_light_and_leaves_no_trail() {
    const SIZE: [u32; 2] = [320, 180];
    let [w, h] = SIZE;
    let room = Room::of(SIZE, 18, false, false).unwrap();
    let layout = Layout::read(room);
    let at = |what: &str| layout.at(what);
    let mut bench = Bench::new();
    let host = crate::host::host().unwrap();
    let own = Own::new().expect("every pipeline");
    let mut seed = 1u32;
    let mut random = move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        seed as f32 / 4_294_967_296.0
    };
    // (camera that moves, slab that moves), in metres a frame
    for (name, camera_goes, slab_goes) in [("camera", 0.05f32, 0.0f32), ("slab", 0.0, 0.05), ("still", 0.0, 0.0)] {
        let world = host.uav_buffer(crate::hostmem::Pool::RayTracing, room.bytes()).unwrap();
        memory::begin(host, &world, room).unwrap();
        let control = Control { spread: 4, ..Control::START };
        let words = words(&control, 15, 0, false);
        // Depth, light, whether slab, by the picture's place at a frame.
        let look = |x: u32, frame: u32| {
            let ndc = (x as f32 + 0.5) / w as f32 * 2.0 - 1.0;
            let place = ndc * 3.0 + camera_goes * frame as f32 - slab_goes * frame as f32;
            if (-1.0..0.5).contains(&place) { (3.0f32, 0.15f32, true) } else { (10.0, 1.0, false) }
        };
        const FRAMES: u32 = 30;
        let n = (w * h) as usize;
        let mut raw = 0.0;
        for frame in 1..=FRAMES {
            let tick = frame + 1;
            let f = f32::to_bits;
            let mut head = [0u32; 80];
            head[0] = tick;
            head[2..4].copy_from_slice(&[room.pixels, room.word()]);
            head[4..6].copy_from_slice(&SIZE);
            for side in 0..2 {
                let then = if tick & 1 == side { frame } else { frame - 1 };
                let v = [f(1.0), 0, 0, f(1.0), 0, 0, f(0.5625), 0, 0, f(1.0), 0, 0, f(camera_goes * then as f32), 0, 0, 0];
                head[32 + side as usize * 24..][..16].copy_from_slice(&v);
            }
            let (mut face, mut light, mut moved) = (Vec::with_capacity(n * 4), Vec::with_capacity(n * 2), Vec::with_capacity(n));
            raw = 0.0;
            for y in 0..h {
                for x in 0..w {
                    let (z, truth, slab) = look(x, frame);
                    // One in eight finds eight times the light: what a path tracer's noise is like.
                    let found = if random() < 0.125 { truth * 8.0 } else { 0.0 };
                    raw += (found - truth).powi(2) / truth.powi(2);
                    face.extend([f(z), normal([0.0, -1.0, 0.0]), 128, 0x0080_0080]);
                    light.extend(halves([found; 3], 0.0));
                    let went = camera_goes - if slab { slab_goes } else { 0.0 };
                    let was = [x as f32 + went / z * 0.5 * w as f32, y as f32].map(|v| ((v + 512.0) * 8.0).round() as u32);
                    moved.push(was[0] | was[1] << 16);
                }
            }
            let glow: Vec<u32> = light.chunks_exact(2).flat_map(|v| [v[0], v[1] | half(5.0) << 16]).collect();
            let none = vec![u32::MAX; n];
            // (996: light may be remembered as long as anybody likes)
            bench.write(&world, &[
                (0, &head), (996, &[f(512.0)]), (at("OFF_FG"), &face), (at("OFF_LIGHT"), &light), (at("OFF_GLOW"), &glow), (at("OFF_THRU"), &none),
                (at("OFF_MOVED"), &moved), (at("OFF_CLEAN"), &[tick]),
            ]);
            bench.go(|l, mark| unsafe {
                l.SetComputeRootSignature(&own.root);
                l.SetComputeRootUnorderedAccessView(1, world.GetGPUVirtualAddress());
                l.SetComputeRoot32BitConstants(0, 16, words.as_ptr().cast(), 0);
                own.clean(l, groups(SIZE), control.spread, mark);
            });
        }
        let said = bench.read(&world, at("OFF_CLEAN"), 3);
        assert_eq!(said[1], FRAMES + 1, "the light of this frame is said to be clean");
        let clean = bench.read(&world, at(&format!("cleanAt(0, {})", said[2])), n * 4);
        for (what, from) in [("light", 0), ("mirrored", 2)] {
            let seen: Vec<[f32; 3]> = clean.chunks_exact(4).flat_map(|v| lights(&v[from..from + 2])).collect();
            picture_of(&format!("denoiser-{name}-{what}"), SIZE, &seen);
            assert!(seen.iter().flatten().all(|v| v.is_finite() && *v >= 0.0));
            // The error of all, and of what came out from behind the slab in the last six frames.
            let (mut all, mut fresh, mut count, mut sum) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
            for (i, c) in seen.iter().enumerate() {
                let x = i as u32 % w;
                let truth = look(x, FRAMES).1;
                all += (c[0] - truth).powi(2) / truth.powi(2);
                sum += c[0] / truth;
                let back = |frames: u32| {
                    let z = 10.0;
                    let then = x as f32 + camera_goes * frames as f32 / z * 0.5 * w as f32;
                    then >= 0.0 && then < w as f32 && look(then as u32, FRAMES - frames).2
                };
                if !look(x, FRAMES).2 && (2..6).any(back) {
                    fresh += c[0] - truth;
                    count += 1.0;
                }
            }
            let (before, after) = ((raw / n as f32).sqrt(), (all / n as f32).sqrt());
            let trail = if count > 0.0 { fresh / count } else { 0.0 };
            eprintln!("{name}, {what}: error {before:.3} to {after:.3}, mean {:.3}, uncovered {count} pixels, off by {trail:.3}", sum / n as f32);
            assert!(after < before * 0.15, "{name} {what}: {before} {after}");
            assert!((sum / n as f32 - 1.0).abs() < 0.12, "no light is lost or made");
            assert!(name == "still" || count > 100.0);
            assert!(trail.abs() < 0.2, "the wall's own light there, not the slab's: {trail}");
        }
    }
}

// -------------------------------------------------- whole frames, and their cost

/// A town of plain blocks along streets, seen from one of them, around the camera.
struct Town {
    /// Three corners each, nine floats.
    triangles: Vec<f32>,
}
const PITCH: f32 = 20.0;
const EYE: f32 = 1.7;
fn tall(i: i32, j: i32) -> f32 {
    6.0 + ((i.wrapping_mul(73_856_093) ^ j.wrapping_mul(19_349_663)) as u32 % 30) as f32
}
impl Town {
    fn new() -> Town {
        let mut t = Town { triangles: Vec::new() };
        t.face([-300.0, -300.0, -EYE], [0.0, 2.0, 0.0], [2.0, 0.0, 0.0], [300, 300]);
        for (i, j) in (-15..15).flat_map(|i| (-15..15).map(move |j| (i, j))) {
            let (x, y, z) = (i as f32 * PITCH + 4.0, j as f32 * PITCH + 4.0, -EYE);
            let up = [0.0, 0.0, 2.0];
            let n = [(tall(i, j) / 2.0) as u32, 6];
            t.face([x, y, z], up, [2.0, 0.0, 0.0], n);
            t.face([x + 12.0, y + 12.0, z], up, [-2.0, 0.0, 0.0], n);
            t.face([x, y + 12.0, z], up, [0.0, -2.0, 0.0], n);
            t.face([x + 12.0, y, z], up, [0.0, 2.0, 0.0], n);
            t.face([x, y, z + n[0] as f32 * 2.0], [0.0, 2.0, 0.0], [2.0, 0.0, 0.0], [6, 6]);
        }
        t
    }
    /// Squares from `o` along `a` and `b`, seen from the side `b` x `a` looks to.
    fn face(&mut self, o: [f32; 3], a: [f32; 3], b: [f32; 3], n: [u32; 2]) {
        let at = |i: u32, j: u32| [0, 1, 2].map(|k| o[k] + a[k] * i as f32 + b[k] * j as f32);
        for (i, j) in (0..n[0]).flat_map(|i| (0..n[1]).map(move |j| (i, j))) {
            for p in [at(i, j), at(i, j + 1), at(i + 1, j), at(i + 1, j), at(i, j + 1), at(i + 1, j + 1)] {
                self.triangles.extend(p);
            }
        }
    }
    /// How far along the view and which way the surface faces, for a way with y = 1.
    fn seen(d: [f32; 3]) -> Option<(f32, [f32; 3])> {
        let mut best = if d[2] < 0.0 { Some((EYE / -d[2], [0.0, 0.0, 1.0])) } else { None };
        // From crossing to crossing of the streets, block by block.
        for j in 0..15 {
            for i in -15..15 {
                let low = [i as f32 * PITCH + 4.0, j as f32 * PITCH + 4.0, -EYE];
                let high = [low[0] + 12.0, low[1] + 12.0, -EYE + (tall(i, j) / 2.0).floor() * 2.0];
                let (mut near, mut far, mut n) = (0.0f32, f32::MAX, [0.0; 3]);
                for k in 0..3 {
                    let (a, b) = (low[k] / d[k], high[k] / d[k]);
                    let (a, b) = if d[k] == 0.0 { if low[k] <= 0.0 && high[k] >= 0.0 { (0.0, f32::MAX) } else { (f32::MAX, 0.0) } } else { (a.min(b), a.max(b)) };
                    if a > near {
                        near = a;
                        n = [0.0; 3];
                        n[k] = -d[k].signum();
                    }
                    far = far.min(b);
                }
                if near < far && near > 0.0 && best.is_none_or(|(t, _)| near < t) {
                    best = Some((near, n));
                }
            }
            if best.is_some_and(|(t, _)| t < (j + 1) as f32 * PITCH) {
                break;
            }
        }
        best.filter(|(t, _)| *t < 280.0)
    }
}

struct Stage {
    bench: Bench,
    own: Own,
    /// The town, and a top level with nothing in it for what moves.
    scenes: [ID3D12Resource; 2],
    _below: ID3D12Resource,
    triangles: ID3D12Resource,
    nothing: ID3D12Resource,
}

impl Stage {
    fn new() -> Stage {
        let mut bench = Bench::new();
        let own = Own::new().expect("every pipeline");
        let device = bench.device.clone();
        let device5: ID3D12Device5 = device.cast().unwrap();
        let town = Town::new();
        let count = town.triangles.len() as u32 / 9;
        let uav = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
        let plain = |size| buffer(&device, size, D3D12_HEAP_TYPE_DEFAULT, uav, D3D12_RESOURCE_STATE_COMMON);
        let nothing = plain(1 << 20);
        // As `crate::rt` lays its copies out: how many parts, where each begins, then the corners.
        let mut pool = vec![1, 0, count];
        pool.extend(town.triangles.iter().map(|v| v.to_bits()));
        let triangles = plain(pool.len() as u64 * 4);
        bench.write(&triangles, &[(0, &pool)]);
        // SAFETY: descriptions of live buffers.
        let scenes = unsafe {
            let shape = D3D12_RAYTRACING_GEOMETRY_DESC {
                Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
                Flags: D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE,
                Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                    Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                        VertexFormat: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32G32B32_FLOAT,
                        VertexCount: count * 3,
                        VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE { StartAddress: triangles.GetGPUVirtualAddress() + 12, StrideInBytes: 12 },
                        ..Default::default()
                    },
                },
            };
            let mut build = |inputs: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS| {
                let mut sizes = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO::default();
                device5.GetRaytracingAccelerationStructurePrebuildInfo(&inputs, &mut sizes);
                let made = buffer(&device, sizes.ResultDataMaxSizeInBytes, D3D12_HEAP_TYPE_DEFAULT, uav, D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE);
                let scratch = buffer(&device, sizes.ScratchDataSizeInBytes, D3D12_HEAP_TYPE_DEFAULT, uav, D3D12_RESOURCE_STATE_COMMON);
                bench.go(|l, _| {
                    let desc = D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC {
                        DestAccelerationStructureData: made.GetGPUVirtualAddress(), Inputs: inputs, SourceAccelerationStructureData: 0,
                        ScratchAccelerationStructureData: scratch.GetGPUVirtualAddress(),
                    };
                    l.BuildRaytracingAccelerationStructure(&desc, None);
                    l.ResourceBarrier(&[everything()]);
                });
                made
            };
            let fast = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_PREFER_FAST_TRACE;
            let below = build(D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
                Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL, Flags: fast, NumDescs: 1, DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
                Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 { pGeometryDescs: &shape },
            });
            let mut one = D3D12_RAYTRACING_INSTANCE_DESC { AccelerationStructure: below.GetGPUVirtualAddress(), _bitfield1: 0xff << 24, ..Default::default() };
            (one.Transform[0], one.Transform[5], one.Transform[10]) = (1.0, 1.0, 1.0);
            let placed = upload(&device, &std::mem::transmute::<D3D12_RAYTRACING_INSTANCE_DESC, [u32; 16]>(one));
            let mut above = |count| build(D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS {
                Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL, Flags: fast, NumDescs: count, DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
                Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 { InstanceDescs: placed.GetGPUVirtualAddress() },
            });
            let scenes = [above(1), above(0)];
            // Every view the materials ask for holds nothing: plain grey things.
            let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
            let start = bench.heap.GetCPUDescriptorHandleForHeapStart();
            let raw = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_TYPELESS, ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Buffer: D3D12_BUFFER_SRV { NumElements: 1 << 18, Flags: D3D12_BUFFER_SRV_FLAG_RAW, ..Default::default() } },
            };
            (0..64).for_each(|i| device.CreateShaderResourceView(&nothing, Some(&raw), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: start.ptr + i * step }));
            (scenes, below)
        };
        Stage { bench, own, scenes: scenes.0, _below: scenes.1, triangles, nothing }
    }

    /// The title's depth, normals and shadow mask, all lit, as the sun's passes find them.
    fn pictures(&mut self, [w, h]: [u32; 2], faces: &[u32]) -> Vec<ID3D12Resource> {
        use windows::Win32::Graphics::Dxgi::Common::*;
        const NEAR: f32 = 0.1;
        let packed = |n: u32| {
            // The title's 12 bits each way, from ours of 16.
            let e = [n & 65535, n >> 16].map(|v| ((v as f32 / 65535.0) * 4095.0).round() as u32);
            (e[0] | e[1] << 12) << 8
        };
        let depth: Vec<u32> = faces.chunks_exact(4).map(|f| { let z = f32::from_bits(f[0]); if z > 0.0 { NEAR / z } else { 0.0 }.to_bits() }).collect();
        let normals: Vec<u32> = faces.chunks_exact(4).map(|f| packed(f[1])).collect();
        let lit = vec![u32::MAX; depth.len()];
        let (mut out, step) = (Vec::new(), unsafe { self.bench.device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) } as usize);
        for (slot, format, words) in [(10usize, DXGI_FORMAT_R32_FLOAT, &depth), (11, DXGI_FORMAT_R8G8B8A8_UNORM, &normals), (12, DXGI_FORMAT_R8G8B8A8_UNORM, &lit)] {
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D, Width: w.into(), Height: h, DepthOrArraySize: 1, MipLevels: 1, Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, ..Default::default()
            };
            let pitch = (w * 4).next_multiple_of(256);
            let mut rows = vec![0u32; (pitch / 4 * h) as usize];
            words.chunks_exact(w as usize).enumerate().for_each(|(y, line)| rows[y * (pitch / 4) as usize..][..w as usize].copy_from_slice(line));
            let up = upload(&self.bench.device, &rows);
            let mut made: Option<ID3D12Resource> = None;
            // SAFETY: plain creation, a copy of whole rows, and a view of it in our own heap.
            unsafe {
                let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
                self.bench.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut made).unwrap();
                let made = made.unwrap();
                let place = |r: &ID3D12Resource, anonymous, kind| D3D12_TEXTURE_COPY_LOCATION { pResource: std::mem::transmute_copy(r), Type: kind, Anonymous: anonymous };
                let from = place(&up, D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0, Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: format, Width: w, Height: h, Depth: 1, RowPitch: pitch } } }, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT);
                let to = place(&made, D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 }, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX);
                self.bench.go(|l, _| {
                    l.CopyTextureRegion(&to, 0, 0, 0, &from, None);
                    gpu::turn(l, &made, D3D12_RESOURCE_STATE_COPY_DEST, if slot == 12 { D3D12_RESOURCE_STATE_UNORDERED_ACCESS } else { D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE });
                });
                let at = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: self.bench.heap.GetCPUDescriptorHandleForHeapStart().ptr + slot * step };
                if slot == 12 {
                    self.bench.device.CreateUnorderedAccessView(&made, None, None, at);
                } else {
                    self.bench.device.CreateShaderResourceView(&made, None, at);
                }
                out.push(made);
            }
        }
        out
    }

    /// `frames` of the town with these settings: the light raw, the light denoised (none without
    /// a denoiser), and what each group took on average over the second half of them.
    fn frames(&mut self, size: [u32; 2], room: Room, control: &Control, frames: u32) -> (Vec<[f32; 3]>, Option<Vec<[f32; 3]>>, Vec<(&'static str, f64)>, u32, f64) {
        let [w, h] = size;
        let host = crate::host::host().unwrap();
        let world = host.uav_buffer(crate::hostmem::Pool::RayTracing, room.bytes()).expect("memory on the card");
        memory::begin(host, &world, room).unwrap();
        let layout = Layout::read(room);
        let f = f32::to_bits;
        let tall_ = h as f32 / w as f32;
        let mut faces = Vec::with_capacity((w * h * 4) as usize);
        let mut moved = Vec::with_capacity((w * h) as usize);
        for (x, y) in (0..h).flat_map(|y| (0..w).map(move |x| (x, y))) {
            let ndc = [(x as f32 + 0.5) / w as f32 * 2.0 - 1.0, 1.0 - (y as f32 + 0.5) / h as f32 * 2.0];
            // The street is wet, the houses are dull.
            faces.extend(match Town::seen([ndc[0], 1.0, ndc[1] * tall_]) {
                Some((z, n)) => [f(z), normal(n), if n[2] > 0.5 { 50 } else { 160 }, 0x00ff_ffff],
                None => [0; 4],
            });
            moved.push((x + 512) * 8 | (y + 512) * 8 << 16);
        }
        let shadow = self.pictures(size, &faces);
        let sky: Vec<u32> = std::iter::repeat_n(halves([0.35, 0.5, 0.8], 0.0), 256 * 256).flatten().collect();
        self.bench.write(&world, &[
            (1024, &sky[..32 * 32 * 2]), (layout.at("OFF_FINE"), &sky), (layout.at("OFF_FG"), &faces), (layout.at("OFF_MOVED"), &moved),
        ]);
        let sun = [0.35f32, -0.45, 0.82];
        let words = words(control, 15, 3, false);
        let mut spent: Vec<(&'static str, f64)> = Vec::new();
        let mut fastest = f64::MAX;
        for frame in 0..frames {
            let tick = frame + 2;
            let mut head = [0u32; 32];
            head[..8].copy_from_slice(&[tick, 0x5054_3237, room.pixels, room.word(), w, h, 0, f(1.0)]);
            head[8..20].copy_from_slice(&[3, 0, tick, 0, f(sun[0]), f(sun[1]), f(sun[2]), 1, f(6.0), f(5.4), f(4.5), 0]);
            head[20..25].copy_from_slice(&[0, 0, 0, tick, tick]);
            let camera = [f(1.0), 0, 0, f(1.0), 0, 0, f(tall_), 0, 0, f(1.0), 0, 0, 0, 0, 0, 0];
            // As the title's sun pass holds it: depth of 0.1 at one, then the same three ways.
            let view = [w, h, 1, 0, f(-0.1), f(-1.0), f(1.0), 0, 0, 0, 0, f(1.0), 0, f(tall_), 0, 0, 10, 11, 12, 12, f(-sun[0]), f(-sun[1]), f(-sun[2])];
            let still = self.bench.read(&world, 24, 1)[0];
            head[6] = still;
            let level = self.bench.read(&world, 100, 7);
            head[25..32].copy_from_slice(&level);
            self.bench.write(&world, &[
                (0, &head), (128, &camera), (224, &camera), (776, &[3, 0, 1]), (800, &view), (912, &[0; 3]), (layout.at("OFF_CLEAN"), &[tick]),
            ]);
            let (own, scenes, triangles, nothing) = (&self.own, &self.scenes, &self.triangles, &self.nothing);
            let took = self.bench.go(|l, mark| unsafe {
                l.SetComputeRootSignature(&own.root);
                l.SetComputeRootUnorderedAccessView(1, world.GetGPUVirtualAddress());
                l.SetComputeRootUnorderedAccessView(2, nothing.GetGPUVirtualAddress());
                l.SetComputeRootUnorderedAccessView(3, triangles.GetGPUVirtualAddress());
                l.SetComputeRootUnorderedAccessView(4, nothing.GetGPUVirtualAddress());
                l.SetComputeRootShaderResourceView(5, scenes[0].GetGPUVirtualAddress());
                l.SetComputeRootShaderResourceView(6, nothing.GetGPUVirtualAddress());
                l.SetComputeRootShaderResourceView(7, scenes[1].GetGPUVirtualAddress());
                l.SetComputeRootUnorderedAccessView(8, nothing.GetGPUVirtualAddress());
                let suns = sun_words(control, false);
                l.SetComputeRoot32BitConstants(0, 16, suns.as_ptr().cast(), 0);
                own.sun(l, groups(size), suns[14] & CLEAN != 0, mark);
                l.SetComputeRoot32BitConstants(0, 16, words.as_ptr().cast(), 0);
                own.passes(l, &words, groups(size), room, (control.fog > 0.0).then_some(control.fog), mark);
                if words[14] & CLEAN != 0 {
                    own.clean(l, groups(size), control.spread, mark);
                }
            });
            if frame >= frames / 2 {
                fastest = fastest.min(took.iter().map(|(_, ms)| ms).sum());
                let share = f64::from(frames - frames / 2);
                for (name, ms) in took {
                    match spent.iter_mut().find(|(n, _)| *n == name) {
                        Some((_, sum)) => *sum += ms / share,
                        None => spent.push((name, ms / share)),
                    }
                }
            }
        }
        drop(shadow);
        let n = (w * h) as usize;
        let raw = lights(&self.bench.read(&world, layout.at("OFF_LIGHT"), n * 2));
        let clean = (words[14] & CLEAN != 0).then(|| {
            let half = self.bench.read(&world, layout.at("OFF_CLEAN") + 8, 1)[0];
            self.bench.read(&world, layout.at(&format!("cleanAt(0, {half})")), n * 4).chunks_exact(4).flat_map(|v| lights(&v[..2])).collect()
        });
        let rays = self.bench.read(&world, layout.at("OFF_RAYS"), 1)[0];
        (raw, clean, spent, rays, fastest)
    }
}

fn debug_messages() -> Vec<String> {
    let host = crate::host::host().unwrap();
    let Ok(m) = host.device.cast::<ID3D12InfoQueue>() else { return Vec::new() };
    let mut said = Vec::new();
    // SAFETY: sizes as the queue gives them.
    unsafe {
        for i in 0..m.GetNumStoredMessages() {
            let mut n = 0usize;
            let _ = m.GetMessage(i, None, &mut n);
            let mut room = vec![0u64; n.div_ceil(8)];
            let one = room.as_mut_ptr().cast::<D3D12_MESSAGE>();
            if m.GetMessage(i, Some(one), &mut n).is_ok() && (*one).Severity.0 <= D3D12_MESSAGE_SEVERITY_WARNING.0 {
                said.push(std::ffi::CStr::from_ptr((*one).pDescription.cast()).to_string_lossy().into_owned());
            }
        }
    }
    said
}

fn stray(seen: &[[f32; 3]], truth: &[[f32; 3]], faces: impl Fn(usize) -> bool) -> (f32, f32) {
    let (mut error, mut mean, mut count) = (0.0f64, 0.0f64, 0.0f64);
    for (i, (a, b)) in seen.iter().zip(truth).enumerate().filter(|(i, _)| faces(*i)) {
        let (a, b) = (f64::from(luminance(*a)), f64::from(luminance(*b)));
        assert!(a.is_finite(), "pixel {i}");
        error += ((a - b) / (b + 0.05)).powi(2);
        mean += a - b;
        count += 1.0;
    }
    ((error / count).sqrt() as f32, (mean / count) as f32)
}

/// Every pass of a frame on the card, in order, for each choice: a town under the sun and an even
/// sky. What it costs, and how near it comes to the same light summed up over many long paths.
/// Lamps, glass, water and the title's own materials are not in it.
#[test]
#[ignore = "run alone on a hardware adapter with ray tracing"]
fn a_frame_on_the_card() {
    let mut stage = Stage::new();
    for size in [[1280, 720], [1920, 1080]] {
        let reference = (size[0] == 1280).then(|| {
            let control = Control { still: true, fog: 0.0, bounces: 8, samples: 4, ..Control::START };
            let room = Room::of(size, 18, false, false).unwrap();
            let (light, ..) = stage.frames(size, room, &control, 96);
            picture_of("reference", size, &light);
            light
        });
        let mut rays_before = 0;
        for profile in &Profile::ALL[1..] {
            let room = profile.room(size).unwrap();
            let control = profile.control();
            let (raw, clean, spent, rays, fastest) = stage.frames(size, room, &control, 32);
            let total: f64 = spent.iter().map(|(_, ms)| ms).sum();
            let groups: Vec<String> = spent.iter().filter(|(_, ms)| *ms >= 0.05).map(|(name, ms)| format!("{name} {ms:.2}")).collect();
            eprintln!("{} at {} x {}: {total:.2} ms ({fastest:.2} the fastest frame), {} MB, {:.2} rays a pixel; {}", profile.name(), size[0], size[1], room.bytes() >> 20, f64::from(rays) / f64::from(size[0] * size[1]), groups.join(", "));
            // (Balanced and High send as many: what differs by chance is less than this.)
            assert!(f64::from(rays) > 0.98 * f64::from(rays_before), "a higher level sends no fewer rays: {rays_before} {rays}");
            if *profile == Profile::Ultra {
                assert!(f64::from(rays) > 1.7 * f64::from(rays_before), "two ways of each kind: {rays_before} {rays}");
            }
            rays_before = rays;
            let clean = clean.expect("denoised");
            let lit = raw.iter().filter(|c| luminance(**c) > 0.0).count() as f32 / raw.len() as f32;
            assert!(lit > 0.3, "{lit}");
            if let Some(truth) = &reference {
                picture_of(&format!("{}-raw", profile.name()), size, &raw);
                picture_of(&format!("{}-clean", profile.name()), size, &clean);
                let there = |i: usize| luminance(truth[i]) > 0.0;
                let (noise, off) = stray(&raw, truth, there);
                let (left, off_clean) = stray(&clean, truth, there);
                eprintln!("  against the reference: error {noise:.3} raw, {left:.3} denoised; mean off by {off:.3} and {off_clean:.3}");
                assert!(left < noise, "the denoiser brings it nearer: {noise} {left}");
            }
        }
    }
    let said = debug_messages();
    assert!(said.is_empty(), "{said:#?}");
}
