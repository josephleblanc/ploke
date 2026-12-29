# Storing a crate at the cost of the crate: design

2026-12-29, for task 3f (F129). Proposed by a sub-agent that had the problem, the figures and the code, not my candidate. Taken in place of mine.

## Cause

`Table::crate_rows` runs once for each of about 59 tables. Cozo copies the whole table, looks up the crate of each ID in `id_crate`, and keeps the rows of one crate. So storing one crate reads the rows of all. The first storing of a workspace does it for
each member, though nothing is stored yet that it could be compared with.

## Chosen: each crate lists its IDs, and the tables that have rows of them

    id_crate { namespace, id, at => tables }        before: { id, at => namespace }

One read by the first key column gives the IDs of a crate and where they have rows. Then only rows that exist are looked up by their key. No query looks up the crate of an ID through this table, so nothing gets slower by the new order.

rustc is alike: a definition is keyed by its crate first, and the crate is the unit that is loaded and compared. (From memory of the sub-agent.)

## Alternatives that lose

- My candidate: read the IDs of the crate once and still read each table. Fewer lookups, but still every row of the database.
- One row for each crate, table and ID: the same lookups, more rows.
- Look up every ID in every table: most lookups find nothing. Measured for `859bac6bd`: slower for a whole crate.
- Compare the whole workspace in one pass for each table: helps the first storing only.
- `namespace` first in the key of every table: every lookup by ID would become a scan.

## The four questions

Work thrown away: none any more. The cost grows with the crate; to grow with the edit it would need to know what changed, which is parked (F111). It goes around nothing. Later it asks that whatever writes rows of a crate also lists them; there is one such place, `differences`.

## Steps

1. A crate that is not stored has nothing to compare with. Measured.
2. The new `id_crate`. Measured. A stored crate without its list is an error, not an empty crate.
3. `xtask measure` gets a workspace, whose missing hid this.

Tests: allocations for the first storing and for a comment, beside 10 and 40 other crates. The list names exactly the tables that a full scan finds. An item that stays but leaves a table (its only attribute goes) equals a fresh database.

Seen on the way: storing a workspace writes the row of its metadata again even if it is equal, which adds history for nothing, and in a transaction of its own.

For 3b: the mirror tables need no owner column. Their old and new rows follow from those of the table they mirror.
