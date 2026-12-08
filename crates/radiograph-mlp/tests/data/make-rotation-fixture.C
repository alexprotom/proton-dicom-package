// Writes weplator-rotation.root, the ROOT file of the projection tests of
// radiograph-mlp. It is committed, so this only has to run again when the
// fixture changes:
//
//   cd crates/radiograph-mlp/tests/data
//   root -l -b -q make-rotation-fixture.C
//
// The file was written with ROOT 6.34. It has the layout of a WEPLator
// output (E0:Xmu:Ymu:Xmd:Ymd:wepl:wepl_e:chi2:t) for an object that turns
// about a vertical axis at x = 0.3 cm, scanned at four angles - t = 0, 1, 2,
// 3 with 90 degrees per step - in the geometry of Geometry.txt (next to this
// file). A few particles have t = 4: one turn later, the same angle as t = 0.
//
// The object turns as a whole: a vertical cylinder of radius 0.7 cm centred
// on the axis, and inside it a denser one of radius 0.25 cm, 0.3 cm from the
// axis. Each projection looks different, the sum of the four is symmetric
// about the axis, and outside the object there is air:
//
//   WEPL = (3 x chord through the large + 3 x chord through the small one)
//          x (1 + 0.15 y)
//
// with what a real file has on top: scattering between the trackers, a few
// per cent of particles that were deflected or lost range in a nuclear
// interaction, and some with a bad chi2.
//
// rotating-movie/Angle*.txt and rotating-movie/run.log, also next to this
// file, are what the original ROOT macro makes of it - RotatingMovie.C with
// its helpers, this Geometry.txt and
//
//   RotatingMovie(0.1, 24, 18, 3, 0.3, 0, 0, 0, 0, 90, 90, 0, 0, 1, 0, 35, 1, 2, 15)
//
// i.e. 24 x 18 pixels of 0.1 cm, 3 sigma cuts in cells of 0.3 cm, image
// plane and object centre at z = 0, 90 degrees per time step in bins of 90,
// energy layers on (residual range 2 to 10.5 cm), rotation axis estimated
// from rows 2 to 15. The test `the_projections_are_those_of_the_macro`
// compares the tool with them. Rewrite them with the macro whenever this
// file changes. The beam energy stays at or below 229.9 MeV: above it the
// macro takes the hits for positions in cm rather than channel numbers.
//
// As in make-fixtures.C, the particles keep away from the lower edges of the
// image, and the image is a whole number of cut cells wide and high.

void make_rotation_fixture()
{
   // Geometry.txt, in cm.
   const double Sx = 660, Sy = 730;
   const double Zux = -20.2 + 0.4, Zuy = -20.2 - 0.4; // dzu = -0.8
   const double Zdx = 21.7 + 0.1, Zdy = 21.7 - 0.1;   // dzd = -0.2
   const double xuOff = -0.3, yuOff = 0.2, xdOff = 0.1, ydOff = -0.15;
   const double pitch = 0.5 * 0.101; // a channel is half a fibre

   // The object.
   const double axis = 0.3, outer = 0.7, distance = 0.3, inner = 0.25;
   auto chord = [](double off, double r) { return fabs(off) < r ? 2 * sqrt(r * r - off * off) : 0.0; };

   TRandom3 rnd(20261209);
   TFile f("weplator-rotation.root", "RECREATE");
   // 4000-byte baskets hold 1000 entries: several baskets per branch.
   TNtuple nt("ntuple", "ntuple", "E0:Xmu:Ymu:Xmd:Ymd:wepl:wepl_e:chi2:t", 4000);

   const int per_angle = 1300;
   for (int step = 0; step <= 4; step++) {
      // t = 4 is a few particles one turn after t = 0.
      const int n = step < 4 ? per_angle : per_angle / 10;
      const double theta = TMath::Pi() / 2 * step;
      const double xc = axis + distance * cos(theta);
      for (int i = 0; i < n; i++) {
         // 0.2 cm from the edges of the image: five standard deviations of
         // the scattering at the image plane.
         double x = rnd.Uniform(-1.0, 1.0);
         double y = rnd.Uniform(-0.7, 0.7);
         const bool outlier = rnd.Uniform() < 0.04;
         if (outlier) {
            // In air a deflected particle is traced half way between its
            // hits: it starts near the middle so that it stays in the image.
            x *= 0.3;
            y *= 0.25;
         }

         double wepl = (3 * chord(x - axis, outer) + 3 * chord(x - xc, inner)) * (1 + 0.15 * y) +
                       rnd.Gaus(0, 0.12);

         // Straight from the source through (x, y) at z = 0, then scattered.
         double xu = x * (Sx + Zux) / Sx, yu = y * (Sy + Zuy) / Sy;
         double xd = x * (Sx + Zdx) / Sx + rnd.Gaus(0, 0.08);
         double yd = y * (Sy + Zdy) / Sy + rnd.Gaus(0, 0.08);
         if (outlier) {
            if (rnd.Uniform() < 0.5) {
               xd += (rnd.Uniform() < 0.5 ? -1 : 1) * rnd.Uniform(0.8, 1.2);
               yd += (rnd.Uniform() < 0.5 ? -1 : 1) * rnd.Uniform(0.8, 1.2);
            } else {
               wepl -= rnd.Uniform(1, 2);
            }
         }

         const double chi2 = rnd.Uniform() < 0.03 ? 20 : 0;
         nt.Fill(200,
                 TMath::Nint((xu - xuOff) / pitch + 383.5),
                 TMath::Nint((yu - yuOff) / pitch + 383.5),
                 TMath::Nint((xd - xdOff) / pitch + 383.5),
                 TMath::Nint((yd - ydOff) / pitch + 383.5),
                 wepl, wepl + 0.1, chi2, step);
      }
   }
   nt.Write();
}
