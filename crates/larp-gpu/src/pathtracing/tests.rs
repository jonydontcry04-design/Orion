use super::memory::Room;
use super::*;
use crate::descriptor::host::KINDS_AT;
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

/// Our rays off glass lose the card ("glassTrace", a page fault): no profile asks for them.
/// Goes when a run with `LARP_PT_TUNE=glass=1` lasts.
#[test]
fn no_profile_traces_glass_while_that_loses_the_card() {
    for profile in Profile::ALL {
        assert_eq!(profile.control().with_env(true, |_| None).glass, 0, "{profile:?}");
    }
    assert!(Profile::Balanced.control().water != 0, "water is another program, and runs");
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
    let w = words(&c, 7, 3, true);
    assert_eq!((w[0], w[1], w[6] & 255, w[6] >> 16 & 31, w[7]), (4, 1, 7, 3, 1));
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
            ("OFF_FIRST", "TODO_MAX * 8"), ("OFF_CLEAN", "256"), ("OFF_PAST", "PIXELS * 56"), ("OFF_MOVED", "PIXELS * 8"), ("OFF_SHONE", "PIXELS * 8"), ("OFF_TINT", "PIXELS * 4 + 524288"),
            ("OFF_HUE", "CELLS * 8"), ("OFF_END", "0"),
        ];
        let mut end = 65536;
        for (name, length) in areas {
            let at = l.at(name);
            assert!(at >= end && at.is_multiple_of(4), "{name} at {at} begins before {end} ({room:?})");
            end = at + l.at(length);
        }
        assert_eq!(l.at("OFF_END"), room.bytes(), "{room:?}");
        assert_eq!((l.at("OFF_TINT"), l.at("OFF_HUE") - l.at("OFF_TINT")), (room.tints(), room.tint_bytes()));
        assert!(room.tints().is_multiple_of(512), "where a copy may begin");
        assert!(room.bytes() < 1 << 32, "a shader's address has 32 bits");
        // The last of each kind lies in its own area.
        for (last, bytes, end) in [
            ("pathAt(PIXELS - 1, 1)", 16, "OFF_ENDS"), ("endAt(PIXELS - 1, 1)", 4, "OFF_HELD"), ("heldAt(PIXELS - 1, 1)", 8, "OFF_CACHE"),
            ("rayAt(RAYS - 1)", 8, "foundAt(0)"), ("foundAt(RAYS - 1)", 8, "OFF_STUFF"), ("stuffAt(PIXELS - 1)", 4, "OFF_HINT"),
            ("cleanAt(PIXELS - 1, 1)", 16, "OFF_STUFF"), ("pastLight(PIXELS - 1, 1)", 8, "pastGlow(0, 0)"), ("pastGlow(PIXELS - 1, 1)", 8, "pastThru(0, 0)"),
            ("pastThru(PIXELS - 1, 1)", 4, "pastSquare(0, 0)"), ("pastSquare(PIXELS - 1, 1)", 4, "pastFace(0, 0)"), ("pastFace(PIXELS - 1, 1)", 4, "OFF_MOVED"),
            ("thruAt(PIXELS - 1, 1)", 4, "OFF_SHONE"), ("shoneAt(PIXELS - 1, 1)", 4, "OFF_TINT"),
            ("hueAt(CELLS - 1)", 8, "OFF_END"),
        ] {
            assert!(l.at(last) + bytes <= l.at(end), "{last} runs into {end}");
        }
    }
    let l = Layout::read(Room::of([1280, 720], 18, false, false).unwrap());
    assert_eq!((l.at("TODO_MAX"), l.at("HINTS")), (memory::TODO, memory::HINTS));
    assert_eq!(l.at("KINDS_AT"), KINDS_AT, "where the heap says what its slots hold");
}

/// A view read as another kind than it is sends the card to an address that is nobody's. Where a
/// pass on our own root signature takes one by a number, the lines before ask what the slot holds.
#[test]
fn a_view_is_taken_by_a_number_only_where_the_heap_holds_its_kind() {
    let files = [
        ("trace", include_str!("shaders/trace.hlsl")), ("path", include_str!("shaders/path.hlsl")), ("base", include_str!("shaders/base.hlsli")),
        ("stages", include_str!("shaders/stages.hlsl")), ("glass", include_str!("shaders/glass.hlsl")), ("clean", include_str!("shaders/clean.hlsl")),
        ("cache", include_str!("shaders/cache.hlsli")), ("shared", include_str!("shaders/shared.hlsli")),
    ];
    let mut taken = 0;
    for (name, text) in files {
        let lines: Vec<&str> = text.lines().map(|l| l.split("//").next().unwrap()).collect();
        for (i, line) in lines.iter().enumerate().filter(|(_, l)| l.contains("ResourceDescriptorHeap[")) {
            // (what the title's own pass right before this one had bound)
            if line.contains("gSlots.") {
                continue;
            }
            let asks = if line.contains("RWTexture") {
                panic!("{name}:{}: nothing is written by a number", i + 1)
            } else if line.contains("Texture2D<") {
                "isFlat("
            } else if line.contains("TextureCube<") {
                "isRound("
            } else if line.contains("ByteAddressBuffer ") {
                if line.contains("gRecordView") { "!gRecords" } else { "isRaw(" }
            } else {
                assert!(line.contains(" Buffer<"), "{name}:{}: {line}", i + 1);
                "isTyped("
            };
            assert!(lines[i.saturating_sub(8)..i].iter().any(|l| l.contains(asks)), "{name}:{}: does not ask {asks}: {line}", i + 1);
            taken += 1;
        }
    }
    assert!(taken >= 14, "{taken}");
}

/// Nothing of how the title makes its colours is in the shaders, neither its tables nor its steps,
/// nor the numbers of its formulas for light (docs/path-tracing.md).
#[test]
fn no_material_program_of_the_title_is_repeated() {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/pathtracing/shaders");
    assert!(!folder.join("rules.hlsli").exists() && !folder.join("colour.hlsli").exists());
    let gone = [
        "RULES", "EDGES", "MOVES", "LAYERS", "GLOWS", "GLOWING", "titleColour", "titleGlow", "glowRow", "layered", "walls", "unruled", "painted", "marked", "carPart",
        "celled", "carried", "paletteTint", "tintRow", "stateOf", "gVarnish", "gFinish", "OFF_WORN", "OFF_MOVES",
        // The numbers of its formulas for narrow places, thin sheets, rough things, lamps and clouds.
        "1.1764705", "0.698131", "0.872664", "0.0913707", "0.0961797", "0.9533", "0.33775", "0.9822", "10.6845", "1.442695",
    ];
    for file in std::fs::read_dir(folder).unwrap().map(|f| f.unwrap().path()).filter(|f| f.extension().is_some_and(|e| e == "hlsl" || e == "hlsli")) {
        let text = std::fs::read_to_string(&file).unwrap();
        // (what a comment tells is no step)
        for (i, line) in text.lines().enumerate().map(|(i, l)| (i, l.split("//").next().unwrap())) {
            for name in gone {
                let own = |c: Option<char>| c.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
                let found = line.match_indices(name).any(|(at, _)| !own(line[..at].chars().next_back()) && !own(line[at + name.len()..].chars().next()));
                assert!(!found, "{}:{}: {name}", file.display(), i + 1);
            }
        }
    }
}

/// The numbers of a table in one of the shaders.
fn table<const N: usize>(file: &str, name: &str) -> [f64; N] {
    let text = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/pathtracing/shaders").join(file)).unwrap();
    let list = text.split_once(&format!("{name} = {{")).unwrap().1.split_once('}').unwrap().0;
    list.split(',').map(|v| v.trim().parse().unwrap()).collect::<Vec<_>>().try_into().unwrap()
}

/// The sums of path.hlsl ("whole", "spreads") are those of the published lobes they stand for:
/// GGX with Smith's term for both sides, and Burley's diffuse as it was renormalised in 2014.
#[test]
fn the_lobes_sum_to_what_their_fits_say() {
    const SIDE: usize = 48;
    let lost: [f64; 12] = table("path.hlsl", "LOST");
    let sum: [f64; 6] = table("path.hlsl", "SUM");
    let spots = || (0..SIDE * SIDE).map(|i| [(i / SIDE) as f64 + 0.5, (i % SIDE) as f64 + 0.5].map(|v| v / SIDE as f64));
    let unit = |v: [f64; 3]| { let l = v.iter().map(|x| x * x).sum::<f64>().sqrt(); v.map(|x| x / l) };
    for (rough, nv) in (0..=10).flat_map(|r| (0..=10).map(move |v| (f64::from(r) / 10.0, 0.02 + 0.098 * f64::from(v)))) {
        let (alpha, eye) = ((rough * rough).max(0.0025), [(1.0 - nv * nv).sqrt(), 0.0, nv]);
        let slant = |c: f64| (alpha * alpha * (1.0 - c * c) + c * c).sqrt();
        let (mut mirror, mut dull) = (0.0, 0.0);
        for [u, v] in spots() {
            // A facet as often as the eye sees it: a cap of the stretched sphere (Dupuy and Benyoub 2023).
            let from = unit([alpha * eye[0], 0.0, eye[2]]);
            let (up, turn) = ((1.0 - u) * (1.0 + from[2]) - from[2], std::f64::consts::TAU * v);
            let wide = (1.0 - up * up).max(0.0).sqrt();
            let cap = [wide * turn.cos() + from[0], wide * turn.sin(), up + from[2]];
            let facet = unit([alpha * cap[0], alpha * cap[1], cap[2].max(1e-9)]);
            let light = 2.0 * (eye[0] * facet[0] + eye[2] * facet[2]) * facet[2] - nv;
            if light > 0.0 {
                mirror += light * (nv + slant(nv)) / (nv * slant(light) + light * slant(nv));
            }
            let (r, turn) = (u.sqrt(), std::f64::consts::TAU * v);
            let light = [r * turn.cos(), r * turn.sin(), (1.0 - u).sqrt()];
            let half = unit([eye[0] + light[0], light[1], eye[2] + light[2]]);
            let edge = 0.5 * rough + 2.0 * rough * (eye[0] * half[0] + eye[2] * half[2]).powi(2) - 1.0;
            dull += (1.0 + edge * (1.0 - light[2]).powi(5)) * (1.0 + edge * (1.0 - nv).powi(5));
        }
        let many = (SIDE * SIDE) as f64;
        let (mirror, dull) = (mirror / many, dull / many * (1.0 + (1.0 / 1.51 - 1.0) * rough));
        let said = 1.0 - (0..12).map(|i| lost[i] * rough.powi(i as i32 / 4 + 1) * nv.powi(i as i32 % 4)).sum::<f64>();
        assert!((mirror - said).abs() < 0.05, "mirror at {rough}, {nv}: {mirror} {said}");
        let said = (0..3).map(|i| rough.powi(i) * (sum[2 * i as usize] + sum[2 * i as usize + 1] * (1.0 - nv).powi(5))).sum::<f64>();
        assert!((dull - said).abs() < 0.03, "dull at {rough}, {nv}: {dull} {said}");
    }
}

/// The target with the colours is known by the formats beside it, and by the picture's size.
#[test]
fn the_colours_are_copied_as_long_as_there_is_room() {
    let room = Profile::Lite.room([1920, 1080]).unwrap();
    assert_eq!(drawn::pitch([1920, 1080], room), Some(7680));
    assert_eq!(drawn::pitch([1706, 960], Profile::Lite.room([1706, 960]).unwrap()), Some(6912));
    assert_eq!(drawn::word(6912), 27 << 8);
    assert_eq!(drawn::pitch([3840, 2160], room), None, "larger than the memory made for it");
    assert_eq!(drawn::pitch([0, 1080], room), None);
    // The first bit still says whether there are two scenes.
    assert_eq!(words(&Profile::High.control(), 7, 3, true)[7] | drawn::word(7680), 1 | 30 << 8);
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

/// The table our passes ask what a slot holds, as a heap of the title's has it: raw buffers in
/// the 64 slots of a test, but for `others`; nothing that is known behind them.
fn kinds(bench: &mut Bench, others: &[(u32, u8)]) -> ID3D12Resource {
    let size = KINDS_AT + u64::from(larp_shader::emit::SLOT_STRIDES_COUNT);
    let made = buffer(&bench.device, size, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON);
    let mut told = [11u8; 64];
    others.iter().for_each(|&(slot, kind)| told[slot as usize] = kind);
    let words: Vec<u32> = told.chunks_exact(4).map(|v| u32::from_le_bytes(v.try_into().unwrap())).collect();
    bench.write(&made, &[(KINDS_AT, &words)]);
    made
}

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
            if let Err(e) = self.device.GetDeviceRemovedReason() {
                panic!("the card was lost: {e}; {}", self.lost());
            }
            let mut at = std::ptr::null_mut();
            back.Map(0, None, Some(&mut at)).unwrap();
            let ticks = std::slice::from_raw_parts(at.cast::<u64>(), count as usize);
            names.iter().zip(ticks.windows(2)).map(|(n, t)| (*n, (t[1] - t[0]) as f64 * 1000.0 / self.hz)).collect()
        }
    }

    /// Where the card stood when it was lost, and the address it asked for (`LARP_D3D12_DRED=hw`).
    fn lost(&self) -> String {
        let Ok(dred) = self.device.cast::<ID3D12DeviceRemovedExtendedData1>() else { return "no DRED".to_owned() };
        let mut said = String::new();
        // SAFETY: the lists of nodes live as long as the device.
        unsafe {
            if let Ok(fault) = dred.GetPageFaultAllocationOutput1() {
                said += &format!("page fault at {:#x}", fault.PageFaultVA);
            }
            if let Ok(crumbs) = dred.GetAutoBreadcrumbsOutput1() {
                let mut node = crumbs.pHeadAutoBreadcrumbNode;
                while let Some(n) = node.as_ref() {
                    let (done, of) = (n.pLastBreadcrumbValue.as_ref().copied().unwrap_or(0), n.BreadcrumbCount);
                    if done > 0 && done < of {
                        let ops = std::slice::from_raw_parts(n.pCommandHistory, of as usize);
                        said += &format!("; a list stopped at {done} of {of}: {:?}", ops.iter().map(|o| o.0).collect::<Vec<_>>());
                    }
                    node = n.pNext;
                }
            }
        }
        said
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

/// A colour as screens take it, 8 bits each.
fn screen(c: [f32; 3]) -> u32 {
    c.iter().enumerate().fold(255 << 24, |v, (k, c)| {
        let s = if *c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
        v | ((s * 255.0).round() as u32) << (8 * k)
    })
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
    /// Three corners each, nine floats: the ground, then the houses of three colours.
    parts: [Vec<f32>; 4],
}
/// What each part spreads of the light that falls on it, as the title would draw it.
const COLOURS: [[f32; 3]; 4] = [[0.25, 0.25, 0.27], [0.7, 0.2, 0.12], [0.18, 0.42, 0.22], [0.72, 0.66, 0.5]];
fn part(i: i32, j: i32) -> usize {
    1 + (i * 7 + j * 13).rem_euclid(3) as usize
}
const PITCH: f32 = 20.0;
const EYE: f32 = 1.7;
fn tall(i: i32, j: i32) -> f32 {
    6.0 + ((i.wrapping_mul(73_856_093) ^ j.wrapping_mul(19_349_663)) as u32 % 30) as f32
}
impl Town {
    fn new() -> Town {
        let mut t = Town { parts: Default::default() };
        t.face(0, [-300.0, -300.0, -EYE], [0.0, 2.0, 0.0], [2.0, 0.0, 0.0], [300, 300]);
        for (i, j) in (-15..15).flat_map(|i| (-15..15).map(move |j| (i, j))) {
            let (x, y, z) = (i as f32 * PITCH + 4.0, j as f32 * PITCH + 4.0, -EYE);
            let up = [0.0, 0.0, 2.0];
            let n = [(tall(i, j) / 2.0) as u32, 6];
            let p = part(i, j);
            t.face(p, [x, y, z], up, [2.0, 0.0, 0.0], n);
            t.face(p, [x + 12.0, y + 12.0, z], up, [-2.0, 0.0, 0.0], n);
            t.face(p, [x, y + 12.0, z], up, [0.0, -2.0, 0.0], n);
            t.face(p, [x + 12.0, y, z], up, [0.0, 2.0, 0.0], n);
            t.face(p, [x, y, z + n[0] as f32 * 2.0], [0.0, 2.0, 0.0], [2.0, 0.0, 0.0], [6, 6]);
        }
        t
    }
    /// Squares from `o` along `a` and `b`, seen from the side `b` x `a` looks to.
    fn face(&mut self, part: usize, o: [f32; 3], a: [f32; 3], b: [f32; 3], n: [u32; 2]) {
        let at = |i: u32, j: u32| [0, 1, 2].map(|k| o[k] + a[k] * i as f32 + b[k] * j as f32);
        for (i, j) in (0..n[0]).flat_map(|i| (0..n[1]).map(move |j| (i, j))) {
            for p in [at(i, j), at(i, j + 1), at(i + 1, j), at(i + 1, j), at(i, j + 1), at(i + 1, j + 1)] {
                self.parts[part].extend(p);
            }
        }
    }
    /// How far along the view, which way the surface faces and which part it is of, for a way with y = 1.
    fn seen(d: [f32; 3]) -> Option<(f32, [f32; 3], usize)> {
        let mut best = if d[2] < 0.0 { Some((EYE / -d[2], [0.0, 0.0, 1.0], 0)) } else { None };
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
                if near < far && near > 0.0 && best.is_none_or(|(t, ..)| near < t) {
                    best = Some((near, n, part(i, j)));
                }
            }
            if best.is_some_and(|(t, ..)| t < (j + 1) as f32 * PITCH) {
                break;
            }
        }
        best.filter(|(t, ..)| *t < 280.0)
    }
}

/// How the town is looked at, and what is known of its colours.
#[derive(Clone, Copy)]
struct Look<'a> {
    /// Whether the textures have the colours; else all are the same grey, as where the title
    /// makes its colours in a way that is not known.
    known: bool,
    /// Whether the picture's own colours are there.
    drawn: bool,
    /// Which way the camera looks, in radians to the right, and for how many frames.
    turns: &'a [(f32, u32)],
    /// For each of those how bright the sky is, 1 by day; below a tenth there is no sun. The eye
    /// gets used to it over [`ADAPTS`] frames. Missing: as before.
    skies: &'a [f32],
}
const ADAPTS: f32 = 60.0;
/// Where the views of the test's own things lie in its heap.
const RECORDS: [u32; 2] = [20, 21];
const TEXTURES: [u32; 2] = [24, 28];
/// Records whose numbers name slots that hold something else, and the same without any number.
const ASTRAY: u32 = 22;
const PLAIN: u32 = 23;
/// A slot nothing was ever written to.
const UNKNOWN: u32 = 41;

struct Stage {
    bench: Bench,
    own: Own,
    /// The town, and a top level with nothing in it for what moves.
    scenes: [ID3D12Resource; 2],
    _below: ID3D12Resource,
    triangles: ID3D12Resource,
    nothing: ID3D12Resource,
    kinds: ID3D12Resource,
    _materials: Vec<ID3D12Resource>,
}

impl Stage {
    fn new() -> Stage {
        let mut bench = Bench::new();
        let own = Own::new().expect("every pipeline");
        let device = bench.device.clone();
        let device5: ID3D12Device5 = device.cast().unwrap();
        let town = Town::new();
        let counts = town.parts.each_ref().map(|p| p.len() as u32 / 9);
        let uav = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
        let plain = |size| buffer(&device, size, D3D12_HEAP_TYPE_DEFAULT, uav, D3D12_RESOURCE_STATE_COMMON);
        let nothing = plain(1 << 20);
        // As `crate::rt` lays its copies out: how many parts, where each begins, then the corners.
        let mut pool = vec![counts.len() as u32, 0];
        counts.iter().for_each(|n| pool.push(pool[pool.len() - 1] + n));
        let firsts = pool[1..5].to_vec();
        let corners = pool.len() as u64 * 4;
        pool.extend(town.parts.iter().flatten().map(|v| v.to_bits()));
        let triangles = plain(pool.len() as u64 * 4);
        bench.write(&triangles, &[(0, &pool)]);
        // SAFETY: descriptions of live buffers.
        let scenes = unsafe {
            let shapes: Vec<_> = counts.iter().zip(&firsts).map(|(&count, &first)| D3D12_RAYTRACING_GEOMETRY_DESC {
                Type: D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
                Flags: D3D12_RAYTRACING_GEOMETRY_FLAG_OPAQUE,
                Anonymous: D3D12_RAYTRACING_GEOMETRY_DESC_0 {
                    Triangles: D3D12_RAYTRACING_GEOMETRY_TRIANGLES_DESC {
                        VertexFormat: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32G32B32_FLOAT,
                        VertexCount: count * 3,
                        VertexBuffer: D3D12_GPU_VIRTUAL_ADDRESS_AND_STRIDE { StartAddress: triangles.GetGPUVirtualAddress() + corners + u64::from(first) * 36, StrideInBytes: 12 },
                        ..Default::default()
                    },
                },
            }).collect();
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
                Type: D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL, Flags: fast, NumDescs: shapes.len() as u32, DescsLayout: D3D12_ELEMENTS_LAYOUT_ARRAY,
                Anonymous: D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS_0 { pGeometryDescs: shapes.as_ptr() },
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
        let mut others = vec![(10, 2), (11, 2), (12, 0x42), (UNKNOWN, 0)];
        others.extend((TEXTURES[0]..TEXTURES[1] + 4).map(|slot| (slot, 2)));
        let kinds = kinds(&mut bench, &others);
        let mut stage = Stage { bench, own, scenes: scenes.0, _below: scenes.1, triangles, nothing, kinds, _materials: Vec::new() };
        stage.materials();
        stage
    }

    /// Binds what every pass of ours reads, as `own_root` does, and the constants `words`.
    fn binds(&self, world: &ID3D12Resource) -> impl Fn(&ID3D12GraphicsCommandList4, &[u32; 16]) + use<> {
        let root = self.own.root.clone();
        // SAFETY: questions to live buffers.
        let [world, nothing, triangles, scene, scene1, kinds] =
            [world, &self.nothing, &self.triangles, &self.scenes[0], &self.scenes[1], &self.kinds].map(|b| unsafe { b.GetGPUVirtualAddress() });
        // SAFETY: an open list on the bench's heap; the stage and the caller hold the buffers.
        move |l, words| unsafe {
            l.SetComputeRootSignature(&root);
            l.SetComputeRootUnorderedAccessView(1, world);
            l.SetComputeRootUnorderedAccessView(2, nothing);
            l.SetComputeRootUnorderedAccessView(3, triangles);
            l.SetComputeRootUnorderedAccessView(4, nothing);
            l.SetComputeRootShaderResourceView(5, scene);
            l.SetComputeRootShaderResourceView(6, kinds);
            l.SetComputeRootShaderResourceView(7, scene1);
            l.SetComputeRootUnorderedAccessView(8, nothing);
            l.SetComputeRoot32BitConstants(0, 16, words.as_ptr().cast(), 0);
        }
    }

    /// A buffer that holds `words`, viewed in `slot`.
    fn raw(&mut self, slot: u32, words: &[u32]) {
        let held = upload(&self.bench.device, words);
        let raw = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_TYPELESS, ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Buffer: D3D12_BUFFER_SRV { NumElements: words.len() as u32, Flags: D3D12_BUFFER_SRV_FLAG_RAW, ..Default::default() } },
        };
        // SAFETY: a view of a live buffer in our own heap.
        unsafe { self.bench.device.CreateShaderResourceView(&held, Some(&raw), self.slot(slot)) };
        self._materials.push(held);
    }

    /// A record of 116 bytes for each part, with a texture of its colour; the same, all grey.
    fn materials(&mut self) {
        use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM;
        for (set, colours) in [COLOURS, [[0.5; 3]; 4]].into_iter().enumerate() {
            let mut records = vec![0u32; 29 * 4];
            for (i, c) in colours.into_iter().enumerate() {
                let slot = TEXTURES[set] + i as u32;
                records[i * 29] = (10 + i as u32) << 22;
                records[i * 29 + 13] = slot;
                let texel = c.iter().enumerate().fold(255 << 24, |v, (k, c)| v | ((c * 255.0).round() as u32) << (8 * k));
                let made = self.texture([4, 4], DXGI_FORMAT_R8G8B8A8_UNORM, D3D12_RESOURCE_FLAG_NONE, &[texel; 16], D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE);
                // SAFETY: a view of a live texture in our own heap.
                unsafe { self.bench.device.CreateShaderResourceView(&made, None, self.slot(slot)) };
                self._materials.push(made);
            }
            self.raw(RECORDS[set], &records);
        }
        // Words 3, 4 and 13 name the corners, what is at them and the texture, 5 another view of
        // their normals, 7 to 12 how those lie there.
        let mut plain = vec![0u32; 29 * 4];
        (0..4).for_each(|i| plain[i * 29] = (10 + i as u32) << 22);
        let mut astray = plain.clone();
        let (picture, rows) = (TEXTURES[0], 40);
        for (part, words) in [
            [(3, rows), (4, rows), (5, picture), (8, 1), (13, rows)],      // a buffer as the texture, a texture as the normals
            [(3, rows), (4, picture), (10, 4), (12, 1), (13, UNKNOWN)],    // a texture as the corners' buffer
            [(3, picture), (4, picture), (8, 1), (10, 4), (13, picture)],  // and as their numbers
            [(3, 0x07ff_ffff), (4, UNKNOWN), (5, UNKNOWN), (8, 1), (13, 0x07ff_ffff)],
        ].into_iter().enumerate() {
            words.into_iter().for_each(|(at, word)| astray[part * 29 + at] = word);
        }
        self.raw(PLAIN, &plain);
        self.raw(ASTRAY, &astray);
    }

    /// What a pane beside the street, or water over it, mirrors: colour and how far, by the passes
    /// of a frame that the gather has not counted yet. `noted`: the slots the last frame's own
    /// pass (32) and this frame's sun pass (776) say the records are in; the second counts if there.
    fn mirrored(&mut self, size: [u32; 2], wet: bool, noted: (u32, Option<u32>)) -> Vec<Option<([f32; 3], f32)>> {
        let [w, h] = size;
        let profile = Profile::Ultra;
        let (room, control) = (profile.room(size).unwrap(), Control { glass: 1, ..profile.control() });
        assert!(room.panes && control.water != 0);
        let host = crate::host::host().unwrap();
        let world = host.uav_buffer(crate::hostmem::Pool::RayTracing, room.bytes()).expect("memory on the card");
        memory::begin(host, &world, room).unwrap();
        let layout = Layout::read(room);
        let f = f32::to_bits;
        let tall_ = h as f32 / w as f32;
        let camera = [f(1.0), 0, 0, f(1.0), 0, 0, f(tall_), 0, 0, f(1.0), 0, 0, 0, 0, 0, 0];
        const TICK: u32 = 7;
        const NEAR: f32 = 0.1;
        let mut head = [0u32; 32];
        head[..8].copy_from_slice(&[TICK, 0x5054_3237, room.pixels, room.word(), w, h, 0, f(1.0)]);
        let own_tick = if noted.1.is_some() { TICK - 1 } else { TICK };
        head[8..20].copy_from_slice(&[noted.0, 0, own_tick, 0, f(0.35), f(-0.45), f(0.82), 1, f(6.0), f(5.4), f(4.5), 0]);
        head[31] = f(0.5);
        let sky: Vec<u32> = std::iter::repeat_n(halves([0.35, 0.5, 0.8], 0.0), 256 * 256).flatten().collect();
        let (mut panes, mut faces) = (Vec::new(), Vec::new());
        let turned = |n: [f32; 3]| {
            // The title's 12 bits each way, from ours of 16.
            let e = [normal(n) & 65535, normal(n) >> 16].map(|v| ((v as f32 / 65535.0) * 4095.0).round() as u32);
            e[0] | e[1] << 12
        };
        for (_, y) in (0..h).flat_map(|y| (0..w).map(move |x| (x, y))) {
            let down = -(1.0 - (y as f32 + 0.5) / h as f32 * 2.0) * tall_;
            let ground = if down > 0.02 { EYE / down } else { 0.0 };
            faces.extend([f(ground), normal([0.0, 0.0, 1.0]), 160, 0x00ff_ffff]);
            // A window across the street turned to the houses on the left; or water a hand deep.
            panes.extend(match (wet, ground > 0.0) {
                (false, _) => [turned([-0.5, -0.866, 0.0]), f(NEAR / 3.0)],
                (true, true) => [turned([0.0, 0.0, 1.0]), f(NEAR * down / (EYE - 0.1))],
                (true, false) => [0; 2],
            });
        }
        let mut about = [0u32; 64];
        (about[0], about[4], about[5]) = (2, w, h);
        about[8..24].copy_from_slice(&camera);
        about[24..40].copy_from_slice(&camera);
        about[40..42].copy_from_slice(&[f(-NEAR), f(-1.0)]);
        let (area, inputs) = if wet { ("OFF_WATER", "OFF_WATER + 256") } else { ("OFF_GLASS", "OFF_GLASS + 256 + PIXELS * 4") };
        self.bench.write(&world, &[
            (0, &head), (128, &camera), (224, &camera), (1024, &sky[..32 * 32 * 2]), (layout.at("OFF_FINE"), &sky), (layout.at("OFF_FG"), &faces),
            (776, &[noted.1.unwrap_or(0), 0, 1]), (layout.at("OFF_SILH + 16"), &[if noted.1.is_some() { TICK } else { 0 }]),
            (layout.at(area), &about), (layout.at(inputs), &panes),
        ]);
        let mut words = words(&control, 7, 3, false);
        words[14] |= EARLY;
        if wet {
            words[1] = water_word(&control);
        }
        let (own, bind) = (&self.own, self.binds(&world));
        let took = self.bench.go(|l, mark| {
            bind(l, &words);
            // SAFETY: the list is open with our arguments set, and the inputs are written.
            unsafe { own.panes(l, wet, &words, groups(size), mark) };
        });
        eprintln!("{took:?} {noted:?}");
        let raw = self.bench.read(&world, layout.at("OFF_GLASS + 256 + PIXELS * 12"), (w * h * 2) as usize);
        raw.chunks_exact(2).map(|v| (v[0] != u32::MAX).then(|| {
            let step = ((v[0] >> 27) as f32 - 24.0).exp2();
            let away = if wet { real(v[1] & 0xffff) } else { f32::from_bits(v[1]) };
            ([0, 9, 18].map(|bit| (v[0] >> bit & 511) as f32 * step), away)
        })).collect()
    }

    fn slot(&self, slot: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        // SAFETY: plain questions to a live heap and its device.
        let (start, step) = unsafe {
            (self.bench.heap.GetCPUDescriptorHandleForHeapStart(), self.bench.device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV))
        };
        D3D12_CPU_DESCRIPTOR_HANDLE { ptr: start.ptr + (slot * step) as usize }
    }

    /// A texture of four bytes a pixel that holds `words`, left in `state`.
    fn texture(
        &mut self, [w, h]: [u32; 2], format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT, flags: D3D12_RESOURCE_FLAGS, words: &[u32], state: D3D12_RESOURCE_STATES,
    ) -> ID3D12Resource {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D, Width: w.into(), Height: h, DepthOrArraySize: 1, MipLevels: 1, Format: format,
            SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 }, Flags: flags, ..Default::default()
        };
        let pitch = (w * 4).next_multiple_of(256);
        let mut rows = vec![0u32; (pitch / 4 * h) as usize];
        words.chunks_exact(w as usize).enumerate().for_each(|(y, line)| rows[y * (pitch / 4) as usize..][..w as usize].copy_from_slice(line));
        let up = upload(&self.bench.device, &rows);
        let mut made: Option<ID3D12Resource> = None;
        // SAFETY: plain creation, and a copy of whole rows that is waited for.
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
                gpu::turn(l, &made, D3D12_RESOURCE_STATE_COPY_DEST, state);
            });
            made
        }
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
        let mut out = Vec::new();
        for (slot, format, words) in [(10u32, DXGI_FORMAT_R32_FLOAT, &depth), (11, DXGI_FORMAT_R8G8B8A8_UNORM, &normals), (12, DXGI_FORMAT_R8G8B8A8_UNORM, &lit)] {
            let state = if slot == 12 { D3D12_RESOURCE_STATE_UNORDERED_ACCESS } else { D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE };
            let made = self.texture([w, h], format, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, words, state);
            // SAFETY: views of a live texture in our own heap.
            unsafe {
                if slot == 12 {
                    self.bench.device.CreateUnorderedAccessView(&made, None, None, self.slot(slot));
                } else {
                    self.bench.device.CreateShaderResourceView(&made, None, self.slot(slot));
                }
            }
            out.push(made);
        }
        out
    }

    /// The town with these settings, looked at like that: the light raw, the light denoised (none
    /// without a denoiser), and what each group took on average over the second half of the last turn.
    fn frames(&mut self, size: [u32; 2], room: Room, control: &Control, look: Look) -> (Vec<[f32; 3]>, Option<Vec<[f32; 3]>>, Vec<(&'static str, f64)>, u32, f64) {
        let [w, h] = size;
        let host = crate::host::host().unwrap();
        let world = host.uav_buffer(crate::hostmem::Pool::RayTracing, room.bytes()).expect("memory on the card");
        memory::begin(host, &world, room).unwrap();
        let layout = Layout::read(room);
        let f = f32::to_bits;
        let tall_ = h as f32 / w as f32;
        let sky_of = |by: f32| -> Vec<u32> { std::iter::repeat_n(halves([0.35 * by, 0.5 * by, 0.8 * by], 0.0), 256 * 256).flatten().collect() };
        let level = |at: usize| look.skies.get(at).or(look.skies.last()).copied().unwrap_or(1.0);
        let mut exposed = 1.0 / level(0);
        let sun = [0.35f32, -0.45, 0.82];
        #[allow(unused_mut)]
        let mut words = words(control, 7, 3, false);
        let mut spent: Vec<(&'static str, f64)> = Vec::new();
        let mut fastest = f64::MAX;
        let camera = |turn: f32, exposed: f32| {
            let (s, c) = turn.sin_cos();
            [f(c), f(-s), 0, f(exposed), 0, 0, f(tall_), 0, f(s), f(c), 0, 0, 0, 0, 0, 0]
        };
        let (mut frame, mut before, mut shadow, mut tints) = (0u32, look.turns[0].0, Vec::new(), None);
        let frames = look.turns[look.turns.len() - 1].1;
        for (at, now) in look.turns.iter().enumerate().flat_map(|(at, (_, frames))| (0..*frames).map(move |now| (at, now))) {
            let turn = look.turns[at].0;
            let (bright, exposed_before) = (level(at), exposed);
            exposed *= (1.0 / bright / exposed).powf(3.0 / ADAPTS);
            if now == 0 {
                let sky = sky_of(bright);
                self.bench.write(&world, &[(1024, &sky[..32 * 32 * 2]), (layout.at("OFF_FINE"), &sky)]);
                let (s, c) = turn.sin_cos();
                let (mut faces, mut colours) = (Vec::with_capacity((w * h * 4) as usize), Vec::with_capacity((w * h) as usize));
                for (x, y) in (0..h).flat_map(|y| (0..w).map(move |x| (x, y))) {
                    let ndc = [(x as f32 + 0.5) / w as f32 * 2.0 - 1.0, 1.0 - (y as f32 + 0.5) / h as f32 * 2.0];
                    let way = [ndc[0] * c + s, c - ndc[0] * s, ndc[1] * tall_];
                    // The street is wet, the houses are dull.
                    let seen = Town::seen([way[0] / way[1], 1.0, way[2] / way[1]]);
                    faces.extend(match seen {
                        Some((t, n, _)) => [f(t / way[1]), normal(n), if n[2] > 0.5 { 50 } else { 160 }, 0x00ff_ffff],
                        None => [0; 4],
                    });
                    colours.push(seen.map_or(0, |(.., part)| screen(COLOURS[part])));
                }
                shadow = self.pictures(size, &faces);
                self.bench.write(&world, &[(layout.at("OFF_FG"), &faces)]);
                tints = look.drawn.then(|| {
                    let format = windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM_SRGB;
                    self.texture(size, format, D3D12_RESOURCE_FLAG_NONE, &colours, D3D12_RESOURCE_STATE_COPY_SOURCE)
                });
            }
            let tick = frame + 2;
            frame += 1;
            let mut head = [0u32; 32];
            head[..8].copy_from_slice(&[tick, 0x5054_3237, room.pixels, room.word(), w, h, 0, f(exposed)]);
            // (a sun that is down has no light left, as "lampsCopy" leaves it)
            let day = if bright > 0.1 { bright } else { 0.0 };
            head[8..20].copy_from_slice(&[RECORDS[usize::from(!look.known)], 0, tick, 0, f(sun[0]), f(sun[1]), f(sun[2]), u32::from(bright > 0.1), f(6.0 * day), f(5.4 * day), f(4.5 * day), 0]);
            head[20..25].copy_from_slice(&[0, 0, 0, tick, tick]);
            // As the title's sun pass holds it: depth of 0.1 at one, then the same three ways.
            let own_ = camera(turn, exposed);
            let view = [w, h, 1, 0, f(-0.1), f(-1.0), own_[0], 0, own_[8], own_[1], 0, own_[9], 0, f(tall_), 0, 0, 10, 11, 12, 12, f(-sun[0]), f(-sun[1]), f(-sun[2])];
            let still = self.bench.read(&world, 24, 1)[0];
            head[6] = still;
            let level = self.bench.read(&world, 100, 7);
            head[25..32].copy_from_slice(&level);
            let cameras = if tick & 1 == 0 { [own_, camera(before, exposed_before)] } else { [camera(before, exposed_before), own_] };
            // (where it was: at the same place, or right after a turn nobody knows)
            let moved: Option<Vec<u32>> = (now < 2).then(|| {
                (0..h).flat_map(|y| (0..w).map(move |x| if now == 0 && at > 0 && turn != before { u32::MAX } else { (x + 512) * 8 | (y + 512) * 8 << 16 })).collect()
            });
            before = turn;
            let records = [RECORDS[usize::from(!look.known)], 0, 1];
            let mut parts: Vec<(u64, &[u32])> = vec![
                (0, &head), (128, &cameras[0]), (224, &cameras[1]), (776, &records), (800, &view), (912, &[0; 3]), (layout.at("OFF_CLEAN"), std::slice::from_ref(&tick)),
            ];
            if let Some(moved) = &moved {
                parts.push((layout.at("OFF_MOVED"), moved));
            }
            self.bench.write(&world, &parts);
            let pitch = drawn::pitch(size, room).unwrap();
            if tints.is_some() {
                words[7] |= drawn::word(pitch);
            }
            let (own, bind) = (&self.own, self.binds(&world));
            let took = self.bench.go(|l, mark| unsafe {
                if let Some(tints) = &tints {
                    mark("drawn");
                    // (as the gather's own passes leave it)
                    l.ResourceBarrier(&[everything()]);
                    drawn::rows(l, tints, &world, room.tints(), size, pitch);
                }
                let suns = sun_words(control, false);
                bind(l, &suns);
                own.sun(l, groups(size), suns[14] & CLEAN != 0, mark);
                l.SetComputeRoot32BitConstants(0, 16, words.as_ptr().cast(), 0);
                own.passes(l, &words, groups(size), room, (control.fog > 0.0).then_some(control.fog), mark);
                if words[14] & CLEAN != 0 {
                    own.clean(l, groups(size), control.spread, mark);
                }
            });
            if at + 1 == look.turns.len() && now >= frames / 2 {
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

/// With the words of `ORION_PT_TUNE` (as `LARP_PT_TUNE`), to try what a number is worth.
fn tuned(mut control: Control) -> Control {
    if let Ok(tune) = std::env::var("ORION_PT_TUNE") {
        control.read(&tune);
    }
    control
}

/// Every pass of a frame on the card, in order, for each choice: a town under the sun and an even
/// sky. What it costs, and how near it comes to the same light summed up over many long paths.
/// Lamps, glass and water are not in it.
#[test]
#[ignore = "run alone on a hardware adapter with ray tracing"]
fn a_frame_on_the_card() {
    let mut stage = Stage::new();
    let known = Look { known: true, drawn: false, turns: &[(0.0, 96)], skies: &[] };
    for size in [[1280, 720], [1920, 1080]] {
        let reference = (size[0] == 1280).then(|| {
            let control = Control { still: true, fog: 0.0, bounces: 8, samples: 4, ..Control::START };
            let room = Room::of(size, 18, false, false).unwrap();
            let (light, ..) = stage.frames(size, room, &control, known);
            picture_of("reference", size, &light);
            light
        });
        let mut rays_before = 0;
        for profile in &Profile::ALL[1..] {
            let room = profile.room(size).unwrap();
            let control = tuned(profile.control());
            let (raw, clean, spent, rays, fastest) = stage.frames(size, room, &control, Look { drawn: true, turns: &[(0.0, 32)], ..known });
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

/// As `stray`, but of the three colours each by itself.
fn astray(seen: &[[f32; 3]], truth: &[[f32; 3]]) -> f32 {
    let (mut error, mut count) = (0.0f64, 0.0f64);
    for (a, b) in seen.iter().zip(truth).filter(|(_, b)| luminance(**b) > 0.0) {
        let whole = f64::from(luminance(*b)) + 0.05;
        error += (0..3).map(|k| (f64::from(a[k] - b[k]) / whole).powi(2)).sum::<f64>() / 3.0;
        count += 1.0;
    }
    (error / count).sqrt() as f32
}

/// The same town where the textures do not have its colours: what the picture and the cells'
/// memory bring back of the light that bounces, on the first look and after the camera turned.
#[test]
#[ignore = "run alone on a hardware adapter with ray tracing"]
fn the_colours_of_a_town_come_from_the_picture() {
    const SIZE: [u32; 2] = [1280, 720];
    const TURN: f32 = 0.6;
    let mut stage = Stage::new();
    let long = Control { still: true, fog: 0.0, bounces: 8, samples: 4, ..Control::START };
    let still = Room::of(SIZE, 18, false, false).unwrap();
    let truth = [0.0, TURN].map(|turn| stage.frames(SIZE, still, &long, Look { known: true, drawn: false, turns: &[(turn, 96)], skies: &[] }).0);
    for profile in &Profile::ALL[1..] {
        let (room, control) = (profile.room(SIZE).unwrap(), profile.control());
        let mut error = |what: &str, known, drawn, turns: &[(f32, u32)]| {
            let light = stage.frames(SIZE, room, &control, Look { known, drawn, turns, skies: &[] }).1.expect("denoised");
            picture_of(&format!("colours-{}-{what}", profile.name()), SIZE, &light);
            astray(&light, &truth[usize::from(turns[turns.len() - 1].0 != 0.0)])
        };
        let known = error("known", true, false, &[(0.0, 48)]);
        let grey = error("grey", false, false, &[(0.0, 48)]);
        let drawn = error("drawn", false, true, &[(0.0, 48)]);
        let known_turned = error("known-turned", true, false, &[(0.0, 48), (TURN, 32)]);
        let grey_turned = error("grey-turned", false, false, &[(0.0, 48), (TURN, 32)]);
        let turned = error("turned", false, true, &[(0.0, 48), (TURN, 32)]);
        eprintln!("{}: colour error {known:.4} with the true textures, {grey:.4} all grey, {drawn:.4} grey with the picture; after a turn {known_turned:.4}, {grey_turned:.4}, {turned:.4}", profile.name());
        assert!(drawn < grey && turned < grey_turned, "the picture brings it nearer: {grey} {drawn}, {grey_turned} {turned}");
    }
    let said = debug_messages();
    assert!(said.is_empty(), "{said:#?}");
}

/// What `base.hlsli` says of single places before a wall that is red on the left and green on
/// the right: taken from the picture only where it shows them, without a jump where it stops.
#[test]
#[ignore = "run alone on a hardware adapter"]
fn a_base_colour_is_taken_only_from_what_the_picture_shows() {
    const SIZE: [u32; 2] = [320, 180];
    const RED: [f32; 3] = [0.6, 0.1, 0.05];
    const GREEN: [f32; 3] = [0.1, 0.5, 0.15];
    const GREY: [f32; 3] = [0.3; 3];
    const WALL: f32 = 10.0;
    let [w, h] = SIZE;
    let room = Room::of(SIZE, 18, true, false).unwrap();
    let layout = Layout::read(room);
    let at = |what: &str| layout.at(what);
    let mut bench = Bench::new();
    let host = crate::host::host().unwrap();
    let own = Own::new().expect("every pipeline");
    let probe = gpu::compute(&own.root, include_bytes!("shaders/probe.dxil")).unwrap();
    let uav = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
    let plain = |size| buffer(&bench.device, size, D3D12_HEAP_TYPE_DEFAULT, uav, D3D12_RESOURCE_STATE_COMMON);
    let (nothing, asked) = (plain(1 << 20), plain(1 << 16));
    let world = host.uav_buffer(crate::hostmem::Pool::RayTracing, room.bytes()).unwrap();
    memory::begin(host, &world, room).unwrap();
    // SAFETY: views of a live buffer in our own heap: every record holds nothing.
    unsafe {
        let raw = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_TYPELESS, ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Buffer: D3D12_BUFFER_SRV { NumElements: 1 << 18, Flags: D3D12_BUFFER_SRV_FLAG_RAW, ..Default::default() } },
        };
        let step = bench.device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
        let start = bench.heap.GetCPUDescriptorHandleForHeapStart();
        (0..64).for_each(|i| bench.device.CreateShaderResourceView(&nothing, Some(&raw), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: start.ptr + i * step }));
    }
    let kinds = kinds(&mut bench, &[]);
    let f = f32::to_bits;
    let pitch = drawn::pitch(SIZE, room).unwrap();
    let mut faces = Vec::new();
    let mut tints = vec![0u32; (pitch / 4 * h) as usize];
    for (x, y) in (0..h).flat_map(|y| (0..w).map(move |x| (x, y))) {
        faces.extend([f(WALL), normal([0.0, -1.0, 0.0]), 128, 0x0080_0080]);
        // (three stripes at the top: black, white, and black again)
        let c = if y < 20 { if (100..200).contains(&x) { [1.0; 3] } else { [0.0; 3] } } else if x < w / 2 { RED } else { GREEN };
        tints[(y * (pitch / 4) + x) as usize] = screen(c);
    }
    let tall_ = h as f32 / w as f32;
    let camera = |x: f32| [f(1.0), 0, 0, f(1.0), 0, 0, f(tall_), 0, 0, f(1.0), 0, 0, f(x), 0, 0, 0];
    bench.write(&world, &[(at("OFF_FG"), &faces), (at("OFF_TINT"), &tints)]);
    #[derive(Clone, Copy)]
    struct Ask {
        place: [f32; 3],
        faces: [f32; 3],
        wide: f32,
        make: bool,
    }
    // Of a place on the wall by the pixel that shows it.
    let on = |x: f32, y: f32| Ask {
        place: [(x / w as f32 * 2.0 - 1.0) * WALL, WALL, (1.0 - y / h as f32 * 2.0) * tall_ * WALL], faces: [0.0, -1.0, 0.0], wide: 0.3, make: false,
    };
    // The colour, how sure the picture is and how sure the cell.
    let mut ask = |tick: u32, picture: bool, early: Option<f32>, asks: &[Ask]| -> Vec<([f32; 3], f32, f32)> {
        let head = [tick, 0x5054_3237, room.pixels, room.word(), w, h, 0, f(1.0), 3, 0, tick, 0];
        let glass = camera(early.unwrap_or(0.0));
        bench.write(&world, &[(0, &head), (128, &camera(0.0)), (224, &camera(0.0)), (at("OFF_GLASS") + 32, &glass)]);
        let words_: Vec<u32> = asks.iter().flat_map(|a| {
            let mut v = [0u32; 16];
            v[..3].copy_from_slice(&a.place.map(f));
            v[4..7].copy_from_slice(&a.faces.map(f));
            (v[7], v[8]) = (f(a.wide), u32::from(a.make));
            v
        }).collect();
        bench.write(&asked, &[(0, &words_)]);
        let mut words = words(&Profile::Balanced.control(), 7, 3, false);
        words[7] |= if picture { drawn::word(pitch) } else { 0 };
        words[14] |= if early.is_some() { EARLY } else { 0 };
        // SAFETY: an open list, live buffers and views.
        bench.go(|l, _| unsafe {
            l.SetComputeRootSignature(&own.root);
            l.SetComputeRootUnorderedAccessView(1, world.GetGPUVirtualAddress());
            l.SetComputeRootUnorderedAccessView(4, asked.GetGPUVirtualAddress());
            l.SetComputeRootShaderResourceView(6, kinds.GetGPUVirtualAddress());
            l.SetComputeRoot32BitConstants(0, 16, words.as_ptr().cast(), 0);
            l.SetPipelineState(&probe);
            l.Dispatch(asks.len() as u32, 1, 1);
            l.ResourceBarrier(&[everything()]);
        });
        bench.read(&asked, 0, asks.len() * 16).chunks_exact(16).map(|v| {
            let r = |i: usize| f32::from_bits(v[i]);
            ([r(8), r(9), r(10)], r(11), r(12))
        }).collect()
    };
    let near = |a: [f32; 3], b: [f32; 3], by: f32| a.iter().zip(b).all(|(a, b)| (a - b).abs() <= by);

    // Taken: what the picture shows, whichever of the two colours; both on their edge.
    let said = ask(2, true, None, &[on(80.5, 90.5), on(240.5, 90.5), on(160.0, 90.5), on(50.5, 10.5), on(150.5, 10.5)]);
    assert!(near(said[0].0, RED, 0.01) && said[0].1 > 0.99, "{:?}", said[0]);
    assert!(near(said[1].0, GREEN, 0.01) && said[1].1 > 0.99, "{:?}", said[1]);
    assert!(near(said[2].0, [0.35, 0.3, 0.1], 0.02), "{:?}", said[2]);
    // No surface takes all the light away, and none sends all of it on.
    assert_eq!((said[3].0, said[4].0), ([0.02; 3], [0.9; 3]));

    // Not taken: behind the wall, before it, facing another way, out of the picture, behind the eye.
    let base = on(80.5, 90.5);
    let along = |by: f32| Ask { place: base.place.map(|v| v * by), ..base };
    let refused = [
        along(1.2), along(0.8), Ask { faces: [1.0, 0.0, 0.0], ..base }, Ask { faces: [0.0, 1.0, 0.0], ..base }, on(-20.0, 90.0), on(80.0, 200.0),
        Ask { place: [0.0, -5.0, 0.0], ..base },
    ];
    for (i, said) in ask(2, true, None, &refused).iter().enumerate() {
        assert!(said.1 == 0.0 && near(said.0, GREY, 1e-4), "{i}: {said:?}");
    }
    // Nor at all where the picture's colours were not copied.
    assert!(ask(2, false, None, &[base]).iter().all(|said| said.1 == 0.0 && near(said.0, GREY, 1e-4)));

    // Out of the picture a quarter of a pixel at a time, and away from the wall a millimetre at a
    // time: less and less sure, never a jump, and at the end the colour that stands in for it.
    let leaving: Vec<Ask> = (0..80).map(|i| on(12.0 - i as f32 * 0.25, 90.5)).collect();
    let lifting: Vec<Ask> = (0..160).map(|i| Ask { place: [base.place[0], WALL + i as f32 * 0.001, base.place[2]], ..base }).collect();
    for (what, way) in [("leaving", leaving), ("lifting", lifting)] {
        let said = ask(2, true, None, &way);
        assert!(said[0].1 > 0.99 && near(said[0].0, RED, 0.01) && near(said[way.len() - 1].0, GREY, 1e-4), "{what}");
        for pair in said.windows(2) {
            assert!(pair[1].1 <= pair[0].1 + 1e-4, "{what}: sure again {pair:?}");
            assert!(near(pair[0].0, pair[1].0, 0.05), "{what}: a jump {pair:?}");
        }
    }

    // Ahead of the gather the picture is of the camera before this one's.
    let went = 0.5;
    let moved = Ask { place: [base.place[0] - went, base.place[1], base.place[2]], ..base };
    assert!(near(ask(2, true, Some(went), &[moved])[0].0, RED, 0.01));

    // What was seen is remembered where the picture shows it no more, but not in a fine mirror,
    // and not for ever.
    let asks: Vec<Ask> = (0..64).map(|i| Ask { make: true, ..on(60.5 + (i % 8) as f32 * 4.0, 60.5 + (i / 8) as f32 * 4.0) }).collect();
    assert!(ask(2, false, None, &asks).iter().all(|said| said.2 == 0.0), "nothing seen, nothing known");
    (3..67).for_each(|tick| _ = ask(tick, true, None, &asks));
    let kept = ask(67, false, None, &asks);
    assert!(kept.iter().all(|said| said.2 > 0.5), "each cell saw it: {:?}", kept.iter().map(|said| said.2).fold(1.0, f32::min));
    let far = |c: [f32; 3]| (c[0] - RED[0]).abs();
    assert!(kept.iter().all(|said| far(said.0) < 0.5 * far(GREY)), "{:?}", kept[0]);
    let narrow: Vec<Ask> = asks.iter().map(|a| Ask { wide: 0.002, make: false, ..*a }).collect();
    assert!(ask(67, false, None, &narrow).iter().all(|said| near(said.0, GREY, 1e-4)));
    let late = ask(67 + 36_000, false, None, &asks);
    assert!(late.iter().all(|said| said.2 < 0.01 && near(said.0, GREY, 0.01)), "{:?}", late[0]);
    let said = debug_messages();
    assert!(said.is_empty(), "{said:#?}");
}

/// "glassTrace" and "waterTrace" on the card, ahead of the gather as in a frame of the title's:
/// they find the street, with its colours; and where the records name slots that hold something
/// else, or are not records at all, the card holds and things are the grey of what is not known.
#[test]
#[ignore = "run alone on a hardware adapter with ray tracing"]
fn glass_and_water_mirror_the_street_whatever_its_records_name() {
    const SIZE: [u32; 2] = [640, 360];
    let mut stage = Stage::new();
    for wet in [false, true] {
        let what = if wet { "water" } else { "glass" };
        let mut seen = |noted, name: &str| {
            let found = stage.mirrored(SIZE, wet, noted);
            let light: Vec<[f32; 3]> = found.iter().map(|v| v.map_or([0.0; 3], |v| v.0)).collect();
            picture_of(&format!("{what}-{name}"), SIZE, &light);
            assert!(light.iter().flatten().all(|v| v.is_finite() && *v >= 0.0), "{what} {name}");
            let near = found.iter().flatten().filter(|(_, away)| *away > 0.0 && *away < 100.0).count();
            (light, found.iter().flatten().count(), near)
        };
        let (plain, rays, near) = seen((PLAIN, None), "plain");
        let all = (SIZE[0] * SIZE[1]) as usize;
        // (water shares its rays out over two frames, and lies in the lower half)
        assert!(rays >= if wet { all / 5 } else { all }, "{what}: {rays} of {all} have a ray");
        assert!(near > rays / 20, "{what}: {near} of {rays} meet the houses");
        let apart = |other: &[[f32; 3]]| {
            let off: f32 = plain.iter().zip(other).map(|(a, b)| (0..3).map(|k| (a[k] - b[k]).abs()).sum::<f32>()).sum();
            off / plain.iter().flatten().sum::<f32>()
        };
        // The textures are read where there are some.
        let coloured = apart(&seen((RECORDS[0], None), "known").0);
        assert!(coloured > 0.01, "{what}: the colours of the houses, {coloured}");
        for (noted, name) in [
            ((ASTRAY, None), "astray"),                       // the numbers name something else
            ((TEXTURES[0], Some(ASTRAY)), "astray-of-the-sun"), // as noted in this frame
            ((TEXTURES[0], None), "no-records"),              // the slot has a texture by now
            ((UNKNOWN, None), "unwritten"),
            ((999_999, None), "past-the-end"),
        ] {
            let off = apart(&seen(noted, name).0);
            eprintln!("{what}, {name}: {off:.4} from plain, {coloured:.4} with the colours");
            assert!(off < 0.02, "{what} {name}: {off}");
        }
    }
    let said = debug_messages();
    assert!(said.is_empty(), "{said:#?}");
}

/// The sky goes from day to night at once, as when the hour is changed: the light has to come down
/// with it, in what is kept of the picture and in the cells, while the eye still gets used to it.
#[test]
#[ignore = "run alone on a hardware adapter with ray tracing"]
fn the_light_of_the_day_does_not_stay_at_night() {
    const SIZE: [u32; 2] = [1280, 720];
    const NIGHT: f32 = 0.001;
    let mut stage = Stage::new();
    let look = Look { known: true, drawn: false, turns: &[(0.0, 96)], skies: &[NIGHT] };
    let long = Control { still: true, fog: 0.0, bounces: 8, samples: 4, ..Control::START };
    let truth = stage.frames(SIZE, Room::of(SIZE, 18, false, false).unwrap(), &long, look).0;
    let mut late = false;
    let mean = |light: &[[f32; 3]]| light.iter().map(|c| f64::from(luminance(*c))).sum::<f64>() / light.len() as f64;
    for profile in &Profile::ALL[1..] {
        let (room, control) = (profile.room(SIZE).unwrap(), profile.control());
        let control = tuned(control);
        for frames in [15, 30, 60, 240] {
            // (the eye is not there yet: as bright as the exposure makes it)
            let light = stage.frames(SIZE, room, &control, Look { turns: &[(0.0, 48), (0.0, frames)], skies: &[1.0, NIGHT], ..look }).1.expect("denoised");
            let exposed = f64::from(NIGHT).powf((1.0 - 3.0 / f64::from(ADAPTS)).powi(frames as i32));
            let part = mean(&light) / (mean(&truth) * exposed);
            eprintln!("{} {frames} frames after nightfall: {part:.3} of the light there is", profile.name());
            late |= frames >= 60 && !(0.85..1.15).contains(&part);
        }
    }
    assert!(!late, "light of the day stays");
    let said = debug_messages();
    assert!(said.is_empty(), "{said:#?}");
}
