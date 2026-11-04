//! pct-recon — proton CT and proton radiography reconstruction.
//!
//! A Rust port of the ROOT macros in `reconstruction/` of
//! <https://github.com/alexprotom/pCT_sim>: single-event WEPL data (one row
//! per proton: tracker hits, energy, WEPL, projection angle) are turned into
//! WEPL radiographs and, through most-likely-path (MLP) tracking and an
//! iterative least-squares solver, into a volume of relative stopping power
//! (RSP). Results are written as text, PNG and DICOM (RT Image, CT series).
//!
//! The stages mirror the original macros:
//!
//! | original macro            | module / function                      |
//! |---------------------------|----------------------------------------|
//! | `Get_Geometry`            | [`geometry`]                           |
//! | `K_to_R`, `R_to_K`        | [`range`]                              |
//! | `SigmaMatrix`, `MLI`, `MLP_plane`, `MLP_Calc` | [`scatter`]        |
//! | `EntryExit`               | [`entry_exit`]                         |
//! | `Statistical_Cuts`, `EnergyLayers` | [`cuts`]                      |
//! | `Fiber_Positions`, `GetTD` | [`tracker`]                           |
//! | `Radiograph_MLP`, `RotatingMovie` | [`radiograph`]                 |
//! | `Filter`                  | [`filter`]                             |
//! | `Save_MLP_steps`          | [`mlp_steps`]                          |
//! | `VoxelChord`, `Read_MLP_steps`, `GetVoxels` | [`voxel`]            |
//! | `DV_Optimize`, `DV_Sequence` | [`dv`]                              |
//! | `MakeHull`                | [`hull`]                               |
//! | `Read_RSP`                | [`rspmap`]                             |

pub mod config;
pub mod cuts;
pub mod dicom;
pub mod dv;
pub mod entry_exit;
pub mod events;
pub mod filter;
pub mod geometry;
pub mod hull;
pub mod image;
pub mod mlp_steps;
pub mod progress;
pub mod radiograph;
pub mod range;
pub mod rng;
pub mod rspmap;
pub mod scatter;
pub mod table;
pub mod trace;
pub mod tracker;
pub mod voxel;
