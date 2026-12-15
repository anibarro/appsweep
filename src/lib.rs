//! AppSweep core: find installed apps, find every file an app leaves behind,
//! find leftovers of apps that are already gone, and remove things safely.
//!
//! Everything here is GUI-free and works against an [`env::Env`], so the whole
//! thing can be tested against a fake `~/Library` tree.

pub mod apps;
pub mod env;
pub mod junk;
pub mod leftovers;
pub mod orphans;
pub mod remove;
pub mod util;
