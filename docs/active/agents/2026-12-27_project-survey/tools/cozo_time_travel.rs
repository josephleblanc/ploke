//! Checks what Cozo does with `Validity` tables, for `docs/dependency_details/cozo/time-travel-in-ploke.md`.
//! Run it again after changing the Cozo version: copy it to `crates/ploke-db/examples/`, then
//! `cargo run -p ploke-db --example cozo_time_travel`, and delete the copy.
use cozo::*;
use std::panic::{catch_unwind, AssertUnwindSafe};
fn run(db: &Db<MemStorage>, label: &str, s: &str) {
    let r = catch_unwind(AssertUnwindSafe(|| {
        db.run_script(s, Default::default(), ScriptMutability::Mutable)
    }));
    match r {
        Err(_) => println!("{label}\n    {s}\n    => PANIC"),
        Ok(Err(e)) => println!("{label}\n    {s}\n    => ERROR {e}"),
        Ok(Ok(r)) => println!("{label}\n    {s}\n    => {:?}", r.rows),
    }
}
fn main() {
    std::panic::set_hook(Box::new(|_| {}));
    let db = Db::new(MemStorage::default()).unwrap();
    db.initialize().unwrap();
    let nap = || std::thread::sleep(std::time::Duration::from_millis(3));
    run(
        &db,
        "create",
        ":create r {id: Int, at: Validity => v: String}",
    );
    run(&db, "create", ":create vec {id: Int, at: Validity}");
    run(&db, "create plain", ":create plain {id: Int => v: String}");
    run(
        &db,
        "put",
        "?[id,at,v] <- [[1,'ASSERT','a'],[2,'ASSERT','b'],[3,'ASSERT','c']] :put r {id, at => v}",
    );
    run(
        &db,
        "put",
        "?[id,at] <- [[1,'ASSERT'],[2,'ASSERT']] :put vec {id, at}",
    );
    nap();
    run(
        &db,
        "update 1",
        "?[id,at,v] <- [[1,'ASSERT','a2']] :put r {id, at => v}",
    );
    nap();
    run(
        &db,
        "retract 2",
        "?[id,at,v] := *r{id,v @ 'NOW'}, id=2, at='RETRACT' :put r {id, at => v}",
    );
    run(
        &db,
        "retract vec 2",
        "?[id,at] <- [[2,'RETRACT']] :put vec {id, at}",
    );
    nap();
    run(&db, "now", "?[id,v] := *r{id,v @ 'NOW'}");
    run(&db, "no @", "?[id,v] := *r{id,v}");
    run(&db, "no @, id only", "?[id] := *r{id}");
    run(&db, "count now", "?[count(id)] := *r{id @ 'NOW'}");
    run(&db, "count no @", "?[count(id)] := *r{id}");
    run(&db, "no @ but at bound", "?[id,at] := *r{id,at}");
    run(&db, "neg no @", "?[id] := *r{id @ 'NOW'}, not *vec{id}");
    run(
        &db,
        "neg no @ all nodes",
        "?[id] := id in [1,2,3], not *vec{id}",
    );
    run(
        &db,
        "neg rule",
        "has[id] := *vec{id @ 'NOW'} ?[id] := id in [1,2,3], not has[id]",
    );
    run(&db, "@ on plain", "?[id] := *plain{id @ 'NOW'}");
    run(&db, "trailing comma", "?[id] := *r{id, @ 'NOW'}");
    run(&db, "@ var", "t[x] <- [[5]] ?[id] := t[x], *r{id @ x}");
    run(
        &db,
        "put without at",
        "?[id,v] <- [[9,'z']] :put r {id => v}",
    );
    run(
        &db,
        "retract without value",
        "?[id,at] <- [[3,'RETRACT']] :put r {id, at}",
    );
    run(&db, "rm by id", "?[id] <- [[3]] :rm r {id}");
    run(&db,"same tx assert then retract","{?[id,at] <- [[7,'ASSERT']] :put vec {id, at}} {?[id,at] <- [[7,'RETRACT']] :put vec {id, at}}");
    run(&db, "-> visible?", "?[id] := *vec{id @ 'NOW'}, id=7");
    nap();
    run(&db, "-> later", "?[id] := *vec{id @ 'NOW'}, id=7");
    run(&db,"same tx retract then assert","{?[id,at] <- [[1,'RETRACT']] :put vec {id, at}} {?[id,at] <- [[1,'ASSERT']] :put vec {id, at}}");
    run(&db, "-> visible?", "?[id] := *vec{id @ 'NOW'}, id=1");
    run(
        &db,
        "write+read NOW in same script",
        "{?[id,at] <- [[8,'ASSERT']] :put vec {id, at}} {?[id] := *vec{id @ 'NOW'}}",
    );
    run(
        &db,
        "retract nonexistent",
        "?[id,at] <- [[55,'RETRACT']] :put vec {id, at}",
    );
    run(&db, "-> now", "?[id] := *vec{id @ 'NOW'}, id=55");
    run(&db, "-> no @", "?[id] := *vec{id}, id=55");
    run(&db, "END", "?[id] := *vec{id @ 'END'}");
    run(&db, "neg @", "?[id] := id in [1,2,3], not *vec{id @ 'NOW'}");
    run(&db, "after panic still usable", "?[id] := *vec{id @ 'NOW'}");
    run(&db, "at colon", "?[id] := *vec{id, at: 'NOW'}");
    run(
        &db,
        "neg empty left",
        "?[id] := *plain{id}, not *vec{id @ 'NOW'}",
    );
    run(&db, "after neg", "?[id] := *vec{id @ 'NOW'}");
    run(
        &db,
        "explain rule form",
        "::explain { has[id] := *vec{id @ 'NOW'} ?[id] := id in [1,2,3], not has[id] }",
    );
    run(
        &db,
        "explain neg",
        "::explain { ?[id] := id in [1,2,3], not *vec{id @ 'NOW'} }",
    );
    run(&db, "after explain read", "?[id] := *vec{id @ 'NOW'}");
    run(
        &db,
        "after explain write",
        "?[id,at] <- [[4,'ASSERT']] :put vec {id, at}",
    );
}
