//! Who wrote an item, as rustc says it. `driver.rs` writes this and `compare-rustc` reads it, so
//! this file uses only the standard library.

use std::fmt;
use std::str::FromStr;

const WRITTEN: &str = "written";
const SEPARATOR: &str = " | ";

/// The package that holds a macro.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Home {
    /// The package whose items are listed.
    Own,
    Package(String),
    Standard,
}

/// The macro that wrote an item, or the compiler itself.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum Maker {
    /// A `macro_rules!`.
    Rules {
        home: Home,
        name: String,
    },
    /// A macro that the compiler implements and that is no derive, such as `include!`.
    BuiltIn {
        name: String,
    },
    /// A derive that the compiler implements.
    Derive {
        name: String,
    },
    /// Code that only the compiler may write, such as an impl of an unstable trait. `writer` is
    /// the derive or the compiler pass that adds it.
    Internal {
        writer: String,
    },
    Procedural {
        package: String,
        name: String,
    },
    /// A file that the build script wrote and the package includes.
    Generated {
        file: String,
    },
}

/// Why an item exists.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Origin {
    /// Nobody, if the item is written in a file of the package.
    pub maker: Option<Maker>,
    /// The `cfg` conditions on the item and around it that hold only because of names that the
    /// build script sets.
    pub conditions: Vec<String>,
}

impl fmt::Display for Home {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Own => "crate",
            Self::Package(name) => name,
            Self::Standard => "std",
        })
    }
}

impl fmt::Display for Maker {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Rules { home, name } => write!(f, "macro_rules {home}::{name}"),
            Self::BuiltIn { name } => write!(f, "built-in {name}"),
            Self::Derive { name } => write!(f, "derive {name}"),
            Self::Internal { writer } => write!(f, "internal {writer}"),
            Self::Procedural { package, name } => write!(f, "procedural {package}::{name}"),
            Self::Generated { file } => write!(f, "generated {file}"),
        }
    }
}

impl fmt::Display for Origin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.maker {
            Some(maker) => write!(f, "{maker}")?,
            None => f.write_str(WRITTEN)?,
        }
        let mut conditions = self.conditions.iter();
        conditions.try_for_each(|condition| write!(f, "{SEPARATOR}{condition}"))
    }
}

#[derive(Debug)]
pub struct UnknownOrigin(String);

impl fmt::Display for UnknownOrigin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "cannot read the origin `{}`", self.0)
    }
}

impl std::error::Error for UnknownOrigin {}

impl FromStr for Maker {
    type Err = UnknownOrigin;

    fn from_str(text: &str) -> Result<Self, UnknownOrigin> {
        let unknown = || UnknownOrigin(text.to_string());
        let (kind, name) = text.split_once(' ').ok_or_else(unknown)?;
        let path = || name.split_once("::").ok_or_else(unknown);
        let name = name.to_string();
        Ok(match kind {
            "macro_rules" => {
                let (home, name) = path()?;
                let home = match home {
                    "crate" => Home::Own,
                    "std" => Home::Standard,
                    package => Home::Package(package.to_string()),
                };
                Self::Rules {
                    home,
                    name: name.to_string(),
                }
            }
            "built-in" => Self::BuiltIn { name },
            "derive" => Self::Derive { name },
            "internal" => Self::Internal { writer: name },
            "procedural" => {
                let (package, name) = path()?;
                Self::Procedural {
                    package: package.to_string(),
                    name: name.to_string(),
                }
            }
            "generated" => Self::Generated { file: name },
            _ => return Err(unknown()),
        })
    }
}

impl FromStr for Origin {
    type Err = UnknownOrigin;

    fn from_str(text: &str) -> Result<Self, UnknownOrigin> {
        let mut parts = text.split(SEPARATOR);
        let maker = match parts.next() {
            Some(WRITTEN) => None,
            maker => Some(maker.unwrap_or_default().parse()?),
        };
        Ok(Self {
            maker,
            conditions: parts.map(str::to_string).collect(),
        })
    }
}
