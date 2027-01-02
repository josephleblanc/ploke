//! Where the entries of `forbidden.txt` are defined, said by rustc. `check-reach --binary` puts this into a package of its own,
//! as a function in machine code has the path of its definition: `std::thread::spawn` is `std::thread::functions::spawn`.
//!
//! Everything here is only named, nothing is called. An entry of the list that is missing here is an error of the tool: rustc refuses
//! this program if a name is not there, also for the macros, which are used beside their line.
#![feature(dirfd, exitcode_exit_method, file_buffered, linux_pidfd, rename_noreplace, set_permissions_nofollow)]
#![feature(unix_mkfifo, unix_send_signal, alloc_error_hook, panic_always_abort, panic_update_hook, stdio_swap)]
#![feature(abort_immediate, breakpoint, thread_spawn_hook, core_intrinsics, path_absolute_method)]
#![allow(deprecated, internal_features, unused_imports)]

use std::any::{type_name, type_name_of_val as of};

/// A function, or a type with everything below it.
fn door(entry: &str, defined: &str) {
    println!("{entry}\tpath\t{defined}");
}

/// The trait of this method, for all types that have it.
fn of_trait(entry: &str, method: &str) {
    println!("{entry}\ttrait\t{method}");
}

/// A module. Something in it shows that the path is right. What it exports from elsewhere needs a line of its own.
fn module(entry: &str, defined: &str, within: &str) {
    assert!(within.starts_with(defined), "{entry}: {within} is not in {defined}");
    println!("{entry}\tpath\t{defined}");
}

/// The compiler puts instructions in its place, so machine code cannot show it. The call stands beside a use of the entry, so
/// that rustc refuses this program if it is not there.
fn unseen(entry: &str) {
    println!("{entry}\tunseen\t");
}

/// Its feature is off. The caller proves it with a name that would be there twice.
fn absent<T>(entry: &str) {
    println!("{entry}\tabsent\t{}", type_name::<T>());
}

type Text = &'static str;

fn main() {
    of_std();
    #[cfg(feature = "outside")]
    outside::all();
}

fn of_std() {
    use std::fs::{self, File};
    use std::os::unix;
    use std::process::{self, Command};
    use std::thread;

    door("std::process::Command", type_name::<Command>());
    door("std::process::Child::kill", of(&process::Child::kill));
    of_trait("std::os::unix::process::ChildExt", of(&<process::Child as unix::process::ChildExt>::send_signal));
    door("std::os::linux::process::PidFd", type_name::<std::os::linux::process::PidFd>());
    of_trait("std::os::unix::process::CommandExt", of(&<Command as unix::process::CommandExt>::exec));

    door("std::fs::write", of(&fs::write::<Text, Text>));
    door("std::fs::copy", of(&fs::copy::<Text, Text>));
    door("std::fs::rename", of(&fs::rename::<Text, Text>));
    door("std::fs::rename_noreplace", of(&fs::rename_noreplace::<Text, Text>));
    door("std::fs::hard_link", of(&fs::hard_link::<Text, Text>));
    door("std::fs::soft_link", of(&fs::soft_link::<Text, Text>));
    door("std::fs::create_dir", of(&fs::create_dir::<Text>));
    door("std::fs::create_dir_all", of(&fs::create_dir_all::<Text>));
    door("std::fs::remove_file", of(&fs::remove_file::<Text>));
    door("std::fs::remove_dir", of(&fs::remove_dir::<Text>));
    door("std::fs::remove_dir_all", of(&fs::remove_dir_all::<Text>));
    door("std::fs::set_permissions", of(&fs::set_permissions::<Text>));
    door("std::fs::set_permissions_nofollow", of(&fs::set_permissions_nofollow::<Text>));
    door("std::fs::File::set_len", of(&File::set_len));
    door("std::fs::File::set_modified", of(&File::set_modified));
    door("std::fs::File::set_permissions", of(&File::set_permissions));
    door("std::fs::File::set_times", of(&File::set_times));
    door("std::fs::Dir", type_name::<fs::Dir>());
    door("std::fs::set_times", of(&fs::set_times::<Text>));
    door("std::fs::set_times_nofollow", of(&fs::set_times_nofollow::<Text>));
    door("std::fs::File::create", of(&File::create::<Text>));
    door("std::fs::File::create_new", of(&File::create_new::<Text>));
    door("std::fs::File::create_buffered", of(&File::create_buffered::<Text>));
    door("std::fs::File::options", of(&File::options));
    door("std::fs::OpenOptions", type_name::<fs::OpenOptions>());
    door("std::fs::DirBuilder", type_name::<fs::DirBuilder>());
    door("std::os::unix::fs::symlink", of(&unix::fs::symlink::<Text, Text>));
    door("std::os::unix::fs::mkfifo", of(&unix::fs::mkfifo::<Text>));
    door("std::os::unix::fs::chown", of(&unix::fs::chown::<Text>));
    door("std::os::unix::fs::lchown", of(&unix::fs::lchown::<Text>));
    door("std::os::unix::fs::fchown", of(&unix::fs::fchown::<File>));
    door("std::os::unix::fs::chroot", of(&unix::fs::chroot::<Text>));

    door("std::thread::spawn", of(&thread::spawn::<fn(), ()>));
    door("std::thread::scope", of(&thread::scope::<for<'s> fn(&'s thread::Scope<'s, 'static>), ()>));
    door("std::thread::Builder", type_name::<thread::Builder>());
    door("std::thread::add_spawn_hook", of(&thread::add_spawn_hook::<fn(&thread::Thread) -> fn(), fn()>));
    door("std::thread::Scope", type_name::<thread::Scope<'static, 'static>>());

    door("std::process::exit", of(&process::exit));
    door("std::process::ExitCode::exit_process", of(&process::ExitCode::exit_process));
    door("std::process::abort", of(&process::abort));
    door("std::alloc::handle_alloc_error", of(&std::alloc::handle_alloc_error));
    door("std::process::crash", of(&process::crash));
    door("std::process::resumable_breakpoint", of(&process::resumable_breakpoint));
    door("std::arch::breakpoint", of(&std::arch::breakpoint));
    door("std::intrinsics::abort_immediate", of(&core::intrinsics::abort_immediate));

    door("std::env::set_current_dir", of(&std::env::set_current_dir::<Text>));
    door("std::env::set_var", of(&std::env::set_var::<Text, Text>));
    door("std::env::remove_var", of(&std::env::remove_var::<Text>));

    door("std::panic::set_hook", of(&std::panic::set_hook));
    door("std::panic::take_hook", of(&std::panic::take_hook));
    type Hook = fn(&(dyn Fn(&std::panic::PanicHookInfo<'_>) + Send + Sync + 'static), &std::panic::PanicHookInfo<'_>);
    door("std::panic::update_hook", of(&std::panic::update_hook::<Hook>));
    door("std::panic::always_abort", of(&std::panic::always_abort));
    door("std::alloc::set_alloc_error_hook", of(&std::alloc::set_alloc_error_hook));
    door("std::alloc::take_alloc_error_hook", of(&std::alloc::take_alloc_error_hook));
    of_trait("std::os::unix::io::StdioExt", of(&<std::io::Stdin as unix::io::StdioExt>::set_fd::<File>));
    door("std::os::fd::BorrowedFd::try_clone_to_owned", of(&std::os::fd::BorrowedFd::try_clone_to_owned));

    // A lock on a file holds up others, as `cargo build` on its lock of the build folder.
    door("std::fs::File::lock", of(&File::lock));
    door("std::fs::File::lock_shared", of(&File::lock_shared));
    door("std::fs::File::try_lock", of(&File::try_lock));
    door("std::fs::File::try_lock_shared", of(&File::try_lock_shared));

    // For a `SocketAddr` or an `IpAddr` it only passes the value on.
    use std::net::ToSocketAddrs as Lookup;
    door("std::net::ToSocketAddrs", of(&<str as Lookup>::to_socket_addrs));
    door("std::net::ToSocketAddrs", of(&<String as Lookup>::to_socket_addrs));
    door("std::net::ToSocketAddrs", of(&<(Text, u16) as Lookup>::to_socket_addrs));
    door("std::net::ToSocketAddrs", of(&<(String, u16) as Lookup>::to_socket_addrs));
    door("std::net::TcpStream", type_name::<std::net::TcpStream>());
    door("std::net::TcpListener", type_name::<std::net::TcpListener>());
    door("std::net::UdpSocket", type_name::<std::net::UdpSocket>());
    module("std::os::unix::net", "std::os::unix::net", type_name::<unix::net::UnixStream>());

    module("std::arch", "core::core_arch", of(&std::arch::x86_64::_rdtsc));
    door("std::mem::transmute", of(&std::mem::transmute::<u8, u8>));
    door("std::mem::transmute_copy", of(&std::mem::transmute_copy::<u8, u8>));
    // Macros: a use of each stands beside its line.
    unseen("std::arch::asm");
    let only_assembly = || unsafe { std::arch::asm!("") };
    let _ = only_assembly;
    unseen("std::arch::global_asm");
    unseen("std::arch::naked_asm");

    reads();
}

/// Reading by a path, the environment and the arguments.
fn reads() {
    use std::fs::{self, File};
    use std::os::unix;
    use std::path::Path;

    door("std::fs::read", of(&fs::read::<Text>));
    door("std::fs::read_to_string", of(&fs::read_to_string::<Text>));
    door("std::fs::read_link", of(&fs::read_link::<Text>));
    door("std::fs::canonicalize", of(&fs::canonicalize::<Text>));
    door("std::fs::metadata", of(&fs::metadata::<Text>));
    door("std::fs::symlink_metadata", of(&fs::symlink_metadata::<Text>));
    door("std::fs::read_dir", of(&fs::read_dir::<Text>));
    door("std::fs::exists", of(&fs::exists::<Text>));
    door("std::fs::File::open", of(&File::open::<Text>));
    door("std::fs::File::open_buffered", of(&File::open_buffered::<Text>));
    door("std::fs::File::metadata", of(&File::metadata));
    door("std::fs::File::try_clone", of(&File::try_clone));
    door("std::fs::ReadDir", type_name::<fs::ReadDir>());
    door("std::fs::DirEntry::metadata", of(&fs::DirEntry::metadata));
    of_trait("std::os::unix::fs::FileExt", of(&<File as unix::fs::FileExt>::read_at));
    door("std::path::Path::exists", of(&Path::exists));
    door("std::path::Path::try_exists", of(&Path::try_exists));
    door("std::path::Path::metadata", of(&Path::metadata));
    door("std::path::Path::symlink_metadata", of(&Path::symlink_metadata));
    door("std::path::Path::read_link", of(&Path::read_link));
    door("std::path::Path::canonicalize", of(&Path::canonicalize));
    door("std::path::Path::absolute", of(&Path::absolute));
    door("std::path::Path::read_dir", of(&Path::read_dir));
    door("std::path::Path::is_file", of(&Path::is_file));
    door("std::path::Path::is_dir", of(&Path::is_dir));
    door("std::path::Path::is_symlink", of(&Path::is_symlink));
    door("std::env::var", of(&std::env::var::<Text>));
    door("std::env::var_os", of(&std::env::var_os::<Text>));
    door("std::env::vars", of(&std::env::vars));
    door("std::env::vars_os", of(&std::env::vars_os));
    door("std::env::args", of(&std::env::args));
    door("std::env::args_os", of(&std::env::args_os));
    door("std::env::current_dir", of(&std::env::current_dir));
    door("std::env::current_exe", of(&std::env::current_exe));
    door("std::env::home_dir", of(&std::env::home_dir));
    door("std::env::temp_dir", of(&std::env::temp_dir));
}

// Macros without a function in machine code: a use of each stands beside its line in `of_std`, or here.
core::arch::global_asm!("");
#[unsafe(naked)]
unsafe extern "C" fn _naked() {
    core::arch::naked_asm!("");
}

#[cfg(feature = "outside")]
mod outside {
    use super::*;

    // `impl AsRef<Path>` as an argument cannot be written behind the name.
    fn one<R, F: Fn(Text) -> R>(_: F) -> &'static str {
        type_name::<F>()
    }
    fn two<R, F: Fn(Text, Text) -> R>(_: F) -> &'static str {
        type_name::<F>()
    }
    fn permissions<R, F: Fn(Text, std::fs::Permissions) -> R>(_: F) -> &'static str {
        type_name::<F>()
    }

    /// Two globs with one name: an error as soon as the feature is on and the second has it, too.
    mod no_pool {
        mod own {
            pub struct ThreadPool;
        }
        use futures::executor::*;
        use own::*;
        pub fn say() {
            crate::absent::<ThreadPool>("futures::executor::ThreadPool");
        }
    }
    mod no_task {
        mod own {
            pub mod task {
                pub struct Absent;
            }
        }
        use own::*;
        use tokio_util::*;
        pub fn say() {
            crate::absent::<task::Absent>("tokio_util::task");
        }
    }

    pub fn all() {
        no_pool::say();
        no_task::say();

        module("tokio::process", "tokio::process", type_name::<tokio::process::Command>());
        door("cargo_metadata::MetadataCommand", type_name::<cargo_metadata::MetadataCommand>());

        door("tokio::fs::write", two(tokio::fs::write));
        door("tokio::fs::copy", two(tokio::fs::copy));
        door("tokio::fs::rename", two(tokio::fs::rename));
        door("tokio::fs::hard_link", two(tokio::fs::hard_link));
        door("tokio::fs::symlink", two(tokio::fs::symlink));
        door("tokio::fs::create_dir", one(tokio::fs::create_dir));
        door("tokio::fs::create_dir_all", one(tokio::fs::create_dir_all));
        door("tokio::fs::remove_file", one(tokio::fs::remove_file));
        door("tokio::fs::remove_dir", one(tokio::fs::remove_dir));
        door("tokio::fs::remove_dir_all", one(tokio::fs::remove_dir_all));
        door("tokio::fs::set_permissions", permissions(tokio::fs::set_permissions));
        door("tokio::fs::File::create", one(tokio::fs::File::create));
        door("tokio::fs::File::create_new", one(tokio::fs::File::create_new));
        door("tokio::fs::File::options", of(&tokio::fs::File::options));
        door("tokio::fs::File::set_len", of(&tokio::fs::File::set_len));
        door("tokio::fs::File::set_permissions", of(&tokio::fs::File::set_permissions));
        module("tokio::fs", "tokio::fs", type_name::<tokio::fs::ReadDir>());
        door("tokio::fs::OpenOptions", type_name::<tokio::fs::OpenOptions>());
        door("tokio::fs::DirBuilder", type_name::<tokio::fs::DirBuilder>());
        door("memmap2::MmapMut", type_name::<memmap2::MmapMut>());
        door("memmap2::MmapOptions", type_name::<memmap2::MmapOptions>());

        type Future = std::future::Ready<()>;
        door("tokio::spawn", of(&tokio::spawn::<Future>));
        door("tokio::task::spawn", of(&tokio::task::spawn::<Future>));
        door("tokio::task::spawn_local", of(&tokio::task::spawn_local::<Future>));
        door("tokio::task::spawn_blocking", of(&tokio::task::spawn_blocking::<fn(), ()>));
        door("tokio::task::block_in_place", of(&tokio::task::block_in_place::<fn(), ()>));
        door("tokio::task::JoinSet", type_name::<tokio::task::JoinSet<()>>());
        door("tokio::task::LocalSet", type_name::<tokio::task::LocalSet>());
        module("tokio::runtime", "tokio::runtime", type_name::<tokio::runtime::Runtime>());
        door("rayon::spawn", of(&rayon::spawn::<fn()>));
        door("rayon::spawn_fifo", of(&rayon::spawn_fifo::<fn()>));
        door("rayon::scope", of(&rayon::scope::<fn(&rayon::Scope<'static>), ()>));
        door("rayon::join", of(&rayon::join::<fn(), fn(), (), ()>));
        door("rayon::join_context", of(&rayon::join_context::<fn(rayon::FnContext), fn(rayon::FnContext), (), ()>));
        door("rayon::scope_fifo", of(&rayon::scope_fifo::<fn(&rayon::Scope<'static>), ()>));
        door("rayon::in_place_scope", of(&rayon::in_place_scope::<fn(&rayon::Scope<'static>), ()>));
        door("rayon::in_place_scope_fifo", of(&rayon::in_place_scope_fifo::<fn(&rayon::Scope<'static>), ()>));
        door("rayon::ThreadPool::install", of(&rayon::ThreadPool::install::<fn(), ()>));
        door("rayon::broadcast", of(&rayon::broadcast::<fn(rayon::BroadcastContext<'_>), ()>));
        door("rayon::ThreadPoolBuilder", type_name::<rayon::ThreadPoolBuilder>());
        module("crossbeam::thread", "crossbeam_utils::thread", type_name::<crossbeam::thread::Scope<'static>>());
        door("crossbeam::scope", of(&crossbeam::scope::<fn(&crossbeam::thread::Scope<'static>), ()>));
        type Told = fn(notify::Result<notify::Event>);
        door("notify::recommended_watcher", of(&notify::recommended_watcher::<Told>));
        door(
            "notify::RecommendedWatcher::new",
            of(&<notify::RecommendedWatcher as notify::Watcher>::new::<Told>),
        );

        // What is given here runs in protected code that logs.
        door("log::set_logger", of(&log::set_logger));
        door("log::set_boxed_logger", of(&log::set_boxed_logger));
        door("tracing::subscriber::set_global_default", of(&tracing::subscriber::set_global_default::<tracing::subscriber::NoSubscriber>));
        door(
            "tracing_core::dispatcher::set_global_default",
            of(&tracing_core::dispatcher::set_global_default::<tracing_core::subscriber::NoSubscriber>),
        );
        // A limit of 0 open files stops everything.
        door("rlimit::setrlimit", of(&rlimit::setrlimit));
        door("rlimit::prlimit", of(&rlimit::prlimit));
        door("rlimit::increase_nofile_limit", of(&rlimit::increase_nofile_limit));
        // Files through SQLite, which is C code.
        door("cozo::DbInstance::new", of(&cozo::DbInstance::new));
        door("cozo::DbInstance::new_with_str", of(&cozo::DbInstance::new_with_str));
        door("cozo::DbInstance::backup_db", of(&cozo::DbInstance::backup_db::<std::path::PathBuf>));
        door("cozo::DbInstance::backup_db_str", of(&cozo::DbInstance::backup_db_str));
        door("cozo::DbInstance::restore_backup", of(&cozo::DbInstance::restore_backup::<std::path::PathBuf>));
        door("cozo::DbInstance::restore_backup_str", of(&cozo::DbInstance::restore_backup_str));
        door("cozo::DbInstance::import_from_backup", of(&cozo::DbInstance::import_from_backup::<std::path::PathBuf>));
        door("cozo::DbInstance::import_from_backup_str", of(&cozo::DbInstance::import_from_backup_str));
        door("cozo::new_cozo_sqlite", of(&cozo::new_cozo_sqlite::<std::path::PathBuf>));

        module("tokio::net", "tokio::net", type_name::<tokio::net::TcpStream>());
        module("tokio::signal", "tokio::signal", of(&tokio::signal::ctrl_c));
        door("reqwest::get", of(&reqwest::get::<Text>));
        door("reqwest::Client", type_name::<reqwest::Client>());
        door("reqwest::ClientBuilder", type_name::<reqwest::ClientBuilder>());
        module("reqwest::blocking", "reqwest::blocking", type_name::<reqwest::blocking::Client>());
    }
}
