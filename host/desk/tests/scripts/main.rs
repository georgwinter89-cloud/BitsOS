//! The desk scripts (host/desk/*.sh) run against a temporary folder with fake cargo, gh, node and secret scan, so
//! what they do is checked without a gate, a release or a machine.

mod common;
mod env;
mod gate;
mod release;
mod second_run;
mod tools;
