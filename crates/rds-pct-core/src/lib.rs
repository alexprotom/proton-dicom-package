//! rds-pct-core - what the tools of Rust DICOM Station: pCT package share.
//!
//! * [`rootfile`]: a reader for the columns of a ROOT `TNtuple`;
//! * [`inputs`]: the input files of a run - files, folders and wildcards;
//! * [`dicom`]: UIDs, Decimal Strings, the patient / study / equipment
//!   modules and the file meta information;
//! * [`rtimage`]: the DICOM RT Image writer for a WEPL map;
//! * [`ctimage`]: a volume cut into slices and written as a DICOM CT series;
//! * [`config`]: the configuration sections that mean the same in every
//!   tool (`[patient]`, `[study]`, `[geometry]`), configuration files in
//!   TOML or Markdown, and how one is found and laid over the built-in
//!   defaults;
//! * [`tracker`]: the scanner - the columns of a list of measured particles
//!   (`[input]`), the beam source and trackers (`[tracker]`, `Geometry.txt`),
//!   the beam (`[beam]`) and where a particle hit;
//! * [`physics`]: range and energy in water, the slab a particle crosses and
//!   its most likely path (the macros `EntryExit.C`, `MLI.C`, `MLP_plane.C`,
//!   `MLP_Calc.C`, `SigmaMatrix.C`);
//! * [`cuts`]: the statistical cuts and energy layers (`Statistical_Cuts.C`,
//!   `EnergyLayers.C`) and their `[cuts]` section;
//! * [`parallel`]: numbered jobs on several threads, results in job order.
//!
//! One definition of each, so that two tools cannot drift apart in how they
//! read a file, trace a particle or write a DICOM object.

pub mod config;
pub mod ctimage;
pub mod cuts;
pub mod dicom;
pub mod inputs;
pub mod parallel;
pub mod physics;
mod range_table;
pub mod rootfile;
pub mod rtimage;
pub mod tracker;
