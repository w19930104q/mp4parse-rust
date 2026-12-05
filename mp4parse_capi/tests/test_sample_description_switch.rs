use mp4parse_capi::*;
use std::io::{Cursor, Read};
use std::os::raw::c_void;

extern "C" fn read_cursor(buf: *mut u8, size: usize, userdata: *mut c_void) -> isize {
    let cursor = unsafe { &mut *(userdata as *mut Cursor<std::vec::Vec<u8>>) };
    let dst = unsafe { std::slice::from_raw_parts_mut(buf, size) };
    match cursor.read(dst) {
        Ok(read) => read as isize,
        Err(_) => -1,
    }
}

fn box_(name: &[u8; 4], payload: std::vec::Vec<u8>) -> std::vec::Vec<u8> {
    let mut result = std::vec::Vec::with_capacity(8 + payload.len());
    result.extend_from_slice(&(8u32 + payload.len() as u32).to_be_bytes());
    result.extend_from_slice(name);
    result.extend_from_slice(&payload);
    result
}

fn full_box(
    name: &[u8; 4],
    version: u8,
    flags: u32,
    payload: std::vec::Vec<u8>,
) -> std::vec::Vec<u8> {
    let mut content = std::vec::Vec::with_capacity(4 + payload.len());
    content.push(version);
    content.extend_from_slice(&flags.to_be_bytes()[1..]);
    content.extend_from_slice(&payload);
    box_(name, content)
}

fn u16_be(value: u16) -> [u8; 2] {
    value.to_be_bytes()
}

fn u32_be(value: u32) -> [u8; 4] {
    value.to_be_bytes()
}

fn avc_config(profile_marker: u8) -> std::vec::Vec<u8> {
    std::vec![
        1,                     // configurationVersion
        0x42 + profile_marker, // AVCProfileIndication
        0x00,                  // profile_compatibility
        0x1f,                  // AVCLevelIndication
        0xff,                  // lengthSizeMinusOne = 3 (4-byte NAL lengths)
        0xe1,                  // one SPS
        0x00,
        0x04, // SPS length
        profile_marker,
        0x67,
        0x42,
        0x00, // distinct SPS content
        0x01, // one PPS
        0x00,
        0x03, // PPS length
        profile_marker,
        0x68,
        0xce, // distinct PPS content
    ]
}

fn video_sample_entry(width: u16, height: u16, config: &[u8]) -> std::vec::Vec<u8> {
    let mut payload = std::vec::Vec::new();
    payload.extend_from_slice(&[0u8; 6]); // reserved
    payload.extend_from_slice(&u16_be(1)); // data_reference_index
    payload.extend_from_slice(&[0u8; 16]); // reserved VisualSampleEntry fields
    payload.extend_from_slice(&u16_be(width));
    payload.extend_from_slice(&u16_be(height));
    payload.extend_from_slice(&u32_be(0x0048_0000)); // 72 dpi horizontal
    payload.extend_from_slice(&u32_be(0x0048_0000)); // 72 dpi vertical
    payload.extend_from_slice(&u32_be(0)); // reserved
    payload.extend_from_slice(&u16_be(1)); // frame_count
    payload.extend_from_slice(&[0u8; 32]); // compressorname
    payload.extend_from_slice(&u16_be(0x0018)); // depth
    payload.extend_from_slice(&(-1i16).to_be_bytes()); // pre_defined
    payload.extend_from_slice(&box_(b"avcC", config.to_vec()));
    box_(b"avc1", payload)
}

fn build_stbl(second_description_index: u32, chunk_offsets: &[u32]) -> std::vec::Vec<u8> {
    let first_config = avc_config(1);
    let second_config = avc_config(2);
    let stsd_payload = {
        let mut payload = std::vec::Vec::new();
        payload.extend_from_slice(&u32_be(2)); // entry_count
        payload.extend_from_slice(&video_sample_entry(16, 16, &first_config));
        payload.extend_from_slice(&video_sample_entry(32, 24, &second_config));
        payload
    };
    let stsd = full_box(b"stsd", 0, 0, stsd_payload);

    let stts = full_box(
        b"stts",
        0,
        0,
        [
            u32_be(1).as_slice(),
            u32_be(4).as_slice(),    // four samples
            u32_be(1000).as_slice(), // each lasts 1000 track ticks
        ]
        .concat(),
    );

    let stsc = full_box(
        b"stsc",
        0,
        0,
        [
            u32_be(2).as_slice(),
            // chunk 1: two samples use description 1
            u32_be(1).as_slice(),
            u32_be(2).as_slice(),
            u32_be(1).as_slice(),
            // chunk 2: two samples use the switch description
            u32_be(2).as_slice(),
            u32_be(2).as_slice(),
            u32_be(second_description_index).as_slice(),
        ]
        .concat(),
    );

    let sample_sizes = [10u32, 12, 20, 24];
    let mut stsz_payload = std::vec::Vec::new();
    stsz_payload.extend_from_slice(&u32_be(0)); // per-sample sizes are listed
    stsz_payload.extend_from_slice(&u32_be(sample_sizes.len() as u32));
    for size in sample_sizes {
        stsz_payload.extend_from_slice(&u32_be(size));
    }
    let stsz = full_box(b"stsz", 0, 0, stsz_payload);

    let mut stco_payload = std::vec::Vec::new();
    stco_payload.extend_from_slice(&u32_be(chunk_offsets.len() as u32));
    for offset in chunk_offsets {
        stco_payload.extend_from_slice(&u32_be(*offset));
    }
    let stco = full_box(b"stco", 0, 0, stco_payload);

    // Mark the first sample of each description/chunk as a sync sample.
    let stss = full_box(
        b"stss",
        0,
        0,
        [
            u32_be(2).as_slice(),
            u32_be(1).as_slice(),
            u32_be(3).as_slice(),
        ]
        .concat(),
    );

    box_(b"stbl", [stsd, stts, stsc, stsz, stco, stss].concat())
}

fn build_moov(second_description_index: u32, chunk_offsets: &[u32]) -> std::vec::Vec<u8> {
    let mvhd_payload = [
        u32_be(0).as_slice(),           // creation
        u32_be(0).as_slice(),           // modification
        u32_be(1000).as_slice(),        // timescale
        u32_be(4000).as_slice(),        // duration
        u32_be(0x0001_0000).as_slice(), // rate
        u16_be(0x0100).as_slice(),      // volume
        u16_be(0).as_slice(),           // reserved
        u32_be(0).as_slice(),
        u32_be(0).as_slice(),
        // identity matrix
        u32_be(0x0001_0000).as_slice(),
        u32_be(0).as_slice(),
        u32_be(0).as_slice(),
        u32_be(0).as_slice(),
        u32_be(0x0001_0000).as_slice(),
        u32_be(0).as_slice(),
        u32_be(0).as_slice(),
        u32_be(0).as_slice(),
        u32_be(0x4000_0000).as_slice(),
        // pre-defined
        u32_be(0).as_slice(),
        u32_be(0).as_slice(),
        u32_be(0).as_slice(),
        u32_be(0).as_slice(),
        u32_be(0).as_slice(),
        u32_be(0).as_slice(),
        u32_be(2).as_slice(), // next track ID
    ]
    .concat();
    let mvhd = full_box(b"mvhd", 0, 0, mvhd_payload);

    let tkhd_payload = [
        u32_be(0).as_slice(),    // creation
        u32_be(0).as_slice(),    // modification
        u32_be(1).as_slice(),    // track ID
        u32_be(0).as_slice(),    // reserved
        u32_be(4000).as_slice(), // duration
        u32_be(0).as_slice(),
        u32_be(0).as_slice(),
        u16_be(0).as_slice(), // layer
        u16_be(0).as_slice(), // alternate group
        u16_be(0).as_slice(), // volume
        u16_be(0).as_slice(), // reserved
        // identity matrix
        u32_be(0x0001_0000).as_slice(),
        u32_be(0).as_slice(),
        u32_be(0).as_slice(),
        u32_be(0).as_slice(),
        u32_be(0x0001_0000).as_slice(),
        u32_be(0).as_slice(),
        u32_be(0).as_slice(),
        u32_be(0).as_slice(),
        u32_be(0x4000_0000).as_slice(),
        u32_be(32 << 16).as_slice(), // display width
        u32_be(24 << 16).as_slice(), // display height
    ]
    .concat();
    let tkhd = full_box(b"tkhd", 0, 0x0000_0003, tkhd_payload);

    let mdhd_payload = [
        u32_be(0).as_slice(),      // creation
        u32_be(0).as_slice(),      // modification
        u32_be(1000).as_slice(),   // timescale
        u32_be(4000).as_slice(),   // duration
        u16_be(0x55c4).as_slice(), // language: und
        u16_be(0).as_slice(),      // pre-defined
    ]
    .concat();
    let mdhd = full_box(b"mdhd", 0, 0, mdhd_payload);

    let hdlr = full_box(
        b"hdlr",
        0,
        0,
        [
            u32_be(0).as_slice(), // pre-defined
            b"vide",
            u32_be(0).as_slice(), // reserved
            u32_be(0).as_slice(),
            u32_be(0).as_slice(),
            b"VideoHandler\0",
        ]
        .concat(),
    );

    let minf = box_(b"minf", build_stbl(second_description_index, chunk_offsets));
    let mdia = box_(b"mdia", [mdhd, hdlr, minf].concat());
    let trak = box_(b"trak", [tkhd, mdia].concat());
    box_(b"moov", [mvhd, trak].concat())
}

fn build_file(second_description_index: u32) -> std::vec::Vec<u8> {
    let sample_payloads: [std::vec::Vec<u8>; 4] = [
        std::vec![0x10; 10],
        std::vec![0x11; 12],
        std::vec![0x20; 20],
        std::vec![0x21; 24],
    ];
    let mdat_payload = sample_payloads.concat();
    let ftyp = box_(
        b"ftyp",
        [
            b"isom".as_slice(),
            u32_be(0x0000_0200).as_slice(),
            b"isom".as_slice(),
        ]
        .concat(),
    );

    // The offset values do not change box sizes, so build once to measure moov.
    let provisional_moov = build_moov(second_description_index, &[0, 22]);
    let mdat_data_start = (ftyp.len() + provisional_moov.len() + 8) as u32;
    let moov = build_moov(
        second_description_index,
        &[mdat_data_start, mdat_data_start + 22],
    );
    debug_assert_eq!(moov.len(), provisional_moov.len());

    [ftyp, moov, box_(b"mdat", mdat_payload)].concat()
}

fn parse_file(bytes: &[u8]) -> *mut Mp4parseParser {
    let mut cursor = Cursor::new(bytes.to_vec());
    let io = Mp4parseIo {
        read: Some(read_cursor),
        userdata: &mut cursor as *mut Cursor<std::vec::Vec<u8>> as *mut c_void,
    };

    let mut parser = std::ptr::null_mut();
    let rv = unsafe { mp4parse_new(&io, &mut parser) };
    assert_eq!(rv, Mp4parseStatus::Ok);
    assert!(!parser.is_null());
    parser
}

#[test]
fn switched_video_track_uses_per_sample_description_index() {
    let bytes = build_file(2);
    let parser = parse_file(&bytes);

    unsafe {
        let mut track_count = 0;
        assert_eq!(
            mp4parse_get_track_count(parser, &mut track_count),
            Mp4parseStatus::Ok
        );
        assert_eq!(track_count, 1);

        let mut track_info = Mp4parseTrackInfo::default();
        assert_eq!(
            mp4parse_get_track_info(parser, 0, &mut track_info),
            Mp4parseStatus::Ok
        );
        assert_eq!(track_info.track_type, Mp4parseTrackType::Video);
        assert_eq!(track_info.track_id, 1);

        let mut video_info = Mp4parseTrackVideoInfo::default();
        assert_eq!(
            mp4parse_get_track_video_info(parser, 0, &mut video_info),
            Mp4parseStatus::Ok
        );
        assert_eq!(video_info.sample_info_count, 2);

        let first = &*video_info.sample_info;
        let second = &*video_info.sample_info.offset(1);
        assert_eq!(first.codec_type, Mp4parseCodec::Avc);
        assert_eq!(second.codec_type, Mp4parseCodec::Avc);
        assert_eq!((first.image_width, first.image_height), (16, 16));
        assert_eq!((second.image_width, second.image_height), (32, 24));
        assert_eq!(first.extra_data.length, avc_config(1).len());
        assert_eq!(second.extra_data.length, avc_config(2).len());
        let first_config =
            std::slice::from_raw_parts(first.extra_data.data, first.extra_data.length);
        let second_config =
            std::slice::from_raw_parts(second.extra_data.data, second.extra_data.length);
        assert_eq!(first_config, avc_config(1).as_slice());
        assert_eq!(second_config, avc_config(2).as_slice());

        let mut indices = Mp4parseByteData::default();
        assert_eq!(
            mp4parse_get_indice_table(parser, track_info.track_id, &mut indices),
            Mp4parseStatus::Ok
        );
        assert_eq!(indices.length, 4);

        let sample_payload_len = [10usize, 12, 20, 24].iter().sum::<usize>();
        let mdat_data_start = (bytes.len() - sample_payload_len) as u64;
        let expected_starts = [
            mdat_data_start,
            mdat_data_start + 10,
            mdat_data_start + 22,
            mdat_data_start + 42,
        ];
        let expected_ends = [
            mdat_data_start + 10,
            mdat_data_start + 22,
            mdat_data_start + 42,
            mdat_data_start + 66,
        ];
        let expected_description_indices = [1u32, 1, 2, 2];
        let expected_sync = [true, false, true, false];

        for i in 0..indices.length {
            let sample = &*indices.indices.add(i);
            assert_eq!(sample.start_offset.0, expected_starts[i]);
            assert_eq!(sample.end_offset.0, expected_ends[i]);
            assert_eq!(sample.start_decode.0, (i as i64) * 1000);
            assert_eq!(sample.start_composition.0, (i as i64) * 1000);
            assert_eq!(
                sample.end_composition.0,
                if i == 3 { 4000 } else { (i as i64 + 1) * 1000 }
            );
            assert_eq!(sample.sync, expected_sync[i]);
            assert_eq!(
                sample.sample_description_index,
                expected_description_indices[i]
            );

            let description = &*video_info
                .sample_info
                .add((sample.sample_description_index - 1) as usize);
            let expected_dimensions = if sample.sample_description_index == 1 {
                (16, 16)
            } else {
                (32, 24)
            };
            assert_eq!(
                (description.image_width, description.image_height),
                expected_dimensions
            );

            let sample_start = sample.start_offset.0 as usize;
            let sample_end = sample.end_offset.0 as usize;
            let built_payload = match i {
                0 => &[0x10u8; 10][..],
                1 => &[0x11u8; 12][..],
                2 => &[0x20u8; 20][..],
                _ => &[0x21u8; 24][..],
            };
            assert_eq!(&bytes[sample_start..sample_end], built_payload);
        }

        // The payload bytes at the indexed ranges are exactly the four built samples.
        assert_eq!(
            &bytes[expected_starts[0] as usize..expected_ends[0] as usize],
            &[0x10u8; 10]
        );
        assert_eq!(
            &bytes[expected_starts[1] as usize..expected_ends[1] as usize],
            &[0x11u8; 12]
        );
        assert_eq!(
            &bytes[expected_starts[2] as usize..expected_ends[2] as usize],
            &[0x20u8; 20]
        );
        assert_eq!(
            &bytes[expected_starts[3] as usize..expected_ends[3] as usize],
            &[0x21u8; 24]
        );

        mp4parse_free(parser);
    }
}

#[test]
fn out_of_range_description_index_does_not_fall_back_to_first_description() {
    for bad_index in [0u32, 3] {
        let bytes = build_file(bad_index);
        let parser = parse_file(&bytes);

        unsafe {
            let mut track_info = Mp4parseTrackInfo::default();
            assert_eq!(
                mp4parse_get_track_info(parser, 0, &mut track_info),
                Mp4parseStatus::Ok
            );

            let mut video_info = Mp4parseTrackVideoInfo::default();
            assert_eq!(
                mp4parse_get_track_video_info(parser, 0, &mut video_info),
                Mp4parseStatus::Ok
            );
            assert_eq!(video_info.sample_info_count, 2);

            let mut indices = Mp4parseByteData::default();
            let rv = mp4parse_get_indice_table(parser, track_info.track_id, &mut indices);
            assert_eq!(rv, Mp4parseStatus::Invalid);
            assert_eq!(indices.length, 0);
            assert!(indices.indices.is_null());

            mp4parse_free(parser);
        }
    }
}
