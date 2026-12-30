#!/usr/bin/env bash
# Joins the results of several versions to one table. Use: bash table.sh start.tsv nomon.tsv wren.tsv merged.tsv
# Prints a line for each check: its name and `ok`, `WRONG` or `not run` for each file.
set -eu
awk -F'\t' '
  FNR == 1 { file++ }
  { result[$1, file] = $2; names[$1] = 1 }
  END { for (name in names) { line = name; for (i = 1; i <= file; i++) line = line "\t" ((name, i) in result ? result[name, i] : "not run"); print line } }
' "$@" | sort -V
