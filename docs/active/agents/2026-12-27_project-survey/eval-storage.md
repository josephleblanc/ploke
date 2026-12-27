# What `ploke-eval` stores, and where

From reading code on 2026-12-27; nothing was run. A sub-agent did the survey by search
and partial reading of about 271,000 lines. I checked the claims marked † in the code.
"No reader" means none was found: check again before deleting anything.

## Databases

| Database | Relations | Notes |
|---|---:|---|
| `<campaign>/prototype1/eval-store.cozo.sqlite` ("owner") | 76 | Copied and replaced whole on every write † |
| `<eval home>/records/mirror.cozo.sqlite` ("mirror") | 1 | Copies of every JSON record. Read only by tests † |

How the 77 relations are used by non-test code:

| Use | Relations |
|---|---:|
| No reader found | 12: `oracle_gate`, 2 target-part tables, `runner_request_arg`, all 8 harness tables, and the mirror |
| Only their rows are counted | 35 |
| Contents or duplicates checked | 30 |

`provider_attempt` has no live writer. There are no migrations: if a required relation is missing,
the error says to regenerate the database.

## Files

At least 40 kinds. The main groups:

| Group | Examples | Concern |
|---|---|---|
| Campaign and registries | `campaign.json`, `closure-state.json`, model lists | Also copied into owner tables |
| Benchmark run | `record.json.gz`, execution log, status files, snapshots | `validation-audit.json` has no reader |
| Loop state | `scheduler.json`, `branches.json`, `transition-journal.jsonl`, `history/` | `scheduler.json` is written at setup, then goes stale. `branches.json` is really JSONL |
| Per node | request, result, invocation, channel, stream and report files | A runner result is kept in two files, a channel message, a journal entry and both databases |
| Logs | process logs, API payloads, full responses, observations | The first two have no reader |
| Read, but never written | `successor-ready/`, `successor-completion/` | Old readers remain |

## Does the code keep to its own rule?

The rule in evalnomicon and the History docs: sealed History is the authority and everything else is
a projection.

- With the `dual-strict` storage setting, the selected successor is loaded from the owner database †.
  In other modes the database copy is only compared, and a missing one is accepted †.
- The History index is described as rebuildable, but no rebuild code was found.
- The `database` setting behaves the same as `db-mirror`.

## Failures that go unnoticed

- Owner database writes from two processes can overwrite each other (F47) †.
- Writers named `*_if_owner_db_exists` succeed without writing when the file is absent.
- A run counts as complete when its record could not be written (F48) †.
- Log writers drop lines when busy, including the full-response log used as evidence.
- An unreadable History line is counted by `ploke-tree`, not treated as an error.

## Proposal (for discussion)

1. Keep sealed History as the only authority, with indexes rebuilt from it.
2. One locked, flushed journal per campaign for transitions, control and comparisons.
3. One unchanging record per attempt. Retire `scheduler.json`, `branches.json` and duplicate results.
4. Make the owner database an index one importer can rebuild. Start with relations whose contents
   are read; drop the rest.
5. Delete the mirror database and the storage setting.
6. Fail the step when a required record cannot be written or read.
