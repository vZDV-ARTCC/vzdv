//! Checking filed routes against ZDV's SOPs and LOAs.
//!
//! [`rules`] reads the rules, one JSON file per document in `ids_routes/` at
//! the repository root, and documents their format.

pub mod rules;
