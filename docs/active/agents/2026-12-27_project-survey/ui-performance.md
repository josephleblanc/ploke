# `ploke-egui` and `ploke-walk-ui` speed

From reading code and the 29 benchmark result folders committed in May 2026. Nothing was run,
and there is no campaign data on this machine.

**`ploke-egui` is slow to load, not to draw.** Committed medians are 0.9 to 3.8 ms per frame.
Loading one 19-node run takes 0.94 to 1.2 s on the UI thread, so the window freezes. All of
those reports used debug builds, and frame timing leaves out GPU work.

**`ploke-walk-ui` has never been measured.**

| Change | Why | Confidence |
|---|---|---|
| Buffer the run-record reader | `read_compressed_record` (`ploke-records/src/run_record.rs:82`) feeds `GzDecoder` straight to `from_reader`. The profiled version beside it reads everything first and took 116 ms for 19 files | High that it is faster; its share of load time is not measured |
| Load off the UI thread | `ui/app/mod.rs:522`, `native.rs:193` | High |
| Use an optimised build | Every benchmark is a debug build | High, if that is how it is normally run |
| `ploke-walk-ui`: pass a repaint handle to health requests; cache formatted JSON | Replies can wait for the next input (`mod.rs:144`); JSON is parsed again every frame (`panels/trace.rs:716`) | High; medium |
| `ploke-egui`: stop hashing the forest and comparing all labels each frame | Grows with the square of the label count (`label.rs:141`) | Medium for large runs |

First step: time each record type in `FsRunStore::load` on a real or made-up run. That needs no window.
