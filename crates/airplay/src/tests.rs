//! Round trips that tests.yaml does not cover.

use super::*;

const KEY: [u8; 32] = [0x42; 32];

fn pattern(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i * 7) as u8).collect()
}

#[test]
fn channel_frames_open_what_seal_wrote() {
    for (len, max_chunk) in [(0, 1024), (1, 1024), (1024, 1024), (3000, 1024), (10, 3)] {
        let plaintext = pattern(len);
        let sealed = seal_frames(&KEY, 11, &plaintext, max_chunk).unwrap();
        let opened = open_frames(&KEY, 11, &sealed.data).unwrap();
        assert_eq!(opened.plaintext, plaintext);
        assert_eq!(opened.counter, sealed.counter);
        assert!(opened.rest.is_empty());
    }
}

#[test]
fn channel_frames_split_across_reads() {
    let sealed = seal_frames(&KEY, 0, &pattern(2500), 1024).unwrap();
    let (first, second) = sealed.data.split_at(1500);
    let opened = open_frames(&KEY, 0, first).unwrap();
    assert_eq!(opened.counter, 1);
    let mut buffer = opened.rest.to_vec();
    buffer.extend_from_slice(second);
    let more = open_frames(&KEY, opened.counter, &buffer).unwrap();
    assert_eq!([opened.plaintext, more.plaintext].concat(), pattern(2500));
    assert_eq!(more.counter, 3);
}

#[test]
fn screen_frames_open_what_seal_wrote() {
    let header = ScreenHeader {
        marker: FIRST_FRAME_MARKER,
        ..ScreenHeader::new(Opcode::VideoFrame)
    }
    .with_params(&[7u64.to_le_bytes()])
    .unwrap();
    let video = seal_screen_frame(&KEY, 5, &header, &pattern(300)).unwrap();
    assert_eq!(video.counter, 6);

    let config = ScreenHeader {
        flags: flags::ENCRYPTED,
        ..ScreenHeader::new(Opcode::VideoConfig)
    };
    let clear = seal_screen_frame(&KEY, video.counter, &config, &pattern(20)).unwrap();
    assert_eq!(clear.counter, 6);

    let stream = [video.data, clear.data].concat();
    let ScreenRead::Complete(first) = open_screen_frame(&KEY, 5, &stream).unwrap() else {
        panic!("first frame incomplete");
    };
    assert_eq!(first.header.opcode, Opcode::VideoFrame);
    assert_eq!(first.header.body_size, 316);
    assert_eq!(first.header.params, header.params);
    assert_eq!(first.payload, pattern(300));
    assert_eq!(first.counter, 6);

    let ScreenRead::Complete(second) = open_screen_frame(&KEY, first.counter, first.rest).unwrap()
    else {
        panic!("second frame incomplete");
    };
    assert_eq!(second.header.opcode, Opcode::VideoConfig);
    assert_eq!(second.payload, pattern(20));
    assert_eq!(second.counter, 6);
    assert!(second.rest.is_empty());
}

#[test]
fn split_avcc_inverts_join_avcc() {
    let nals = [pattern(1), pattern(2), pattern(700)];
    let joined = join_avcc(&nals).unwrap();
    assert_eq!(split_avcc(&joined).unwrap(), nals);
}

#[test]
fn annexb_to_avcc_and_back() {
    let stream = [
        &[0, 0, 0, 1][..],
        &[0x09, 0xf0],
        &[0, 0, 1],
        &[0x65, 0x88, 0x00, 0x00, 0x03, 0x01],
    ]
    .concat();
    let nals = split_annexb(&stream).unwrap();
    let avcc = join_avcc(&nals).unwrap();
    assert_eq!(split_avcc(&avcc).unwrap(), nals);
}

#[test]
fn tlv8_decode_inverts_encode() {
    let items = vec![
        Tlv8Item::new(6, [1]),
        Tlv8Item::new(3, pattern(600)),
        Tlv8Item::new(9, []),
        Tlv8Item::new(5, pattern(510)),
        Tlv8Item::new(1, [0xaa]),
        Tlv8Item::new(0xff, []),
        Tlv8Item::new(1, [0xbb]),
    ];
    assert_eq!(tlv8_decode(&tlv8_encode(&items)).unwrap(), items);
}

#[test]
fn avc_config_parses_back() {
    let sps = [
        vec![0x67, 0x64, 0x00, 0x1f, 0xac],
        vec![0x67, 0x42, 0xc0, 0x1e],
    ];
    let pps = [vec![0x68, 0xee, 0x3c, 0x80]];
    let parsed = parse_avc_config(&avc_config(&sps, &pps).unwrap()).unwrap();
    assert_eq!(
        (parsed.profile, parsed.level, parsed.length_size),
        (0x64, 0x1f, 4)
    );
    assert_eq!(parsed.sps, sps);
    assert_eq!(parsed.pps, pps);
}

#[test]
fn hostile_report_count_is_an_error() {
    // Report size 1, report count 0xffffffff, input (data, variable).
    let descriptor = [0x75, 0x01, 0x97, 0xff, 0xff, 0xff, 0xff, 0x81, 0x02];
    assert_eq!(hid_input_fields(&descriptor), Err(Error::TooManyFields));
}
