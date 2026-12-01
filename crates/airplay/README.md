# airplay

The byte formats of the AirPlay sender side: TLV8, channel keys and nonces, the encrypted
control and events framing, the screen stream, audio packets and format bits, H.264 packaging and HID touch reports.

Written clean room from `libs/airplay/SPEC.md` and `libs/airplay/tests.yaml` only, without
reading any other AirPlay, CarPlay or HomeKit implementation. Runtime dependencies are the
RustCrypto primitives `chacha20poly1305`, `hkdf` and `sha2`.

## Tests

```sh
cd crates/airplay
cargo test
```

`tests/conformance.rs` runs all 160 cases in `libs/airplay/tests.yaml` and fails on an unknown
function or a changed case count. Unit tests in `src/tests.rs` cover round trips the YAML does
not: sealing then opening channel and screen frames, AVCC split after join, and TLV8 decode
after encode.
