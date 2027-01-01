//! What the common procedural macros of packages make, since ploke never runs one. A macro without a line here can make
//! anything: also an impl for a type that it does not stand on.

/// A derive or attribute of a package that adds nothing to the program but impls of `traits` for the item that it is on. It
/// makes no impl without a trait, no `fn drop` and no other item, and it leaves the names of functions as they are.
///
/// What the user writes in its attributes is not counted: `#[arg(default_value_t = { impl Lamp { .. } 1 })]`.
#[derive(Debug, PartialEq, Eq)]
pub struct KnownMacro {
    /// The package that has the macro, with the version that was compared. Another version can make more.
    pub package: &'static str,
    /// For a derive the one in `#[proc_macro_derive(name)]`.
    pub name: &'static str,
    /// The last names of the traits, as the macro writes them. Where it is used, such a name can lead to another trait.
    pub traits: &'static [&'static str],
    /// The function or method that it is on keeps all but the code in its braces, word for word: its other attributes, its
    /// visibility and its signature. So whoever calls it gets what is written.
    pub keeps_signature: bool,
}

const fn known(
    package: &'static str,
    name: &'static str,
    traits: &'static [&'static str],
) -> KnownMacro {
    KnownMacro {
        package,
        name,
        traits,
        keeps_signature: false,
    }
}

impl KnownMacro {
    /// `tests/rustc/known.txt` has what rustc makes of each, and a test compares both. That shows only what the uses there
    /// make, so a new line also needs a look at each `impl` and each string that is read as code in the source of the macro.
    pub const ALL: &[Self] = &[
        known("async-trait 0.1.88", "async_trait", &[]),
        known("clap_derive 4.5.49", "Args", &["Args", "FromArgMatches"]),
        known(
            "clap_derive 4.5.49",
            "Parser",
            // `Args` for a struct, `Subcommand` for an enum
            &[
                "Args",
                "CommandFactory",
                "FromArgMatches",
                "Parser",
                "Subcommand",
            ],
        ),
        known(
            "clap_derive 4.5.49",
            "Subcommand",
            &["FromArgMatches", "Subcommand"],
        ),
        known("clap_derive 4.5.49", "ValueEnum", &["ValueEnum"]),
        known("tokio-macros 2.7.0", "main", &[]),
        known("tokio-macros 2.7.0", "test", &[]),
        KnownMacro {
            keeps_signature: true,
            ..known("tracing-attributes 0.1.31", "instrument", &[])
        },
    ];

    /// `package`: name and version, such as `clap_derive 4.5.49`.
    pub fn find(package: &str, name: &str) -> Option<&'static Self> {
        let mut all = Self::ALL.iter();
        all.find(|known| known.package == package && known.name == name)
    }
}
