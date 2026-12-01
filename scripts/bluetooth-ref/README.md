# bluetooth reference tooling

Spec-side tools for `libs/bluetooth/`. Not part of the product.

- `gen_replay.py`: writes `replay.yaml`, scripted head-unit conversations for the offline test.
  From a scratch directory: `uv run --no-project --with pyyaml python -I gen_replay.py`, then
  copy `replay.yaml` into `libs/bluetooth/`.

The SYN is the CFMOTO 1000MT-X dash's, via carjack's tests (MIT or Apache-2.0). Message
parameter ids match carjack's iAP2 implementation. Certificates and signatures are synthetic.
