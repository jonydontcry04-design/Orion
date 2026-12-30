//! What macOS reports about the Mac, and what the engine asks of it. Nothing
//! here calls the system, so the tests also run on Windows.
//!
//! The engine is a Windows program for x86-64 with AVX2 and Direct3D 12.
//! - Apple documents that Rosetta translates AVX2, and that it stays a general
//!   tool through macOS 27:
//!   https://developer.apple.com/documentation/apple-silicon/about-the-rosetta-translation-environment
//! - vodka-macos (GPL-3.0, https://github.com/mathiash98/vodka-macos) found that
//!   D3DMetal has the enhanced barriers this engine family needs from 4.0 beta 3.
use serde_json::Value;

#[derive(Debug, Default, PartialEq)]
pub(crate) struct Graphics {
    pub name: String,
    /// Only for a card with memory of its own. Apple silicon shares the RAM.
    pub vram_bytes: Option<usize>,
    pub cores: Option<u32>,
    /// Width, height and refresh rate of the main display.
    pub display: Option<(u32, u32, Option<u32>)>,
}

/// Reads `system_profiler -json SPDisplaysDataType`.
pub(crate) fn graphics(json: &str) -> Vec<Graphics> {
    let Ok(report) = serde_json::from_str::<Value>(json) else {
        return Vec::new();
    };
    let Some(cards) = report["SPDisplaysDataType"].as_array() else {
        return Vec::new();
    };
    cards
        .iter()
        .filter_map(|card| {
            let text = |key: &str| card[key].as_str().filter(|text| !text.is_empty());
            Some(Graphics {
                name: text("sppci_model").or_else(|| text("_name"))?.to_owned(),
                vram_bytes: text("spdisplays_vram").and_then(bytes),
                cores: text("sppci_cores").and_then(|n| n.parse().ok()),
                display: card["spdisplays_ndrvs"].as_array().and_then(|all| {
                    all.iter()
                        .find(|one| one["spdisplays_main"] == "spdisplays_yes")
                        .and_then(display)
                }),
            })
        })
        .collect()
}

/// "4 GB" or "1536 MB". `spdisplays_vram_shared` is a different key and stays out.
fn bytes(text: &str) -> Option<usize> {
    let (number, unit) = text.split_once(' ')?;
    let shift = match unit {
        "GB" => 30,
        "MB" => 20,
        _ => return None,
    };
    number.parse::<usize>().ok()?.checked_mul(1 << shift)
}

/// "3456 x 2234" in pixels, and "1728 x 1117 @ 120.00Hz" as shown.
fn display(one: &Value) -> Option<(u32, u32, Option<u32>)> {
    let shown = one["_spdisplays_resolution"].as_str().unwrap_or_default();
    let size = |text: &str| {
        let (width, height) = text.split('@').next()?.split_once('x')?;
        Some((width.trim().parse().ok()?, height.trim().parse().ok()?))
    };
    let (width, height) = one["_spdisplays_pixels"]
        .as_str()
        .and_then(size)
        .or_else(|| size(shown))?;
    let hz = shown
        .split_once('@')
        .and_then(|(_, rate)| rate.trim().trim_end_matches("Hz").parse::<f64>().ok())
        .map(|rate| rate.round() as u32)
        .filter(|rate| *rate > 0);
    Some((width, height, hz))
}

#[derive(Clone, Debug)]
pub(crate) struct Mac {
    /// "Apple M3 Pro" or "Intel(R) Core(TM) i7-9750H CPU @ 2.60GHz".
    pub chip: String,
    pub apple_silicon: bool,
    /// "15.6.1"
    pub version: String,
    pub rosetta: bool,
}

/// Why the engine cannot run on this Mac at all, before looking at any runner.
pub(crate) fn blocked(mac: &Mac) -> Option<&'static str> {
    let major = mac
        .version
        .split('.')
        .next()
        .and_then(|n| n.parse::<u32>().ok());
    if !mac.apple_silicon {
        return Some(
            "The game cannot run on this Mac: D3DMetal needs Apple silicon. The launcher only manages settings and saves here.",
        );
    }
    // An unreadable version is not proof of an old system.
    if major.is_some_and(|major| major < 15) {
        return Some(
            "The game needs macOS 15 or newer. The engine uses AVX2, which Rosetta does not translate on older versions.",
        );
    }
    (!mac.rosetta).then_some(
        "Rosetta is not installed. macOS offers to install it the first time you open an app for Intel.",
    )
}

/// Whether D3DMetal, as in "3.0" or "4.0b3", has what the engine asks for.
/// `None` when the version cannot be understood.
pub(crate) fn metal_is_enough(version: &str) -> Option<bool> {
    let (numbers, beta) = match version.trim().split_once('b') {
        Some((numbers, beta)) => (numbers, Some(beta.parse::<u32>().ok()?)),
        None => (version.trim(), None),
    };
    let mut parts = numbers.split('.').map(str::parse::<u32>);
    let major = parts.next()?.ok()?;
    let minor = parts.next().transpose().ok()?.unwrap_or(0);
    Some((major, minor) > (4, 0) || ((major, minor) == (4, 0) && beta.is_none_or(|beta| beta >= 3)))
}

/// Wine shows the whole disk as `Z:`.
pub(crate) fn guest_path(path: &str) -> String {
    format!("Z:{}", path.replace('/', "\\"))
}

/// A bottle is one folder. A path could leave the folder CrossOver keeps them in.
pub(crate) fn bottle_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['.', '-'])
        && !name.contains(['/', '\\', ':', '\r', '\n', '\0'])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apple_silicon_reports_cores_and_a_display_but_no_vram() {
        let json = r#"{"SPDisplaysDataType":[{"_name":"Apple M3 Pro","sppci_model":"Apple M3 Pro",
            "sppci_cores":"18","spdisplays_vendor":"sppci_vendor_Apple","spdisplays_ndrvs":[
            {"_name":"Side","_spdisplays_pixels":"1920 x 1080"},
            {"_name":"Color LCD","_spdisplays_pixels":"3456 x 2234","spdisplays_main":"spdisplays_yes",
             "_spdisplays_resolution":"1728 x 1117 @ 120.00Hz"}]}]}"#;
        assert_eq!(
            graphics(json),
            [Graphics {
                name: "Apple M3 Pro".into(),
                vram_bytes: None,
                cores: Some(18),
                display: Some((3456, 2234, Some(120))),
            }]
        );
    }

    #[test]
    fn intel_macs_give_memory_only_for_the_card_that_has_its_own() {
        let json = r#"{"SPDisplaysDataType":[
            {"_name":"kHW_IntelUHDGraphics630Item","sppci_model":"Intel UHD Graphics 630","spdisplays_vram_shared":"1536 MB"},
            {"_name":"kHW_AMDRadeonPro5300MItem","sppci_model":"AMD Radeon Pro 5300M","spdisplays_vram":"4 GB",
             "spdisplays_ndrvs":[{"spdisplays_main":"spdisplays_yes","_spdisplays_resolution":"1792 x 1120"}]}]}"#;
        let cards = graphics(json);
        assert_eq!(cards[0].vram_bytes, None);
        assert_eq!(cards[1].vram_bytes, Some(4 << 30));
        assert_eq!(cards[1].display, Some((1792, 1120, None)));
        for bad in ["", "{}", "[1]", r#"{"SPDisplaysDataType":[{}]}"#] {
            assert!(graphics(bad).is_empty(), "{bad}");
        }
    }

    #[test]
    fn a_mac_is_refused_for_the_first_thing_that_cannot_work() {
        let mac = |apple_silicon, version: &str, rosetta| Mac {
            chip: String::new(),
            apple_silicon,
            version: version.into(),
            rosetta,
        };
        assert!(
            blocked(&mac(false, "15.0", true))
                .unwrap()
                .contains("Apple silicon")
        );
        assert!(
            blocked(&mac(true, "14.7.1", true))
                .unwrap()
                .contains("macOS 15")
        );
        assert!(
            blocked(&mac(true, "15.0", false))
                .unwrap()
                .contains("Rosetta")
        );
        for version in ["15.0", "27.2.1", ""] {
            assert_eq!(blocked(&mac(true, version, true)), None, "{version}");
        }
    }

    #[test]
    fn d3dmetal_is_enough_from_the_third_beta_of_4_0() {
        for (version, enough) in [
            ("2.1", Some(false)),
            ("3.0", Some(false)),
            ("4.0b2", Some(false)),
            ("4.0b3\n", Some(true)),
            ("4.0", Some(true)),
            ("4.1b1", Some(true)),
            ("5", Some(true)),
            ("", None),
            ("new", None),
        ] {
            assert_eq!(metal_is_enough(version), enough, "{version}");
        }
    }

    #[test]
    fn guest_paths_and_bottle_names() {
        assert_eq!(guest_path("/Users/a b/juego"), r"Z:\Users\a b\juego");
        assert!(bottle_name("My game"));
        for bad in ["", "../x", ".hidden", "--help", "a/b", "a\nb"] {
            assert!(!bottle_name(bad), "{bad}");
        }
    }
}
