// A part of the standard library, for `known.rs`. Not compiled: only the declarations below are read.
//
// - The fields of a struct stand for what is in it. They decide whether it is `Send`, `Sync`, `Unpin` and `Sized`.
// - `#[derive(..)]` makes an impl that asks the same of each type parameter.
// - Of a method, the type of `self` and what it gives. `names!` has those that give a type that is not in this file.
// - `ints! { .. N .. }` repeats what is in it for each of these types.
// - A trait or type is complete: if no impl is here, there is none. `#[partial]` takes that back. For a trait it is about
//   types of `std` only, so every blanket impl has to be here. For a type it is about all traits but `Send` and the like,
//   and `Deref`: what `*` makes of a type decides where a method is looked for.

mod marker {
    trait Sized {}
    trait Copy: clone::Clone {}
    unsafe auto trait Send {}
    unsafe auto trait Sync {}
    auto trait Unpin {}

    struct PhantomData<T: ?Sized>(T, ());
    #[derive(
        clone::Clone,
        marker::Copy,
        fmt::Debug,
        default::Default,
        cmp::PartialEq,
        cmp::Eq,
        cmp::PartialOrd,
        cmp::Ord,
        hash::Hash,
    )]
    struct PhantomPinned;
}

mod panic {
    auto trait UnwindSafe {}
    auto trait RefUnwindSafe {}
    #[partial]
    struct Location;
    #[partial]
    struct AssertUnwindSafe<T>(T);
}

mod clone {
    trait Clone: marker::Sized {
        fn clone(&self) -> Self;
        fn clone_from(&mut self);
    }
}

mod default {
    trait Default: marker::Sized {
        fn default() -> Self;
    }
}

mod cmp {
    trait PartialEq<Rhs: ?Sized = Self> {
        fn eq(&self) -> bool;
        fn ne(&self) -> bool;
    }
    trait Eq: cmp::PartialEq<Self> {}
    trait PartialOrd<Rhs: ?Sized = Self>: cmp::PartialEq<Rhs> {
        fn partial_cmp(&self) -> option::Option<cmp::Ordering>;
        fn lt(&self) -> bool;
        fn le(&self) -> bool;
        fn gt(&self) -> bool;
        fn ge(&self) -> bool;
    }
    trait Ord: cmp::Eq + cmp::PartialOrd<Self> {
        fn cmp(&self) -> cmp::Ordering;
        fn max(self) -> Self;
        fn min(self) -> Self;
        fn clamp(self) -> Self;
    }

    #[derive(
        clone::Clone,
        marker::Copy,
        fmt::Debug,
        cmp::PartialEq,
        cmp::Eq,
        cmp::PartialOrd,
        cmp::Ord,
        hash::Hash,
    )]
    struct Ordering;
    #[derive(
        clone::Clone,
        marker::Copy,
        fmt::Debug,
        default::Default,
        cmp::PartialEq,
        cmp::Eq,
        hash::Hash,
    )]
    struct Reverse<T>(T);
}

mod hash {
    trait Hash {
        fn hash(&self);
    }
    trait Hasher {
        fn finish(&self) -> u64;
        names! { &mut self: write write_u8 write_u16 write_u32 write_u64 write_u128 write_usize write_i8 write_i16 write_i32 write_i64 write_i128 write_isize }
    }
    trait BuildHasher {
        type Hasher: hash::Hasher;
        fn build_hasher(&self) -> Self::Hasher;
        fn hash_one(&self) -> u64;
    }
    #[partial]
    struct RandomState;
    #[partial]
    struct DefaultHasher;
    #[partial]
    struct BuildHasherDefault<H>(fn() -> H);
}

mod fmt {
    trait Debug {
        fn fmt(&self) -> fmt::Result;
    }
    trait Display {
        fn fmt(&self) -> fmt::Result;
    }
    trait Write {
        fn write_str(&mut self) -> fmt::Result;
        fn write_char(&mut self) -> fmt::Result;
        fn write_fmt(&mut self) -> fmt::Result;
    }
    trait Pointer {
        fn fmt(&self) -> fmt::Result;
    }
    trait LowerHex {
        fn fmt(&self) -> fmt::Result;
    }
    trait UpperHex {
        fn fmt(&self) -> fmt::Result;
    }
    trait Octal {
        fn fmt(&self) -> fmt::Result;
    }
    trait Binary {
        fn fmt(&self) -> fmt::Result;
    }
    trait LowerExp {
        fn fmt(&self) -> fmt::Result;
    }
    trait UpperExp {
        fn fmt(&self) -> fmt::Result;
    }
    #[derive(
        clone::Clone,
        marker::Copy,
        fmt::Debug,
        default::Default,
        cmp::PartialEq,
        cmp::Eq,
        cmp::PartialOrd,
        cmp::Ord,
        hash::Hash,
    )]
    struct Error;
    #[partial]
    struct Formatter(&'static mut dyn fmt::Write);
    type Result = result::Result<(), fmt::Error>;
}

mod error {
    trait Error: fmt::Debug + fmt::Display {
        fn source(&self) -> option::Option<&'static (dyn error::Error)>;
        fn cause(&self) -> option::Option<&'static (dyn error::Error)>;
        fn description(&self) -> &str;
    }
}

mod any {
    trait Any {
        fn type_id(&self) -> any::TypeId;
    }
    #[derive(
        clone::Clone,
        marker::Copy,
        fmt::Debug,
        cmp::PartialEq,
        cmp::Eq,
        cmp::PartialOrd,
        cmp::Ord,
        hash::Hash,
    )]
    struct TypeId;
}

mod convert {
    #[partial]
    trait From<T>: marker::Sized {
        fn from() -> Self;
    }
    trait Into<T>: marker::Sized {
        fn into(self) -> T;
    }
    #[partial]
    trait TryFrom<T>: marker::Sized {
        type Error;
        fn try_from() -> result::Result<Self, Self::Error>;
    }
    trait TryInto<T>: marker::Sized {
        type Error;
        fn try_into(self) -> result::Result<T, Self::Error>;
    }
    trait AsRef<T: ?Sized> {
        fn as_ref(&self) -> &T;
    }
    trait AsMut<T: ?Sized> {
        fn as_mut(&mut self) -> &mut T;
    }
    type Infallible = !;
}

mod borrow {
    trait Borrow<Borrowed: ?Sized> {
        fn borrow(&self) -> &Borrowed;
    }
    trait BorrowMut<Borrowed: ?Sized>: borrow::Borrow<Borrowed> {
        fn borrow_mut(&mut self) -> &mut Borrowed;
    }
    trait ToOwned {
        type Owned: borrow::Borrow<Self>;
        fn to_owned(&self) -> Self::Owned;
        fn clone_into(&self);
    }
}

mod str {
    #[derive(clone::Clone, fmt::Debug, cmp::PartialEq, cmp::Eq)]
    struct ParseBoolError;
    trait FromStr: marker::Sized {
        type Err;
        fn from_str() -> result::Result<Self, Self::Err>;
    }
    #[partial]
    struct Chars;
    #[derive(clone::Clone, marker::Copy, fmt::Debug, cmp::PartialEq, cmp::Eq)]
    struct Utf8Error;
}

mod char {
    #[derive(clone::Clone, fmt::Debug, cmp::PartialEq, cmp::Eq)]
    struct ParseCharError;
}

mod string {
    trait ToString {
        fn to_string(&self) -> string::String;
    }
    struct String(u8);
    #[partial]
    struct FromUtf8Error;
}

mod ops {
    #[partial]
    trait Drop {
        fn drop(&mut self);
    }
    trait FnOnce<Args> {
        type Output;
    }
    trait FnMut<Args>: ops::FnOnce<Args> {}
    trait Fn<Args>: ops::FnMut<Args> {}
    trait Deref {
        type Target: ?Sized;
        fn deref(&self) -> &Self::Target;
    }
    trait DerefMut: ops::Deref {
        fn deref_mut(&mut self) -> &mut Self::Target;
    }
    trait Index<Idx: ?Sized> {
        type Output: ?Sized;
        fn index(&self) -> &Self::Output;
    }
    trait IndexMut<Idx: ?Sized>: ops::Index<Idx> {
        fn index_mut(&mut self) -> &mut Self::Output;
    }
    trait Add<Rhs = Self> {
        type Output;
        fn add(self) -> Self::Output;
    }
    trait Sub<Rhs = Self> {
        type Output;
        fn sub(self) -> Self::Output;
    }
    trait Mul<Rhs = Self> {
        type Output;
        fn mul(self) -> Self::Output;
    }
    trait Div<Rhs = Self> {
        type Output;
        fn div(self) -> Self::Output;
    }
    trait Rem<Rhs = Self> {
        type Output;
        fn rem(self) -> Self::Output;
    }
    trait BitAnd<Rhs = Self> {
        type Output;
        fn bitand(self) -> Self::Output;
    }
    trait BitOr<Rhs = Self> {
        type Output;
        fn bitor(self) -> Self::Output;
    }
    trait BitXor<Rhs = Self> {
        type Output;
        fn bitxor(self) -> Self::Output;
    }
    #[partial]
    trait Shl<Rhs = Self> {
        type Output;
        fn shl(self) -> Self::Output;
    }
    #[partial]
    trait Shr<Rhs = Self> {
        type Output;
        fn shr(self) -> Self::Output;
    }
    trait Not {
        type Output;
        fn not(self) -> Self::Output;
    }
    trait Neg {
        type Output;
        fn neg(self) -> Self::Output;
    }
    trait AddAssign<Rhs = Self> {
        fn add_assign(&mut self);
    }
    trait SubAssign<Rhs = Self> {
        fn sub_assign(&mut self);
    }
    trait MulAssign<Rhs = Self> {
        fn mul_assign(&mut self);
    }
    trait DivAssign<Rhs = Self> {
        fn div_assign(&mut self);
    }
    trait RemAssign<Rhs = Self> {
        fn rem_assign(&mut self);
    }
    #[partial]
    trait ShlAssign<Rhs = Self> {
        fn shl_assign(&mut self);
    }
    #[partial]
    trait ShrAssign<Rhs = Self> {
        fn shr_assign(&mut self);
    }
    trait BitAndAssign<Rhs = Self> {
        fn bitand_assign(&mut self);
    }
    trait BitOrAssign<Rhs = Self> {
        fn bitor_assign(&mut self);
    }
    trait BitXorAssign<Rhs = Self> {
        fn bitxor_assign(&mut self);
    }
    trait RangeBounds<T: ?Sized> {
        fn start_bound(&self) -> ops::Bound<&T>;
        fn end_bound(&self) -> ops::Bound<&T>;
        fn contains(&self) -> bool;
    }
    #[derive(clone::Clone, default::Default, cmp::PartialEq, cmp::Eq, hash::Hash, fmt::Debug)]
    struct Range<Idx>(Idx);
    #[derive(clone::Clone, cmp::PartialEq, cmp::Eq, hash::Hash, fmt::Debug)]
    struct RangeFrom<Idx>(Idx);
    #[derive(clone::Clone, marker::Copy, cmp::PartialEq, cmp::Eq, hash::Hash, fmt::Debug)]
    struct RangeTo<Idx>(Idx);
    #[derive(clone::Clone, cmp::PartialEq, cmp::Eq, hash::Hash, fmt::Debug)]
    struct RangeInclusive<Idx>(Idx);
    #[derive(
        clone::Clone,
        marker::Copy,
        default::Default,
        cmp::PartialEq,
        cmp::Eq,
        hash::Hash,
        fmt::Debug,
    )]
    struct RangeFull;
    #[derive(clone::Clone, marker::Copy, cmp::PartialEq, cmp::Eq, hash::Hash, fmt::Debug)]
    struct Bound<T>(T);
    #[partial]
    struct ControlFlow<B, C = ()>(B, C);
}

mod iter {
    trait Step: clone::Clone + cmp::PartialOrd<Self> {}
    trait Iterator {
        type Item;
        fn next(&mut self) -> option::Option<Self::Item>;
        fn size_hint(&self) -> (usize, option::Option<usize>);
        fn count(self) -> usize;
        fn last(self) -> option::Option<Self::Item>;
        fn reduce(self) -> option::Option<Self::Item>;
        fn max(self) -> option::Option<Self::Item>;
        fn max_by(self) -> option::Option<Self::Item>;
        fn max_by_key(self) -> option::Option<Self::Item>;
        fn min(self) -> option::Option<Self::Item>;
        fn min_by(self) -> option::Option<Self::Item>;
        fn min_by_key(self) -> option::Option<Self::Item>;
        fn nth(&mut self) -> option::Option<Self::Item>;
        fn find(&mut self) -> option::Option<Self::Item>;
        fn for_each(self);
        fn by_ref(&mut self) -> &mut Self;
        fn all(&mut self) -> bool;
        fn any(&mut self) -> bool;
        fn position(&mut self) -> option::Option<usize>;
        fn rposition(&mut self) -> option::Option<usize>;
        fn cmp(self) -> cmp::Ordering;
        fn partial_cmp(self) -> option::Option<cmp::Ordering>;
        fn eq(self) -> bool;
        fn ne(self) -> bool;
        fn lt(self) -> bool;
        fn le(self) -> bool;
        fn gt(self) -> bool;
        fn ge(self) -> bool;
        fn is_sorted(self) -> bool;
        fn is_sorted_by(self) -> bool;
        fn is_sorted_by_key(self) -> bool;
        names! { self: step_by chain zip map filter filter_map enumerate peekable skip_while take_while map_while skip take scan flat_map flatten fuse inspect collect partition fold sum product unzip copied cloned rev cycle }
        names! { &mut self: try_fold try_for_each find_map }
    }
    trait IntoIterator {
        type Item;
        type IntoIter: iter::Iterator<Item = Self::Item>;
        fn into_iter(self) -> Self::IntoIter;
    }
    trait DoubleEndedIterator: iter::Iterator {
        fn next_back(&mut self) -> option::Option<Self::Item>;
        fn nth_back(&mut self) -> option::Option<Self::Item>;
        fn rfind(&mut self) -> option::Option<Self::Item>;
        names! { self: rfold }
        names! { &mut self: try_rfold }
    }
    trait ExactSizeIterator: iter::Iterator {
        fn len(&self) -> usize;
    }
    trait FusedIterator: iter::Iterator {}
    #[partial]
    trait Extend<A> {
        fn extend(&mut self);
    }
    #[partial]
    trait FromIterator<A>: marker::Sized {
        fn from_iter() -> Self;
    }
    trait Sum<A = Self>: marker::Sized {
        fn sum() -> Self;
    }
    trait Product<A = Self>: marker::Sized {
        fn product() -> Self;
    }
}

mod future {
    trait Future {
        type Output;
        fn poll(self: pin::Pin<&mut Self>) -> task::Poll<Self::Output>;
    }
    trait IntoFuture {
        type Output;
        type IntoFuture: future::Future<Output = Self::Output>;
        fn into_future(self) -> Self::IntoFuture;
    }
}

mod io {
    trait Read {
        fn read(&mut self) -> io::Result<usize>;
        fn read_vectored(&mut self) -> io::Result<usize>;
        fn read_to_end(&mut self) -> io::Result<usize>;
        fn read_to_string(&mut self) -> io::Result<usize>;
        fn read_exact(&mut self) -> io::Result<()>;
        fn by_ref(&mut self) -> &mut Self;
        names! { self: bytes chain take }
    }
    trait Write {
        fn write(&mut self) -> io::Result<usize>;
        fn write_vectored(&mut self) -> io::Result<usize>;
        fn flush(&mut self) -> io::Result<()>;
        fn write_all(&mut self) -> io::Result<()>;
        fn write_fmt(&mut self) -> io::Result<()>;
        fn by_ref(&mut self) -> &mut Self;
    }
    trait Seek {
        fn seek(&mut self) -> io::Result<u64>;
        fn stream_position(&mut self) -> io::Result<u64>;
        fn rewind(&mut self) -> io::Result<()>;
        fn seek_relative(&mut self) -> io::Result<()>;
    }
    trait BufRead: io::Read {
        fn fill_buf(&mut self) -> io::Result<&[u8]>;
        fn consume(&mut self);
        fn read_until(&mut self) -> io::Result<usize>;
        fn skip_until(&mut self) -> io::Result<usize>;
        fn read_line(&mut self) -> io::Result<usize>;
        names! { self: split lines }
    }
    #[partial]
    struct Error(boxed::Box<dyn error::Error + marker::Send + marker::Sync>);
    #[derive(
        clone::Clone,
        marker::Copy,
        fmt::Debug,
        cmp::PartialEq,
        cmp::Eq,
        cmp::PartialOrd,
        cmp::Ord,
        hash::Hash,
    )]
    struct ErrorKind;
    type Result<T> = result::Result<T, io::Error>;
    #[partial]
    struct IoSlice(&'static [u8]);
    #[partial]
    struct IoSliceMut(&'static mut [u8]);
}

mod option {
    #[partial]
    struct IntoIter<T>(T);
    #[partial]
    struct Iter<'a, T>(&'a T);
    #[partial]
    struct IterMut<'a, T>(&'a mut T);
    #[derive(
        clone::Clone,
        marker::Copy,
        fmt::Debug,
        cmp::PartialEq,
        cmp::Eq,
        cmp::PartialOrd,
        cmp::Ord,
        hash::Hash,
    )]
    struct Option<T>(T);
}

mod result {
    #[partial]
    struct IntoIter<T>(T);
    #[partial]
    struct Iter<'a, T>(&'a T);
    #[partial]
    struct IterMut<'a, T>(&'a mut T);
    #[derive(
        clone::Clone,
        marker::Copy,
        fmt::Debug,
        cmp::PartialEq,
        cmp::Eq,
        cmp::PartialOrd,
        cmp::Ord,
        hash::Hash,
    )]
    struct Result<T, E>(T, E);
}

mod boxed {
    struct Box<T: ?Sized>(*mut T);
}

mod rc {
    struct Rc<T: ?Sized>(*mut T);
    #[partial]
    struct Weak<T: ?Sized>(*mut cell::Cell<usize>, *mut T);
}

mod sync {
    struct Arc<T: ?Sized>(*mut T);
    #[partial]
    struct Weak<T: ?Sized>(*mut T);
    #[partial]
    struct Mutex<T: ?Sized>(u8, cell::UnsafeCell<T>);
    #[partial]
    struct RwLock<T: ?Sized>(u8, cell::UnsafeCell<T>);
    #[partial]
    struct Condvar(u8);
    #[partial]
    struct Once(u8);
    #[partial]
    struct OnceLock<T>(cell::UnsafeCell<T>);
    mod atomic {
        #[partial]
        struct AtomicBool(u8);
        #[partial]
        struct AtomicU8(u8);
        #[partial]
        struct AtomicU16(u8);
        #[partial]
        struct AtomicU32(u8);
        #[partial]
        struct AtomicU64(u8);
        #[partial]
        struct AtomicUsize(u8);
        #[partial]
        struct AtomicI32(u8);
        #[partial]
        struct AtomicI64(u8);
        #[partial]
        struct AtomicIsize(u8);
        #[partial]
        struct AtomicPtr<T>(*mut T);
        #[derive(clone::Clone, marker::Copy, fmt::Debug, cmp::PartialEq, cmp::Eq, hash::Hash)]
        struct Ordering;
    }
}

mod cell {
    #[partial]
    struct UnsafeCell<T: ?Sized>(T);
    #[partial]
    struct Cell<T: ?Sized>(cell::UnsafeCell<T>);
    #[partial]
    struct RefCell<T: ?Sized>(cell::Cell<isize>, cell::UnsafeCell<T>);
    #[partial]
    struct OnceCell<T>(cell::UnsafeCell<T>);
}

mod mem {
    #[partial]
    struct ManuallyDrop<T: ?Sized>(T);
    #[partial]
    struct MaybeUninit<T>(T);
    #[partial]
    struct Discriminant<T>(isize);
}

mod ptr {
    struct NonNull<T: ?Sized>(*const T);
}

mod pin {
    struct Pin<P>(P);
}

mod vec {
    struct Vec<T>(T);
    #[partial]
    struct IntoIter<T>(T);
}

mod slice {
    trait SliceIndex<T: ?Sized> {
        type Output: ?Sized;
    }
    #[partial]
    struct Iter<'a, T>(&'a T);
    #[partial]
    struct IterMut<'a, T>(&'a mut T);
}

mod array {
    #[partial]
    struct IntoIter<T, const N: usize>(T);
}

mod collections {
    #[partial]
    struct VecDeque<T>(T);
    #[partial]
    struct BTreeMap<K, V>(K, V);
    #[partial]
    struct BTreeSet<T>(collections::BTreeMap<T, ()>);
    #[partial]
    struct BinaryHeap<T>(T);
    #[partial]
    struct HashMap<K, V, S = hash::RandomState>(K, V, S);
    #[partial]
    struct HashSet<T, S = hash::RandomState>(T, S);
}

mod time {
    #[derive(
        clone::Clone,
        marker::Copy,
        fmt::Debug,
        default::Default,
        cmp::PartialEq,
        cmp::Eq,
        cmp::PartialOrd,
        cmp::Ord,
        hash::Hash,
    )]
    struct Duration;
    #[derive(
        clone::Clone,
        marker::Copy,
        fmt::Debug,
        cmp::PartialEq,
        cmp::Eq,
        cmp::PartialOrd,
        cmp::Ord,
        hash::Hash,
    )]
    struct Instant;
    #[derive(
        clone::Clone,
        marker::Copy,
        fmt::Debug,
        cmp::PartialEq,
        cmp::Eq,
        cmp::PartialOrd,
        cmp::Ord,
        hash::Hash,
    )]
    struct SystemTime;
}

mod task {
    #[derive(
        clone::Clone,
        marker::Copy,
        fmt::Debug,
        cmp::PartialEq,
        cmp::Eq,
        cmp::PartialOrd,
        cmp::Ord,
        hash::Hash,
    )]
    struct Poll<T>(T);
    #[partial]
    struct Waker(u8);
    #[partial]
    struct Context(*const ());
}

mod path {
    #[partial]
    struct Path([u8]);
    #[partial]
    struct PathBuf(u8);
}

mod ffi {
    #[partial]
    struct OsStr([u8]);
    #[partial]
    struct OsString(u8);
    #[partial]
    struct CStr([u8]);
    #[partial]
    struct CString(u8);
}

mod process {
    #[partial]
    struct Command(boxed::Box<dyn ops::FnMut() + marker::Send + marker::Sync>);
    #[partial]
    struct Child(i32);
}

mod fs {
    #[partial]
    struct File(i32);
    #[partial]
    struct OpenOptions(u32);
    #[partial]
    struct DirBuilder(u32);
}

mod net {
    #[partial]
    struct TcpStream(i32);
    #[partial]
    struct TcpListener(i32);
    #[partial]
    struct UdpSocket(i32);
}

mod num {
    #[derive(clone::Clone, fmt::Debug, cmp::PartialEq, cmp::Eq)]
    struct ParseFloatError;
    #[derive(clone::Clone, fmt::Debug, cmp::PartialEq, cmp::Eq)]
    struct ParseIntError;
}

mod alloc {
    #[partial]
    struct Layout(usize);
}

// ---- Rules for forms of types ----

impl<T: ?Sized> clone::Clone for &T {}
impl<T: ?Sized> marker::Copy for &T {}
impl<T: ?Sized> clone::Clone for *const T {}
impl<T: ?Sized> marker::Copy for *const T {}
impl<T: ?Sized> clone::Clone for *mut T {}
impl<T: ?Sized> marker::Copy for *mut T {}
impl<T: clone::Clone, const N: usize> clone::Clone for [T; N] {}
impl<T: marker::Copy, const N: usize> marker::Copy for [T; N] {}
impl clone::Clone for ! {}
impl marker::Copy for ! {}

impl<T: ?Sized> !marker::Send for *const T {}
impl<T: ?Sized> !marker::Send for *mut T {}
impl<T: ?Sized> !marker::Sync for *const T {}
impl<T: ?Sized> !marker::Sync for *mut T {}
impl<T: marker::Sync + ?Sized> marker::Send for &T {}
impl<T: ?Sized> marker::Unpin for &T {}
impl<T: ?Sized> marker::Unpin for &mut T {}
impl<T: ?Sized> marker::Unpin for *const T {}
impl<T: ?Sized> marker::Unpin for *mut T {}
impl<T: ?Sized> !panic::UnwindSafe for &mut T {}
impl<T: panic::RefUnwindSafe + ?Sized> panic::UnwindSafe for &T {}
impl<T: panic::RefUnwindSafe + ?Sized> panic::UnwindSafe for *const T {}
impl<T: panic::RefUnwindSafe + ?Sized> panic::UnwindSafe for *mut T {}

impl<A, F: ops::Fn<A> + ?Sized> ops::Fn<A> for &F {}
impl<A, F: ops::Fn<A> + ?Sized> ops::FnMut<A> for &F {}
impl<A, F: ops::Fn<A> + ?Sized> ops::FnOnce<A> for &F {
    type Output = F::Output;
}
impl<A, F: ops::FnMut<A> + ?Sized> ops::FnMut<A> for &mut F {}
impl<A, F: ops::FnMut<A> + ?Sized> ops::FnOnce<A> for &mut F {
    type Output = F::Output;
}

// ---- Primitive types ----

ints! {
    impl fmt::Debug for N {}
    impl fmt::Display for N {}
    impl default::Default for N {}
    impl cmp::PartialEq for N {}
    impl cmp::Eq for N {}
    impl cmp::PartialOrd for N {}
    impl cmp::Ord for N {}
    impl hash::Hash for N {}
    impl fmt::LowerHex for N {}
    impl fmt::UpperHex for N {}
    impl fmt::Octal for N {}
    impl fmt::Binary for N {}
    impl fmt::LowerExp for N {}
    impl fmt::UpperExp for N {}
    impl str::FromStr for N {
        type Err = num::ParseIntError;
    }
    impl iter::Step for N {}
}
short_ints! {
    impl iter::ExactSizeIterator for ops::Range<N> {}
}
shorter_ints! {
    impl iter::ExactSizeIterator for ops::RangeInclusive<N> {}
}
shown_floats! {
    impl str::FromStr for N {
        type Err = num::ParseFloatError;
    }
    impl fmt::Display for N {}
    impl fmt::LowerExp for N {}
    impl fmt::UpperExp for N {}
}
floats! {
    impl fmt::Debug for N {}
    impl default::Default for N {}
    impl cmp::PartialEq for N {}
    impl cmp::PartialOrd for N {}
}
numbers! {
    impl ops::Add<N> for N {
        type Output = N;
    }
    impl ops::Add<&N> for N {
        type Output = N;
    }
    impl ops::Add<N> for &N {
        type Output = N;
    }
    impl ops::Add<&N> for &N {
        type Output = N;
    }
    impl ops::AddAssign<N> for N {}
    impl ops::AddAssign<&N> for N {}
    impl ops::Sub<N> for N {
        type Output = N;
    }
    impl ops::Sub<&N> for N {
        type Output = N;
    }
    impl ops::Sub<N> for &N {
        type Output = N;
    }
    impl ops::Sub<&N> for &N {
        type Output = N;
    }
    impl ops::SubAssign<N> for N {}
    impl ops::SubAssign<&N> for N {}
    impl ops::Mul<N> for N {
        type Output = N;
    }
    impl ops::Mul<&N> for N {
        type Output = N;
    }
    impl ops::Mul<N> for &N {
        type Output = N;
    }
    impl ops::Mul<&N> for &N {
        type Output = N;
    }
    impl ops::MulAssign<N> for N {}
    impl ops::MulAssign<&N> for N {}
    impl ops::Div<N> for N {
        type Output = N;
    }
    impl ops::Div<&N> for N {
        type Output = N;
    }
    impl ops::Div<N> for &N {
        type Output = N;
    }
    impl ops::Div<&N> for &N {
        type Output = N;
    }
    impl ops::DivAssign<N> for N {}
    impl ops::DivAssign<&N> for N {}
    impl ops::Rem<N> for N {
        type Output = N;
    }
    impl ops::Rem<&N> for N {
        type Output = N;
    }
    impl ops::Rem<N> for &N {
        type Output = N;
    }
    impl ops::Rem<&N> for &N {
        type Output = N;
    }
    impl ops::RemAssign<N> for N {}
    impl ops::RemAssign<&N> for N {}
    impl iter::Sum<N> for N {}
    impl iter::Sum<&N> for N {}
    impl iter::Product<N> for N {}
    impl iter::Product<&N> for N {}
}
bits! {
    impl ops::BitAnd<N> for N {
        type Output = N;
    }
    impl ops::BitAnd<&N> for N {
        type Output = N;
    }
    impl ops::BitAnd<N> for &N {
        type Output = N;
    }
    impl ops::BitAnd<&N> for &N {
        type Output = N;
    }
    impl ops::BitAndAssign<N> for N {}
    impl ops::BitAndAssign<&N> for N {}
    impl ops::BitOr<N> for N {
        type Output = N;
    }
    impl ops::BitOr<&N> for N {
        type Output = N;
    }
    impl ops::BitOr<N> for &N {
        type Output = N;
    }
    impl ops::BitOr<&N> for &N {
        type Output = N;
    }
    impl ops::BitOrAssign<N> for N {}
    impl ops::BitOrAssign<&N> for N {}
    impl ops::BitXor<N> for N {
        type Output = N;
    }
    impl ops::BitXor<&N> for N {
        type Output = N;
    }
    impl ops::BitXor<N> for &N {
        type Output = N;
    }
    impl ops::BitXor<&N> for &N {
        type Output = N;
    }
    impl ops::BitXorAssign<N> for N {}
    impl ops::BitXorAssign<&N> for N {}
    impl ops::Not for N {
        type Output = N;
    }
    impl ops::Not for &N {
        type Output = N;
    }
}
signed! {
    impl ops::Neg for N {
        type Output = N;
    }
    impl ops::Neg for &N {
        type Output = N;
    }
}
impl<T: ?Sized> convert::AsRef<T> for ! {}
impl<T: ?Sized> convert::AsMut<T> for ! {}
impl ops::Not for ! {
    type Output = !;
}
impl<T, U: iter::Sum<T>> iter::Sum<option::Option<T>> for option::Option<U> {}
impl<T, U: iter::Product<T>> iter::Product<option::Option<T>> for option::Option<U> {}
impl<T, U: iter::Sum<T>, E> iter::Sum<result::Result<T, E>> for result::Result<U, E> {}
impl<T, U: iter::Product<T>, E> iter::Product<result::Result<T, E>> for result::Result<U, E> {}
impl str::FromStr for bool {
    type Err = str::ParseBoolError;
}
impl str::FromStr for char {
    type Err = char::ParseCharError;
}
words! {
    impl fmt::Debug for N {}
    impl fmt::Display for N {}
    impl default::Default for N {}
    impl cmp::PartialEq for N {}
    impl cmp::Eq for N {}
    impl cmp::PartialOrd for N {}
    impl cmp::Ord for N {}
    impl hash::Hash for N {}
}
impl iter::Step for char {}
impl<A: iter::Step> iter::Iterator for ops::Range<A> {
    type Item = A;
}
impl<A: iter::Step> iter::DoubleEndedIterator for ops::Range<A> {}
impl<A: iter::Step> iter::FusedIterator for ops::Range<A> {}
impl<A: iter::Step> iter::Iterator for ops::RangeInclusive<A> {
    type Item = A;
}
impl<A: iter::Step> iter::DoubleEndedIterator for ops::RangeInclusive<A> {}
impl<A: iter::Step> iter::FusedIterator for ops::RangeInclusive<A> {}
impl<A: iter::Step> iter::Iterator for ops::RangeFrom<A> {
    type Item = A;
}
impl<A: iter::Step> iter::FusedIterator for ops::RangeFrom<A> {}

impl fmt::Debug for str {}
impl fmt::Display for str {}
impl cmp::PartialEq for str {}
impl cmp::Eq for str {}
impl cmp::PartialOrd for str {}
impl cmp::Ord for str {}
impl hash::Hash for str {}
impl default::Default for &str {}
impl default::Default for &mut str {}
impl borrow::ToOwned for str {
    type Owned = string::String;
}
impl convert::AsRef<str> for str {}
impl convert::AsRef<[u8]> for str {}
impl convert::AsRef<path::Path> for str {}
impl convert::AsRef<ffi::OsStr> for str {}

impl fmt::Debug for ! {}
impl fmt::Display for ! {}
impl cmp::PartialEq for ! {}
impl cmp::Eq for ! {}
impl cmp::PartialOrd for ! {}
impl cmp::Ord for ! {}
impl hash::Hash for ! {}
impl error::Error for ! {}

impl<T: fmt::Debug> fmt::Debug for [T] {}
impl<T: hash::Hash> hash::Hash for [T] {}
impl<T: cmp::PartialEq<U>, U> cmp::PartialEq<[U]> for [T] {}
impl<T: cmp::Eq> cmp::Eq for [T] {}
impl<T: cmp::PartialOrd> cmp::PartialOrd for [T] {}
impl<T: cmp::Ord> cmp::Ord for [T] {}
impl<T> default::Default for &[T] {}
impl<T> default::Default for &mut [T] {}
impl<T: clone::Clone> borrow::ToOwned for [T] {
    type Owned = vec::Vec<T>;
}
impl<T> convert::AsRef<[T]> for [T] {}
impl<T> convert::AsMut<[T]> for [T] {}
impl<'a, T> iter::IntoIterator for &'a [T] {
    type Item = &'a T;
    type IntoIter = slice::Iter<'a, T>;
}
impl<'a, T> iter::IntoIterator for &'a mut [T] {
    type Item = &'a mut T;
    type IntoIter = slice::IterMut<'a, T>;
}

impl<T: fmt::Debug, const N: usize> fmt::Debug for [T; N] {}
impl<T: hash::Hash, const N: usize> hash::Hash for [T; N] {}
impl<T: cmp::PartialEq<U>, U, const N: usize> cmp::PartialEq<[U; N]> for [T; N] {}
impl<T: cmp::Eq, const N: usize> cmp::Eq for [T; N] {}
impl<T: cmp::PartialOrd, const N: usize> cmp::PartialOrd for [T; N] {}
impl<T: cmp::Ord, const N: usize> cmp::Ord for [T; N] {}
impl<T, const N: usize> convert::AsRef<[T]> for [T; N] {}
impl<T, const N: usize> convert::AsMut<[T]> for [T; N] {}
impl<T, const N: usize> borrow::Borrow<[T]> for [T; N] {}
array_lengths! {
    impl<T: default::Default> default::Default for [T; N] {}
}
impl<T> default::Default for [T; 0] {}

impl<T: fmt::Debug + ?Sized> fmt::Debug for &T {}
impl<T: fmt::Debug + ?Sized> fmt::Debug for &mut T {}
impl<T: fmt::Display + ?Sized> fmt::Display for &T {}
impl<T: fmt::Display + ?Sized> fmt::Display for &mut T {}
impl<T: ?Sized> fmt::Pointer for &T {}
impl<T: ?Sized> fmt::Pointer for &mut T {}
impl<T: hash::Hash + ?Sized> hash::Hash for &T {}
impl<T: hash::Hash + ?Sized> hash::Hash for &mut T {}
impl<A: cmp::PartialEq<B> + ?Sized, B: ?Sized> cmp::PartialEq<&B> for &A {}
impl<A: cmp::PartialEq<B> + ?Sized, B: ?Sized> cmp::PartialEq<&mut B> for &mut A {}
impl<A: cmp::PartialEq<B> + ?Sized, B: ?Sized> cmp::PartialEq<&mut B> for &A {}
impl<A: cmp::PartialEq<B> + ?Sized, B: ?Sized> cmp::PartialEq<&B> for &mut A {}
impl<A: cmp::Eq + ?Sized> cmp::Eq for &A {}
impl<A: cmp::Eq + ?Sized> cmp::Eq for &mut A {}
impl<A: cmp::PartialOrd<B> + ?Sized, B: ?Sized> cmp::PartialOrd<&B> for &A {}
impl<A: cmp::PartialOrd<B> + ?Sized, B: ?Sized> cmp::PartialOrd<&mut B> for &mut A {}
impl<A: cmp::Ord + ?Sized> cmp::Ord for &A {}
impl<A: cmp::Ord + ?Sized> cmp::Ord for &mut A {}
impl<T: ?Sized> ops::Deref for &T {
    type Target = T;
}
impl<T: ?Sized> ops::Deref for &mut T {
    type Target = T;
}
impl<T: ?Sized> ops::DerefMut for &mut T {}
impl<T: error::Error + ?Sized> error::Error for &T {}
impl<H: hash::Hasher + ?Sized> hash::Hasher for &mut H {}
impl<W: fmt::Write + ?Sized> fmt::Write for &mut W {}
impl<R: io::Read + ?Sized> io::Read for &mut R {}
impl<W: io::Write + ?Sized> io::Write for &mut W {}
impl<S: io::Seek + ?Sized> io::Seek for &mut S {}
impl<B: io::BufRead + ?Sized> io::BufRead for &mut B {}
impl io::Read for &[u8] {}
impl io::BufRead for &[u8] {}
impl io::Write for &mut [u8] {}
impl<T: ?Sized + convert::AsRef<U>, U: ?Sized> convert::AsRef<U> for &T {}
impl<T: ?Sized + convert::AsRef<U>, U: ?Sized> convert::AsRef<U> for &mut T {}
impl<T: ?Sized + convert::AsMut<U>, U: ?Sized> convert::AsMut<U> for &mut T {}
impl<F: future::Future + marker::Unpin + ?Sized> future::Future for &mut F {
    type Output = F::Output;
}
impl<I: iter::Iterator + ?Sized> iter::Iterator for &mut I {
    type Item = I::Item;
}
impl<I: iter::DoubleEndedIterator + ?Sized> iter::DoubleEndedIterator for &mut I {}
impl<I: iter::ExactSizeIterator + ?Sized> iter::ExactSizeIterator for &mut I {}
impl<I: iter::FusedIterator + ?Sized> iter::FusedIterator for &mut I {}

impl<T> default::Default for *const T {}
impl<T> default::Default for *mut T {}
impl<T: ?Sized> fmt::Debug for *const T {}
impl<T: ?Sized> fmt::Debug for *mut T {}
impl<T: ?Sized> fmt::Pointer for *const T {}
impl<T: ?Sized> fmt::Pointer for *mut T {}
impl<T: ?Sized> cmp::PartialEq for *const T {}
impl<T: ?Sized> cmp::PartialEq for *mut T {}
impl<T: ?Sized> cmp::Eq for *const T {}
impl<T: ?Sized> cmp::Eq for *mut T {}
impl<T: ?Sized> cmp::PartialOrd for *const T {}
impl<T: ?Sized> cmp::PartialOrd for *mut T {}
impl<T: ?Sized> cmp::Ord for *const T {}
impl<T: ?Sized> cmp::Ord for *mut T {}
impl<T: ?Sized> hash::Hash for *const T {}
impl<T: ?Sized> hash::Hash for *mut T {}

// ---- Blanket impls ----

impl<T: ?Sized> any::Any for T {}
impl fmt::Debug for dyn any::Any {}
impl fmt::Debug for dyn any::Any + marker::Send {}
impl fmt::Debug for dyn any::Any + marker::Send + marker::Sync {}
impl<T> convert::From<T> for T {}
impl<T, U: convert::From<T>> convert::Into<U> for T {}
impl<T, U: convert::Into<T>> convert::TryFrom<U> for T {
    type Error = convert::Infallible;
}
impl<T, U: convert::TryFrom<T>> convert::TryInto<U> for T {
    type Error = U::Error;
}
impl<T: ?Sized> borrow::Borrow<T> for T {}
impl<T: ?Sized> borrow::BorrowMut<T> for T {}
impl<T: ?Sized> borrow::Borrow<T> for &T {}
impl<T: ?Sized> borrow::Borrow<T> for &mut T {}
impl<T: ?Sized> borrow::BorrowMut<T> for &mut T {}
impl<T: clone::Clone> borrow::ToOwned for T {
    type Owned = T;
}
impl<T: fmt::Display + ?Sized> string::ToString for T {}
impl<I: iter::Iterator> iter::IntoIterator for I {
    type Item = I::Item;
    type IntoIter = I;
}
impl<F: future::Future> future::IntoFuture for F {
    type Output = F::Output;
    type IntoFuture = F;
}

// ---- Types ----

impl<T: ?Sized> clone::Clone for marker::PhantomData<T> {}
impl<T: ?Sized> marker::Copy for marker::PhantomData<T> {}
impl<T: ?Sized> default::Default for marker::PhantomData<T> {}
impl<T: ?Sized> fmt::Debug for marker::PhantomData<T> {}
impl<T: ?Sized> cmp::PartialEq for marker::PhantomData<T> {}
impl<T: ?Sized> cmp::Eq for marker::PhantomData<T> {}
impl<T: ?Sized> cmp::PartialOrd for marker::PhantomData<T> {}
impl<T: ?Sized> cmp::Ord for marker::PhantomData<T> {}
impl<T: ?Sized> hash::Hash for marker::PhantomData<T> {}
impl !marker::Unpin for marker::PhantomPinned {}

impl fmt::Display for fmt::Error {}
impl error::Error for fmt::Error {}
impl fmt::Display for str::Utf8Error {}
impl error::Error for str::Utf8Error {}
impl fmt::Display for num::ParseIntError {}
impl error::Error for num::ParseIntError {}
impl fmt::Display for io::ErrorKind {}
impl fmt::Debug for io::Error {}
impl fmt::Display for io::Error {}
impl error::Error for io::Error {}
impl convert::From<io::ErrorKind> for io::Error {}

impl<T: cmp::PartialOrd> cmp::PartialOrd for cmp::Reverse<T> {}
impl<T: cmp::Ord> cmp::Ord for cmp::Reverse<T> {}

impl<T> default::Default for option::Option<T> {}
impl<T> convert::From<T> for option::Option<T> {}

impl clone::Clone for string::String {}
impl fmt::Debug for string::String {}
impl fmt::Display for string::String {}
impl default::Default for string::String {}
impl cmp::PartialEq for string::String {}
impl cmp::PartialEq<str> for string::String {}
impl cmp::PartialEq<&str> for string::String {}
impl cmp::Eq for string::String {}
impl cmp::PartialOrd for string::String {}
impl cmp::Ord for string::String {}
impl hash::Hash for string::String {}
impl fmt::Write for string::String {}
impl ops::Deref for string::String {
    type Target = str;
}
impl ops::DerefMut for string::String {}
impl str::FromStr for string::String {
    type Err = convert::Infallible;
}
impl convert::From<&str> for string::String {}
impl convert::From<char> for string::String {}
impl convert::From<boxed::Box<str>> for string::String {}
impl convert::From<string::String> for vec::Vec<u8> {}
impl convert::AsRef<str> for string::String {}
impl convert::AsRef<[u8]> for string::String {}
impl convert::AsRef<path::Path> for string::String {}
impl convert::AsRef<ffi::OsStr> for string::String {}
impl borrow::Borrow<str> for string::String {}
impl iter::Extend<char> for string::String {}
impl iter::Extend<string::String> for string::String {}
impl<'a> iter::Extend<&'a str> for string::String {}
impl iter::FromIterator<char> for string::String {}
impl iter::FromIterator<string::String> for string::String {}
impl<'a> iter::FromIterator<&'a str> for string::String {}

impl<T: clone::Clone> clone::Clone for vec::Vec<T> {}
impl<T: fmt::Debug> fmt::Debug for vec::Vec<T> {}
impl<T> default::Default for vec::Vec<T> {}
impl<T: cmp::PartialEq<U>, U> cmp::PartialEq<vec::Vec<U>> for vec::Vec<T> {}
impl<T: cmp::Eq> cmp::Eq for vec::Vec<T> {}
impl<T: cmp::PartialOrd> cmp::PartialOrd for vec::Vec<T> {}
impl<T: cmp::Ord> cmp::Ord for vec::Vec<T> {}
impl<T: hash::Hash> hash::Hash for vec::Vec<T> {}
impl<T> ops::Drop for vec::Vec<T> {}
impl io::Write for vec::Vec<u8> {}
impl<T> ops::Deref for vec::Vec<T> {
    type Target = [T];
}
impl<T> ops::DerefMut for vec::Vec<T> {}
impl<T> convert::AsRef<[T]> for vec::Vec<T> {}
impl<T> convert::AsRef<vec::Vec<T>> for vec::Vec<T> {}
impl<T> convert::AsMut<[T]> for vec::Vec<T> {}
impl<T> borrow::Borrow<[T]> for vec::Vec<T> {}
impl<T: clone::Clone> convert::From<&[T]> for vec::Vec<T> {}
impl<T, const N: usize> convert::From<[T; N]> for vec::Vec<T> {}
impl convert::From<&str> for vec::Vec<u8> {}
impl<T> iter::Extend<T> for vec::Vec<T> {}
impl<'a, T: marker::Copy> iter::Extend<&'a T> for vec::Vec<T> {}
impl<T> iter::FromIterator<T> for vec::Vec<T> {}
impl<T> iter::IntoIterator for vec::Vec<T> {
    type Item = T;
    type IntoIter = vec::IntoIter<T>;
}
impl<'a, T> iter::IntoIterator for &'a vec::Vec<T> {
    type Item = &'a T;
    type IntoIter = slice::Iter<'a, T>;
}
impl<'a, T> iter::IntoIterator for &'a mut vec::Vec<T> {
    type Item = &'a mut T;
    type IntoIter = slice::IterMut<'a, T>;
}
impl<T> iter::Iterator for vec::IntoIter<T> {
    type Item = T;
}
impl<'a, T> iter::Iterator for slice::Iter<'a, T> {
    type Item = &'a T;
}
impl<'a, T> iter::Iterator for slice::IterMut<'a, T> {
    type Item = &'a mut T;
}
impl<T> clone::Clone for slice::Iter<'_, T> {}

impl<T: ?Sized> marker::Unpin for boxed::Box<T> {}
impl<T: marker::Send + ?Sized> marker::Send for boxed::Box<T> {}
impl<T: marker::Sync + ?Sized> marker::Sync for boxed::Box<T> {}
impl<T: panic::UnwindSafe + ?Sized> panic::UnwindSafe for boxed::Box<T> {}
impl<T: clone::Clone> clone::Clone for boxed::Box<T> {}
impl<T: clone::Clone> clone::Clone for boxed::Box<[T]> {}
impl clone::Clone for boxed::Box<str> {}
impl clone::Clone for boxed::Box<path::Path> {}
impl clone::Clone for boxed::Box<ffi::OsStr> {}
impl clone::Clone for boxed::Box<ffi::CStr> {}
impl<T: default::Default> default::Default for boxed::Box<T> {}
impl<T> default::Default for boxed::Box<[T]> {}
impl default::Default for boxed::Box<str> {}
impl default::Default for boxed::Box<ffi::OsStr> {}
impl default::Default for boxed::Box<ffi::CStr> {}
impl<T: fmt::Debug + ?Sized> fmt::Debug for boxed::Box<T> {}
impl<T: fmt::Display + ?Sized> fmt::Display for boxed::Box<T> {}
impl<T: ?Sized> fmt::Pointer for boxed::Box<T> {}
impl<T: cmp::PartialEq + ?Sized> cmp::PartialEq for boxed::Box<T> {}
impl<T: cmp::Eq + ?Sized> cmp::Eq for boxed::Box<T> {}
impl<T: cmp::PartialOrd + ?Sized> cmp::PartialOrd for boxed::Box<T> {}
impl<T: cmp::Ord + ?Sized> cmp::Ord for boxed::Box<T> {}
impl<T: hash::Hash + ?Sized> hash::Hash for boxed::Box<T> {}
impl<T: hash::Hasher + ?Sized> hash::Hasher for boxed::Box<T> {}
impl<T: ?Sized> ops::Drop for boxed::Box<T> {}
impl<T: ?Sized> ops::Deref for boxed::Box<T> {
    type Target = T;
}
impl<T: ?Sized> ops::DerefMut for boxed::Box<T> {}
impl<T: ?Sized> convert::AsRef<T> for boxed::Box<T> {}
impl<T: ?Sized> convert::AsMut<T> for boxed::Box<T> {}
impl<T: ?Sized> borrow::Borrow<T> for boxed::Box<T> {}
impl<T> convert::From<T> for boxed::Box<T> {}
impl<T: error::Error> error::Error for boxed::Box<T> {}
impl<E: error::Error> convert::From<E> for boxed::Box<dyn error::Error> {}
impl<E: error::Error + marker::Send + marker::Sync> convert::From<E>
    for boxed::Box<dyn error::Error + marker::Send + marker::Sync>
{
}
impl<A, F: ops::Fn<A> + ?Sized> ops::Fn<A> for boxed::Box<F> {}
impl<A, F: ops::FnMut<A> + ?Sized> ops::FnMut<A> for boxed::Box<F> {}
impl<A, F: ops::FnOnce<A> + ?Sized> ops::FnOnce<A> for boxed::Box<F> {
    type Output = F::Output;
}
impl<I: iter::Iterator + ?Sized> iter::Iterator for boxed::Box<I> {
    type Item = I::Item;
}
impl<I: iter::DoubleEndedIterator + ?Sized> iter::DoubleEndedIterator for boxed::Box<I> {}
impl<I: iter::ExactSizeIterator + ?Sized> iter::ExactSizeIterator for boxed::Box<I> {}
impl<I: iter::FusedIterator + ?Sized> iter::FusedIterator for boxed::Box<I> {}
impl<F: future::Future + marker::Unpin + ?Sized> future::Future for boxed::Box<F> {
    type Output = F::Output;
}
impl<R: io::Read + ?Sized> io::Read for boxed::Box<R> {}
impl<W: io::Write + ?Sized> io::Write for boxed::Box<W> {}
impl<S: io::Seek + ?Sized> io::Seek for boxed::Box<S> {}
impl<B: io::BufRead + ?Sized> io::BufRead for boxed::Box<B> {}

shared! {
    impl<T: ?Sized> marker::Unpin for N<T> {}
    impl<T: ?Sized> clone::Clone for N<T> {}
    impl<T: default::Default> default::Default for N<T> {}
    impl default::Default for N<str> {}
    impl<T> default::Default for N<[T]> {}
    impl default::Default for N<ffi::CStr> {}
    impl<T: fmt::Debug + ?Sized> fmt::Debug for N<T> {}
    impl<T: fmt::Display + ?Sized> fmt::Display for N<T> {}
    impl<T: ?Sized> fmt::Pointer for N<T> {}
    impl<T: cmp::PartialEq + ?Sized> cmp::PartialEq for N<T> {}
    impl<T: cmp::Eq + ?Sized> cmp::Eq for N<T> {}
    impl<T: cmp::PartialOrd + ?Sized> cmp::PartialOrd for N<T> {}
    impl<T: cmp::Ord + ?Sized> cmp::Ord for N<T> {}
    impl<T: hash::Hash + ?Sized> hash::Hash for N<T> {}
    impl<T: ?Sized> ops::Drop for N<T> {}
    impl<T: ?Sized> ops::Deref for N<T> {
        type Target = T;
    }
    impl<T: ?Sized> convert::AsRef<T> for N<T> {}
    impl<T: ?Sized> borrow::Borrow<T> for N<T> {}
    impl<T> convert::From<T> for N<T> {}
    impl<T: panic::RefUnwindSafe + ?Sized> panic::UnwindSafe for N<T> {}
}
impl<T: ?Sized> !marker::Send for rc::Rc<T> {}
impl<T: ?Sized> !marker::Sync for rc::Rc<T> {}
impl<T: panic::RefUnwindSafe + ?Sized> panic::RefUnwindSafe for rc::Rc<T> {}
impl<T: marker::Send + marker::Sync + ?Sized> marker::Send for sync::Arc<T> {}
impl<T: marker::Send + marker::Sync + ?Sized> marker::Sync for sync::Arc<T> {}
impl<T: error::Error + ?Sized> error::Error for sync::Arc<T> {}
impl<T: ?Sized> !marker::Send for rc::Weak<T> {}
impl<T: ?Sized> !marker::Sync for rc::Weak<T> {}
impl<T: marker::Send + marker::Sync + ?Sized> marker::Send for sync::Weak<T> {}
impl<T: marker::Send + marker::Sync + ?Sized> marker::Sync for sync::Weak<T> {}

impl<K: panic::RefUnwindSafe, V: panic::RefUnwindSafe> panic::UnwindSafe
    for collections::BTreeMap<K, V>
{
}
impl<R, F: ops::FnOnce<(), Output = R>> ops::FnOnce<()> for panic::AssertUnwindSafe<F> {
    type Output = R;
}
impl<T> panic::UnwindSafe for panic::AssertUnwindSafe<T> {}
impl<T> panic::RefUnwindSafe for panic::AssertUnwindSafe<T> {}
impl<T: ?Sized> !marker::Sync for cell::UnsafeCell<T> {}
impl<T: ?Sized> !panic::RefUnwindSafe for cell::UnsafeCell<T> {}
impl<T: marker::Send + ?Sized> marker::Send for sync::Mutex<T> {}
impl<T: marker::Send + ?Sized> marker::Sync for sync::Mutex<T> {}
impl<T: ?Sized> panic::UnwindSafe for sync::Mutex<T> {}
impl<T: ?Sized> panic::RefUnwindSafe for sync::Mutex<T> {}
impl<T: marker::Send + ?Sized> marker::Send for sync::RwLock<T> {}
impl<T: marker::Send + marker::Sync + ?Sized> marker::Sync for sync::RwLock<T> {}
impl<T: ?Sized> panic::UnwindSafe for sync::RwLock<T> {}
impl<T: ?Sized> panic::RefUnwindSafe for sync::RwLock<T> {}
impl<T: marker::Send> marker::Send for sync::OnceLock<T> {}
impl<T: marker::Send + marker::Sync> marker::Sync for sync::OnceLock<T> {}
impl<T: panic::UnwindSafe> panic::UnwindSafe for sync::OnceLock<T> {}
impl<T: panic::RefUnwindSafe + panic::UnwindSafe> panic::RefUnwindSafe for sync::OnceLock<T> {}
impl<T> marker::Send for sync::atomic::AtomicPtr<T> {}
impl<T> marker::Sync for sync::atomic::AtomicPtr<T> {}
impl<T> panic::RefUnwindSafe for sync::atomic::AtomicPtr<T> {}
impl<T: marker::Copy> clone::Clone for mem::MaybeUninit<T> {}
impl<T: marker::Copy> marker::Copy for mem::MaybeUninit<T> {}
impl<T: clone::Clone + ?Sized> clone::Clone for mem::ManuallyDrop<T> {}
impl<T: marker::Copy + ?Sized> marker::Copy for mem::ManuallyDrop<T> {}

impl<T: ?Sized> !marker::Send for ptr::NonNull<T> {}
impl<T: ?Sized> !marker::Sync for ptr::NonNull<T> {}
impl<T: ?Sized> marker::Unpin for ptr::NonNull<T> {}
impl<T: panic::RefUnwindSafe + ?Sized> panic::UnwindSafe for ptr::NonNull<T> {}
impl<T: ?Sized> clone::Clone for ptr::NonNull<T> {}
impl<T: ?Sized> marker::Copy for ptr::NonNull<T> {}
impl<T: ?Sized> fmt::Debug for ptr::NonNull<T> {}
impl<T: ?Sized> fmt::Pointer for ptr::NonNull<T> {}
impl<T: ?Sized> cmp::PartialEq for ptr::NonNull<T> {}
impl<T: ?Sized> cmp::Eq for ptr::NonNull<T> {}
impl<T: ?Sized> cmp::PartialOrd for ptr::NonNull<T> {}
impl<T: ?Sized> cmp::Ord for ptr::NonNull<T> {}
impl<T: ?Sized> hash::Hash for ptr::NonNull<T> {}

impl<P: clone::Clone> clone::Clone for pin::Pin<P> {}
impl<P: marker::Copy> marker::Copy for pin::Pin<P> {}
impl<P: fmt::Debug> fmt::Debug for pin::Pin<P> {}
impl<P: fmt::Display> fmt::Display for pin::Pin<P> {}
impl<P: fmt::Pointer> fmt::Pointer for pin::Pin<P> {}
impl ops::Deref for ffi::CString {
    type Target = ffi::CStr;
}
impl ops::Deref for ffi::OsString {
    type Target = ffi::OsStr;
}
impl ops::DerefMut for ffi::OsString {}
impl ops::Deref for path::PathBuf {
    type Target = path::Path;
}
impl ops::DerefMut for path::PathBuf {}
impl ops::Deref for io::IoSlice {
    type Target = [u8];
}
impl ops::Deref for io::IoSliceMut {
    type Target = [u8];
}
impl ops::DerefMut for io::IoSliceMut {}
impl<T: ?Sized> ops::Deref for mem::ManuallyDrop<T> {
    type Target = T;
}
impl<T: ?Sized> ops::DerefMut for mem::ManuallyDrop<T> {}
impl<T> ops::Deref for panic::AssertUnwindSafe<T> {
    type Target = T;
}
impl<T> ops::DerefMut for panic::AssertUnwindSafe<T> {}
impl<P: ops::Deref> ops::Deref for pin::Pin<P> {
    type Target = P::Target;
}
impl<P: ops::DerefMut> ops::DerefMut for pin::Pin<P> where P::Target: marker::Unpin {}
impl<P: ops::DerefMut> future::Future for pin::Pin<P>
where
    P::Target: future::Future,
{
    type Output = <P::Target as future::Future>::Output;
}
impl<P: ops::Deref> cmp::Eq for pin::Pin<P> where P::Target: cmp::Eq {}
impl<P: ops::Deref> cmp::Ord for pin::Pin<P> where P::Target: cmp::Ord {}
impl<P: ops::Deref> hash::Hash for pin::Pin<P> where P::Target: hash::Hash {}
impl<T: default::Default> default::Default for pin::Pin<boxed::Box<T>> {}
impl<T: default::Default> default::Default for pin::Pin<rc::Rc<T>> {}
impl<T: default::Default> default::Default for pin::Pin<sync::Arc<T>> {}
impl fmt::Display for num::ParseFloatError {}
impl error::Error for num::ParseFloatError {}
impl fmt::Display for str::ParseBoolError {}
impl error::Error for str::ParseBoolError {}
impl fmt::Display for char::ParseCharError {}
impl error::Error for char::ParseCharError {}

// ---- Operators and views of types ----

impl<T: fmt::LowerHex + ?Sized> fmt::LowerHex for &T {}
impl<T: fmt::LowerHex + ?Sized> fmt::LowerHex for &mut T {}
impl<T: fmt::UpperHex + ?Sized> fmt::UpperHex for &T {}
impl<T: fmt::UpperHex + ?Sized> fmt::UpperHex for &mut T {}
impl<T: fmt::Octal + ?Sized> fmt::Octal for &T {}
impl<T: fmt::Octal + ?Sized> fmt::Octal for &mut T {}
impl<T: fmt::Binary + ?Sized> fmt::Binary for &T {}
impl<T: fmt::Binary + ?Sized> fmt::Binary for &mut T {}
impl<T: fmt::LowerExp + ?Sized> fmt::LowerExp for &T {}
impl<T: fmt::LowerExp + ?Sized> fmt::LowerExp for &mut T {}
impl<T: fmt::UpperExp + ?Sized> fmt::UpperExp for &T {}
impl<T: fmt::UpperExp + ?Sized> fmt::UpperExp for &mut T {}
impl ops::Add<&str> for string::String {
    type Output = string::String;
}
impl ops::AddAssign<&str> for string::String {}
impl ops::Add for time::Duration {
    type Output = time::Duration;
}
impl ops::AddAssign for time::Duration {}
impl ops::Add<time::Duration> for time::Instant {
    type Output = time::Instant;
}
impl ops::AddAssign<time::Duration> for time::Instant {}
impl ops::Add<time::Duration> for time::SystemTime {
    type Output = time::SystemTime;
}
impl ops::AddAssign<time::Duration> for time::SystemTime {}
impl ops::Sub for time::Duration {
    type Output = time::Duration;
}
impl ops::SubAssign for time::Duration {}
impl ops::Sub<time::Duration> for time::Instant {
    type Output = time::Instant;
}
impl ops::SubAssign<time::Duration> for time::Instant {}
impl ops::Sub<time::Duration> for time::SystemTime {
    type Output = time::SystemTime;
}
impl ops::SubAssign<time::Duration> for time::SystemTime {}
impl ops::Mul<u32> for time::Duration {
    type Output = time::Duration;
}
impl ops::MulAssign<u32> for time::Duration {}
impl ops::Div<u32> for time::Duration {
    type Output = time::Duration;
}
impl ops::DivAssign<u32> for time::Duration {}
impl ops::Mul<time::Duration> for u32 {
    type Output = time::Duration;
}
impl ops::Sub for time::Instant {
    type Output = time::Duration;
}
impl iter::Sum for time::Duration {}
impl iter::Sum<&time::Duration> for time::Duration {}

impl<T> slice::SliceIndex<[T]> for usize {
    type Output = T;
}
ranges! {
    impl<T> slice::SliceIndex<[T]> for N<usize> {
        type Output = [T];
    }
    impl slice::SliceIndex<str> for N<usize> {
        type Output = str;
    }
    impl<T> ops::RangeBounds<T> for N<T> {}
    impl<T> ops::RangeBounds<T> for N<&T> {}
}
impl<T> slice::SliceIndex<[T]> for ops::RangeFull {
    type Output = [T];
}
impl slice::SliceIndex<str> for ops::RangeFull {
    type Output = str;
}
impl<T> slice::SliceIndex<[T]> for (ops::Bound<usize>, ops::Bound<usize>) {
    type Output = [T];
}
impl slice::SliceIndex<str> for (ops::Bound<usize>, ops::Bound<usize>) {
    type Output = str;
}
impl<T: ?Sized> ops::RangeBounds<T> for ops::RangeFull {}
impl<T> ops::RangeBounds<T> for (ops::Bound<T>, ops::Bound<T>) {}
impl<T: ?Sized> ops::RangeBounds<T> for (ops::Bound<&T>, ops::Bound<&T>) {}
impl<T, I: slice::SliceIndex<[T]>> ops::Index<I> for [T] {
    type Output = I::Output;
}
impl<T, I: slice::SliceIndex<[T]>> ops::IndexMut<I> for [T] {}
impl<T, I, const N: usize> ops::Index<I> for [T; N]
where
    [T]: ops::Index<I>,
{
    type Output = <[T] as ops::Index<I>>::Output;
}
impl<T, I, const N: usize> ops::IndexMut<I> for [T; N] where [T]: ops::IndexMut<I> {}
impl<T, I: slice::SliceIndex<[T]>> ops::Index<I> for vec::Vec<T> {
    type Output = I::Output;
}
impl<T, I: slice::SliceIndex<[T]>> ops::IndexMut<I> for vec::Vec<T> {}
impl<I: slice::SliceIndex<str>> ops::Index<I> for str {
    type Output = I::Output;
}
impl<I: slice::SliceIndex<str>> ops::IndexMut<I> for str {}
impl<I: slice::SliceIndex<str>> ops::Index<I> for string::String {
    type Output = I::Output;
}
impl<I: slice::SliceIndex<str>> ops::IndexMut<I> for string::String {}

impl convert::AsMut<str> for str {}
impl convert::AsMut<str> for string::String {}
impl<T> convert::AsMut<vec::Vec<T>> for vec::Vec<T> {}
impl<T> borrow::BorrowMut<[T]> for vec::Vec<T> {}
impl<T, const N: usize> borrow::BorrowMut<[T]> for [T; N] {}
impl borrow::BorrowMut<str> for string::String {}
impl<T: ?Sized> borrow::BorrowMut<T> for boxed::Box<T> {}

impl<T, const N: usize> iter::IntoIterator for [T; N] {
    type Item = T;
    type IntoIter = array::IntoIter<T, N>;
}
impl<'a, T, const N: usize> iter::IntoIterator for &'a [T; N] {
    type Item = &'a T;
    type IntoIter = slice::Iter<'a, T>;
}
impl<'a, T, const N: usize> iter::IntoIterator for &'a mut [T; N] {
    type Item = &'a mut T;
    type IntoIter = slice::IterMut<'a, T>;
}
impl<T, const N: usize> iter::Iterator for array::IntoIter<T, N> {
    type Item = T;
}
impl<T> iter::IntoIterator for option::Option<T> {
    type Item = T;
    type IntoIter = option::IntoIter<T>;
}
impl<'a, T> iter::IntoIterator for &'a option::Option<T> {
    type Item = &'a T;
    type IntoIter = option::Iter<'a, T>;
}
impl<'a, T> iter::IntoIterator for &'a mut option::Option<T> {
    type Item = &'a mut T;
    type IntoIter = option::IterMut<'a, T>;
}
impl<T, E> iter::IntoIterator for result::Result<T, E> {
    type Item = T;
    type IntoIter = result::IntoIter<T>;
}
impl<'a, T, E> iter::IntoIterator for &'a result::Result<T, E> {
    type Item = &'a T;
    type IntoIter = result::Iter<'a, T>;
}
impl<'a, T, E> iter::IntoIterator for &'a mut result::Result<T, E> {
    type Item = &'a mut T;
    type IntoIter = result::IterMut<'a, T>;
}
enders! {
    impl<T> iter::Iterator for N::IntoIter<T> {
        type Item = T;
    }
    impl<'a, T> iter::Iterator for N::Iter<'a, T> {
        type Item = &'a T;
    }
    impl<'a, T> iter::Iterator for N::IterMut<'a, T> {
        type Item = &'a mut T;
    }
}
impl<T> iter::IntoIterator for boxed::Box<[T]> {
    type Item = T;
    type IntoIter = vec::IntoIter<T>;
}
impl<'a, T> iter::IntoIterator for &'a boxed::Box<[T]> {
    type Item = &'a T;
    type IntoIter = slice::Iter<'a, T>;
}
impl<'a, T> iter::IntoIterator for &'a mut boxed::Box<[T]> {
    type Item = &'a mut T;
    type IntoIter = slice::IterMut<'a, T>;
}

impl cmp::PartialEq<string::String> for str {}
impl cmp::PartialEq<string::String> for &str {}
impl<T: cmp::PartialEq<U>, U, const N: usize> cmp::PartialEq<[U]> for [T; N] {}
impl<T: cmp::PartialEq<U>, U, const N: usize> cmp::PartialEq<[U; N]> for [T] {}
impl<T: cmp::PartialEq<U>, U, const N: usize> cmp::PartialEq<&[U]> for [T; N] {}
impl<T: cmp::PartialEq<U>, U, const N: usize> cmp::PartialEq<&mut [U]> for [T; N] {}
impl<T: cmp::PartialEq<U>, U, const N: usize> cmp::PartialEq<[U; N]> for &[T] {}
impl<T: cmp::PartialEq<U>, U, const N: usize> cmp::PartialEq<[U; N]> for &mut [T] {}
impl<T: cmp::PartialEq<U>, U> cmp::PartialEq<[U]> for vec::Vec<T> {}
impl<T: cmp::PartialEq<U>, U> cmp::PartialEq<&[U]> for vec::Vec<T> {}
impl<T: cmp::PartialEq<U>, U> cmp::PartialEq<&mut [U]> for vec::Vec<T> {}
impl<T: cmp::PartialEq<U>, U, const N: usize> cmp::PartialEq<[U; N]> for vec::Vec<T> {}
impl<T: cmp::PartialEq<U>, U, const N: usize> cmp::PartialEq<&[U; N]> for vec::Vec<T> {}
impl<T: cmp::PartialEq<U>, U> cmp::PartialEq<vec::Vec<U>> for [T] {}
impl<T: cmp::PartialEq<U>, U> cmp::PartialEq<vec::Vec<U>> for &[T] {}
impl<T: cmp::PartialEq<U>, U> cmp::PartialEq<vec::Vec<U>> for &mut [T] {}
impl<P: ops::Deref, Q: ops::Deref> cmp::PartialEq<pin::Pin<Q>> for pin::Pin<P> where
    P::Target: cmp::PartialEq<Q::Target>
{
}
impl<P: ops::Deref, Q: ops::Deref> cmp::PartialOrd<pin::Pin<Q>> for pin::Pin<P> where
    P::Target: cmp::PartialOrd<Q::Target>
{
}
