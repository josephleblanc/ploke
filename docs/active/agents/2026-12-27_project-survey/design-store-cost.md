# Storing a crate at the cost of the crate: design

2026-12-29, for task 3f (F129). Proposed by a sub-agent that had the problem, the figures and the code, not my candidate. Taken in place of mine.

## Cause

`Table::crate_rows` runs once for each of about 59 tables. Cozo copies the whole table, looks up the crate of each ID in `id_crate`, and keeps the rows of one crate. So storing one crate reads the rows of all. The first storing of a workspace does it for
each member, though nothing is stored yet that it could be compared with.

## Chosen: for each crate and table, the IDs that have rows there

    crate_ids { namespace, relation => ids }        before: id_crate { id, at => namespace }

One read by the first key column gives the IDs of a crate and where they have rows. Then only rows that exist are looked up by their key. No query looked up the crate of an ID through the old table.

The sub-agent proposed one row for each ID with the names of its tables. That was built first and measured: as fast, but 2 to 9% more memory at rest and up to 40% more at the peak, since Cozo needs some 150 bytes for a row. A list for each table takes a third of all rows away.

It is the only table of the graph without history. A list is replaced as a whole, so with history each edit would leave a copy of it behind. It only says what is stored now; what an item was is in the history of its own rows.

rustc is alike: a definition is keyed by its crate first, and the crate is the unit that is loaded and compared. (From memory of the sub-agent.)

## Alternatives that lose

- My candidate: read the IDs of the crate once and still read each table. Fewer lookups, but still every row of the database.
- One row for each crate, table and ID: the same lookups, more rows.
- Look up every ID in every table: most lookups find nothing. Measured for `859bac6bd`: slower for a whole crate.
- Compare the whole workspace in one pass for each table: helps the first storing only.
- `namespace` first in the key of every table: every lookup by ID would become a scan.

## The four questions

Work thrown away: none any more. The cost grows with the crate; to grow with the edit it would need to know what changed, which is parked (F111). It goes around nothing. Later it asks that whatever writes rows of a crate also lists them; there is one such place, `differences`.

## Result

Release builds, `1be862bc8` against the new code:

| | Before | After |
|---|---|---|
| ploke's 30 crates, first storing | 94.8 s | 1.9 s |
| A comment in its smallest crate, storing | 2,850 ms | 2 ms |
| A comment in `ploke-db`, storing | 3,068 ms | 131 ms |
| `syn` alone, rescan after a comment | 604 ms | 424 ms |
| Memory at rest, once indexed | | 4 to 18% less |
| Rows | | 30 to 34% fewer |

The peak is the same within 5%, and half for a workspace. The cost beside other crates is 21 allocations for each of them: their one row in `crate_context` is read, to find a crate that was renamed or moved.

## Steps

1. A crate that is not stored has nothing to compare with. Measured.
2. The new table. Measured. A stored crate without its list is an error, not an empty crate.
3. `xtask measure` gets a workspace, whose missing hid this.

Tests: allocations for the first storing and for a comment, beside 10 and 40 other crates. The list names exactly the tables that a full scan finds. An item that stays but leaves a table (its only attribute goes) equals a fresh database.

Seen on the way: storing a workspace writes the row of its metadata again even if it is equal, which adds history for nothing, and in a transaction of its own.

For 3b: the mirror tables need no owner column. Their old and new rows follow from those of the table they mirror.
