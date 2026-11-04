// Export a ROOT TNtuple / TTree to the table formats read by pct-recon.
//
//   root -l -b -q 'export_ntuple.C("WEPLator.root", "WEPLator.bin")'
//   root -l -b -q 'export_ntuple.C("TD.root", "TD.txt")'
//   root -l -b -q 'export_ntuple.C("Hull.root", "Hull.bin", "ntuple")'
//
// An output name ending in .bin gives the compact PDPTBL1 binary table
// (magic "PDPTBL1\0", uint32 column count, per column uint16 name length +
// name, uint64 row count, then all values as little-endian float32, row by
// row); anything else a text table with a header line of the branch names.
// Every branch must hold a single number (as the TNtuples of pCT_sim do).

#include "TFile.h"
#include "TTree.h"
#include "TBranch.h"
#include "TLeaf.h"
#include "TObjArray.h"
#include <cstdio>
#include <cstring>
#include <string>
#include <vector>

void export_ntuple(const char *input, const char *output, const char *tree_name = "ntuple")
{
  TFile *f = TFile::Open(input);
  if (!f || f->IsZombie()) { printf("cannot open %s\n", input); return; }
  TTree *tree = (TTree *)f->Get(tree_name);
  if (!tree) { printf("no tree '%s' in %s\n", tree_name, input); return; }

  TObjArray *branches = tree->GetListOfBranches();
  int ncols = branches->GetEntries();
  std::vector<std::string> names(ncols);
  std::vector<float> values(ncols, 0.f);
  std::vector<double> dvalues(ncols, 0.);
  std::vector<int> ivalues(ncols, 0);
  std::vector<int> kind(ncols, 0); // 0 float, 1 double, 2 int
  for (int c = 0; c < ncols; c++) {
    TBranch *b = (TBranch *)branches->At(c);
    names[c] = b->GetName();
    TLeaf *leaf = b->GetLeaf(b->GetName());
    std::string t = leaf ? leaf->GetTypeName() : "Float_t";
    if (t == "Double_t") { kind[c] = 1; tree->SetBranchAddress(b->GetName(), &dvalues[c]); }
    else if (t == "Int_t" || t == "UInt_t" || t == "Short_t" || t == "Bool_t") { kind[c] = 2; tree->SetBranchAddress(b->GetName(), &ivalues[c]); }
    else tree->SetBranchAddress(b->GetName(), &values[c]);
  }

  Long64_t n = tree->GetEntries();
  std::string out = output;
  bool binary = out.size() > 4 && out.compare(out.size() - 4, 4, ".bin") == 0;
  FILE *fp = fopen(output, binary ? "wb" : "w");
  if (!fp) { printf("cannot write %s\n", output); return; }

  if (binary) {
    fwrite("PDPTBL1\0", 1, 8, fp);
    unsigned int nc = ncols;
    fwrite(&nc, 4, 1, fp);
    for (int c = 0; c < ncols; c++) {
      unsigned short len = names[c].size();
      fwrite(&len, 2, 1, fp);
      fwrite(names[c].c_str(), 1, len, fp);
    }
    unsigned long long nrows = n;
    fwrite(&nrows, 8, 1, fp);
  } else {
    for (int c = 0; c < ncols; c++) fprintf(fp, "%s%s", c ? " " : "", names[c].c_str());
    fprintf(fp, "\n");
  }

  std::vector<float> row(ncols);
  for (Long64_t i = 0; i < n; i++) {
    tree->GetEntry(i);
    for (int c = 0; c < ncols; c++)
      row[c] = kind[c] == 1 ? (float)dvalues[c] : kind[c] == 2 ? (float)ivalues[c] : values[c];
    if (binary) fwrite(row.data(), 4, ncols, fp);
    else {
      for (int c = 0; c < ncols; c++) fprintf(fp, "%s%.9g", c ? " " : "", row[c]);
      fprintf(fp, "\n");
    }
    if (i % 1000000 == 0 && i) printf("%lld / %lld\n", i, n);
  }
  fclose(fp);
  printf("%s: %lld rows, %d columns -> %s\n", input, n, ncols, output);
}
