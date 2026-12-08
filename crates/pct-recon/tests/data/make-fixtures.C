// Writes the ROOT file the tests of pct-recon read. It is committed, so this
// only has to run again when the fixture changes:
//
//   cd crates/pct-recon/tests/data
//   root -l -b -q make-fixtures.C
//
// The file was written with ROOT 6.34. It has the layout of a WEPLator
// output - one entry per particle, E0:Xmu:Ymu:Xmd:Ymd:wepl:wepl_e:chi2:t -
// for a scan of a made-up phantom that turns about the vertical (y) axis:
// 36 projections, 10 degrees apart (t = 0 .. 35), of
//
//   a cylinder of water (RSP 1), radius 2 cm, about the y axis, with
//   an insert of RSP 1.6, radius 0.6 cm, centred at x = 0.8 cm, z = 0
//
// in the frame of the phantom, scanned with 200 MeV in the geometry of
// Geometry.txt (next to this file). The particles go straight from the
// source (no scattering), so their WEPL is the RSP integrated along that
// line - with the line turned into the frame of the phantom exactly as
// pct-recon turns its paths - plus a little noise. Every hit is rounded to
// a tracker channel, as in a measurement.
//
// RSP_macro.root, also next to this file, is what the original macros make
// of it (run_macros.C says how); the test `the_volume_is_the_one_of_the_macro`
// compares with it. Rewrite it with the macros whenever this file changes.

void make_fixtures()
{
   // Geometry.txt, in cm.
   const double Sx = 660, Sy = 730;
   const double Zux = -20.2 + 0.4, Zuy = -20.2 - 0.4; // dzu = -0.8
   const double Zdx = 21.7 + 0.1, Zdy = 21.7 - 0.1;   // dzd = -0.2
   const double xuOff = -0.3, yuOff = 0.2, xdOff = 0.1, ydOff = -0.15;
   const double pitch = 0.5 * 0.101; // a channel is half a fibre

   TRandom3 rnd(20261209);
   TFile f("phantom-rotation.root", "RECREATE");
   // 4000-byte baskets hold 1000 entries: several baskets per branch.
   TNtuple nt("ntuple", "ntuple", "E0:Xmu:Ymu:Xmd:Ymd:wepl:wepl_e:chi2:t", 4000);

   const int perProjection = 800;
   const double dz = 0.002;
   for (int t = 0; t < 36; t++) {
      const double a = 10.0 * t * TMath::DegToRad();
      const double s = sin(a), c = cos(a);
      for (int i = 0; i < perProjection; i++) {
         // Through (x, y) at the isocentre, straight from the source.
         const double x = rnd.Uniform(-2.8, 2.8);
         const double y = rnd.Uniform(-0.5, 0.5);
         const double slant = sqrt(1 + pow(x / Sx, 2) + pow(y / Sy, 2));
         double wepl = 0;
         for (double z = -3.0 + 0.5 * dz; z < 3.0; z += dz) {
            const double px = x * (Sx + z) / Sx;
            // Into the frame of the phantom.
            const double ox = px * c - z * s, oz = px * s + z * c;
            double rsp = 0;
            if (ox * ox + oz * oz < 2.0 * 2.0)
               rsp = 1.0;
            if ((ox - 0.8) * (ox - 0.8) + oz * oz < 0.6 * 0.6)
               rsp = 1.6;
            wepl += rsp * dz * slant;
         }
         wepl += rnd.Gaus(0, 0.05);

         const double xu = x * (Sx + Zux) / Sx, yu = y * (Sy + Zuy) / Sy;
         const double xd = x * (Sx + Zdx) / Sx, yd = y * (Sy + Zdy) / Sy;
         nt.Fill(200,
                 TMath::Nint((xu - xuOff) / pitch + 383.5),
                 TMath::Nint((yu - yuOff) / pitch + 383.5),
                 TMath::Nint((xd - xdOff) / pitch + 383.5),
                 TMath::Nint((yd - ydOff) / pitch + 383.5),
                 wepl, wepl + 0.1, 0, t);
      }
   }
   nt.Write();
}
