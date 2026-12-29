//! Where the text of an item is.

use std::fmt;
use std::ops::Range;

use serde::{Deserialize, Serialize};

use super::MacroCallNodeId;

/// Bytes of a file that are the text of one item, so an edit may replace them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct FileSpan {
    start: u32,
    end: u32,
}

impl FileSpan {
    /// Only for a range that the parser found in the text of a file.
    pub(crate) fn new(range: Range<usize>) -> Self {
        let byte =
            |at| u32::try_from(at).expect("`proc_macro2` counts the bytes of a file in 32 bits");
        Self {
            start: byte(range.start),
            end: byte(range.end),
        }
    }

    pub fn range(self) -> Range<usize> {
        self.start as usize..self.end as usize
    }
}

/// The text of an item: in its file, or made by a macro call.
///
/// Two kinds, since a macro can make an item whose text is nowhere in the file. An edit must not take a
/// place inside of the call for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum ItemSpan {
    Written {
        place: FileSpan,
        /// The macro call that has the item word for word in its argument.
        call: Option<MacroCallNodeId>,
    },
    Made {
        call: MacroCallNodeId,
        /// Bytes of the text that the call made.
        start: u32,
        end: u32,
    },
}

impl ItemSpan {
    pub(crate) fn in_file(range: Range<usize>) -> Self {
        Self::Written {
            place: FileSpan::new(range),
            call: None,
        }
    }

    /// The call that the item came through.
    pub fn call(self) -> Option<MacroCallNodeId> {
        match self {
            Self::Written { call, .. } => call,
            Self::Made { call, .. } => Some(call),
        }
    }

    /// For a range in the text that this call made.
    pub(crate) fn made_by(call: MacroCallNodeId, range: Range<usize>) -> Self {
        Self::Made {
            call,
            start: range.start as u32,
            end: range.end as u32,
        }
    }

    /// The bytes in the file, unless a macro made the item.
    pub fn written(self) -> Option<Range<usize>> {
        match self {
            Self::Written { place, .. } => Some(place.range()),
            Self::Made { .. } => None,
        }
    }
}

impl fmt::Display for ItemSpan {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Written { place, .. } => write!(f, "bytes {} to {}", place.start, place.end),
            Self::Made { call, start, end } => {
                write!(
                    f,
                    "bytes {start} to {end} of what the macro call {call} made"
                )
            }
        }
    }
}
