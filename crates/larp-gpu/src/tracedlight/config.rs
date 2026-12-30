//! What a traced lighting pass is told besides the frame: its rays and how far they reach.
//! Adapted from larp-more-better v0.9.1 (`crates/larp-gpu/src/pt/config.rs`, GPL-3.0-or-later).

/// The variables that tune the passes, and what each sets. None of them turns a pass on.
const KEYS: [&str; 12] = [
    "LARP_PT_SUN_SPP",
    "LARP_PT_SUN_RADIUS_DEG",
    "LARP_PT_GI_SPP",
    "LARP_PT_GI_RADIUS",
    "LARP_PT_GI_STRENGTH",
    "LARP_PT_CONTACT_MASK",
    "LARP_PT_RTAO_RADIUS",
    "LARP_PT_RTAO_STRENGTH",
    "LARP_PT_AO_RECEIVER_BEGIN",
    "LARP_PT_AO_RECEIVER_END",
    "LARP_PT_SPLIT_X",
    "LARP_PT_FILTER",
];

/// A switch that turns a pass on: only a plain yes does.
pub(super) fn opted_in(value: Option<&str>) -> bool {
    value.is_some_and(|value| switch(value.trim()) == Some(true))
}

fn switch(text: &str) -> Option<bool> {
    match text.to_ascii_lowercase().as_str() {
        "1" | "true" | "on" | "yes" => Some(true),
        "0" | "false" | "off" | "no" => Some(false),
        _ => None,
    }
}

fn ray_mask(text: &str) -> Option<u32> {
    let text = text.to_ascii_lowercase();
    let mask = match text.strip_prefix("0x") {
        Some(digits) => u32::from_str_radix(digits, 16),
        None => text.parse(),
    };
    mask.ok().filter(|mask| (1..=0xff).contains(mask))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Params {
    /// Rays towards the sun of each pixel, and the sun's radius as seen from the ground.
    pub(super) sun_spp: u32,
    pub(super) sun_radius_deg: f32,
    pub(super) gi_spp: u32,
    pub(super) gi_radius: f32,
    pub(super) gi_strength: f32,
    /// The instances the occlusion rays meet.
    pub(super) contact_mask: u32,
    /// The half-resolution occlusion's reach and strength.
    pub(super) rtao_radius: f32,
    pub(super) rtao_strength: f32,
    /// Where the half-resolution occlusion begins to fade, and where it ends, in metres.
    pub(super) ao_receiver_begin: f32,
    pub(super) ao_receiver_end: f32,
    /// The part of the picture's width left to the title's own light, to compare the two.
    pub(super) split_x: f32,
    /// Averages the few rays of a pixel with its neighbours on the same surface.
    pub(super) filter: bool,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            sun_spp: 2,
            sun_radius_deg: 0.27,
            gi_spp: 2,
            gi_radius: 1.75,
            gi_strength: 0.42,
            contact_mask: 0xDA,
            rtao_radius: 1.5,
            rtao_strength: 0.70,
            ao_receiver_begin: 60.0,
            ao_receiver_end: 90.0,
            split_x: 0.0,
            filter: true,
        }
    }
}

impl Params {
    /// The half-resolution passes read their own reach and strength where the others read theirs.
    pub(super) fn at_half(self) -> Self {
        Self { gi_radius: self.rtao_radius, gi_strength: self.rtao_strength, ..self }
    }

    fn set(&mut self, name: &str, value: &str) -> Option<()> {
        let number = |least: f32, most: f32| {
            value.parse::<f32>().ok().filter(|v| v.is_finite()).map(|v| v.clamp(least, most))
        };
        let count = |most: u32| value.parse::<u32>().ok().map(|v| v.clamp(1, most));
        match name {
            "LARP_PT_SUN_SPP" => self.sun_spp = count(16)?,
            "LARP_PT_SUN_RADIUS_DEG" => self.sun_radius_deg = number(0.05, 3.0)?,
            "LARP_PT_GI_SPP" => self.gi_spp = count(8)?,
            "LARP_PT_GI_RADIUS" => self.gi_radius = number(0.25, 12.0)?,
            "LARP_PT_GI_STRENGTH" => self.gi_strength = number(0.0, 1.0)?,
            "LARP_PT_CONTACT_MASK" => self.contact_mask = ray_mask(value)?,
            "LARP_PT_RTAO_RADIUS" => self.rtao_radius = number(0.25, 12.0)?,
            "LARP_PT_RTAO_STRENGTH" => self.rtao_strength = number(0.0, 1.0)?,
            "LARP_PT_AO_RECEIVER_BEGIN" => self.ao_receiver_begin = number(0.0, 4096.0)?,
            "LARP_PT_AO_RECEIVER_END" => self.ao_receiver_end = number(1.0, 4096.0)?,
            "LARP_PT_SPLIT_X" => self.split_x = number(0.0, 1.0)?,
            "LARP_PT_FILTER" => self.filter = switch(value)?,
            _ => return None,
        }
        Some(())
    }

    pub(super) fn with_env(mut self, read: impl Fn(&str) -> Option<String>) -> Self {
        for name in KEYS {
            if let Some(value) = read(name)
                && self.set(name, value.trim()).is_none()
            {
                tracing::warn!(name, value, "traced light: a value it does not take, ignored");
            }
        }
        self
    }

    /// As the variables of this start have them.
    pub(super) fn current() -> Self {
        static NOW: std::sync::OnceLock<Params> = std::sync::OnceLock::new();
        *NOW.get_or_init(|| Self::default().with_env(|name| std::env::var(name).ok()))
    }
}
