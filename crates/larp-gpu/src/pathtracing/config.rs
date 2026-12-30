//! What each choice of the path tracing is, and the settings its passes read.
//! `Control` and what its fields mean are adapted from VIPT, commit 759e553
//! (`crates/larp-gpu/src/full_pt.rs`, GPL-3.0); the profiles and the budget are ORION's.

/// The choices of the setting `path_tracing`. Each is a different way to trace, not a label.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum Profile {
    #[default]
    Off = 0,
    Lite = 1,
    Balanced = 2,
}

impl Profile {
    pub const ALL: [Profile; 3] = [Profile::Off, Profile::Lite, Profile::Balanced];

    pub(super) fn of(word: u8) -> Self {
        Self::ALL.into_iter().find(|p| *p as u8 == word).unwrap_or(Self::Off)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Lite => "lite",
            Self::Balanced => "balanced",
        }
    }

    /// How many cells the light cache has, as a power of two.
    pub(super) fn cells_log2(self) -> u32 {
        if self == Self::Lite { 18 } else { 19 }
    }

    /// The memory this choice needs, and no more: glass, water and a second path for each pixel
    /// have theirs only where `control` asks for them.
    pub(super) fn room(self, picture: [u32; 2], control: &Control) -> Option<super::memory::Room> {
        super::memory::Room::of(picture, self.cells_log2(), control.water != 0, control.samples > 1).map(|r| r.glazed(control.glass != 0))
    }

    /// What our passes may take of the card each frame, in milliseconds, before they do with
    /// less ([`Control::lowered`]): what the dearest streets took on an RX 7600 at 1280 x 720 and
    /// a little more.
    pub(super) fn budget(self) -> Option<f32> {
        match self {
            Self::Off => None,
            Self::Lite => Some(20.0),
            Self::Balanced => Some(30.0),
        }
    }

    pub(super) fn control(self) -> Control {
        let base = Control::START;
        match self {
            // One new path for every other pixel, two bounces, a short reach.
            Self::Off | Self::Lite => Control {
                bounces: 2, half: true, merge: 0.3, share: 1, cells: 16, reach: 800.0, sun_reach: 800.0,
                water: 0, fog: 0.0, spread: 3, ..base
            },
            // A path for every pixel; water has one for every other. (A second path, a second lamp
            // and longer ways took up to 7 ms more on an RX 7600 at 1280 x 720 and came no nearer
            // to the reference: there is no level above this one.)
            Self::Balanced => Control { bounces: 4, cells: 32, reach: 1500.0, sun_reach: 1500.0, water: 2, ..base },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Control {
    pub(super) strength: f32,
    /// The part of the picture's width left to the title's own light, to compare the two.
    pub(super) split: f32,
    pub(super) bounces: u32,
    pub(super) samples: u32,
    pub(super) far: f32,
    pub(super) clamp: f32,
    pub(super) reach: f32,
    pub(super) sun_reach: f32,
    pub(super) sun: f32,
    pub(super) lamps: bool,
    /// Whether the sky gives light; without it, for tests, the rest is seen alone.
    pub(super) sky: bool,
    pub(super) mirrors: bool,
    /// How many lamps a pixel asks.
    pub(super) picks: u32,
    /// What of the title's own light is left out (`CUT` in mod.rs).
    pub(super) cut: u32,
    pub(super) merge: f32,
    /// Every other pixel sends no new path while it still knows a way.
    pub(super) half: bool,
    /// How far, by its distance, a pixel looks for plants in the picture.
    pub(super) plants: f32,
    /// How much of the title's own measure of narrow places dims the light:
    /// everywhere, among plants (which the rays' scene has not), and on dull mirrors.
    pub(super) deep: f32,
    pub(super) green: f32,
    pub(super) veil: f32,
    /// How near a lamp its housing does not shade it, and how near a plant its own do not.
    pub(super) gap: f32,
    pub(super) hedge: f32,
    /// Whose shade of trees: 0 the rays', 1 the title's for far lumps, 2 for all leaves.
    pub(super) trees: u32,
    /// The title's shadow counts where it lets less than one part of this through.
    pub(super) fine: f32,
    /// How strong the light is that surfaces send into the haze.
    pub(super) fog: f32,
    /// Whether light that bounces asks only the lamps near where it lands.
    pub(super) grid: bool,
    /// For how many frames a pixel keeps to a way it found light along, 2 to this; 0 none.
    pub(super) restir: u32,
    /// How many pixels around may lend a pixel their ways.
    pub(super) share: u32,
    /// Whether light that bounces ends in the light cache, and how many of its cells get new
    /// light each frame, in thousands.
    pub(super) cache: bool,
    pub(super) cells: u32,
    /// The least radius of a lamp, for the edge of its shadows.
    pub(super) least: f32,
    /// The reference: long paths, nothing kept, shared or filtered, summed up for as long as
    /// the camera rests.
    pub(super) still: bool,
    /// Whether rays go by what others found from the same place before.
    pub(super) hints: bool,
    /// How much of the light that bounces outdoors counts, and how much the shade there gets.
    pub(super) outdoor: f32,
    pub(super) shade: f32,
    /// How much narrower than they are mirrors spread, 0 as they are.
    pub(super) sharp: f32,
    /// What glass in front of the picture mirrors: 0 the title's, 1 ours, 2 ours and the
    /// title's own left out.
    pub(super) glass: u32,
    /// What water mirrors: 0 the title's, 1 ours, 2 ours with a ray for every other pixel.
    pub(super) water: u32,
    pub(super) wet: f32,
    pub(super) glints: f32,
    pub(super) drown: f32,
    pub(super) see: f32,
    /// ORION's denoiser: how many times its filter goes over the light, 0 not at all.
    pub(super) spread: u32,
}

impl Control {
    pub(super) const START: Control = Control {
        strength: 1.0,
        split: 0.0,
        bounces: 6,
        samples: 1,
        far: 20000.0,
        clamp: 100.0,
        reach: 2000.0,
        sun_reach: 2000.0,
        sun: 1.0,
        lamps: true,
        sky: true,
        mirrors: true,
        picks: 1,
        cut: 3,
        merge: 0.5,
        half: false,
        plants: 1.0,
        deep: 0.55,
        green: 1.0,
        veil: 1.0,
        gap: 0.35,
        hedge: 0.5,
        trees: 1,
        fine: 1.0,
        fog: 1.0,
        grid: true,
        restir: 1,
        share: 2,
        cache: true,
        cells: 48,
        least: 0.004,
        still: false,
        // What they win in evenness did not show, outdoors nor in a lamp-lit room.
        hints: false,
        outdoor: 1.0,
        shade: 0.75,
        sharp: 1.0,
        // Off in every profile: "glassTrace" read an address that is nobody's in two starts, and the
        // card was lost each time (0x887A0006; DRED names its dispatch). Three later runs of about
        // 20 minutes lasted, but why is not known. The title's own reflections stay.
        // `LARP_PT_TUNE=glass=1` runs it.
        glass: 0,
        water: 1,
        wet: 1.1,
        glints: 0.0,
        drown: 0.5,
        see: 0.22,
        spread: 4,
    };

    /// `key=value` words, for tests while ORION is being worked on (`LARP_PT_TUNE`).
    pub(super) fn read(&mut self, text: &str) {
        for word in text.split([' ', ',', ';']).filter(|w| !w.is_empty()) {
            let pair = word.split_once('=').and_then(|(k, v)| Some((k, v.parse::<f32>().ok().filter(|v| v.is_finite())?)));
            if pair.and_then(|(key, value)| self.set(key, value)).is_none() {
                tracing::warn!(word, "path tracing: a word of LARP_PT_TUNE it does not take, ignored");
            }
        }
    }

    fn set(&mut self, key: &str, v: f32) -> Option<()> {
        match key {
            "strength" => self.strength = v.clamp(0.0, 4.0),
            "split" => self.split = v.clamp(0.0, 1.0),
            "bounces" => self.bounces = (v as u32).clamp(1, 8),
            "samples" => self.samples = (v as u32).clamp(1, 4),
            "far" => self.far = v.clamp(10.0, 20000.0),
            "clamp" => self.clamp = v.max(0.1),
            "reach" => self.reach = v.clamp(1.0, 5000.0),
            "sunreach" => self.sun_reach = v.clamp(1.0, 5000.0),
            "sun" => self.sun = v.clamp(0.0, 1.0),
            "lamps" => self.lamps = v != 0.0,
            "sky" => self.sky = v != 0.0,
            "mirrors" => self.mirrors = v != 0.0,
            "picks" => self.picks = (v as u32).clamp(1, 8),
            "cut" => self.cut = v as u32 & 31,
            "merge" => self.merge = v.clamp(0.0, 2.0),
            "half" => self.half = v != 0.0,
            "plants" => self.plants = v.clamp(0.0, 4.0),
            "deep" => self.deep = v.clamp(0.0, 4.0),
            "green" => self.green = v.clamp(0.0, 4.0),
            "veil" => self.veil = v.clamp(0.0, 4.0),
            "gap" => self.gap = v.clamp(0.0, 2.0),
            "hedge" => self.hedge = v.clamp(0.0, 4.0),
            "trees" => self.trees = (v as u32).min(2),
            "fine" => self.fine = v.clamp(1.0, 100.0),
            "fog" => self.fog = v.clamp(0.0, 8.0),
            "grid" => self.grid = v != 0.0,
            "restir" => self.restir = (v as u32).min(5),
            "share" => self.share = (v as u32).min(4),
            "cache" => self.cache = v != 0.0,
            "cells" => self.cells = (v as u32).clamp(1, 64),
            "least" => self.least = v.clamp(0.0, 0.5),
            "still" => self.still = v != 0.0,
            "hints" => self.hints = v != 0.0,
            "outdoor" => self.outdoor = v.clamp(0.0, 2.5),
            "shade" => self.shade = v.clamp(0.0, 2.5),
            "sharp" => self.sharp = v.clamp(0.0, 1.0),
            "glass" => self.glass = (v as u32).min(2),
            "water" => self.water = (v as u32).min(2),
            "wet" => self.wet = v.clamp(0.0, 15.0),
            "glints" => self.glints = v.clamp(0.0, 15.0),
            "drown" => self.drown = v.clamp(0.0, 15.0),
            "see" => self.see = v.clamp(0.0, 1.0),
            "spread" => self.spread = (v as u32).min(6),
            _ => return None,
        }
        Some(())
    }

    /// As the variables of this start change it.
    pub(super) fn with_env(mut self, read: impl Fn(&str) -> Option<String>) -> Self {
        if let Some(split) = read("LARP_PT_SPLIT_X").and_then(|v| v.trim().parse::<f32>().ok()).filter(|v| v.is_finite()) {
            self.split = split.clamp(0.0, 1.0);
        }
        if read("LARP_PT_DENOISE").is_some_and(|v| matches!(v.trim(), "0" | "off")) {
            self.spread = 0;
        }
        if let Some(text) = read("LARP_PT_TUNE") {
            self.read(&text);
        }
        self
    }

    /// The same with less work, a step at a time: what the budget of a profile brings about.
    pub(super) fn lowered(mut self, steps: u32) -> Self {
        if steps >= 1 {
            self.cells = (self.cells / 2).max(8);
            self.bounces = self.bounces.min(4);
            self.samples = 1;
        }
        if steps >= 2 {
            self.half = true;
            self.water = if self.water == 1 { 2 } else { self.water };
        }
        if steps >= 3 {
            self.bounces = self.bounces.min(2);
            self.picks = 1;
            self.share = self.share.min(1);
            self.fog = 0.0;
            // The title's own water. Ours was seen to take 100 ms beside a pool.
            self.water = 0;
        }
        self
    }
}

/// The most steps [`Control::lowered`] has.
pub(super) const STEPS: u32 = 3;

/// Which step the budget asks for next, from the time our passes took on average.
pub(super) fn step_for(step: u32, took: f32, budget: Option<f32>) -> u32 {
    match budget {
        None => 0,
        Some(most) if took > most => (step + 1).min(STEPS),
        // Well below it: one step costs about a third more, which has to fit too.
        Some(most) if took < 0.6 * most => step.saturating_sub(1),
        Some(_) => step,
    }
}

/// For how many of the clock's windows the last step stays once it was needed: what it leaves out
/// may be what cost too much, and would be back at once.
pub(super) const REST: u32 = 60;

/// [`step_for`], and how much of that rest is left.
pub(super) fn step_after(step: u32, rest: u32, took: f32, budget: Option<f32>) -> (u32, u32) {
    let next = step_for(step, took, budget);
    match (step, next) {
        _ if budget.is_none() => (next, 0),
        (_, STEPS) if step < STEPS => (STEPS, REST),
        (STEPS, n) if n < STEPS && rest > 0 => (STEPS, rest - 1),
        _ => (next, rest.saturating_sub(1)),
    }
}

/// Switches of `tune` (`trace.hlsl`).
pub(super) const CACHE: u32 = 0x200;
pub(super) const REFERENCE: u32 = 0x400;
pub(super) const HALF: u32 = 0x1000;
pub(super) const GRID: u32 = 0x2000;
pub(super) const HINTED: u32 = 0x4000;
pub(super) const EARLY: u32 = 0x8000;
pub(super) const CLEAN: u32 = 0x20;
/// A bit of `scenes` (`trace.hlsl`).
pub(super) const NO_SKY: u32 = 2;

/// The settings of the water, as "samples" of `glass.hlsl` holds them; 0 without.
pub(super) fn water_word(c: &Control) -> u32 {
    let sixteenths = |v: f32| ((v * 16.0).round() as u32).min(255);
    if c.water == 0 {
        return 0;
    }
    c.water | ((c.see * 63.0).round() as u32).min(63) << 2 | sixteenths(c.wet) << 8 | sixteenths(c.glints) << 16 | sixteenths(c.drown) << 24
}

/// The settings as the passes of ours read them.
pub(super) fn words(c: &Control, whole: u32, cut: u32, near: bool) -> [u32; 16] {
    let part = |v: f32, bit: u32| ((v * 100.0).round() as u32).min(1023) << bit;
    let when = |on: bool, bit: u32| if on { bit } else { 0 };
    let grid = when(c.grid && c.lamps, GRID);
    let tune = if c.still {
        REFERENCE | grid
    } else {
        c.restir.min(5) | c.share.min(4) << 6 | grid | when(c.cache, CACHE) | when(c.half, HALF) | when(c.hints, HINTED)
            | when(c.spread > 0, CLEAN)
    };
    [
        if c.still { 8 } else { c.bounces },
        c.samples,
        c.plants.to_bits(),
        part(c.deep, 0) | part(c.green, 10) | part(c.veil, 20),
        c.strength.to_bits(),
        c.split.to_bits(),
        whole | ((c.merge * 100.0) as u32) << 8 | cut << 16 | ((c.sharp * 50.0).round() as u32) << 26,
        u32::from(near) | when(!c.sky, NO_SKY),
        c.far.to_bits(),
        c.clamp.to_bits(),
        c.gap.to_bits(),
        c.hedge.to_bits(),
        c.reach.to_bits(),
        c.sun_reach.to_bits(),
        tune | ((c.least * 500.0).round() as u32).min(255) << 16 | ((c.outdoor * 100.0).round() as u32).min(255) << 24,
        c.picks | c.cells * 16 << 8 | ((c.shade * 100.0).round() as u32).min(255) << 20,
    ]
}

/// The same for the passes of the sun, which take some of the words for their own.
pub(super) fn sun_words(c: &Control, second: bool) -> [u32; 16] {
    let mut words = [0u32; 16];
    words[0] = c.fine.to_bits();
    words[1] = c.trees;
    words[4] = c.sun.to_bits();
    words[5] = c.split.to_bits();
    words[7] = u32::from(second);
    words[13] = c.sun_reach.to_bits();
    words[14] = if c.spread > 0 && !c.still { CLEAN } else { 0 };
    words
}
