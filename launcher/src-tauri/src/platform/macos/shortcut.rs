//! macOS keeps applications in the Dock and Launchpad. The page hides the
//! shortcut row (`Capabilities::shortcut`), and a direct call is refused.
use crate::shortcut::Entry;
use anyhow::{Result, bail};
use std::path::Path;

pub(crate) const NAME: &str = "Orion";
pub(crate) const ALTERNATE: Option<&str> = None;
const REFUSED: &str = "Keep Orion in the Dock. The launcher makes no shortcuts on macOS.";

pub(crate) fn inspect(_: &Path, _: &Path) -> Result<Option<Entry>> {
    bail!(REFUSED)
}
pub(crate) fn write(_: &Path, _: &Path, _: Entry) -> Result<()> {
    bail!(REFUSED)
}
pub(crate) fn remove(_: &Path, _: &Path, _: &same_file::Handle, _: impl FnOnce()) -> Result<()> {
    bail!(REFUSED)
}
