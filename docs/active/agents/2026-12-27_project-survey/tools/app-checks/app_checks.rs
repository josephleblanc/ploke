//! The app from outside: the same questions asked of every version. See `merge-app.md`.
//! Each test wants a process of its own (one registry file, one global event bus): start them with `run.sh`.
#![allow(dead_code)]

#[path = "app_checks_parts/day.rs"]
mod day;
#[path = "app_checks_parts/driver.rs"]
mod driver;
#[path = "app_checks_parts/lookup.rs"]
mod lookup;
#[path = "app_checks_parts/made.rs"]
mod made;
#[path = "app_checks_parts/meet.rs"]
mod meet;
#[path = "app_checks_parts/save_load.rs"]
mod save_load;
#[path = "app_checks_parts/search.rs"]
mod search;
#[path = "app_checks_parts/workspaces.rs"]
mod workspaces;
