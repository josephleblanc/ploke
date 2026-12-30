#!/usr/bin/perl
# sub.pl <file> < edits : literal replacements. Blocks: <<<<\nold\n====\nnew\n>>>>. Old may hold a line `....` for any text (shortest).
undef $/; my $f = shift; my $e = <STDIN>; open F, $f or die; $_ = <F>; close F; my $n = 0;
while ($e =~ /<<<<\n(.*?)\n====\n(.*?)\n?>>>>\n/gs) { my ($o, $w) = ($1, $2); $n++;
  my $re = join '.*?', map { quotemeta } split /\n\.\.\.\.\n/, $o; my $c = () = /$re/sg; die "$f: edit $n matches $c times:\n$o\n" if $c != 1; s/$re/$w/s; }
open F, ">$f"; print F; close F; print "$f: $n edits\n";
