# iap2

A Rust crate for the iAP2 byte formats a CarPlay head unit and an iPhone use
before video starts: the checksum, link packets and stream splitting, the
detect sequence, link synchronization (SYN) parameters, control session
messages, parameter groups, strings and integers. No timers, retransmission or
session logic.

Standard library only.

## Clean room

Written clean room from `libs/iap2/SPEC.md` and `libs/iap2/tests.yaml` only,
with `libs/iap2/README.md` and the since-removed `libs/iap2/INSTALL.md` for context. No other
iAP2 implementation was read.

## API

Spec functions map to Rust functions of the same name (`checksum`,
`encode_packet`, `split_stream`, `decode_syn`, `encode_message`,
`decode_group`, `encode_uint` and so on). Fields use fixed-width types (`u8`,
`u16`), so most range errors cannot be written; `checked_int` converts a wide
integer from an untyped source into a field type and fails with
`Error::OutOfRange`. Every other failure is a variant of `Error`.

## Tests

```sh
cd crates/iap2
cargo test
```

`tests/conformance.rs` loads `../../libs/iap2/tests.yaml` at test time and runs
all 141 cases. Unit tests in `src/lib.rs` cover the round trips and size limits
the YAML does not.
