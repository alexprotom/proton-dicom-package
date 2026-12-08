// RSP_macro.root, next to this file, is what the original ROOT macros make
// of phantom-rotation.root: the three steps that pct-recon runs, with the
// settings of tests/pipeline.rs (field 6 x 1.2 cm, 3 sigma in cells of
// 0.5 cm, MLP steps of 0.5 cm, one block, 30 x 6 x 30 voxels of 0.2 cm,
// 5 steps, 4 iterations, the paths kept as points - opt 2). The test
// `the_volume_is_the_one_of_the_macro` compares with it. Rewrite it with the
// macros whenever the fixture changes - never with pct-recon itself.
//
// In a copy of pCT_sim/reconstruction (the macros need ACLiC: the ROOT of
// WSL, not the one of Windows), with phantom-rotation.root as WEPLator.root
// and the Geometry.txt of this folder:
//
//   root -l -b -q run_macros.C+
//
// and RSP_0.root becomes RSP_macro.root.

#include "master.C"

void run_macros()
{
  Filter(6, 1.2, 3, 0.5, 0, 0, 0, 0, 10, 10, 0, 0, 10, 0, 0, 14.5, 10, 0);
  Save_MLP_steps(0.5, 0, 0, 1, 0);
  DV_Sequence(0, 0, 0.2, 30, 6, 30, -0.6, 0, 5, 5, 4, 1, 0, 0, 2, 0, -1);
}
