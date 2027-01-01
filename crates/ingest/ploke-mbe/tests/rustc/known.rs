// Uses of the macros in `src/known.rs`, one macro in each module. `make.sh` saves what rustc makes of them as tests.
// The test `all/known.rs` compares: what is new has to be an impl that the line of the macro has.
#![allow(dead_code)]

mod async_trait {
    #[async_trait::async_trait]
    pub trait Plain {
        type Out;
        const SIZE: usize;
        async fn all(&self, name: &str, other: &mut u8) -> Option<u8>;
        async fn with_code(self: Box<Self>, (a, b): (u8, u8)) -> u8
        where
            Self: Sized,
        {
            a + b
        }
        async fn without_self<T: Send>(value: T) -> T;
        fn same(&self) -> impl Sized
        where
            Self: Sized,
        {
        }
    }
    #[async_trait::async_trait(?Send)]
    pub trait Local<'a, T: 'a> {
        async fn get(&'a mut self, value: T);
    }
    pub struct Lamp<T>(T);
    #[async_trait::async_trait]
    impl Plain for Lamp<u8> {
        type Out = u8;
        const SIZE: usize = 1;
        async fn all(&self, _: &str, other: &mut u8) -> Option<u8> {
            struct Inner;
            impl Inner {
                fn one() -> u8 {
                    1
                }
            }
            *other = Inner::one();
            Some(self.0)
        }
        async fn without_self<T: Send>(value: T) -> T {
            value
        }
    }
    #[async_trait::async_trait(?Send)]
    impl<'a, T: 'a> Local<'a, T> for Lamp<T> {
        async fn get(&'a mut self, value: T) {
            self.0 = value;
        }
    }
}

mod args {
    #[derive(clap::Args)]
    #[command(next_help_heading = "Lamps", about = "All { lamps }")]
    #[group(id = "lamps", required = false, multiple = true)]
    pub struct Plain {
        /// Its name
        #[arg(short, long, default_value = "{ impl }", env = "LAMP")]
        name: String,
        #[arg(long, default_value_t = { let one = 1; one + 1 })]
        count: u8,
        #[arg(long, default_values_t = [1, 2])]
        sizes: Vec<u8>,
        #[arg(long, value_parser = parse, num_args = 1..3)]
        pairs: Option<Vec<u16>>,
        #[arg(long, default_value_os_t = std::path::PathBuf::from("a"))]
        path: std::path::PathBuf,
        #[arg(short, action = clap::ArgAction::Count)]
        verbose: u8,
        #[arg(skip = 3)]
        skipped: u8,
        #[command(flatten)]
        inner: Inner,
        #[command(flatten)]
        perhaps: Option<Other>,
    }
    fn parse(text: &str) -> Result<u16, std::num::ParseIntError> {
        text.parse()
    }
    #[derive(clap::Args)]
    #[group(skip)]
    pub struct Inner {
        #[arg(raw = true)]
        rest: Vec<String>,
    }
    #[derive(clap::Args)]
    pub struct Other {
        #[arg(long)]
        other: Option<Option<u8>>,
    }
    #[derive(clap::Args)]
    pub struct Empty;
    #[derive(clap::Args)]
    pub struct Shelf<T: clap::Args>
    where
        T: Clone,
    {
        #[command(flatten)]
        inner: T,
    }
}

mod parser {
    #[derive(clap::Parser)]
    #[command(name = "lamp", version, author = "me", about, long_about = None)]
    pub struct Plain {
        #[arg(long)]
        name: Option<String>,
        #[command(subcommand)]
        task: Option<Task>,
    }
    #[derive(clap::Parser)]
    pub struct Empty;
    #[derive(clap::Parser)]
    pub struct Shelf<T: clap::Args> {
        #[command(flatten)]
        inner: T,
    }
    #[derive(clap::Parser)]
    #[command(rename_all = "snake_case", multicall = true)]
    pub enum Task {
        On,
        #[command(external_subcommand)]
        Other(Vec<String>),
    }
}

mod subcommand {
    use std::ffi::OsString;
    #[derive(clap::Subcommand)]
    pub enum Plain {
        /// Switches it on
        On {
            #[arg(long)]
            count: u8,
        },
        #[command(name = "off", alias = "dark")]
        Off,
        #[command(skip)]
        Skipped,
        #[command(subcommand)]
        Inner(Inner),
        #[command(flatten)]
        Flat(Flat),
        #[command(external_subcommand)]
        Other(Vec<OsString>),
    }
    #[derive(clap::Subcommand)]
    pub enum Inner {
        One,
    }
    #[derive(clap::Subcommand)]
    pub enum Flat {
        Two,
    }
    #[derive(clap::Subcommand)]
    pub enum Shelf<T: clap::Subcommand> {
        #[command(flatten)]
        Inner(T),
    }
}

mod value_enum {
    #[derive(Clone, clap::ValueEnum)]
    #[value(rename_all = "UPPER")]
    pub enum Plain {
        /// Help
        On,
        #[value(name = "off", alias = "dark", help = "no { light }")]
        Off,
        #[value(skip)]
        Other(u8),
    }
}

mod main {
    #[tokio::main]
    async fn plain() {}
    #[tokio::main(flavor = "current_thread", start_paused = true)]
    pub async fn with_type() -> Result<u8, String> {
        struct Inner;
        impl Inner {}
        Ok(1)
    }
    #[tokio::main(flavor = "multi_thread", worker_threads = 2, crate = "tokio")]
    async fn with_argument<T: Clone>(value: T) -> T {
        value.clone()
    }
    pub struct Lamp;
    impl Lamp {
        #[tokio::main]
        async fn method(&self) {}
    }
}

mod test {
    #[tokio::test]
    async fn plain() {}
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "no reason"]
    async fn with_type() -> Result<(), String> {
        Ok(())
    }
    #[tokio::test(start_paused = true, crate = "tokio")]
    #[should_panic]
    async fn panics() {
        struct Inner;
        impl Inner {}
        panic!()
    }
}

mod instrument {
    #[tracing::instrument]
    pub fn plain(a: u8, (b, c): (u8, u8)) -> u8 {
        a + b + c
    }
    #[tracing::instrument(
        name = "a { name }", level = "debug", follows_from = None::<tracing::Id>, target = "here",
        skip(a), fields(size = a.len(), other, text = %{ let b = 1; b }), ret(level = "warn"), err(Debug)
    )]
    pub async fn with_all(a: &str) -> Result<u8, String> {
        struct Inner;
        impl Inner {}
        Ok(a.len() as u8)
    }
    #[tracing::instrument(parent = None, skip_all, err)]
    pub fn with_type<T: Clone>(value: T) -> Result<impl Clone, String> {
        Ok(value)
    }
    #[tracing::instrument(ret)]
    pub fn boxed(a: u8) -> std::pin::Pin<Box<dyn Future<Output = u8>>> {
        Box::pin(async move { a })
    }
    #[inline]
    #[tracing::instrument(skip_all)]
    #[must_use = "{ a }"]
    pub(crate) unsafe extern "C" fn raw<'a, T, const N: usize>(
        mut own: [&'a T; N],
        #[allow(unused)] _: fn(&T) -> u8,
    ) -> (usize, impl Fn(&'a T) -> u8 + use<'a, T, N>)
    where
        T: ?Sized + 'a,
        [u8; N]: Sized,
    {
        own.reverse();
        (N, |_| 1)
    }
    pub struct Lamp;
    pub trait Shine {
        #[tracing::instrument(skip(self))]
        fn shine(&self) {}
        fn other(&self);
    }
    impl Lamp {
        #[tracing::instrument(skip(self), fields(self.size = 1))]
        pub async fn method(&mut self, a: u8) -> u8 {
            a
        }
        #[tracing::instrument(skip(self))]
        pub(super) fn by_box<T>(self: Box<Self>, _: Option<&T>) -> Self
        where
            Self: Sized,
            T: std::fmt::Debug,
        {
            *self
        }
    }
    impl Shine for Lamp {
        #[tracing::instrument(level = tracing::Level::TRACE, skip_all)]
        fn other(&self) {}
    }
}
