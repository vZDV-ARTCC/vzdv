//! Checking filed routes against ZDV's SOPs and LOAs.
//!
//! [`rules`] reads the rules, one JSON file per document in `ids_routes/` at
//! the repository root, and documents their format. [`parse`] reads a filed
//! route. [`aircraft`] tells an aircraft type's engine class, and
//! [`equipment`] whether it can fly RNAV procedures. [`check`] gives a flight
//! plan its verdict, and [`conflict`] says when two rules contradict.

pub mod aircraft;
pub mod check;
pub mod conflict;
pub mod equipment;
pub mod parse;
pub mod rules;

#[cfg(test)]
mod check_tests;
