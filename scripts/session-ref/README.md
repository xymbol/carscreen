# session reference tooling

Spec-side tools for `libs/session/`. Not part of the library.

- `gen_tests.py`: models for SRP, timing, the media clock, audio setup and the modes rules,
  plus cases. The modes model restates SPEC.md "Modes" (catplay read for behaviour);
  nothing in it is copied. From a scratch directory:
  `uv run --no-project --with pyyaml python -I gen_tests.py`, then copy `tests.yaml` into
  `libs/session/`.

The SRP model was checked live: a Python pair-setup client built on it completed M1 to M4
against an independent receiver, and the receiver's proof matched the model's expected proof.
