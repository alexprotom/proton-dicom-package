// Writes the ROOT file the tests of radiograph-mlp read. It is committed,
// so this only has to run again when the fixture changes:
//
//   cd crates/radiograph-mlp/tests/data
//   root -l -b -q make-fixtures.C
//
// The file was written with ROOT 6.34. It has the layout of a WEPLator
// output - one entry per particle, E0:Xmu:Ymu:Xmd:Ymd:wepl:wepl_e:chi2:t -
// for a made-up object of 2.1 x 1.5 cm in the geometry of Geometry.txt
// (next to this file), scanned with two beam energies:
//
//   x < 0: 5 cm of water (rising with y); the 150 MeV beam is the right one
//   x > 0: 17 cm of water; only the 200 MeV beam gets through, the 150 MeV
//          particles report a WEPL close to their range
//
// with what a real file has on top: scattering between the trackers, a few
// per cent of particles that were deflected or lost range in a nuclear
// interaction, some with a bad chi2, and a second projection (t = 1).
//
// RG_Output_macro.txt, also next to this file, is what the original ROOT
// macro makes of it - Radiograph_MLP.C with its helpers, this Geometry.txt
// and
//
//   Radiograph_MLP(24, 18, 0.1, 0, 0, 0, 3, 0.3, 0, 0, 0, 1, 0, 0, 1, 0)
//
// i.e. 24 x 18 pixels of 0.1 cm, image plane and object centre at z = 0,
// 3 sigma cuts in cells of 0.3 cm, energy layers on, projection t = 0. The
// test `the_radiograph_is_the_one_of_the_macro` compares the two. Rewrite
// it with the macro whenever this file changes.
//
// The particles keep away from the lower edges of the image (the macro
// counts the strip of one pixel outside them as the first row and column,
// radiograph-mlp does not), and the image is a whole number of cut cells
// wide and high (what the macro does with the remainder is not copied).

void make_fixtures()
{
   // Geometry.txt, in cm.
   const double Sx = 660, Sy = 730;
   const double Zux = -20.2 + 0.4, Zuy = -20.2 - 0.4; // dzu = -0.8
   const double Zdx = 21.7 + 0.1, Zdy = 21.7 - 0.1;   // dzd = -0.2
   const double xuOff = -0.3, yuOff = 0.2, xdOff = 0.1, ydOff = -0.15;
   const double pitch = 0.5 * 0.101; // a channel is half a fibre

   TRandom3 rnd(20261208);
   TFile f("weplator-2energies.root", "RECREATE");
   // 4000-byte baskets hold 1000 entries: several baskets per branch.
   TNtuple nt("ntuple", "ntuple", "E0:Xmu:Ymu:Xmd:Ymd:wepl:wepl_e:chi2:t", 4000);

   const int n = 3600;
   for (int i = 0; i < n; i++) {
      const double e0 = i % 2 ? 200 : 150;
      double x = rnd.Uniform(-1.05, 1.05);
      double y = rnd.Uniform(-0.75, 0.75);
      const bool outlier = rnd.Uniform() < 0.04;
      if (outlier) {
         // Deflected particles stay in the middle, so that none of them
         // ends up in the strip next to the lower edges.
         x *= 0.45;
         y *= 0.5;
      }

      double wepl;
      if (x < 0)
         wepl = 5 + 0.5 * y + rnd.Gaus(0, 0.15);
      else if (e0 > 175)
         wepl = 17 + 0.5 * y + rnd.Gaus(0, 0.15);
      else
         wepl = TMath::Min(14.6 + rnd.Gaus(0, 0.1), 15.0);

      // Straight from the source through (x, y) at z = 0, then scattered.
      double xu = x * (Sx + Zux) / Sx, yu = y * (Sy + Zuy) / Sy;
      double xd = x * (Sx + Zdx) / Sx + rnd.Gaus(0, 0.08);
      double yd = y * (Sy + Zdy) / Sy + rnd.Gaus(0, 0.08);
      if (outlier) {
         if (rnd.Uniform() < 0.5) {
            xd += (rnd.Uniform() < 0.5 ? -1 : 1) * rnd.Uniform(0.8, 1.5);
            yd += (rnd.Uniform() < 0.5 ? -1 : 1) * rnd.Uniform(0.8, 1.5);
         } else {
            wepl -= rnd.Uniform(2, 4);
         }
      }

      const double chi2 = rnd.Uniform() < 0.03 ? 20 : 0;
      const double t = rnd.Uniform() < 0.1 ? 1 : 0;
      nt.Fill(e0,
              TMath::Nint((xu - xuOff) / pitch + 383.5),
              TMath::Nint((yu - yuOff) / pitch + 383.5),
              TMath::Nint((xd - xdOff) / pitch + 383.5),
              TMath::Nint((yd - ydOff) / pitch + 383.5),
              wepl, wepl + 0.1, chi2, t);
   }
   nt.Write();
}
