//! Checking filed routes against ZDV's SOPs and LOAs.
//!
//! [`rules`] reads the rules, one JSON file per document in `ids_routes/` at
//! the repository root, and documents their format. [`parse`] reads a filed
//! route.

pub mod parse;
pub mod rules;
