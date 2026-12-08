//! pdp-core - what the Proton DICOM Package tools share.
//!
//! * [`rootfile`]: a reader for the columns of a ROOT `TNtuple`;
//! * [`inputs`]: the input files of a run - files, folders and wildcards;
//! * [`dicom`]: UIDs, Decimal Strings, the patient / study / equipment
//!   modules and the file meta information;
//! * [`rtimage`]: the DICOM RT Image writer for a WEPL map;
//! * [`config`]: the configuration sections that mean the same in every
//!   tool (`[patient]`, `[study]`, `[geometry]`), configuration files in
//!   TOML or Markdown, and how one is found and laid over the built-in
//!   defaults.
//!
//! One definition of each, so that two tools cannot drift apart in how they
//! read a file or what they write into a DICOM object.

pub mod config;
pub mod dicom;
pub mod inputs;
pub mod rootfile;
pub mod rtimage;
