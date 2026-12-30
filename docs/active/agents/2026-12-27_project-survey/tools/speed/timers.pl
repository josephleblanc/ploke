# timers.pl <src folder of a copy of ploke-transform> : adds timers to a copy that `prepare.sh` made, never to the repository. A run then prints
# `STEP <name> <ms>` for each step of making the rows, and `ROWS <table> <rows> <ns since the row before> <ns in put_row>`.
use strict; my $src=shift or die "which folder?"; $src=~m{/cmp-perf/|^cmp-perf/} or die "only for a copy in cmp-perf\n"; undef $/;
sub change { my ($file,$how)=@_; open my $h,'<',"$src/$file" or die "$file: $!"; local $_=<$h>; $how->(); open $h,'>',"$src/$file" or die; print $h $_ }
my $helpers=<DATA>;
change('lib.rs',sub{ $_.=$helpers });
change('transform/mod.rs',sub{
  s/^    write_graph\(&parsed, parsed_graph, trees\)\?;/    let begun = std::time::Instant::now();\n$&\n    eprintln!("STEP make_rows {:.4}", begun.elapsed().as_secs_f64() * 1e3);\n    crate::print_rows();/m or die "no write_graph";
  s/^(    let \w+ = )((resolve_types_of_trees|exports_of_library|Parents::new)\([^;]*?\))(\.map_err|\?;)/$1crate::step("$3", || $2)$4/gm;
  s/^    code_graph(\.try_for_each_span\(.*?^    \}\))\?;/    crate::step("item_of_call", || code_graph$1)?;/ms;
  my ($head,$body)=split /^    code_graph\.try_for_each|^    crate::step\("item_of_call/m,$_,2; my $rest=substr($_,length $head); my $end=index($rest,"\n}\n"); my $part=substr($rest,0,$end);
  $part=~s/^    ((transform_\w+|put_\w+|outside\.transform)\(.*\))\?;$/    crate::step("$2", || $1)?;/gm; $_=$head.$part.substr($rest,$end) });
change('transform/replace_crate.rs',sub{ s/(impl PutRow for ParsedRows \{.*?-> Result<\(\), TransformError> \{\n)/$1        let _timed = crate::Timed::new(table);\n/s or die "no put_row" });
__DATA__
// Only in this copy, to measure.
use std::{cell::Cell, collections::BTreeMap, sync::Mutex, time::Instant};
thread_local! { static LAST: Cell<Option<Instant>> = const { Cell::new(None) }; }
/// name -> rows, ns from the row before to the end of this one, ns of that in `put_row`
static ROWS: Mutex<BTreeMap<String, (u64, u64, u64)>> = Mutex::new(BTreeMap::new());
pub(crate) fn step<T>(name: &str, work: impl FnOnce() -> T) -> T {
    let begun = Instant::now();
    LAST.set(Some(begun));
    let done = work();
    eprintln!("STEP {name} {:.4}", begun.elapsed().as_secs_f64() * 1e3);
    LAST.set(None);
    done
}
pub(crate) struct Timed<'a>(&'a str, Instant);
impl<'a> Timed<'a> { pub(crate) fn new(table: &'a str) -> Self { Self(table, Instant::now()) } }
impl Drop for Timed<'_> {
    fn drop(&mut self) {
        let now = Instant::now();
        let from = LAST.replace(Some(now)).unwrap_or(self.1);
        let mut rows = ROWS.lock().unwrap();
        if !rows.contains_key(self.0) { rows.insert(self.0.to_string(), (0, 0, 0)); }
        let row = rows.get_mut(self.0).unwrap();
        row.0 += 1; row.1 += (now - from).as_nanos() as u64; row.2 += (now - self.1).as_nanos() as u64;
    }
}
pub(crate) fn print_rows() {
    for (table, (rows, all, put)) in std::mem::take(&mut *ROWS.lock().unwrap()) { eprintln!("ROWS {table} {rows} {all} {put}"); }
}
