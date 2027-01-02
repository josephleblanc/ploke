//! Stands in for rustc in the build of `cargo xtask record-macros`.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use syn::spanned::Spanned as _;

use super::{Permitted, RunPermit};

/// The folder for the build. It is only set for the processes that Cargo starts there.
pub(super) const FOLDER: &str = "PLOKE_RECORD_MACROS";
/// For the recorder in the macros: where it writes.
const FILE: &str = "PLOKE_RECORD_TO";

/// Appended to the root file of a package with macros.
const RECORDER: &str = include_str!("recorder.rs");

/// What is in the folder was made by this. Cargo does not see a change of it, and would keep the macros with another recorder.
pub(super) const VERSION: &str = concat!(include_str!("recorder.rs"), include_str!("wrapper.rs"));

/// What the macros made in this unit, `name-hash`.
pub(super) fn record_of(folder: &Path, unit: &str) -> PathBuf {
    folder.join("calls").join(format!("{unit}.calls"))
}

/// If Cargo has started this program in the place of rustc: compiles what it asks for.
pub fn stand_in() -> Option<ExitCode> {
    let folder = PathBuf::from(std::env::var_os(FOLDER)?);
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    let code = compile(&folder, arguments).unwrap_or_else(|error| {
        eprintln!("error: cargo xtask record-macros: {error}");
        1
    });
    Some(ExitCode::from(code))
}

/// A call of rustc.
struct Call {
    program: OsString,
    arguments: Vec<String>,
}

impl Call {
    fn read(mut arguments: Vec<OsString>) -> io::Result<Self> {
        if arguments.is_empty() {
            return Err(io::Error::other("Cargo names no compiler"));
        }
        let program = arguments.remove(0);
        let arguments = arguments.into_iter().map(OsString::into_string);
        let arguments = arguments.collect::<Result<_, _>>();
        Ok(Self {
            program,
            arguments: arguments.map_err(|name| {
                io::Error::other(format!("`{}` is no UTF-8", name.to_string_lossy()))
            })?,
        })
    }

    fn value(&self, name: &str) -> Option<&str> {
        let at = self.arguments.iter().position(|it| it == name)?;
        self.arguments.get(at + 1).map(String::as_str)
    }

    /// `name-hash`, as Cargo names the files of the unit. `None` if it only asks rustc something, and for a build script: all of
    /// them have one name, and ploke does not read the macros that they call.
    fn unit(&self) -> Option<String> {
        self.value("--out-dir")?;
        let mut arguments = self.arguments.iter();
        let hash = arguments.find_map(|it| it.strip_prefix("extra-filename="))?;
        Some(format!("{}{hash}", self.value("--crate-name")?))
    }

    fn run(&self, record: Option<&Path>) -> io::Result<u8> {
        let mut command = Command::new(&self.program);
        command.args(&self.arguments).env_remove(FILE);
        command.envs(record.map(|file| (FILE, file)));
        let code = command.status()?.code();
        Ok(code.and_then(|code| u8::try_from(code).ok()).unwrap_or(1))
    }
}

fn compile(folder: &Path, arguments: Vec<OsString>) -> io::Result<u8> {
    let mut call = Call::read(arguments)?;
    let has_macros = call.value("--crate-type") == Some("proc-macro");
    let Some(unit) = call.unit() else {
        return match has_macros && call.value("--out-dir").is_some() {
            true => Err(io::Error::other(
                "a package with macros has no name of its own",
            )),
            false => call.run(None),
        };
    };
    let record = record_of(folder, &unit);
    std::fs::create_dir_all(record.parent().expect("it has a folder"))?;
    // What an earlier build has left is not of this one, also if this one fails.
    if let Err(error) = std::fs::remove_file(&record)
        && error.kind() != io::ErrorKind::NotFound
    {
        return Err(error);
    }
    let copy = match has_macros {
        true => {
            let variable = |name| std::env::var(name).map_err(io::Error::other);
            let package = format!(
                "{} {}",
                variable("CARGO_PKG_NAME")?,
                variable("CARGO_PKG_VERSION")?
            );
            let permit = RunPermit::read(folder)?;
            let permitted = permit.for_package(&package);
            let refused = || io::Error::other(format!("no permit to run the macros of {package}"));
            let source = PathBuf::from(variable("CARGO_MANIFEST_DIR")?);
            let copy = folder.join("macros").join(&unit);
            let copy = Copy::with_recorder(permitted.ok_or_else(refused)?, source, copy, &call)?;
            call.arguments[copy.argument] = copy.root.clone();
            Some(copy)
        }
        false => None,
    };
    let new = record.with_extension("new");
    std::fs::write(&new, "")?;
    let code = call.run(Some(&new))?;
    if code == 0 {
        if let Some(copy) = copy {
            let files = Path::new(call.value("--out-dir").expect("it has a name"));
            copy.restore_names(&files.join(format!("{unit}.d")))?;
        }
        std::fs::rename(new, record)?;
    }
    Ok(code)
}

/// The folder of a package with macros once more: links to all that is in it, and the root file with the recorder.
struct Copy {
    source: PathBuf,
    folder: PathBuf,
    /// The root file, and which argument of rustc names it.
    root: String,
    argument: usize,
}

impl Copy {
    /// From here on the macros of the package run in each call.
    fn with_recorder(
        permitted: Permitted,
        source: PathBuf,
        folder: PathBuf,
        call: &Call,
    ) -> io::Result<Self> {
        let other = |what: &str| io::Error::other(format!("{}: {what}", permitted.label));
        let mut arguments = call.arguments.iter();
        let argument = arguments.position(|it| !it.starts_with('-') && it.ends_with(".rs"));
        let argument = argument.ok_or_else(|| other("rustc gets no file"))?;
        let root = std::path::absolute(&call.arguments[argument])?;
        let place = root.strip_prefix(&source);
        let place = place.map_err(|_| other("its root file is not in its folder"))?;
        link(&source, &folder, place)?;
        let text = with_recorder(&std::fs::read_to_string(&root)?, permitted.label)?;
        let root = folder.join(place);
        std::fs::write(&root, text.text)?;
        if text.left > 0 {
            let names = "macros have no recorder, since another macro makes or changes them";
            eprintln!("warning: {}: {} {names}", permitted.label, text.left);
        }
        let root = root.into_os_string().into_string();
        Ok(Self {
            source,
            folder,
            root: root.map_err(|_| other("its name is no UTF-8"))?,
            argument,
        })
    }

    /// Cargo compiles the package again when a file changes that is named here. That has to be the original.
    fn restore_names(&self, names: &Path) -> io::Result<()> {
        let escaped = |path: &Path| path.display().to_string().replace(' ', "\\ ");
        let text = std::fs::read_to_string(names)?;
        std::fs::write(
            names,
            text.replace(&escaped(&self.folder), &escaped(&self.source)),
        )
    }
}

/// Fills `to` with links to what is in `from`, but for the file `root` and the folders on the way to it.
fn link(from: &Path, to: &Path, root: &Path) -> io::Result<()> {
    std::fs::create_dir_all(to)?;
    let mut way = root.components();
    let first = way.next().map(|part| part.as_os_str().to_owned());
    for entry in std::fs::read_dir(from)? {
        let name = entry?.file_name();
        if Some(&name) == first.as_ref() {
            if way.clone().next().is_some() {
                link(&from.join(&name), &to.join(&name), way.as_path())?;
            }
            continue;
        }
        match std::os::unix::fs::symlink(from.join(&name), to.join(&name)) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            linked => linked?,
        }
    }
    Ok(())
}

struct WithRecorder {
    text: String,
    /// How many macros are left without one.
    left: usize,
}

const ENTRIES: [(&str, &str); 3] = [
    ("proc_macro", "bang"),
    ("proc_macro_attribute", "attribute"),
    ("proc_macro_derive", "derive"),
];

/// Where an attribute of a macro goes: to the function that calls the recorder, or to the macro itself.
enum Place {
    Outer,
    Inner,
    /// Both functions are there or none is.
    Both,
}

impl Place {
    /// `None` for one that can change what the macro makes, so that the recorder would not see all of it.
    fn of(attribute: &syn::Attribute) -> Option<Self> {
        let name = attribute.path().segments.last()?.ident.to_string();
        Some(match name.as_str() {
            "proc_macro" | "proc_macro_attribute" | "proc_macro_derive" | "doc" => Self::Outer,
            // `entry_point` in proc-macro-error: it makes an error out of a panic, and passes all else on. With an error the build
            // fails, and then there is no record.
            "proc_macro_error" => Self::Outer,
            "allow" | "cold" | "deny" | "deprecated" | "expect" | "forbid" | "inline"
            | "must_use" | "track_caller" | "warn" => Self::Inner,
            "cfg" => Self::Both,
            _ => return None,
        })
    }
}

/// The text with each macro under another name, and a function with its name in front that calls the recorder.
fn with_recorder(text: &str, package: &str) -> io::Result<WithRecorder> {
    let file = syn::parse_file(text).map_err(io::Error::other)?;
    let written = |part: &dyn quote::ToTokens| &text[part.span().byte_range()];
    let mut made = String::new();
    let (mut next, mut known) = (0, 0);
    for item in &file.items {
        let syn::Item::Fn(function) = item else {
            continue;
        };
        let Some((entry, kind)) = function.attrs.iter().find_map(|attribute| {
            let of = ENTRIES
                .iter()
                .find(|(name, _)| attribute.path().is_ident(name));
            of.map(|(_, kind)| (attribute, *kind))
        }) else {
            continue;
        };
        let places = function.attrs.iter().map(Place::of);
        let Some(places) = places.collect::<Option<Vec<_>>>() else {
            continue;
        };
        known += 1;
        let signature = &function.sig;
        let own = signature.ident.to_string();
        // Others know a derive by the first word in its brackets.
        let name = match (kind, &entry.meta) {
            ("derive", syn::Meta::List(list)) => list.tokens.clone().into_iter().next(),
            _ => None,
        };
        let name = name.map_or_else(|| own.clone(), |name| name.to_string());
        let (mut outer, mut inner) = (String::new(), String::new());
        for (attribute, place) in function.attrs.iter().zip(places) {
            let line = format!("{}\n", written(attribute));
            if let Place::Outer | Place::Both = place {
                outer += &line;
            }
            if let Place::Inner | Place::Both = place {
                inner += &line;
            }
        }
        let types = signature.inputs.iter().map(|input| match input {
            syn::FnArg::Typed(input) => Ok(written(&input.ty)),
            syn::FnArg::Receiver(_) => Err(io::Error::other(format!("`{own}` has a `self`"))),
        });
        let types = types.collect::<io::Result<Vec<_>>>()?;
        let each = |show: &dyn Fn(usize) -> String| {
            let all: Vec<_> = (0..types.len()).map(show).collect();
            all.join(", ")
        };
        let output = written(&signature.output);
        let whole = function.span().byte_range();
        let inside = signature.paren_token.span.join().byte_range().start;
        made += &text[next..whole.start];
        made += &format!(
            "{outer}pub fn {own}({inputs}) {output} {{ \
             crate::__ploke_recorder::call({package:?}, {kind:?}, {name:?}, &[{copies}], move || __ploke_{plain}({passed})) }}\n\
             {inner}fn __ploke_{plain}{rest}",
            inputs = each(&|at| format!("input{at}: {}", types[at])),
            copies = each(&|at| format!("input{at}.clone()")),
            passed = each(&|at| format!("input{at}")),
            plain = own.trim_start_matches("r#"),
            rest = &text[inside..whole.end],
        );
        next = whole.end;
    }
    made += &text[next..];
    made += "\n";
    made += RECORDER;
    // Also those in the rules of a macro. In a comment there is no space.
    let all = quote::quote!(#file).to_string();
    let of = |(name, _): &(&str, _)| {
        let ends = ["]", " "].map(|end| all.matches(&format!("# [{name}{end}")).count());
        ends.iter().sum::<usize>()
    };
    let all: usize = ENTRIES.iter().map(of).sum();
    Ok(WithRecorder {
        text: made,
        left: all.saturating_sub(known),
    })
}

#[cfg(test)]
mod tests {
    use super::with_recorder;

    /// What stands before the recorder, without the spaces.
    fn made(text: &str) -> (String, usize) {
        let made = with_recorder(text, "echo 1.0.0").expect("a file");
        let (own, recorder) = made.text.split_once("// Put at the end").expect("both");
        assert!(recorder.contains("mod __ploke_recorder"));
        let file = syn::parse_file(own).expect("code");
        (quote::quote!(#file).to_string().replace(' ', ""), made.left)
    }

    #[test]
    fn each_kind_of_macro_gets_a_recorder() {
        let text = r#"
            #![deny(missing_docs)]
            /// Does it.
            #[proc_macro_derive(Name, attributes(help))]
            #[inline]
            #[cfg(unix)]
            pub fn function(input: TokenStream) -> TokenStream { let x = 1; input }
            #[proc_macro_attribute]
            pub fn attribute(a: TokenStream, mut b: proc_macro::TokenStream) -> TokenStream { b }
            #[proc_macro]
            pub fn call(_: TokenStream) -> TokenStream { other() }
            fn other() -> TokenStream { TokenStream::new() }
        "#;
        let expected = r#"
            #![deny(missing_docs)]
            /// Does it.
            #[proc_macro_derive(Name, attributes(help))]
            #[cfg(unix)]
            pub fn function(input0: TokenStream) -> TokenStream {
                crate::__ploke_recorder::call("echo 1.0.0", "derive", "Name", &[input0.clone()], move || __ploke_function(input0))
            }
            #[inline]
            #[cfg(unix)]
            fn __ploke_function(input: TokenStream) -> TokenStream { let x = 1; input }
            #[proc_macro_attribute]
            pub fn attribute(input0: TokenStream, input1: proc_macro::TokenStream) -> TokenStream {
                crate::__ploke_recorder::call("echo 1.0.0", "attribute", "attribute", &[input0.clone(), input1.clone()], move || __ploke_attribute(input0, input1))
            }
            fn __ploke_attribute(a: TokenStream, mut b: proc_macro::TokenStream) -> TokenStream { b }
            #[proc_macro]
            pub fn call(input0: TokenStream) -> TokenStream {
                crate::__ploke_recorder::call("echo 1.0.0", "bang", "call", &[input0.clone()], move || __ploke_call(input0))
            }
            fn __ploke_call(_: TokenStream) -> TokenStream { other() }
            fn other() -> TokenStream { TokenStream::new() }
        "#;
        let expected = syn::parse_file(expected).expect("code");
        let expected = quote::quote!(#expected).to_string().replace(' ', "");
        assert_eq!(made(text), (expected, 0));
    }

    /// Such a macro runs without a recorder, and its calls stay open. That is said, and not passed over.
    #[test]
    fn a_macro_that_another_one_makes_or_changes_is_counted() {
        let text = r#"
            //! `#[proc_macro]` in a comment is none.
            macro_rules! derive { ($n:ident) => { #[proc_macro_derive($n)] pub fn f(i: T) -> T { i } } }
            derive!(Name);
            #[proc_macro] #[other] pub fn g(i: T) -> T { i }
            #[cfg_attr(a, other)] #[proc_macro] pub fn h(i: T) -> T { i }
        "#;
        let file = syn::parse_file(text).expect("code");
        let same = quote::quote!(#file).to_string().replace(' ', "");
        assert_eq!(made(text), (same, 3));
    }

    /// It refuses to stand on a function that is no macro.
    #[test]
    fn what_looks_for_errors_stays_with_the_macro() {
        let (text, left) = made("#[proc_macro] #[proc_macro_error] pub fn g(i: T) -> T { i }");
        assert_eq!(left, 0);
        let start = "#[proc_macro]#[proc_macro_error]pubfng(input0:T)->T{crate::__ploke_recorder";
        assert!(text.starts_with(start), "{text}");
        assert!(text.ends_with("fn__ploke_g(i:T)->T{i}"), "{text}");
    }
}
