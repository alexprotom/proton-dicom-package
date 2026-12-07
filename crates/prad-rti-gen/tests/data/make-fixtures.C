// Writes the ROOT files the tests of prad-rti-gen read. They are committed,
// so this only has to run again when the fixtures change:
//
//   cd crates/prad-rti-gen/tests/data
//   root -l -b -q make-fixtures.C
//
// The files were written with ROOT 6.34. They have the layout of a proton CT
// reconstruction (RSP_<n>.root), on a grid small enough to check by hand and
// deliberately not a cube, so that swapped axes cannot go unnoticed:
//
//   header (first entry): It = last iteration, X Y Z = 4 3 5 voxels,
//                         RSP = 0.2 (voxel size, cm), dev = -0.4 (lower edge, cm)
//   iteration 0: RSP = 0
//   iteration 1: RSP = 2 + (100 x + 10 y + z) / 1000
//   iteration 2: RSP = (100 x + 10 y + z) / 1000 - 0.2    (some values negative)

void fill(TNtuple &nt)
{
   const int nx = 4, ny = 3, nz = 5, last = 2;
   nt.Fill(last, nx, ny, nz, 0.2, -0.4);
   for (int it = 0; it <= last; it++)
      for (int x = 0; x < nx; x++)
         for (int y = 0; y < ny; y++)
            for (int z = 0; z < nz; z++) {
               const double f = (100 * x + 10 * y + z) / 1000.0;
               const double rsp = it == 0 ? 0.0 : it == 1 ? 2.0 + f : f - 0.2;
               nt.Fill(it, x, y, z, rsp, 0.001 * it);
            }
}

void make_fixtures()
{
   {
      // The usual case: zlib (101) and several baskets per branch, flushed
      // to the file by TTree::Write. 400-byte baskets hold about 80 entries.
      TFile f("rsp-4x3x5.root", "RECREATE");
      TNtuple nt("ntuple", "ntuple", "It:X:Y:Z:RSP:dev", 400);
      fill(nt);
      nt.Write();
   }
   {
      // Baskets that never reached the file on their own: WriteTObject does
      // not flush, so the data is stored inside the tree object. Uncompressed.
      TFile f("rsp-4x3x5-embedded.root", "RECREATE", "", 0);
      TNtuple *nt = new TNtuple("ntuple", "ntuple", "It:X:Y:Z:RSP:dev");
      fill(*nt);
      f.WriteTObject(nt);
   }
}
