//! What Verus proves: the app's own modules, by path, so that the code proven is
//! the code shipped and the app is built without Verus. A module listed here
//! can use only `std`.

// A loop's invariant is an attribute on the loop.
#![feature(proc_macro_hygiene)]

#[path = "../src/sql_text/mod.rs"]
pub mod sql_text;
