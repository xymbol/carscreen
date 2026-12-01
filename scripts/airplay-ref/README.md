# airplay reference tooling

Spec-side tools for `libs/airplay/`. Not part of the library.

- `gen_tests.py`: a Python model of every function in SPEC.md on standard primitives, plus
  the cases. Run from a scratch directory:
  `uv run --no-project --with cryptography --with pyyaml python -I gen_tests.py`, then copy
  `tests.yaml` into `libs/airplay/`.

The model was checked against an independent implementation's codecs: 14 agree, 0 differ (NOTES.md,
"Spec reference checks").
