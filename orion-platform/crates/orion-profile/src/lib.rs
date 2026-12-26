//! Title profiles: everything that is specific to one piece of software lives
//! in a data file, never in the engine.
//!
//! A profile states what the software needs. [`evaluate`] compares that with a
//! hardware report and says, requirement by requirement, what was asked, what
//! was found and whether it holds. A requirement whose query failed is
//! reported as unknown, never as met.

use std::path::Path;

use orion_hw::{Adapter, HardwareReport, feature_level_name, shader_model_name};
use serde::{Deserialize, Serialize};

pub const SCHEMA: u32 = 1;

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// A test program written for Orion.
    #[default]
    Lab,
    /// Third-party software the user is entitled to run.
    Title,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct TitleProfile {
    pub schema: u32,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub kind: Kind,
    /// Where the requirements come from, so a reader can weigh them.
    #[serde(default)]
    pub source: String,
    /// How the executable is recognised. Absent for lab programs.
    #[serde(default)]
    pub identity: Option<Identity>,
    #[serde(default)]
    pub requires: Requirements,
    #[serde(default)]
    pub budgets: Budgets,
    /// Lab tests that exercise what this profile needs.
    #[serde(default)]
    pub lab_tests: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Identity {
    pub algorithm: String,
    pub digest: String,
}

impl Identity {
    pub fn matches(&self, algorithm: &str, digest: &str) -> bool {
        self.algorithm.eq_ignore_ascii_case(algorithm) && self.digest.eq_ignore_ascii_case(digest)
    }
}

/// Every field is optional: an absent one asks for nothing.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Requirements {
    pub feature_level: Option<u32>,
    pub shader_model: Option<u32>,
    pub resource_binding_tier: Option<u32>,
    pub tiled_resources_tier: Option<u32>,
    pub wave_ops: Option<bool>,
    /// The device must be able to run waves at least this wide.
    pub wave_lanes: Option<u32>,
    pub mesh_shader_tier: Option<u32>,
    pub raytracing_tier: Option<u32>,
    pub enhanced_barriers: Option<bool>,
    pub dedicated_video_mb: Option<u64>,
    pub physical_memory_mb: Option<u64>,
    pub logical_cores: Option<u32>,
    pub avx2: Option<bool>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Budgets {
    /// Share of the card's budget the software may hold, in percent.
    pub card_percent: Option<u32>,
    /// Memory left to the rest of the system, in MB.
    pub card_reserve_mb: Option<u64>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Met,
    Unmet,
    Unknown,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Finding {
    pub requirement: String,
    pub required: String,
    pub found: String,
    pub status: Status,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Verdict {
    pub profile: String,
    pub adapter: String,
    pub status: Status,
    pub findings: Vec<Finding>,
    /// Card memory the profile may use on this adapter, when both are known.
    pub card_budget_mb: Option<u64>,
}

#[derive(Debug)]
pub enum ProfileError {
    Io(std::io::Error),
    Parse(serde_json::Error),
    Invalid(String),
}

impl std::fmt::Display for ProfileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(e) => write!(f, "the profile could not be read: {e}"),
            Self::Parse(e) => write!(f, "the profile is not valid JSON for this schema: {e}"),
            Self::Invalid(why) => write!(f, "the profile is not usable: {why}"),
        }
    }
}

impl std::error::Error for ProfileError {}

impl TitleProfile {
    pub fn parse(text: &str) -> Result<Self, ProfileError> {
        let profile: Self = serde_json::from_str(text).map_err(ProfileError::Parse)?;
        if profile.schema != SCHEMA {
            return Err(ProfileError::Invalid(format!("schema {} is not {SCHEMA}", profile.schema)));
        }
        let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
        if profile.id.is_empty() || !profile.id.chars().all(plain) {
            return Err(ProfileError::Invalid("the id must be lowercase letters, digits and dashes".into()));
        }
        if let Some(percent) = profile.budgets.card_percent
            && !(1..=100).contains(&percent)
        {
            return Err(ProfileError::Invalid("card_percent must be between 1 and 100".into()));
        }
        if profile.kind == Kind::Lab && profile.identity.is_some() {
            return Err(ProfileError::Invalid("a lab profile has no executable identity".into()));
        }
        Ok(profile)
    }

    pub fn load(path: &Path) -> Result<Self, ProfileError> {
        Self::parse(&std::fs::read_to_string(path).map_err(ProfileError::Io)?)
    }
}

/// Every `*.json` profile in a folder, sorted by id. One bad file fails the load.
pub fn load_dir(dir: &Path) -> Result<Vec<TitleProfile>, ProfileError> {
    let mut profiles = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(ProfileError::Io)? {
        let path = entry.map_err(ProfileError::Io)?.path();
        if path.extension().is_some_and(|e| e == "json") {
            profiles.push(TitleProfile::load(&path)?);
        }
    }
    profiles.sort_by(|a, b| a.id.cmp(&b.id));
    if let Some(pair) = profiles.windows(2).find(|p| p[0].id == p[1].id) {
        return Err(ProfileError::Invalid(format!("two profiles share the id {}", pair[0].id)));
    }
    Ok(profiles)
}

fn at_least<T: PartialOrd + Copy>(
    findings: &mut Vec<Finding>,
    requirement: &str,
    required: Option<T>,
    found: Option<T>,
    show: impl Fn(T) -> String,
) {
    let Some(required) = required else { return };
    let (status, text) = match found {
        Some(found) if found >= required => (Status::Met, show(found)),
        Some(found) => (Status::Unmet, show(found)),
        None => (Status::Unknown, "not reported".to_owned()),
    };
    findings.push(Finding { requirement: requirement.to_owned(), required: format!("at least {}", show(required)), found: text, status });
}

fn needs(findings: &mut Vec<Finding>, requirement: &str, required: Option<bool>, found: Option<bool>) {
    if required != Some(true) {
        return;
    }
    let (status, text) = match found {
        Some(true) => (Status::Met, "yes"),
        Some(false) => (Status::Unmet, "no"),
        None => (Status::Unknown, "not reported"),
    };
    findings.push(Finding { requirement: requirement.to_owned(), required: "yes".to_owned(), found: text.to_owned(), status });
}

/// Compares a profile with one adapter of a hardware report.
pub fn evaluate(profile: &TitleProfile, report: &HardwareReport, adapter: &Adapter) -> Verdict {
    let r = &profile.requires;
    let caps = adapter.caps.clone().unwrap_or_default();
    let mut findings = Vec::new();
    let number = |v: u32| v.to_string();
    let megabytes = |v: u64| format!("{v} MB");
    let tier = |v: u32| if v >= 10 { format!("{}.{}", v / 10, v % 10) } else { v.to_string() };

    at_least(&mut findings, "feature level", r.feature_level, caps.feature_level, feature_level_name);
    at_least(&mut findings, "shader model", r.shader_model, caps.shader_model, shader_model_name);
    at_least(&mut findings, "resource binding tier", r.resource_binding_tier, caps.resource_binding_tier, number);
    at_least(&mut findings, "tiled resources tier", r.tiled_resources_tier, caps.tiled_resources_tier, number);
    needs(&mut findings, "wave operations", r.wave_ops, caps.wave_ops);
    at_least(&mut findings, "wave lanes", r.wave_lanes, caps.wave_lane_max, number);
    at_least(&mut findings, "mesh shader tier", r.mesh_shader_tier, caps.mesh_shader_tier, tier);
    at_least(&mut findings, "ray tracing tier", r.raytracing_tier, caps.raytracing_tier, tier);
    needs(&mut findings, "enhanced barriers", r.enhanced_barriers, caps.enhanced_barriers);
    at_least(&mut findings, "dedicated video memory", r.dedicated_video_mb, Some(adapter.dedicated_video_mb), megabytes);
    let ram = (report.memory.physical_mb > 0).then_some(report.memory.physical_mb);
    at_least(&mut findings, "physical memory", r.physical_memory_mb, ram, megabytes);
    let cores = (report.cpu.logical_cores > 0).then_some(report.cpu.logical_cores);
    at_least(&mut findings, "logical cores", r.logical_cores, cores, number);
    needs(&mut findings, "AVX2", r.avx2, Some(report.cpu.avx2));

    let status = if findings.iter().any(|f| f.status == Status::Unmet) {
        Status::Unmet
    } else if findings.iter().any(|f| f.status == Status::Unknown) {
        Status::Unknown
    } else {
        Status::Met
    };
    Verdict {
        profile: profile.id.clone(),
        adapter: adapter.name.clone(),
        status,
        findings,
        card_budget_mb: card_budget(&profile.budgets, adapter),
    }
}

/// The smaller of the profile's share of the system's budget and the budget
/// less the profile's reserve.
pub fn card_budget(budgets: &Budgets, adapter: &Adapter) -> Option<u64> {
    let system = adapter.local_memory?.budget_mb;
    let share = budgets.card_percent.map_or(system, |p| system * u64::from(p) / 100);
    let kept = budgets.card_reserve_mb.map_or(system, |reserve| system.saturating_sub(reserve));
    Some(share.min(kept))
}

#[cfg(test)]
mod tests {
    use orion_hw::{Caps, Cpu, Memory, VideoMemory};

    use super::*;

    fn machine() -> (HardwareReport, Adapter) {
        let adapter = Adapter {
            name: "Test card".into(),
            dedicated_video_mb: 8152,
            local_memory: Some(VideoMemory { budget_mb: 7400, ..VideoMemory::default() }),
            caps: Some(Caps {
                feature_level: Some(0xc200),
                shader_model: Some(0x66),
                resource_binding_tier: Some(3),
                wave_ops: Some(true),
                wave_lane_max: Some(64),
                mesh_shader_tier: Some(10),
                raytracing_tier: Some(11),
                enhanced_barriers: None,
                ..Caps::default()
            }),
            ..Adapter::default()
        };
        let report = HardwareReport {
            cpu: Cpu { logical_cores: 16, avx2: true, ..Cpu::default() },
            memory: Memory { physical_mb: 32_000, ..Memory::default() },
            adapters: vec![adapter.clone()],
            ..HardwareReport::default()
        };
        (report, adapter)
    }

    fn profile(requires: Requirements) -> TitleProfile {
        TitleProfile { schema: SCHEMA, id: "t".into(), name: "T".into(), requires, ..TitleProfile::default() }
    }

    #[test]
    fn met_requirements_give_a_met_verdict() {
        let (report, adapter) = machine();
        let p = profile(Requirements {
            shader_model: Some(0x66),
            resource_binding_tier: Some(3),
            wave_lanes: Some(32),
            dedicated_video_mb: Some(8000),
            avx2: Some(true),
            ..Requirements::default()
        });
        let verdict = evaluate(&p, &report, &adapter);
        assert_eq!(verdict.status, Status::Met);
        assert_eq!(verdict.findings.len(), 5);
    }

    #[test]
    fn one_unmet_requirement_decides_and_is_named() {
        let (report, adapter) = machine();
        let p = profile(Requirements { shader_model: Some(0x68), avx2: Some(true), ..Requirements::default() });
        let verdict = evaluate(&p, &report, &adapter);
        assert_eq!(verdict.status, Status::Unmet);
        let unmet: Vec<_> = verdict.findings.iter().filter(|f| f.status == Status::Unmet).collect();
        assert_eq!(unmet.len(), 1);
        assert_eq!((unmet[0].required.as_str(), unmet[0].found.as_str()), ("at least 6.8", "6.6"));
    }

    #[test]
    fn a_failed_query_is_unknown_never_met() {
        let (report, adapter) = machine();
        let p = profile(Requirements { enhanced_barriers: Some(true), ..Requirements::default() });
        assert_eq!(evaluate(&p, &report, &adapter).status, Status::Unknown);
    }

    #[test]
    fn an_adapter_without_a_device_meets_no_graphics_requirement() {
        let (report, mut adapter) = machine();
        adapter.caps = None;
        let p = profile(Requirements { feature_level: Some(0xc000), ..Requirements::default() });
        assert_eq!(evaluate(&p, &report, &adapter).status, Status::Unknown);
    }

    #[test]
    fn the_card_budget_is_the_stricter_of_share_and_reserve() {
        let (_, adapter) = machine();
        let budgets = |percent, reserve| Budgets { card_percent: percent, card_reserve_mb: reserve };
        assert_eq!(card_budget(&budgets(Some(80), None), &adapter), Some(5920));
        assert_eq!(card_budget(&budgets(Some(80), Some(2000)), &adapter), Some(5400));
        assert_eq!(card_budget(&budgets(None, None), &adapter), Some(7400));
        assert_eq!(card_budget(&budgets(None, Some(9000)), &adapter), Some(0));
    }

    #[test]
    fn bad_profiles_are_refused_with_the_reason() {
        let text = |body: &str| format!(r#"{{"schema":1,"id":"a-1","name":"A"{body}}}"#);
        assert!(TitleProfile::parse(&text("")).is_ok());
        assert!(TitleProfile::parse(&text(r#","colour":"red""#)).is_err());
        assert!(TitleProfile::parse(&text(r#","budgets":{"card_percent":0}"#)).is_err());
        assert!(TitleProfile::parse(&text(r#","identity":{"algorithm":"sha256","digest":"00"}"#)).is_err());
        assert!(TitleProfile::parse(r#"{"schema":2,"id":"a","name":"A"}"#).is_err());
        assert!(TitleProfile::parse(r#"{"schema":1,"id":"Bad Id","name":"A"}"#).is_err());
    }

    #[test]
    fn identities_compare_without_regard_to_case() {
        let identity = Identity { algorithm: "SHA256".into(), digest: "ABcd".into() };
        assert!(identity.matches("sha256", "abCD"));
        assert!(!identity.matches("sha256", "abce"));
    }

    #[test]
    fn the_shipped_profiles_load() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../profiles");
        let profiles = load_dir(&dir).unwrap();
        assert!(profiles.iter().any(|p| p.id == "lab-baseline"));
        assert!(profiles.iter().all(|p| !p.source.is_empty()));
    }
}
