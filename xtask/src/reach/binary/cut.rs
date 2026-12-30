//! The functions that the walk does not enter. See `xtask/reach/cut.txt`.

use std::collections::HashMap;
use std::path::Path;

use crate::XtaskError;
use crate::compare_rustc::failed;

const FILE: &str = "xtask/reach/cut.txt";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cut {
    Panic,
    Memory,
    /// It calls something through a pointer, which is known by hand.
    Given,
}

/// Unlike in `forbidden.txt`, `core` is not `std` here: `core::panicking` only panics, and `std::panicking` runs closures.
#[derive(Debug)]
pub struct Cuts(HashMap<String, Cut>);

impl Cuts {
    pub fn read(root: &Path) -> Result<Self, XtaskError> {
        let text = std::fs::read_to_string(root.join(FILE)).map_err(|e| failed(FILE, e))?;
        let mut cuts = HashMap::new();
        let mut kind = None;
        for line in text.lines().map(str::trim) {
            match line {
                "" => {}
                _ if line.starts_with('#') => {}
                "[panic]" => kind = Some(Cut::Panic),
                "[memory]" => kind = Some(Cut::Memory),
                "[given]" => kind = Some(Cut::Given),
                _ => {
                    let kind = kind.ok_or_else(|| failed(FILE, format!("`{line}` has no kind")))?;
                    cuts.insert(line.to_string(), kind);
                }
            }
        }
        Ok(Self(cuts))
    }

    /// For a path on the list, and for all below it.
    pub fn of(&self, path: &str) -> Option<Cut> {
        let mut parts = std::iter::successors(Some(path), |path| Some(path.rsplit_once("::")?.0));
        parts.find_map(|part| self.0.get(part).copied())
    }
}
