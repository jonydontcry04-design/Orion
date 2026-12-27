//! `orion-release.json`, published next to the package: what the release is,
//! which versions it can replace and whether shaders are prepared again.
use super::*;

/// Later schemas may add fields freely. A new number means that a launcher
/// that does not know it must not install the release by itself.
const SCHEMA: u64 = 1;
/// The only release published before the manifest existed.
const LAST_WITHOUT: &str = "1.0.0";
/// Formats of the prepared-shader files on disk. When a release names others,
/// none of the prepared shaders can be reused. `scripts/build-release.ps1`
/// copies this value, and a test holds it to the engine's own constants.
pub(super) const SHADER_CACHE: &str = "VSH5-5-VICMAN02-VICBLOB1";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Manifest {
    version: String,
    minimum_version: String,
    shader_cache: String,
    package: Package,
}

#[derive(Deserialize)]
struct Package {
    name: String,
    size: u64,
    sha256: String,
}

pub(super) fn expected(version: &SemVer) -> bool {
    parse_semver(LAST_WITHOUT).is_some_and(|last| *version > last)
}

/// Holds the release metadata to its manifest and completes it.
fn apply(info: &mut UpdateInfo, text: &str) -> Result<()> {
    let json: serde_json::Value = serde_json::from_str(text).with_context(|| format!("Parsing {MANIFEST_NAME}"))?;
    ensure!(
        json["schema"].as_u64() == Some(SCHEMA),
        "Orion v{} cannot be installed from this version. Download it from {}",
        info.latest_version,
        info.release_url
    );
    let manifest: Manifest = serde_json::from_value(json).with_context(|| format!("Parsing {MANIFEST_NAME}"))?;
    let package = &manifest.package;
    ensure!(
        manifest.version == info.latest_version
            && package.name == ASSET_NAME
            && Some(package.size) == info.asset_size
            && package.sha256.len() == 64
            && package.sha256.bytes().all(|b| b.is_ascii_hexdigit())
            && info.asset_sha256.as_ref().is_none_or(|digest| digest.eq_ignore_ascii_case(&package.sha256)),
        "{MANIFEST_NAME} does not describe the published {ASSET_NAME}"
    );
    let minimum = compare_versions(CURRENT_VERSION, &manifest.minimum_version)
        .with_context(|| format!("Unexpected minimum version in {MANIFEST_NAME}"))?;
    info.asset_sha256 = Some(package.sha256.to_ascii_lowercase());
    info.needs_version = (minimum == Ordering::Less).then_some(manifest.minimum_version);
    info.shaders_again = manifest.shader_cache != SHADER_CACHE;
    Ok(())
}

/// Reads the manifest of a release that has one.
pub(super) fn read(info: &mut UpdateInfo) -> Result<()> {
    let Some(address) = info.manifest_url.clone() else { return Ok(()) };
    ensure!(allowed_update_url(&address), "Refusing {MANIFEST_NAME} from an unknown host");
    let client = http_client(Duration::from_secs(20))?;
    let response = retry_interrupted_get(|| client.get(&address).send())
        .with_context(|| format!("Downloading {MANIFEST_NAME}"))?;
    ensure!(
        response.status().is_success(),
        "{MANIFEST_NAME} download returned HTTP {}",
        response.status()
    );
    apply(info, &history::response_text(response, 64 * 1024)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> UpdateInfo {
        UpdateInfo {
            current_version: CURRENT_VERSION.into(),
            latest_version: "9.1.0".into(),
            update_available: true,
            release_name: String::new(),
            release_url: format!("{RELEASE_PAGE}/tag/v9.1.0"),
            notes: String::new(),
            asset_url: None,
            asset_size: Some(42),
            checksums_url: None,
            manifest_url: None,
            asset_sha256: Some("ab".repeat(32)),
            needs_version: None,
            shaders_again: false,
            source: RELEASE_HOST.into(),
        }
    }

    fn json() -> serde_json::Value {
        serde_json::json!({
            "schema": 1, "version": "9.1.0", "minimumVersion": "1.0.0", "shaderCache": SHADER_CACHE,
            "package": { "name": ASSET_NAME, "size": 42, "sha256": "AB".repeat(32) }, "signature": "later"
        })
    }

    #[test]
    fn a_matching_manifest_completes_the_release() {
        let mut release = info();
        release.asset_sha256 = None;
        apply(&mut release, &json().to_string()).unwrap();
        assert_eq!(release.asset_sha256, Some("ab".repeat(32)));
        assert_eq!((release.needs_version, release.shaders_again), (None, false));
    }

    #[test]
    fn a_manifest_about_another_package_is_refused() {
        for (field, value) in [
            ("/version", serde_json::json!("9.1.1")),
            ("/minimumVersion", serde_json::json!("soon")),
            ("/package/name", serde_json::json!("other.zip")),
            ("/package/size", serde_json::json!(43)),
            ("/package/sha256", serde_json::json!("cd".repeat(32))),
            ("/package/sha256", serde_json::json!("ab")),
            ("/schema", serde_json::json!(2)),
            ("/schema", serde_json::Value::Null),
        ] {
            let mut bad = json();
            *bad.pointer_mut(field).unwrap() = value;
            let mut release = info();
            assert!(apply(&mut release, &bad.to_string()).is_err(), "{field}");
            assert_eq!(release.asset_sha256, info().asset_sha256, "{field}");
        }
        assert!(apply(&mut info(), "<html>").is_err());
    }

    #[test]
    fn it_says_which_version_comes_first_and_when_shaders_are_prepared_again() {
        let mut later = json();
        later["minimumVersion"] = "9.0.0".into();
        later["shaderCache"] = "VSH6".into();
        let mut release = info();
        apply(&mut release, &later.to_string()).unwrap();
        assert_eq!(release.needs_version.as_deref(), Some("9.0.0"));
        assert!(release.shaders_again);
    }

    #[test]
    fn only_the_first_release_may_lack_one() {
        for (version, needs) in [("0.4.15", false), ("1.0.0", false), ("1.0.1", true), ("2.0.0", true)] {
            assert_eq!(expected(&parse_semver(version).unwrap()), needs, "{version}");
        }
    }

    #[test]
    fn the_cache_name_follows_the_engine() {
        let engine = |file: &str| {
            fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../crates").join(file)).unwrap()
        };
        let quoted = |source: &str, declaration: &str| {
            let rest = source.split_once(declaration).unwrap().1;
            rest[..rest.find(['"', ';']).unwrap()].to_owned()
        };
        let name = [
            quoted(&engine("larp-gpu/src/shader_cache.rs"), "const MAGIC: &[u8; 4] = b\""),
            quoted(&engine("larp-shader/translation_format.rs"), "pub const BODY_FORMAT: u32 = "),
            quoted(&engine("larp-gpu/src/pipeline/manifest.rs"), "const MAGIC: &[u8; 8] = b\""),
            quoted(&engine("larp-gpu/src/pipeline/blobs.rs"), "const TAG: &[u8; 8] = b\""),
        ]
        .join("-");
        assert_eq!(name, SHADER_CACHE);
    }
}
