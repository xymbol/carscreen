//! Byte formats of the AirPlay sender side, as described in
//! `libs/airplay/SPEC.md`: TLV8, channel keys and nonces, encrypted channel
//! framing, the screen stream, audio packets, H.264 packaging and HID touch reports.
//!
//! Every function is pure. Bad input comes back as an [`Error`].

mod audio;
mod error;
mod frames;
mod h264;
mod hid;
mod keys;
mod screen;
mod tlv8;

pub use audio::{
    AUDIO_OVERHEAD, AudioFormat, Codec, MAX_AUDIO_PACKET, MAX_AUDIO_PAYLOAD, OpenedAudio,
    RTP_HEADER_LEN, RtpHeader, SealedAudio, audio_format, audio_format_bit, open_audio_packet,
    seal_audio_packet,
};
pub use error::{Error, Result};
pub use frames::{DEFAULT_MAX_CHUNK, Opened, Sealed, open_frames, seal_frames};
pub use h264::{AvcConfig, avc_config, join_avcc, parse_avc_config, split_annexb, split_avcc};
pub use hid::{HidField, MAX_INPUT_FIELDS, Touch, hid_input_fields, hid_read, hid_touches};
pub use keys::{
    Channel, ChannelKeys, KEY_LEN, NONCE_LEN, Side, TAG_LEN, channel_keys, hkdf_sha512, nonce,
};
pub use screen::{
    FIRST_FRAME_MARKER, HEADER_LEN, MAX_BODY_SIZE, Opcode, PARAM_LEN, PARAM_SLOTS, ScreenFrame,
    ScreenHeader, ScreenRead, decode_f32_pair, decode_screen_header, encode_f32_pair,
    encode_screen_header, flags, open_screen_frame, seal_screen_frame,
};
pub use tlv8::{Tlv8Item, tlv8_decode, tlv8_encode};

#[cfg(test)]
mod tests;
