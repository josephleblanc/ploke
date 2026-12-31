# Draft of a new `AGENTS.md`

- Date: 2026-12-31
- Task title: New `AGENTS.md` and a skill for repairs
- Task description: Drafts for the owner to accept, change or drop. Neither is in force. The names differ from the real ones so that no agent loads them.

| File | Would become |
|---|---|
| [agents-md.md](agents-md.md) | `AGENTS.md` |
| [skill-fix-wrong-answer.md](skill-fix-wrong-answer.md) | `.claude/skills/fix-wrong-answer/SKILL.md` |

It rests on the audit of 2026-12-31 and on the [record of narrow fixes](../2026-12-31_narrow-fixes.md).

## What is different

| Before | Draft | Why |
|---|---|---|
| Test commands filtered by `E0` | No filter | The filter hides failed tests |
| "Minimum code", "no abstractions for single-use code" | "The smallest change that repairs the rule, not the reported case" | The old text may push towards narrow repairs. Not shown |
| "If uncertain, ask" | Decide routine things, ask in the named cases | The owner's notes say so |
| Ask before making fixtures again | Allowed after a change of the schema | The owner saw no need to be asked |
| Each test run through a sub-agent | Only long runs | A test of two seconds needs no agent |
| What ploke is for: not said | First section | An agent cannot find that in the code |
| Rust naming, project layout in prose, commit examples, log reading | Left out | An agent finds these in the code or knows them |

Kept in meaning: never loosen a check, the naming rule of three parts, strict tests, `@ 'NOW'`, fixtures tied to the schema, no edits of run artifacts.

## What an instruction cannot do

Whether a repair is too narrow is a judgement. The draft asks for a general one, but only a reviewer who did not write the code can see whether it is. Of 35 commits 10 were narrow before any of this; the next reviews show whether the share falls.
