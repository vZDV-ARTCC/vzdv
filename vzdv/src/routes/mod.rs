//! Checking filed routes against ZDV's SOPs and LOAs.
//!
//! [`rules`] reads the rules, one JSON file per document in `ids_routes/` at
//! the repository root, and documents their format. [`parse`] reads a filed
//! route. [`aircraft`] tells an aircraft type's engine class, and
//! [`equipment`] whether it can fly RNAV procedures. [`altitude`] says which cruise
//! altitudes are right for the direction of flight. [`check`] gives a flight
//! plan its verdict, and [`conflict`] says when two rules contradict.
//! [`suggest`] finds a route to offer in place of one that breaks a rule, with
//! the current SIDs and STARs of [`procedures`]. [`excerpt`] says what to show of
//! a long route. [`navdata`] has the places of a route's points, to draw it.

pub mod aircraft;
pub mod altitude;
pub mod check;
pub mod conflict;
pub mod equipment;
pub mod excerpt;
pub mod navdata;
pub mod parse;
pub mod procedures;
pub mod rules;
pub mod suggest;

#[cfg(test)]
mod altitude_tests;
#[cfg(test)]
mod check_tests;
#[cfg(test)]
mod suggest_tests;
