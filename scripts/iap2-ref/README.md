# iap2 reference tooling

Not part of the library. Tools used to build and check `libs/iap2/tests.yaml`.

- `gen_tests.py`: generates tests.yaml (needs PyYAML). Run from a scratch
  directory: `python3 -I gen_tests.py`, then copy `tests.yaml` into `libs/iap2/`.
- `refcheck/`: runs every case against carjack's `iap2-proto` (the reference), which Cargo
  fetches at a pinned commit.
  `CARGO_NET_GIT_FETCH_WITH_CLI=true cargo run -q -- ../../../libs/iap2/tests.yaml`

Expected: 8 cases differ from the reference, all where the spec is deliberately
stricter or the reference has a bug. See NOTES.md, "Spec reference checks".
